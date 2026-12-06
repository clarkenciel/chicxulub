//! The server side of the app: one control task, and one stream task per
//! visible terminal block.
//!
//! The UI never talks to the server directly. It sends [`Command`]s and
//! receives [`Event`]s, and reads each block's grid through its [`Shared`].

use crate::blockinfo::BlockInfo;
use crate::control::{ControlClient, ControlConnection};
use crate::data::DataConnection;
use crate::keymap::KeyEvent;
use crate::proto::{
    self, BlockEvent, ClientBlockEvent, ClientInfo, DeltaMode, EventMessage, Wheel,
};
use crate::session::{SessionSummary, SessionView};
use crate::stream::{RexMessage, TerminalItem, TerminalStream};
use crate::terminal::{Palette, Terminal};
use crate::transport::{Transport, UnixTransport};
use anyhow::{Context, Result, anyhow};
use futures_util::SinkExt;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// How much of the screen to ask `format` for when seeding a grid.
const SEED_MAX_BYTES: u64 = 256 * 1024;

/// As much of one clipboard copy as the client will read back. A program can
/// copy far more than belongs on a clipboard, and the read is in parts.
const CLIPBOARD_MAX_BYTES: usize = 8 * 1024 * 1024;

/// What the UI asks the server to do.
#[derive(Debug, Clone)]
pub enum Command {
    /// A key for the focused block.
    Key(KeyEvent),
    Paste(String),
    /// The wheel, for a program holding the alternate screen. Scrollback is
    /// the client's own business and never comes through here.
    Wheel { block_id: String, delta_x: f32, delta_y: f32, delta_mode: DeltaMode },
    FocusBlock(String),
    FocusWindow(String),
    /// A pane's new size. Applied once this client owns the block.
    Resize { block_id: String, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32 },
    /// Show a different session.
    SelectSession(String),
}

/// What the backend tells the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// The first event: how to reach the backend.
    Ready { commands: mpsc::UnboundedSender<Command> },
    /// The session's structure, whenever it changes.
    View(Arc<SessionView>),
    /// Every session on the server, and which one is being shown.
    Sessions { sessions: Vec<SessionSummary>, current: String },
    /// A block that is now drawn, and the grid to read it from.
    Block { block_id: String, shared: Arc<Shared> },
    /// A block that is no longer drawn. Its grid can be dropped.
    BlockGone { block_id: String },
    /// A block's grid changed. Sent once until the UI clears its dirty flag.
    Redraw { block_id: String },
    /// What the server knows about a terminal besides its screen: its title,
    /// directory, Program Status records and listening ports.
    Info { block_id: String, info: Arc<BlockInfo> },
    /// Text a program copied with OSC 52. The server may be on another
    /// machine, so only the client can reach the user's clipboard.
    Clipboard(String),
    Failed(String),
}

/// One block's grid: written by its stream task, read by the UI.
///
/// Each stream task is the only writer of its block's grid and the UI only
/// reads it, so the lock is held briefly by one writer and one reader.
pub struct Shared {
    pub terminal: Mutex<Terminal>,
    dirty: AtomicBool,
}

impl Shared {
    /// Public so a test can hand the UI a grid it filled itself, with no
    /// server and no stream task behind it.
    pub fn new(terminal: Terminal) -> Self {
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

/// Connects, attaches to a session, and serves the UI until it stops.
///
/// Failures are reported as [`Event::Failed`] rather than returned, because
/// this runs as an iced subscription with nowhere to hand an error.
pub async fn run(endpoint: String, mut output: Output) {
    if let Err(error) = serve(endpoint, &mut output).await {
        let _ = output.send(Event::Failed(format!("{error:#}"))).await;
    }
}

async fn serve(endpoint: String, output: &mut Output) -> Result<()> {
    let transport: Arc<dyn Transport> = Arc::new(UnixTransport::new(&endpoint)?);

    let connection = ControlConnection::open(
        transport.as_ref(),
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

    let view = open_session(&control, &bootstrap).await?;

    let (command_tx, mut commands) = mpsc::unbounded_channel::<Command>();
    output
        .send(Event::Ready { commands: command_tx })
        .await
        .map_err(|_| anyhow!("the UI stopped listening"))?;

    let mut state = Backend {
        transport,
        control,
        session_id: view.session_id.clone(),
        revision: view.revision,
        view: Arc::new(view),
        // Bootstrap already issued a ticket for every visible terminal; using
        // them saves a `data.connect` round trip each.
        tickets: bootstrap_tickets(&bootstrap),
        streams: HashMap::new(),
        info: HashMap::new(),
    };

    state.apply_view(output).await?;
    state.send_sessions(output).await;

    loop {
        tokio::select! {
            event = events.recv() => {
                let Some(event) = event else { break };
                state.on_server_event(event, output).await?;
            }
            command = commands.recv() => {
                let Some(command) = command else { break };
                state.on_command(command, output).await;
            }
        }
    }
    Ok(())
}

/// Picks a session to show, and makes sure it has something in it.
///
/// `session.bootstrap` attaches "the first session it can", which can be one
/// with no windows: a session outlives its last window, so a session whose
/// shell exited stays on the server as an empty shell of itself. Attaching to
/// that one leaves the client with nothing to draw while another session holds
/// the real terminal, so prefer a session that has windows, and give the one
/// we land on a window if none has any.
async fn open_session(control: &ControlClient, bootstrap: &Value) -> Result<SessionView> {
    let selected = bootstrap
        .get("selected_session")
        .and_then(|selected| selected.get("view"))
        .filter(|view| !view.is_null())
        .map(|view| serde_json::from_value::<SessionView>(view.clone()))
        .transpose()
        .context("reading the session's view")?;

    if let Some(view) = &selected
        && !view.windows.is_empty()
    {
        return Ok(selected.expect("just checked"));
    }

    // Look at the server's other sessions before making anything new.
    let others: Vec<String> = bootstrap
        .get("attach_all")
        .and_then(|attach| attach.get("sessions"))
        .and_then(Value::as_array)
        .map(|sessions| {
            sessions
                .iter()
                .filter_map(|session| session.get("session_id")?.as_str())
                .filter(|id| selected.as_ref().is_none_or(|view| view.session_id != *id))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();

    for session_id in others {
        let view = attach_session(control, &session_id).await?;
        if !view.windows.is_empty() {
            return Ok(view);
        }
    }

    // Every session is empty, or there are none at all.
    match selected {
        Some(view) => add_window(control, view).await,
        None => create_session(control).await,
    }
}

/// Attaches to a session and reads its view.
async fn attach_session(control: &ControlClient, session_id: &str) -> Result<SessionView> {
    let attached = control
        .call("session.attach", json!({ "session_id": session_id }))
        .await
        .with_context(|| format!("attaching to {session_id}"))?
        .payload;
    serde_json::from_value(
        attached
            .get("view")
            .cloned()
            .ok_or_else(|| anyhow!("session.attach returned no view"))?,
    )
    .context("reading the session's view")
}

/// Gives an empty session a window with one shell, and returns the new view.
async fn add_window(control: &ControlClient, view: SessionView) -> Result<SessionView> {
    control
        .call(
            "session.new_window",
            json!({
                "session_id": view.session_id,
                "layout": { "block": { "flavor": "com.superlogical.terminal.shell" } },
                "focus": true,
            }),
        )
        .await
        .context("opening a window in the empty session")?;

    let session_id = view.session_id.clone();
    let refreshed = control
        .call("session.view", json!({ "session_id": session_id }))
        .await
        .context("reading the session's view")?
        .payload;
    serde_json::from_value(refreshed).context("reading the session's view")
}

/// Creates a session holding one shell, and attaches to it.
///
/// `session.bootstrap` counts as `session.attach_all`, which isn't enough to
/// open data connections, so the new session is attached properly.
async fn create_session(control: &ControlClient) -> Result<SessionView> {
    let created = control
        .call(
            "session.create",
            json!({
                "initial_windows": [{
                    "layout": { "block": { "flavor": "com.superlogical.terminal.shell" } }
                }]
            }),
        )
        .await
        .context("creating a session")?
        .payload;

    let session_id = created
        .get("session_id")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("session.create returned no session_id"))?;

    let attached = control
        .call("session.attach", json!({ "session_id": session_id }))
        .await
        .context("attaching to the new session")?
        .payload;

    serde_json::from_value(
        attached
            .get("view")
            .cloned()
            .ok_or_else(|| anyhow!("session.attach returned no view"))?,
    )
    .context("reading the new session's view")
}

/// The tickets `session.bootstrap` issued, by block.
fn bootstrap_tickets(bootstrap: &Value) -> HashMap<String, String> {
    bootstrap
        .get("data_tickets")
        .and_then(Value::as_array)
        .map(|tickets| {
            tickets
                .iter()
                .filter_map(|ticket| {
                    Some((
                        ticket.get("block_id")?.as_str()?.to_owned(),
                        ticket.get("ticket")?.as_str()?.to_owned(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

struct Stream {
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

struct Backend {
    transport: Arc<dyn Transport>,
    control: ControlClient,
    session_id: String,
    revision: u64,
    view: Arc<SessionView>,
    tickets: HashMap<String, String>,
    streams: HashMap<String, Stream>,
    /// What the server knows about each visible terminal besides its screen.
    info: HashMap<String, BlockInfo>,
}

impl Backend {
    async fn on_server_event(&mut self, event: EventMessage, output: &mut Output) -> Result<()> {
        // Events about the set of sessions, rather than about one session.
        if matches!(
            event.payload.name.as_str(),
            "session_created" | "session_destroyed" | "session_moved"
        ) {
            let gone = event.payload.name == "session_destroyed"
                && names_session(event.payload.payload.as_ref(), &self.session_id);
            if gone {
                self.leave_destroyed_session(output).await?;
            }
            self.send_sessions(output).await;
            return Ok(());
        }

        let Some(session_event) = event.payload.as_session_event() else {
            return Ok(());
        };
        if session_event.session_id != self.session_id {
            // Another session's label changed, so the switcher needs it.
            if session_event.event.name == "session_label_changed" {
                self.send_sessions(output).await;
            }
            return Ok(());
        }
        if session_event.event.name == "session_label_changed" {
            self.send_sessions(output).await;
        }

        // A terminal telling us something about itself: a new title, a
        // directory, a Program Status report, a port, a clipboard write.
        if let Some(block_event) = session_event.event.as_block_event() {
            self.on_block_event(block_event, output).await;
            return Ok(());
        }

        // Every structural change is followed by `session_view_changed`, so
        // that one event is enough to keep the view current. It can arrive out
        // of order, so only a higher revision is worth a fetch.
        if session_event.event.name == "session_view_changed" {
            let revision = session_event
                .event
                .payload
                .as_ref()
                .and_then(|payload| payload.get("revision"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if revision > self.revision {
                self.refresh_view(output).await?;
            }
        }
        Ok(())
    }

    /// Applies what a terminal reported about itself.
    ///
    /// Each of these events replaces part of the picture the client read once
    /// when the block became visible; every one of the methods behind them
    /// says to call it once and then follow its event.
    async fn on_block_event(&mut self, event: BlockEvent, output: &mut Output) {
        // A clipboard write is the one that isn't state: it is an action to
        // take once, not something to keep.
        if event.name == "clipboard_written" {
            self.copy_to_clipboard(&event, output).await;
            return;
        }

        // Only blocks that are drawn have info; one that isn't will read
        // everything fresh when it next becomes visible.
        let Some(info) = self.info.get_mut(&event.block_id) else { return };
        let payload = event.payload.as_ref();
        match event.name.as_str() {
            "title_changed" => info.set_title(payload),
            "pwd_changed" => info.set_pwd(payload),
            "program_status_changed" => info.apply_status_change(payload),
            "program_status_removed" => info.apply_status_removal(payload),
            "ports_changed" => info.set_ports(payload),
            "process_changed" => info.set_foreground(payload),
            // Everything else a terminal sends is for a later milestone.
            _ => return,
        }
        let info = Arc::new(info.clone());
        let _ = output.send(Event::Info { block_id: event.block_id, info }).await;
    }

    /// Puts text a program copied with OSC 52 on the user's clipboard.
    ///
    /// The event carries the text itself unless it is empty or too large; a
    /// large copy is kept on the server for about a minute and read back by
    /// id.
    async fn copy_to_clipboard(&self, event: &BlockEvent, output: &mut Output) {
        let payload = event.payload.as_ref();
        let text = payload
            .and_then(|payload| payload.get("text"))
            .and_then(Value::as_str);
        if let Some(text) = text {
            let _ = output.send(Event::Clipboard(text.to_owned())).await;
            return;
        }

        // No text and no length means an empty copy, which is nothing to do.
        let bytes = payload
            .and_then(|payload| payload.get("bytes"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let Some(id) = payload.and_then(|payload| payload.get("id")).and_then(Value::as_u64)
        else {
            return;
        };
        if bytes == 0 {
            return;
        }

        match self.read_clipboard(&event.block_id, id).await {
            Ok(text) => {
                let _ = output.send(Event::Clipboard(text)).await;
            }
            Err(error) => eprintln!("chicxulub: reading a clipboard copy: {error:#}"),
        }
    }

    /// Reads one stored clipboard copy, in as many parts as it takes.
    async fn read_clipboard(&self, block_id: &str, id: u64) -> Result<String> {
        let mut text = String::new();
        let mut offset = 0u64;
        loop {
            let reply = self
                .control
                .call_block(
                    "com.superlogical.terminal.clipboard_read",
                    &self.session_id,
                    block_id,
                    json!({ "id": id, "offset": offset }),
                )
                .await?
                .payload;

            let part = reply
                .get("data")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow!("clipboard_read returned no data"))?;
            offset += part.len() as u64;
            text.push_str(part);

            if reply.get("eof").and_then(Value::as_bool).unwrap_or(true) {
                return Ok(text);
            }
            // A reply can be shorter than asked for, but never empty while
            // more remains; without this a bad server would spin forever.
            if part.is_empty() {
                return Ok(text);
            }
            if text.len() > CLIPBOARD_MAX_BYTES {
                return Ok(text);
            }
        }
    }

    /// Reads everything the server knows about a terminal besides its screen.
    ///
    /// Four calls, each the "call it once" half of a method that has an event
    /// to follow. A block that answers none of them still gets an empty entry,
    /// so its events have somewhere to land.
    async fn fetch_info(&mut self, block_id: &str, output: &mut Output) {
        let mut info = BlockInfo::default();

        if let Ok(reply) = self.block_call("title", block_id).await {
            info.set_title(Some(&reply));
        }
        if let Ok(reply) = self.block_call("pwd", block_id).await {
            info.set_pwd(Some(&reply));
        }
        if let Ok(reply) = self.block_call("program_status", block_id).await {
            for record in reply.get("records").and_then(Value::as_array).into_iter().flatten()
            {
                // The reply's records carry their own id and leave it out for
                // the root, which is the shape the event wraps.
                let id = record.get("id").and_then(Value::as_str).unwrap_or_default();
                info.apply_status_change(Some(&json!({ "id": id, "record": record })));
            }
        }
        if let Ok(reply) = self.block_call("ports", block_id).await {
            info.set_ports(Some(&reply));
        }
        // What is actually running. `title` and `pwd` hold only what a
        // program reported, and a shell without shell integration reports
        // neither, so without this most panes have no name at all.
        if let Ok(reply) = self.block_call("process", block_id).await {
            info.set_process(Some(&reply));
        }

        self.info.insert(block_id.to_owned(), info.clone());
        let _ = output
            .send(Event::Info { block_id: block_id.to_owned(), info: Arc::new(info) })
            .await;
    }

    /// Sends one input event to a block: a paste, a wheel turn, the mouse.
    ///
    /// `block.event` runs in order with `client.key`, so these keep their
    /// place among the keys typed around them.
    async fn block_event(&self, block_id: &str, event: ClientBlockEvent) -> Result<()> {
        self.control
            .call(
                "block.event",
                json!({
                    "session_id": self.session_id,
                    "block_id": block_id,
                    "event": event,
                }),
            )
            .await
            .map(|_| ())
    }

    /// One `com.superlogical.terminal` method on a block, with no arguments.
    async fn block_call(&self, method: &str, block_id: &str) -> Result<Value> {
        Ok(self
            .control
            .call_block(
                &format!("com.superlogical.terminal.{method}"),
                &self.session_id,
                block_id,
                json!({}),
            )
            .await?
            .payload)
    }

    /// Tells the UI every session on the server, and which one it is showing.
    async fn send_sessions(&self, output: &mut Output) {
        let sessions = match self.control.call("session.list", json!({})).await {
            Ok(reply) => reply
                .payload
                .get("sessions")
                .cloned()
                .and_then(|sessions| {
                    serde_json::from_value::<Vec<SessionSummary>>(sessions).ok()
                })
                .unwrap_or_default(),
            Err(error) => {
                eprintln!("chicxulub: listing sessions: {error:#}");
                return;
            }
        };
        let _ = output
            .send(Event::Sessions { sessions, current: self.session_id.clone() })
            .await;
    }

    /// Shows a different session, starting its streams and stopping the old
    /// ones. An empty session gets a window, so switching never lands on a
    /// blank screen.
    async fn select_session(&mut self, session_id: &str, output: &mut Output) -> Result<()> {
        if session_id == self.session_id {
            return Ok(());
        }
        let mut view = attach_session(&self.control, session_id).await?;
        if view.windows.is_empty() {
            view = add_window(&self.control, view).await?;
        }

        self.session_id = view.session_id.clone();
        self.revision = view.revision;
        self.view = Arc::new(view);
        // Tickets were issued for the session we are leaving.
        self.tickets.clear();
        self.apply_view(output).await
    }

    /// The session we were showing is gone, so move to another one.
    async fn leave_destroyed_session(&mut self, output: &mut Output) -> Result<()> {
        let listed = self.control.call("session.list", json!({})).await?.payload;
        let others: Vec<SessionSummary> = listed
            .get("sessions")
            .cloned()
            .and_then(|sessions| serde_json::from_value(sessions).ok())
            .unwrap_or_default();

        for session in others {
            if session.session_id != self.session_id
                && self.select_session(&session.session_id, output).await.is_ok()
            {
                return Ok(());
            }
        }

        // Nothing left: make one, as we would on an empty server.
        let view = create_session(&self.control).await?;
        self.session_id = view.session_id.clone();
        self.revision = view.revision;
        self.view = Arc::new(view);
        self.tickets.clear();
        self.apply_view(output).await
    }

    async fn refresh_view(&mut self, output: &mut Output) -> Result<()> {
        let view = self
            .control
            .call("session.view", json!({ "session_id": self.session_id }))
            .await?
            .payload;
        let view: SessionView =
            serde_json::from_value(view).context("reading the session's view")?;

        // A slow response can land after a newer one; keep the newest.
        if view.revision < self.revision {
            return Ok(());
        }
        self.revision = view.revision;
        self.view = Arc::new(view);
        self.apply_view(output).await
    }

    /// Starts and stops streams so that exactly the drawn blocks have one,
    /// claims them, and hands the UI the new view.
    async fn apply_view(&mut self, output: &mut Output) -> Result<()> {
        let visible: Vec<String> = self
            .view
            .visible_blocks()
            .into_iter()
            .filter(|block_id| {
                self.view
                    .active_window()
                    .and_then(|window| window.block(block_id))
                    // Only terminals have a rio-vt grid and a terminal stream.
                    .is_some_and(|block| block.is_terminal())
            })
            .collect();

        // Stop the streams of blocks that are no longer drawn.
        let gone: Vec<String> = self
            .streams
            .keys()
            .filter(|block_id| !visible.contains(block_id))
            .cloned()
            .collect();
        for block_id in gone {
            if let Some(stream) = self.streams.remove(&block_id) {
                stream.task.abort();
            }
            let _ = output.send(Event::BlockGone { block_id }).await;
        }

        for block_id in &visible {
            if self.streams.contains_key(block_id) {
                continue;
            }
            match self.start_stream(block_id, output.clone()).await {
                Ok(stream) => {
                    let shared = Arc::clone(&stream.shared);
                    self.streams.insert(block_id.clone(), stream);
                    let _ = output
                        .send(Event::Block { block_id: block_id.clone(), shared })
                        .await;
                }
                Err(error) => {
                    let _ = output
                        .send(Event::Failed(format!("{block_id}: {error:#}")))
                        .await;
                }
            }
        }

        self.read_blocks(output).await;
        self.claim_blocks(&visible).await;
        let _ = output.send(Event::View(Arc::clone(&self.view))).await;
        Ok(())
    }

    /// Reads what the server knows about every terminal in the session, and
    /// forgets the ones that have gone.
    ///
    /// Every window, not only the one on screen: a tab names the terminal
    /// behind it, and a tab for a window you can't see is exactly the one
    /// that has to say what is happening in it. Block events already arrive
    /// for the whole attached session, so following them costs nothing extra.
    async fn read_blocks(&mut self, output: &mut Output) {
        let known: Vec<String> =
            self.view.terminals().into_iter().map(str::to_owned).collect();

        self.info.retain(|block_id, _| known.contains(block_id));
        for block_id in &known {
            if self.info.contains_key(block_id) {
                continue;
            }
            self.fetch_info(block_id, output).await;
        }
    }

    /// Takes the focused block and asks for the rest.
    ///
    /// When clients disagree about a block's size, the block follows its owner,
    /// so the one a person is typing in is taken outright and the others are
    /// only requested.
    async fn claim_blocks(&self, visible: &[String]) {
        let focused = self
            .view
            .active_window()
            .and_then(|window| window.focused_block_id.clone());

        if let Some(focused) = &focused {
            let _ = self
                .control
                .call(
                    "session.own_block",
                    json!({
                        "session_id": self.session_id,
                        "block_ids": [focused],
                        "mode": "take",
                    }),
                )
                .await;
        }

        let others: Vec<&String> = visible
            .iter()
            .filter(|block_id| Some(*block_id) != focused.as_ref())
            .collect();
        if !others.is_empty() {
            let _ = self
                .control
                .call(
                    "session.own_block",
                    json!({
                        "session_id": self.session_id,
                        "block_ids": others,
                        "mode": "request",
                    }),
                )
                .await;
        }
    }

    /// Seeds a grid and starts reading its stream.
    async fn start_stream(&mut self, block_id: &str, output: Output) -> Result<Stream> {
        // The stream's own opening snapshot is in Ghostty's format, which
        // rio-vt can't read, so the grid is seeded from `format` instead.
        let mut terminal = Terminal::new(80, 24);
        let seed = self
            .control
            .call_block(
                "com.superlogical.terminal.format",
                &self.session_id,
                block_id,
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

        let ticket = match self.tickets.remove(block_id) {
            Some(ticket) => ticket,
            None => self.connect_ticket(block_id).await?,
        };

        let data = DataConnection::open(
            self.transport.as_ref(),
            proto::TERMINAL_SUBPROTOCOL,
            &ticket,
        )
        .await
        .context("opening the terminal's data stream")?;

        let shared = Arc::new(Shared::new(terminal));
        let task = tokio::spawn(stream_task(
            data,
            block_id.to_owned(),
            Arc::clone(&shared),
            output,
        ));
        Ok(Stream { shared, task })
    }

    /// A fresh single-use ticket. Tickets work once and expire.
    async fn connect_ticket(&self, block_id: &str) -> Result<String> {
        let reply = self
            .control
            .call(
                "data.connect",
                json!({
                    "session_id": self.session_id,
                    "block_id": block_id,
                    "data_ref_id": "terminal",
                    "subprotocol": proto::TERMINAL_SUBPROTOCOL,
                }),
            )
            .await
            .context("asking for a data ticket")?
            .payload;
        reply
            .get("ticket")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| anyhow!("data.connect returned no ticket"))
    }

    async fn on_command(&mut self, command: Command, output: &mut Output) {
        let focused = self
            .view
            .active_window()
            .and_then(|window| window.focused_block_id.clone());

        let result = match command {
            Command::Key(key) => {
                let mut payload = json!({ "session_id": self.session_id, "key": key });
                // Without a block_id the server uses the session's focused
                // block, which is what we want anyway; naming it keeps the two
                // from disagreeing mid-change.
                if let Some(block_id) = focused {
                    payload["block_id"] = json!(block_id);
                }
                self.control.call("client.key", payload).await.map(|_| ())
            }

            Command::Paste(text) => match focused {
                Some(block_id) => {
                    self.block_event(&block_id, ClientBlockEvent::Paste { text }).await
                }
                None => Ok(()),
            },

            Command::Wheel { block_id, delta_x, delta_y, delta_mode } => {
                let wheel = Wheel { delta_x, delta_y, delta_mode };
                self.block_event(&block_id, ClientBlockEvent::Wheel(wheel)).await
            }

            Command::FocusBlock(block_id) => self
                .control
                .call(
                    "session.focus_block",
                    json!({ "session_id": self.session_id, "block_id": block_id }),
                )
                .await
                .map(|_| ()),

            Command::FocusWindow(window_id) => self
                .control
                .call(
                    "session.focus_window",
                    json!({ "session_id": self.session_id, "window_id": window_id }),
                )
                .await
                .map(|_| ()),

            Command::SelectSession(session_id) => {
                let result = self.select_session(&session_id, output).await;
                if result.is_ok() {
                    self.send_sessions(output).await;
                }
                result
            }

            Command::Resize { block_id, cols, rows, cell_width_px, cell_height_px } => {
                // Resize our own grid at once so the view doesn't lag; the
                // server confirms with a `resize` on the block's stream.
                if let Some(stream) = self.streams.get(&block_id)
                    && let Ok(mut terminal) = stream.shared.terminal.lock()
                {
                    terminal.resize(cols as usize, rows as usize);
                }
                self.control
                    .call_block(
                        "com.superlogical.terminal.resize",
                        &self.session_id,
                        &block_id,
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

impl Drop for Backend {
    fn drop(&mut self) {
        for (_, stream) in self.streams.drain() {
            stream.task.abort();
        }
    }
}

/// Reads one block's stream, keeps its grid current, and nudges the UI.
async fn stream_task(
    mut data: DataConnection,
    block_id: String,
    shared: Arc<Shared>,
    mut output: Output,
) {
    let mut splitter = TerminalStream::new(data.channel_nonce());

    loop {
        let chunk = match data.next_chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                let _ = output
                    .send(Event::Failed(format!("{block_id}: {error:#}")))
                    .await;
                break;
            }
        };

        let mut changed = false;
        {
            // Held only to apply bytes: never across an await.
            let Ok(mut terminal) = shared.terminal.lock() else { break };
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
                    }
                    TerminalItem::Rex(RexMessage::Theme(theme)) => {
                        let mut palette = *terminal.palette();
                        apply_theme(&mut palette, &theme);
                        terminal.set_palette(palette);
                        changed = true;
                    }
                    // The program ended, but the stream stays open.
                    TerminalItem::Rex(RexMessage::ChildExited(_)) => {}
                    TerminalItem::Rex(RexMessage::Unknown) => {}
                }
            }
        }

        // One redraw in flight at a time, so a busy program can't outrun the
        // UI or make this task wait on it.
        if changed && !shared.dirty.swap(true, Ordering::AcqRel) {
            let _ = output.send(Event::Redraw { block_id: block_id.clone() }).await;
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

/// Whether an event's payload names this session, in either shape the server
/// uses: a bare `session_id`, or a `session` object holding one.
fn names_session(payload: Option<&Value>, session_id: &str) -> bool {
    let Some(payload) = payload else { return false };
    let direct = payload.get("session_id").and_then(Value::as_str);
    let nested = payload
        .get("session")
        .and_then(|session| session.get("session_id"))
        .and_then(Value::as_str);
    direct == Some(session_id) || nested == Some(session_id)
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
    fn bootstrap_tickets_are_collected_by_block() {
        let bootstrap = json!({
            "data_tickets": [
                { "block_id": "block:a", "ticket": "1KYSKn4Ti_Wcf8EjynjkuA" },
                { "block_id": "block:b", "ticket": "2KYSKn4Ti_Wcf8EjynjkuB" },
                { "block_id": "block:c" }
            ]
        });
        let tickets = bootstrap_tickets(&bootstrap);
        assert_eq!(tickets.len(), 2);
        assert_eq!(tickets["block:a"], "1KYSKn4Ti_Wcf8EjynjkuA");
        assert!(!tickets.contains_key("block:c"), "an entry with no ticket is skipped");
    }

    #[test]
    fn a_bootstrap_without_tickets_is_fine() {
        assert!(bootstrap_tickets(&json!({})).is_empty());
    }

    #[test]
    fn an_event_payload_naming_our_session_is_recognised() {
        let direct = json!({ "session_id": "session:a" });
        let nested = json!({ "session": { "session_id": "session:a", "label": "x" } });
        assert!(names_session(Some(&direct), "session:a"));
        assert!(names_session(Some(&nested), "session:a"));
        assert!(!names_session(Some(&direct), "session:b"));
        assert!(!names_session(Some(&json!({})), "session:a"));
        assert!(!names_session(None, "session:a"));
    }
}

