//! The server side of the app: a control task, and one stream task per visible
//! terminal block.
//!
//! The UI never talks to the server directly. It sends [`Command`]s and
//! receives [`Event`]s, and reads the grid through [`Shared`].

use crate::control::{ControlClient, ControlConnection};
use crate::data::DataConnection;
use crate::keymap::KeyEvent;
use crate::proto::{self, ClientInfo};
use crate::stream::{RexMessage, TerminalItem, TerminalStream};
use crate::terminal::{Palette, Terminal};
use crate::transport::UnixTransport;
use anyhow::{Context, Result, anyhow};
use futures_util::SinkExt;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// How much of the screen to ask `format` for when seeding the grid.
const SEED_MAX_BYTES: u64 = 256 * 1024;

/// What the UI asks the server to do.
#[derive(Debug, Clone)]
pub enum Command {
    Key(KeyEvent),
    Paste(String),
    /// The pane's new size. Applied once this client owns the block.
    Resize { cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32 },
}

/// What the backend tells the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// The first event: how to reach the backend and read the grid.
    Ready { commands: mpsc::UnboundedSender<Command>, shared: Arc<Shared> },
    Attached { block_id: String, label: String },
    /// The grid changed. Sent once until the UI clears `Shared::dirty`.
    Redraw,
    /// The server's authoritative size for the block.
    Resized { cols: u16, rows: u16 },
    ChildExited { exit_code: i32 },
    Failed(String),
}

/// State the UI reads and the stream task writes.
///
/// Each stream task is the only writer of its block's grid and the UI only
/// reads it, so the lock is held briefly by one writer and one reader.
pub struct Shared {
    pub terminal: Mutex<Terminal>,
    dirty: AtomicBool,
}

impl Shared {
    fn new(terminal: Terminal) -> Self {
        Self { terminal: Mutex::new(terminal), dirty: AtomicBool::new(false) }
    }

    /// Called by the UI once it has drawn, so the next change sends a redraw.
    pub fn clear_dirty(&self) {
        self.dirty.store(false, Ordering::Release);
    }
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = self.terminal.lock().map(|terminal| terminal.size()).ok();
        f.debug_struct("Shared")
            .field("size", &size)
            .field("dirty", &self.dirty.load(Ordering::Acquire))
            .finish()
    }
}

type Output = iced::futures::channel::mpsc::Sender<Event>;

/// Connects, attaches to one terminal, and serves the UI until it stops.
///
/// Any failure is reported as [`Event::Failed`] rather than returned, because
/// this runs as an iced subscription with nowhere to hand an error.
pub async fn run(endpoint: String, mut output: Output) {
    if let Err(error) = serve(endpoint, &mut output).await {
        let _ = output.send(Event::Failed(format!("{error:#}"))).await;
    }
}

async fn serve(endpoint: String, output: &mut Output) -> Result<()> {
    let transport = UnixTransport::new(&endpoint)?;

    let connection = ControlConnection::open(
        &transport,
        ClientInfo::app("chicxulub", env!("CARGO_PKG_VERSION")),
        None,
    )
    .await?;
    let (control, mut events) = connection.spawn();

    let bootstrap = control
        .call(
            "session.bootstrap",
            json!({
                "event_scope": "session",
                "data_tickets": [{
                    "creator_name": "com.superlogical.terminal",
                    "data_ref_id": "terminal",
                    "subprotocol": proto::TERMINAL_SUBPROTOCOL,
                }],
            }),
        )
        .await?
        .payload;

    let attach = Attachment::from_bootstrap(&bootstrap)?;

    // The block a person is typing in is taken, not requested: when clients
    // disagree about a size, the block follows its owner.
    control
        .call(
            "session.own_block",
            json!({
                "session_id": attach.session_id,
                "block_ids": [attach.block_id],
                "mode": "take",
            }),
        )
        .await
        .context("taking ownership of the block")?;

    // Seed the grid before the stream opens. The stream's own opening snapshot
    // is in Ghostty's format, which rio-vt can't read.
    let mut terminal = Terminal::new(80, 24);
    seed_grid(&control, &attach, &mut terminal).await?;

    let shared = Arc::new(Shared::new(terminal));
    let (command_tx, command_rx) = mpsc::unbounded_channel::<Command>();

    output
        .send(Event::Ready { commands: command_tx, shared: Arc::clone(&shared) })
        .await
        .map_err(|_| anyhow!("the UI stopped listening"))?;
    output
        .send(Event::Attached {
            block_id: attach.block_id.clone(),
            label: attach.label.clone(),
        })
        .await
        .ok();

    let data = DataConnection::open(&transport, proto::TERMINAL_SUBPROTOCOL, &attach.ticket)
        .await
        .context("opening the terminal's data stream")?;

    tokio::spawn(stream_task(data, Arc::clone(&shared), output.clone()));

    // Drain server events so the connection never falls behind. Milestone 3
    // turns these into the session model.
    tokio::spawn(async move { while events.recv().await.is_some() {} });

    command_task(control, attach, command_rx, Arc::clone(&shared)).await;
    Ok(())
}

/// The block this client shows, and how to reach it.
#[derive(Debug, Clone)]
struct Attachment {
    session_id: String,
    block_id: String,
    label: String,
    ticket: String,
}

impl Attachment {
    fn from_bootstrap(bootstrap: &Value) -> Result<Self> {
        let ticket = bootstrap
            .get("data_tickets")
            .and_then(Value::as_array)
            .and_then(|tickets| tickets.first())
            .ok_or_else(|| {
                anyhow!(
                    "no session has a visible terminal, so the server issued no data ticket. \
                     Create one with `rex new`."
                )
            })?;

        let field = |name: &str| -> Result<String> {
            ticket
                .get(name)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("the data ticket has no {name}"))
        };

        let block_id = field("block_id")?;
        let label = find_block_label(bootstrap, &block_id).unwrap_or_else(|| "shell".to_owned());

        Ok(Self {
            session_id: field("session_id")?,
            block_id,
            label,
            ticket: field("ticket")?,
        })
    }
}

/// Finds a block's label in the bootstrap's view, wherever it sits.
fn find_block_label(value: &Value, block_id: &str) -> Option<String> {
    match value {
        Value::Object(map) => {
            if map.get("block_id").and_then(Value::as_str) == Some(block_id)
                && let Some(label) = map.get("label").and_then(Value::as_str)
            {
                return Some(label.to_owned());
            }
            map.values().find_map(|child| find_block_label(child, block_id))
        }
        Value::Array(items) => items.iter().find_map(|item| find_block_label(item, block_id)),
        _ => None,
    }
}

/// Fills the grid from `format` with `format: "vt"`, which returns escape
/// sequences that redraw the screen with its colours, styles and cursor.
async fn seed_grid(
    control: &ControlClient,
    attach: &Attachment,
    terminal: &mut Terminal,
) -> Result<()> {
    let seed = control
        .call_block(
            "com.superlogical.terminal.format",
            &attach.session_id,
            &attach.block_id,
            json!({
                "format": "vt",
                "extra_cursor": true,
                "extra_modes": true,
                "extra_palette": true,
                "extra_scrolling_region": true,
                "extra_style": true,
                "extra_tabstops": true,
                "max_bytes": SEED_MAX_BYTES,
            }),
        )
        .await
        .context("reading the screen to seed the grid")?
        .payload;

    if let Some(content) = seed.get("content").and_then(Value::as_str) {
        terminal.feed(content.as_bytes());
    }
    Ok(())
}

/// Reads the stream, keeps the grid current, and nudges the UI.
async fn stream_task(mut data: DataConnection, shared: Arc<Shared>, mut output: Output) {
    let mut splitter = TerminalStream::new(data.channel_nonce());

    loop {
        let chunk = match data.next_chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                let _ = output.send(Event::Failed(format!("{error:#}"))).await;
                break;
            }
        };

        let mut changed = false;
        let mut notices = Vec::new();

        {
            // Held only to apply bytes: never across an await.
            let mut terminal = match shared.terminal.lock() {
                Ok(terminal) => terminal,
                Err(_) => break,
            };
            for item in splitter.feed(&chunk) {
                match item {
                    // Ghostty's format, which rio-vt can't read.
                    TerminalItem::SnapshotChunk(_) => {}
                    TerminalItem::Vt(bytes) => {
                        terminal.feed(&bytes);
                        changed = true;
                    }
                    TerminalItem::Rex(RexMessage::Resize(resize)) => {
                        terminal.resize(resize.cols as usize, resize.rows as usize);
                        changed = true;
                        notices.push(Event::Resized { cols: resize.cols, rows: resize.rows });
                    }
                    TerminalItem::Rex(RexMessage::Theme(theme)) => {
                        let mut palette = *terminal.palette();
                        apply_theme(&mut palette, &theme);
                        terminal.set_palette(palette);
                        changed = true;
                    }
                    TerminalItem::Rex(RexMessage::ChildExited(exited)) => {
                        notices.push(Event::ChildExited { exit_code: exited.exit_code });
                    }
                    TerminalItem::Rex(RexMessage::Unknown) => {}
                }
            }
        }

        for notice in notices {
            let _ = output.send(notice).await;
        }

        // One redraw in flight at a time, so a busy program can't outrun the
        // UI or make this task wait on it.
        if changed && !shared.dirty.swap(true, Ordering::AcqRel) {
            let _ = output.send(Event::Redraw).await;
        }
    }
}

fn apply_theme(palette: &mut Palette, theme: &crate::stream::Theme) {
    if let Some(color) = theme.foreground.as_deref().and_then(parse_hex) {
        palette.foreground = color;
    }
    if let Some(color) = theme.background.as_deref().and_then(parse_hex) {
        palette.background = color;
    }
    if let Some(color) = theme.cursor.as_deref().and_then(parse_hex) {
        palette.cursor = color;
    }
    // Each entry is `index=RRGGBB`.
    for entry in &theme.palette {
        let Some((index, color)) = entry.split_once('=') else { continue };
        let Ok(index) = index.trim().parse::<usize>() else { continue };
        if let (true, Some(color)) = (index < 256, parse_hex(color)) {
            palette.ansi[index] = color;
        }
    }
}

/// `RRGGBB` or `#RRGGBB`.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let text = text.trim().strip_prefix('#').unwrap_or(text.trim());
    if text.len() != 6 {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&text[range], 16).ok();
    Some([channel(0..2)?, channel(2..4)?, channel(4..6)?])
}

/// Sends the UI's commands to the server, one at a time and in order.
async fn command_task(
    control: ControlClient,
    attach: Attachment,
    mut commands: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
) {
    while let Some(command) = commands.recv().await {
        let result = match command {
            Command::Key(key) => control
                .call(
                    "client.key",
                    json!({
                        "session_id": attach.session_id,
                        "block_id": attach.block_id,
                        "key": key,
                    }),
                )
                .await
                .map(|_| ()),

            Command::Paste(text) => control
                .call(
                    "block.event",
                    json!({
                        "session_id": attach.session_id,
                        "block_id": attach.block_id,
                        "event": { "type": "paste", "payload": { "text": text } },
                    }),
                )
                .await
                .map(|_| ()),

            Command::Resize { cols, rows, cell_width_px, cell_height_px } => {
                // Resize our own grid at once so the view doesn't lag, then
                // tell the server, which confirms with a `resize` on the
                // stream.
                if let Ok(mut terminal) = shared.terminal.lock() {
                    terminal.resize(cols as usize, rows as usize);
                }
                control
                    .call_block(
                        "com.superlogical.terminal.resize",
                        &attach.session_id,
                        &attach.block_id,
                        json!({
                            "columns": cols,
                            "rows": rows,
                            "cell_width_px": cell_width_px,
                            "cell_height_px": cell_height_px,
                        }),
                    )
                    .await
                    .map(|_| ())
            }
        };

        // A failed key isn't worth tearing the app down for; the control task
        // reports a lost connection on its own.
        if let Err(error) = result {
            eprintln!("chicxulub: command failed: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colors_parse_with_and_without_a_hash() {
        assert_eq!(parse_hex("ff0000"), Some([255, 0, 0]));
        assert_eq!(parse_hex("#00ff00"), Some([0, 255, 0]));
        assert_eq!(parse_hex(" #0000ff "), Some([0, 0, 255]));
        assert_eq!(parse_hex("xyzxyz"), None);
        assert_eq!(parse_hex("fff"), None);
    }

    #[test]
    fn a_theme_updates_only_what_it_names() {
        let mut palette = Palette::default();
        let original_foreground = palette.foreground;
        apply_theme(
            &mut palette,
            &crate::stream::Theme {
                foreground: None,
                background: Some("101010".into()),
                cursor: None,
                palette: vec!["1=ff0000".into(), "300=ffffff".into(), "bad".into()],
                scheme: Some("dark".into()),
            },
        );

        assert_eq!(palette.foreground, original_foreground);
        assert_eq!(palette.background, [0x10, 0x10, 0x10]);
        assert_eq!(palette.ansi[1], [0xff, 0, 0]);
    }

    #[test]
    fn the_attachment_comes_out_of_the_bootstrap_result() {
        let bootstrap = json!({
            "data_tickets": [{
                "session_id": "session:s", "block_id": "block:b",
                "data_ref_id": "terminal", "ticket": "1KYSKn4Ti_Wcf8EjynjkuA",
                "subprotocol": "rex.data.terminal.v1", "expires_in_ms": 60000
            }],
            "selected_session": { "view": { "windows": [{ "layers": [{
                "blocks": [{ "block_id": "block:b", "label": "shell" }]
            }] }] } }
        });

        let attach = Attachment::from_bootstrap(&bootstrap).unwrap();
        assert_eq!(attach.session_id, "session:s");
        assert_eq!(attach.block_id, "block:b");
        assert_eq!(attach.ticket, "1KYSKn4Ti_Wcf8EjynjkuA");
        assert_eq!(attach.label, "shell");
    }

    #[test]
    fn no_ticket_explains_what_to_do() {
        let error = Attachment::from_bootstrap(&json!({ "data_tickets": [] })).unwrap_err();
        assert!(format!("{error}").contains("rex new"));
    }
}

