//! The server side of the app: one control task, and one stream task per
//! visible terminal block.
//!
//! The UI never talks to the server directly. It sends [`Command`]s and
//! receives [`Event`]s, and reads each block's grid through its [`Shared`].

use crate::actions::{self, Action, Direction};
use crate::blockinfo::BlockInfo;
use crate::carry::Thing;
use crate::control::{CallResult, ControlClient, ControlConnection};
use crate::creators::{Creators, SHELL_FLAVOR};
use crate::data::{
    self, DataConnection, RejectReason, StreamEnd, StreamItem,
};
use crate::ghostty::Saved;
use crate::keymap::{KeyEvent, Keymap};
use crate::paths::Item;
use crate::prompt::{self, Prompt};
use crate::proto::{
    self, BlockEvent, ClientBlockEvent, ClientInfo, EventMessage, Mouse, MouseAction, Wheel,
};
use crate::session::{LayerKind, SessionSummary, SessionView, Window};
use crate::stream::{RexMessage, TerminalItem, TerminalStream};
use crate::terminal::{Palette, Terminal};
use crate::transport::{Transport, UnixTransport};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::SinkExt;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// How much of the screen to ask `format` for when seeding a grid.
const SEED_MAX_BYTES: u64 = 256 * 1024;

/// As much of one clipboard copy as the client will read back. A program can
/// copy far more than belongs on a clipboard, and the read is in parts.
const CLIPBOARD_MAX_BYTES: usize = 8 * 1024 * 1024;

/// How long to wait at most between attempts to reach the server again.
const RECONNECT_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(5);

/// How many times to try to continue a dropped stream before starting it over.
/// The server holds a stream for 60 seconds, so there is room to be patient.
const RESUME_ATTEMPTS: u32 = 4;

/// How long a close can be undone for, which is what servers before the choice
/// was the client's always gave it.
const UNDO_SECS: u32 = 60;

/// How far a key moves a border: a twentieth of the split it is in.
const RESIZE_STEP: f32 = 0.05;

/// What the UI asks the server to do.
///
/// `PartialEq` so that a test can say which command a key press asked for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// A key for the focused block, and the keys before it when it ends a
    /// sequence.
    Key { event: KeyEvent, prefix: Vec<String> },
    Paste(String),
    /// The wheel, for the program in a block: one that holds the alternate
    /// screen or asked for the mouse. Scrollback is the client's own business
    /// and never comes through here. One command is one report to the program.
    Wheel { block_id: String, wheel: Wheel },
    /// The pointer, for a program that asked for mouse reports.
    Mouse { block_id: String, mouse: Mouse },
    FocusBlock(String),
    FocusWindow(String),
    /// A pane's new size. Applied once this client owns the block.
    Resize { block_id: String, cols: u16, rows: u16, cell_width_px: u32, cell_height_px: u32 },
    /// Show a different session.
    SelectSession(String),
    /// A new tab in this session, which need not be the one being shown.
    NewTabIn(String),
    /// Close this window of the session being shown, which need not be the
    /// window being shown: a tab's own close button. The last window closes
    /// the session, as closing the shown tab does.
    CloseWindow(String),
    /// Rebuild a block's grid from the server's own screen.
    Resync(String),
    /// Move the border between two blocks (`session.resize_pane`): the share
    /// of their split the `before` side gets.
    ResizePane {
        direction: crate::session::Direction,
        before: String,
        after: String,
        ratio: f32,
    },
    /// Move a floating layer (`session.resize_layer`), to `[x, y, w, h]`
    /// fractions of the window.
    ResizeLayer { layer_id: String, bounds: [f64; 4] },
    /// Move a pane into a new, even split with another (`session.move_block`).
    MovePane {
        block_id: String,
        anchor: String,
        direction: crate::session::Direction,
        side: crate::session::Side,
    },
    /// Move a window of the shown session to just before another, or to the
    /// end. `session.move_window`.
    MoveWindow { window_id: String, before: Option<String> },
    /// One of this client's own actions, bound to a key.
    Act(Action),
    /// Make a block of this flavor in a new pane beside the focused one.
    NewBlock(String),
    /// Open a file or directory in a new pane beside this block, in a block of
    /// the flavor `with`, or of the server's choice.
    OpenItem { item: Item, beside: Option<String>, with: Option<String> },
    /// One of this client's own actions, applied to this block instead of the
    /// focused one: what a pane's own controls ask for, which is not always
    /// the pane that has focus.
    ActOn { block_id: String, action: Action },
    /// Take a block's size and colours from this client, as a pane's "Size
    /// from …" note asks for. `session.own_block` with `mode: "take"`.
    Own(String),
    /// An action of the server's — one from the configuration file, or a
    /// block's — bound to a key.
    ///
    /// It goes through `client.action` rather than straight to the block
    /// method it names, so that it keeps its place among the keys typed
    /// around it: the server runs `client.key` and `client.action` one at a
    /// time, in order, and `block.method` doesn't wait in that line.
    ServerAction { action: String, args: Option<Value>, origin: Origin },
    /// Ask a block what can be dragged from a cell of it. The answer is
    /// [`Event::Lifted`].
    Lift { block_id: String, at: (u32, u32) },
    /// Drop things on a cell of a block. `host` is the machine the block is
    /// on, and `from` the one the things are on: `None` for this one.
    Drop { block_id: String, host: Option<String>, at: (u32, u32), things: Vec<Thing>, from: Option<String> },
    /// Name the session being shown. The text is whatever was typed; it is
    /// made acceptable here, where it is sent.
    RenameSession(String),
    /// Answer a prompt a Lua action asked this client to show.
    Reply { call_id: String, result: Value },
    /// Stop waiting out the backoff and try to reach the server now. Only
    /// meaningful while the connection is down; anywhere else it is ignored.
    RetryNow,
    /// Follow this block, in this session, for the panel popup's preview, or
    /// stop following the last one. One at a time, and never a drawn block,
    /// which already has its grid.
    Preview(Option<(String, String)>),
    /// Bring a minimized floating layer back, raised and focused, as a click
    /// on its shelf entry does.
    RestoreLayer(String),
    /// Bring back every minimized layer in the window being shown; the
    /// frontmost of them takes focus.
    RestoreAll,
}

/// What asked for an action, which a configuration file action reads as
/// `ctx.origin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Key,
    Palette,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Key => "key",
            Self::Palette => "palette",
        }
    }
}

/// What the backend tells the UI.
#[derive(Debug, Clone)]
pub enum Event {
    /// The first event: how to reach the backend.
    Ready { commands: mpsc::UnboundedSender<Command> },
    /// Who this client is, and what every client calls itself, so a pane can
    /// tell its owner is someone else and say who. Sent at every attach.
    Client { id: String, labels: HashMap<String, String> },
    /// The newest API revision the server speaks. One newer than this client's
    /// may have kinds of block it hides from us. Sent at every attach.
    Server { revision: u32 },
    /// The shown session's structure, whenever it changes.
    View(Arc<SessionView>),
    /// The structure of a session that is *not* shown, whenever it changes.
    /// Its windows and its blocks, and nothing more: no stream is opened for
    /// any of them.
    Outline(Arc<SessionView>),
    /// Every session on the server, and which one is being shown.
    Sessions { sessions: Vec<SessionSummary>, current: String },
    /// A block that is now drawn, and the grid to read it from.
    Block { block_id: String, shared: Arc<Shared> },
    /// A block that is no longer drawn. Its grid can be dropped.
    BlockGone { block_id: String },
    /// A block's grid changed. Sent once until the UI clears its dirty flag.
    Redraw { block_id: String },
    /// The grid of the block the popup previews, or `None` once it is no
    /// longer followed. Its changes come as [`Event::Redraw`] like any other.
    Preview { block_id: String, shared: Option<Arc<Shared>> },
    /// What the server knows about a terminal besides its screen: its title,
    /// directory, Program Status records and listening ports.
    Info { block_id: String, info: Arc<BlockInfo> },
    /// Text a program copied with OSC 52. The server may be on another
    /// machine, so only the client can reach the user's clipboard.
    Clipboard(String),
    /// What each key does, from `client.keymap`. Sent at every attach and
    /// whenever the server's configuration file is read again.
    Keymap(Arc<Keymap>),
    /// What the server can make blocks of. Sent at every attach, and again
    /// when a plugin is added, crashes or comes back.
    Creators(Arc<Creators>),
    /// What a block said can be dragged from where it was asked, which is
    /// often nothing.
    Lifted { block_id: String, things: Vec<Thing> },
    /// Something the person asked for was refused, or could not be done.
    /// `what` says what they asked for, and `why` is a sentence to show.
    Refused { what: String, why: String },
    /// A question a Lua action wants put to the person using this client.
    Prompt(Arc<Prompt>),
    /// A prompt that ended without this client's answer: another client
    /// answered it, or it timed out. Close it, whatever the reason.
    PromptEnded { call_id: String },
    /// What the connection to the server is doing.
    Status(Status),
    Failed(String),
}

/// What the connection to the server is doing.
///
/// A client that quietly stops following the server looks exactly like a
/// client whose terminals have gone quiet, so this is shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Online,
    /// The connection dropped and is being made again. Everything on screen is
    /// as stale as the moment it dropped. `retry_in` is how long the backend
    /// waits before attempt `attempt + 1`; there is no attempt limit, so the
    /// loop never gives up.
    Reconnecting { attempt: u32, reason: String, retry_in: std::time::Duration },
}

impl Status {
    /// What to show a person, or nothing at all while everything is well.
    pub fn message(&self) -> Option<String> {
        match self {
            Self::Online => None,
            Self::Connecting => Some("connecting…".to_owned()),
            Self::Reconnecting { attempt, reason, .. } => {
                Some(format!("reconnecting (attempt {attempt}): {reason}"))
            }
        }
    }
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
/// A dropped control connection is reconnected rather than reported: the
/// server keeps a client for 60 seconds, with its sessions attached and its
/// blocks owned, so a laptop waking up should find its terminals where it left
/// them. Reconnecting presents the `reconnect_token` from the last welcome,
/// which continues the same client; events that happened meanwhile are gone,
/// so every reconnect reads the state again.
pub async fn run(endpoint: String, requested: Option<String>, mut output: Output) {
    let transport: Arc<dyn Transport> = match UnixTransport::new(&endpoint) {
        Ok(transport) => Arc::new(transport),
        Err(error) => {
            let _ = output.send(Event::Failed(format!("{error:#}"))).await;
            return;
        }
    };

    // The UI keeps this sender for the whole run, across every reconnect, so
    // it is made once and handed over once.
    let (command_tx, mut commands) = mpsc::unbounded_channel::<Command>();
    if output.send(Event::Ready { commands: command_tx }).await.is_err() {
        return;
    }

    let mut token: Option<String> = None;
    let mut attempt = 0u32;

    loop {
        let _ = output.send(Event::Status(Status::Connecting)).await;
        let outcome = serve(
            Arc::clone(&transport),
            requested.as_deref(),
            &mut commands,
            &mut token,
            &mut output,
        )
        .await;

        match outcome {
            // The UI went away, so there is nothing left to serve.
            Ok(()) => return,
            Err(error) => {
                let reason = format!("{error:#}");
                attempt += 1;
                let wait = backoff(attempt);
                let sent = output
                    .send(Event::Status(Status::Reconnecting { attempt, reason, retry_in: wait }))
                    .await;
                if sent.is_err() {
                    return;
                }
                if !wait_or_retry(wait, &mut commands).await {
                    return;
                }
            }
        }
        // Keys typed while the connection was down are stale: sending them on
        // reconnect would type them into a terminal minutes later.
        while commands.try_recv().is_ok() {}
    }
}

/// Waits out the backoff, or less if the person asks to retry now. Anything
/// else typed meanwhile is dropped, as it would be after the wait. `false`
/// when the UI has gone away.
async fn wait_or_retry(
    wait: std::time::Duration,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> bool {
    let sleep = tokio::time::sleep(wait);
    tokio::pin!(sleep);
    loop {
        tokio::select! {
            () = &mut sleep => return true,
            command = commands.recv() => match command {
                None => return false,
                Some(Command::RetryNow) => return true,
                Some(_) => {}
            },
        }
    }
}

/// Commands in the order they were sent, less every `ResizePane` that a later
/// one for the same pair of blocks overtakes. Only the latest ratio of a drag
/// is worth a call, and nothing else is dropped or moved.
fn coalesce(commands: Vec<Command>) -> Vec<Command> {
    let same = |a: &Command, b: &Command| match (a, b) {
        (
            Command::ResizePane { direction: d1, before: b1, after: a1, .. },
            Command::ResizePane { direction: d2, before: b2, after: a2, .. },
        ) => d1 == d2 && b1 == b2 && a1 == a2,
        (Command::ResizeLayer { layer_id: l1, .. }, Command::ResizeLayer { layer_id: l2, .. }) => l1 == l2,
        // Where the pointer is now is all a program needs of a move: a later
        // move, with the same buttons held, overtakes an earlier one.
        (Command::Mouse { block_id: b1, mouse: m1 }, Command::Mouse { block_id: b2, mouse: m2 }) => {
            b1 == b2
                && m1.action == MouseAction::Motion
                && m2.action == MouseAction::Motion
                && m1.buttons == m2.buttons
        }
        _ => false,
    };
    let mut kept = Vec::with_capacity(commands.len());
    for (index, command) in commands.iter().enumerate() {
        if commands[index + 1..].iter().any(|later| same(command, later)) {
            continue;
        }
        kept.push(command.clone());
    }
    kept
}

/// How long to wait before the next attempt. Doubles up to
/// [`RECONNECT_WAIT_MAX`], so a server that is down is polled gently while a
/// connection that dropped is retried at once.
fn backoff(attempt: u32) -> std::time::Duration {
    let millis = 250u64
        .saturating_mul(1 << attempt.min(6))
        .min(RECONNECT_WAIT_MAX.as_millis() as u64);
    std::time::Duration::from_millis(millis)
}

async fn serve(
    transport: Arc<dyn Transport>,
    requested: Option<&str>,
    commands: &mut mpsc::UnboundedReceiver<Command>,
    token: &mut Option<String>,
    output: &mut Output,
) -> Result<()> {
    let connection = ControlConnection::open(
        transport.as_ref(),
        ClientInfo::app("chicxulub", env!("CARGO_PKG_VERSION")),
        token.take(),
    )
    .await?;
    // Each welcome mints a new token and retires the old one, so the one to
    // keep is always the newest.
    *token = connection.welcome().client.reconnect_token.clone();
    let client_id = connection.welcome().client.id.clone();
    let (control, mut events) = connection.spawn();

    let bootstrap = control
        .call(
            "session.bootstrap",
            json!({
                // `all`, not `session`: only `all` delivers `block_event` from
                // sessions this client is not attached to, which is what keeps
                // a blocked agent in another session visible. It also brings
                // `client_joined`, `client_left` and `client_changed`.
                "event_scope": "all",
                "data_tickets": [{
                    "creator_name": "com.superlogical.terminal",
                    "data_ref_id": "terminal",
                    "subprotocol": proto::TERMINAL_SUBPROTOCOL,
                }],
            }),
        )
        .await?
        .payload;

    let view = open_session(&control, &bootstrap, requested).await?;

    let (performed, mut asked) = mpsc::unbounded_channel();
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
        keymap_hash: String::new(),
        creators: Arc::default(),
        info: HashMap::new(),
        client_id,
        outlines: Outlines::default(),
        listed: Vec::new(),
        work: VecDeque::new(),
        preview: None,
        minimized_here: Vec::new(),
        performed,
    };

    let revision = bootstrap
        .pointer("/server_status/api_revision")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    let _ = output.send(Event::Server { revision: revision as u32 }).await;
    state.apply_view(output).await?;
    state.send_sessions(output).await;
    // Every reconnect reads the keymap again: a server that restarted has a
    // new `instance_id`, and its configuration file may have changed while we
    // were away.
    state.send_keymap(output).await;
    state.send_creators(output).await;
    state.send_clients(output).await;
    let _ = output.send(Event::Status(Status::Online)).await;

    loop {
        tokio::select! {
            // Events and commands first: the background reading of other
            // sessions only runs when nothing else is waiting.
            biased;
            event = events.recv() => {
                // The control task has stopped, which means the connection
                // went: reconnect rather than give up.
                let Some(event) = event else {
                    bail!("the control connection closed");
                };
                state.on_server_event(event, output).await?;
            }
            command = commands.recv() => {
                // The UI dropped its sender, so the window has closed.
                let Some(command) = command else { return Ok(()) };
                // A drag sends a border's ratio at every step, and each call
                // waits for the last. Whatever piled up behind one is
                // answered once, with the latest ratio for each border.
                let mut batch = vec![command];
                while let Ok(more) = commands.try_recv() {
                    batch.push(more);
                }
                for command in coalesce(batch) {
                    state.on_command(command, output).await;
                }
            }
            // `state` holds a sender, so this never ends before the loop does.
            Some(action) = asked.recv() => {
                if let Err(error) = state.act(action, output).await {
                    eprintln!("chicxulub: {action:?}: {error:#}");
                }
            }
            _ = std::future::ready(()), if state.has_work() => {
                state.work_one(output).await;
            }
        }
    }
}

/// Resolves what `--session` was given against the server's sessions.
///
/// Accepts a full id (`session:<uuid>`), a bare uuid, a unique id prefix, or a
/// label. `None` asks for nothing, so the caller keeps its default choice.
/// Anything that matches more than one session, or none, is an error that
/// lists the candidates: two sessions can share a label, and guessing between
/// them is exactly what made the wrong one show.
pub fn resolve_session(
    requested: Option<&str>,
    sessions: &[SessionSummary],
) -> Result<Option<String>, String> {
    let Some(requested) = requested else { return Ok(None) };
    let wanted = requested.trim();
    let bare = wanted.strip_prefix("session:").unwrap_or(wanted);
    let bare_id = |s: &SessionSummary| {
        s.session_id.strip_prefix("session:").unwrap_or(&s.session_id).to_owned()
    };
    let describe = |list: &[&SessionSummary]| {
        list.iter()
            .map(|s| {
                if s.label.is_empty() {
                    format!("  {}", s.session_id)
                } else {
                    format!("  {}  {}", s.session_id, s.label)
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    let all: Vec<&SessionSummary> = sessions.iter().collect();

    // A whole id is never ambiguous, even if it is also a prefix of another.
    if !bare.is_empty()
        && let Some(found) = sessions.iter().find(|s| bare_id(s) == bare)
    {
        return Ok(Some(found.session_id.clone()));
    }

    let by_id = |s: &SessionSummary| !bare.is_empty() && bare_id(s).starts_with(bare);
    // `session:` marks an id, so it never names a label.
    let by_label = |s: &SessionSummary| {
        !wanted.starts_with("session:") && !s.label.is_empty() && s.label == wanted
    };
    let matches: Vec<&SessionSummary> =
        sessions.iter().filter(|s| by_id(s) || by_label(s)).collect();

    match matches.as_slice() {
        [one] => Ok(Some(one.session_id.clone())),
        [] if all.is_empty() => {
            Err(format!("no session matches '{requested}': the server has no sessions"))
        }
        [] => Err(format!(
            "no session matches '{requested}'. the server has:\n{}",
            describe(&all)
        )),
        many => Err(format!(
            "'{requested}' matches {} sessions, so it is ambiguous. use a full session id:\n{}",
            many.len(),
            describe(many)
        )),
    }
}

/// Picks a session to show, and makes sure it has something in it.
///
/// `session.bootstrap` attaches "the first session it can", which can be one
/// with no windows: a session outlives its last window, so a session whose
/// shell exited stays on the server as an empty shell of itself. Attaching to
/// that one leaves the client with nothing to draw while another session holds
/// the real terminal, so prefer a session that has windows, and give the one
/// we land on a window if none has any.
async fn open_session(
    control: &ControlClient,
    bootstrap: &Value,
    requested: Option<&str>,
) -> Result<SessionView> {
    // An explicit choice beats the default, which exists only to avoid a
    // dead session when nobody chose. An empty chosen session still gets a
    // window rather than a blank screen.
    if let Some(wanted) = requested {
        let view = attach_session(control, wanted).await?;
        return if view.windows.is_empty() { add_window(control, view).await } else { Ok(view) };
    }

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
                "layout": { "block": { "flavor": SHELL_FLAVOR } },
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
                    "layout": { "block": { "flavor": SHELL_FLAVOR } }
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
    /// The hash of the configuration file the held keymap came from, so a
    /// `keymap_changed` event that changes nothing can be ignored.
    keymap_hash: String,
    creators: Arc<Creators>,
    /// What the server knows about each terminal in every session, shown or
    /// not, besides its screen.
    info: HashMap<String, BlockInfo>,
    /// This client's own ID, to tell it from the others in `client.list`.
    client_id: String,
    /// The latest view of every session that is not the one shown.
    outlines: Outlines,
    /// The IDs of the server's sessions, as last listed.
    listed: Vec<String>,
    /// What is left to read about the other sessions, one item at a time.
    work: VecDeque<Work>,
    /// The one block followed for the panel popup's preview, which is not
    /// drawn and so has no place in `streams`.
    preview: Option<(String, Stream)>,
    /// The floating layers this client minimized, oldest first, for
    /// `pane.restore_floating` to bring back the latest of. Another client's
    /// are not here: the shelf shows them, but this key is about ours.
    minimized_here: Vec<String>,
    /// Actions of this client's own that a finished server action asked for.
    performed: mpsc::UnboundedSender<Action>,
}

/// One piece of background reading about a session that is not shown.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Work {
    /// Read the session's view.
    View(String),
    /// Read what a block in the session is doing.
    Info { session_id: String, block_id: String },
}

/// The views of the sessions that are not shown.
///
/// They are kept current from `session_view_changed`, which carries only a
/// revision, so a view is read again only when the revision is newer.
#[derive(Default)]
struct Outlines {
    views: HashMap<String, Arc<SessionView>>,
}

impl Outlines {
    /// Whether a view at `revision` is news: none is held, or it is newer.
    fn wants(&self, session_id: &str, revision: u64) -> bool {
        self.views.get(session_id).is_none_or(|held| revision > held.revision)
    }

    /// Keeps a view read from the server, unless a newer one is held already.
    /// Returns it when it was kept. A slow reply can land after a newer one.
    fn accept(&mut self, view: SessionView) -> Option<Arc<SessionView>> {
        if !self.wants(&view.session_id, view.revision) {
            return None;
        }
        let view = Arc::new(view);
        self.views.insert(view.session_id.clone(), Arc::clone(&view));
        Some(view)
    }

    /// Forgets the sessions the server no longer has.
    fn keep_only(&mut self, ids: &[String]) {
        self.views.retain(|id, _| ids.contains(id));
    }

    fn terminals(&self) -> impl Iterator<Item = &str> {
        self.views.values().flat_map(|view| view.terminals())
    }
}

impl Backend {
    async fn on_server_event(&mut self, event: EventMessage, output: &mut Output) -> Result<()> {
        // The configuration file was read again, which may have changed any
        // client's keymap. The hash says whether it changed ours.
        if event.payload.name == "keymap_changed" {
            let hash = event
                .payload
                .payload
                .as_ref()
                .and_then(|payload| payload.get("hash"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            if hash != self.keymap_hash {
                self.send_keymap(output).await;
            }
            return Ok(());
        }

        // Every client hears of this, attached to a session or not.
        if event.payload.name == "block_creators_changed" {
            let generation = event
                .payload
                .payload
                .as_ref()
                .and_then(|payload| payload.get("generation"))
                .and_then(Value::as_u64)
                .unwrap_or_default();
            if generation > self.creators.generation {
                self.send_creators(output).await;
            }
            return Ok(());
        }

        // A Lua action is asking this client to put a question to the person
        // using it. Every app that can show it is asked, and the first answer
        // wins.
        if let Some(prompt) = Prompt::from_event(&event.payload) {
            if prompt.kind == prompt::Kind::Unknown {
                // Answering `not_supported` lets the action hear why at once,
                // rather than wait out its timeout for an app that can show
                // this kind of question.
                self.refuse_prompt(&prompt.call_id, "a prompt this client can't show")
                    .await;
                return Ok(());
            }
            let _ = output.send(Event::Prompt(Arc::new(prompt))).await;
            return Ok(());
        }
        // Another client is asking this one to perform one of the actions it
        // declared to `client.keymap` — `rex -C <label> do pane.split.right`,
        // say. The caller waits, and later requests to this client wait
        // behind it, so answer either way.
        if event.payload.name == "client_perform_requested" {
            self.perform_for(event.payload.payload.as_ref(), output).await;
            return Ok(());
        }

        if event.payload.name == "client_prompt_ended" {
            if let Some(call_id) = event
                .payload
                .payload
                .as_ref()
                .and_then(|payload| payload.get("call_id"))
                .and_then(Value::as_str)
            {
                let _ = output
                    .send(Event::PromptEnded { call_id: call_id.to_owned() })
                    .await;
            }
            return Ok(());
        }

        // Another client came, went or changed. The list is short and the
        // events rare, so read it again rather than patch it.
        if matches!(
            event.payload.name.as_str(),
            "client_joined" | "client_left" | "client_changed"
        ) {
            self.send_clients(output).await;
            return Ok(());
        }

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
            self.on_other_session_event(session_event, output).await;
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
        // A block's plugin went down or came back, which the view says too but
        // doesn't count as a change to it.
        if session_event.event.name == "block_availability_changed" {
            return self.refresh_view(output).await;
        }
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

    /// An event from a session that is not shown.
    ///
    /// Only structure and block info are kept up: a view that has changed is
    /// read again (once, however many changes land first), and what a
    /// terminal reports about itself is applied to the info already held.
    async fn on_other_session_event(
        &mut self,
        session_event: proto::SessionEvent,
        output: &mut Output,
    ) {
        let session_id = session_event.session_id;
        let event = session_event.event;
        match event.name.as_str() {
            // The switcher needs the new name.
            "session_label_changed" => self.send_sessions(output).await,
            "session_view_changed" => {
                let revision = event
                    .payload
                    .as_ref()
                    .and_then(|payload| payload.get("revision"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if self.outlines.wants(&session_id, revision) {
                    self.enqueue(Work::View(session_id));
                }
            }
            _ => {
                if let Some(block_event) = event.as_block_event()
                    // A copy in a session nobody is looking at is not for this
                    // clipboard.
                    && block_event.name != "clipboard_written"
                {
                    self.on_block_event(block_event, output).await;
                }
            }
        }
    }

    fn enqueue(&mut self, work: Work) {
        if !self.work.contains(&work) {
            self.work.push_back(work);
        }
    }

    fn has_work(&self) -> bool {
        !self.work.is_empty()
    }

    /// Does the next piece of background reading, and only that. One call
    /// chain at a time, in between everything else, so that a server with
    /// hundreds of terminals is read over a while rather than all at once.
    async fn work_one(&mut self, output: &mut Output) {
        let Some(work) = self.work.pop_front() else { return };
        match work {
            Work::View(session_id) => {
                if session_id == self.session_id || !self.listed.contains(&session_id) {
                    return;
                }
                let view = match self
                    .control
                    .call("session.view", json!({ "session_id": session_id }))
                    .await
                    .map(|reply| serde_json::from_value::<SessionView>(reply.payload))
                {
                    Ok(Ok(view)) => view,
                    Ok(Err(error)) => {
                        eprintln!("chicxulub: reading the view of {session_id}: {error}");
                        return;
                    }
                    Err(error) => {
                        eprintln!("chicxulub: reading the view of {session_id}: {error:#}");
                        return;
                    }
                };
                let Some(view) = self.outlines.accept(view) else { return };
                for block_id in view.terminals() {
                    if !self.info.contains_key(block_id) {
                        self.enqueue(Work::Info {
                            session_id: session_id.clone(),
                            block_id: block_id.to_owned(),
                        });
                    }
                }
                self.prune_info();
                let _ = output.send(Event::Outline(view)).await;
            }
            Work::Info { session_id, block_id } => {
                // It may have been read since this was queued, or have gone.
                if self.info.contains_key(&block_id) || !self.holds(&block_id) {
                    return;
                }
                self.fetch_info(&session_id, &block_id, output).await;
            }
        }
    }

    /// Whether any session this client holds a view of has the block.
    fn holds(&self, block_id: &str) -> bool {
        self.view.terminals().contains(&block_id)
            || self.outlines.terminals().any(|held| held == block_id)
    }

    /// Forgets what blocks were doing once no session holds them.
    fn prune_info(&mut self) {
        let held: HashSet<&str> = self
            .view
            .terminals()
            .into_iter()
            .chain(self.outlines.terminals())
            .collect();
        self.info.retain(|block_id, _| held.contains(block_id.as_str()));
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
                .call_method(
                    "clipboard_read",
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
    async fn fetch_info(&mut self, session_id: &str, block_id: &str, output: &mut Output) {
        let view = if session_id == self.session_id {
            Some(&self.view)
        } else {
            self.outlines.views.get(session_id)
        };
        let block = view
            .and_then(|view| view.windows.iter().find_map(|window| window.block(block_id)))
            .cloned();
        let ready = block.as_ref().is_none_or(|block| block.is_ready());
        let mut info = BlockInfo::default();
        // A shell with nothing to say is named by its process. Another
        // creator's block may have none, so it has its own name to fall back on.
        if let Some(block) = block.filter(|block| !block.is_shell()) {
            info.name = block.name().to_owned();
        }
        // Its plugin is down, so every call would fail. It keeps its name, and
        // is not held as read, so the view that brings it back reads the rest.
        if !ready {
            let info = Arc::new(info);
            let _ = output.send(Event::Info { block_id: block_id.to_owned(), info }).await;
            return;
        }

        if let Ok(reply) = self.block_call(session_id, "title", block_id).await {
            info.set_title(Some(&reply));
        }
        if let Ok(reply) = self.block_call(session_id, "pwd", block_id).await {
            info.set_pwd(Some(&reply));
        }
        match self.block_call(session_id, "program_status", block_id).await {
            Ok(reply) => info.set_statuses(&reply),
            Err(error) => eprintln!("chicxulub: reading program status of {block_id}: {error:#}"),
        }
        if let Ok(reply) = self.block_call(session_id, "ports", block_id).await {
            info.set_ports(Some(&reply));
        }
        // What is actually running. `title` and `pwd` hold only what a
        // program reported, and a shell without shell integration reports
        // neither, so without this most panes have no name at all.
        if let Ok(reply) = self.block_call(session_id, "process", block_id).await {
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

    /// One of a block's own methods, by its short name, with no arguments.
    async fn block_call(&self, session_id: &str, method: &str, block_id: &str) -> Result<Value> {
        Ok(self
            .control
            .call_method(method, session_id, block_id, json!({}))
            .await?
            .payload)
    }

    /// Performs an action for another client's `client.perform`, and says how
    /// it went.
    ///
    /// Only the actions this client declared can be asked for — the server
    /// checks the name against them first — but it doesn't know that some of
    /// them belong to the UI rather than here, so those are refused rather
    /// than quietly dropped.
    async fn perform_for(&mut self, payload: Option<&Value>, output: &mut Output) {
        let Some(call_id) = payload
            .and_then(|payload| payload.get("call_id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
        else {
            return;
        };
        let name = payload
            .and_then(|payload| payload.get("action"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let args = payload.and_then(|payload| payload.get("args"));

        let outcome = match Action::parse(name, args) {
            None => Err(format!("{name} is not an action this client performs")),
            // Scrolling, pasting and the panels are the UI's own, and nothing
            // here can reach them.
            Some(
                Action::Scroll(_)
                | Action::Paste
                | Action::Copy
                | Action::SelectAll
                | Action::Find
                | Action::FindNext
                | Action::FindPrevious
                | Action::TogglePalette
                | Action::Settings
                | Action::ToggleSidebar
                | Action::ToggleTabLayout
                | Action::ClearDone
                | Action::ShowWindow
                | Action::ShowInbox
                | Action::ShowSessions
                | Action::TogglePanelIcon
                | Action::Quit
                | Action::FoldSession
                | Action::RenameSession
                | Action::ForwardKey,
            ) => Err(format!("{name} can only be run from the keyboard")),
            Some(action) => self.act(action, output).await.map_err(|error| format!("{error:#}")),
        };

        let reply = match outcome {
            Ok(()) => json!({ "call_id": call_id, "result": null }),
            Err(message) => json!({
                "call_id": call_id,
                "error": { "code": "not_supported", "message": message },
            }),
        };
        if let Err(error) = self.control.call("client.reply", reply).await {
            eprintln!("chicxulub: answering a perform request: {error:#}");
        }
    }

    /// Tells the server this client can't show a prompt.
    async fn refuse_prompt(&self, call_id: &str, why: &str) {
        let _ = self
            .control
            .call(
                "client.reply",
                json!({
                    "call_id": call_id,
                    "error": { "code": "not_supported", "message": why },
                }),
            )
            .await;
    }

    /// Performs one of this client's own actions.
    ///
    /// Everything here is a session method, which the server runs in order
    /// with the keys around it. The scroll actions are not: they are this
    /// client's own view of a block's scrollback and never leave it, so the UI
    /// handles those itself.
    async fn act(&mut self, action: Action, output: &mut Output) -> Result<()> {
        self.act_on(action, None, output).await
    }

    /// [`Self::act`], on `target` rather than the focused block when one is
    /// given.
    async fn act_on(
        &mut self,
        action: Action,
        target: Option<String>,
        output: &mut Output,
    ) -> Result<()> {
        let session_id = self.session_id.clone();
        let window = self.view.active_window();
        let window_id = window.map(|window| window.window_id.clone());
        let focused = target
            .clone()
            .or_else(|| window.and_then(|window| window.focused_block_id.clone()));

        match action {
            Action::Split(direction) => {
                let shell = self.shell_beside(focused.as_deref()).await;
                self.split(focused.as_deref(), direction, shell).await
            }

            // A tiled pane floats, and a floating one docks: one key does
            // both, as Rex for Mac's Float Pane does.
            Action::FloatPane => {
                let Some(block_id) = focused else { return Ok(()) };
                let Some(window) = self.view.active_window() else { return Ok(()) };
                let Some(layer) = window.layer_of(&block_id) else { return Ok(()) };
                if layer.kind == LayerKind::Floating {
                    return self.dock(&block_id).await;
                }
                // The last pane of the layout stays: a window whose layout is
                // empty has nothing a floating pane could dock beside again.
                if layer.blocks.len() < 2 {
                    return Ok(());
                }
                let bounds = float_bounds(window);
                self.control
                    .call(
                        "session.float_block",
                        json!({
                            "session_id": session_id,
                            "block_id": block_id,
                            "bounds": bounds,
                        }),
                    )
                    .await
                    .map(|_| ())
            }

            Action::DockPane => {
                let Some(block_id) = focused else { return Ok(()) };
                self.dock(&block_id).await
            }

            Action::NewFloatingPane => {
                let Some(window) = self.view.active_window() else { return Ok(()) };
                let bounds = float_bounds(window);
                let shell = self.shell_beside(focused.as_deref()).await;
                self.control
                    .call(
                        "session.new_layer",
                        json!({
                            "session_id": session_id,
                            "window_id": window_id,
                            "bounds": bounds,
                            "layout": shell,
                            "focus": true,
                        }),
                    )
                    .await
                    .map(|_| ())
            }

            // The button and the menu item only show where this can work, but
            // a key can be pressed anywhere: on a tiled pane, or on the last
            // pane still showing, it does nothing.
            Action::MinimizeFloating => {
                let Some(block_id) = focused else { return Ok(()) };
                let Some(window) = self.view.windows.iter().find(|window| window.layer_of(&block_id).is_some())
                else {
                    return Ok(());
                };
                let Some(layer) = window.layer_of(&block_id) else { return Ok(()) };
                if !window.can_minimize(&layer.layer_id) {
                    return Ok(());
                }
                let layer_id = layer.layer_id.clone();
                self.minimize(&layer_id).await
            }

            Action::MinimizeAllFloating => {
                let Some(window) = self.view.active_window() else { return Ok(()) };
                let layers: Vec<String> =
                    window.minimizable().into_iter().map(|layer| layer.layer_id.clone()).collect();
                for layer_id in layers {
                    self.minimize(&layer_id).await?;
                }
                Ok(())
            }

            Action::RestoreFloating => {
                let Some(window) = self.view.active_window() else { return Ok(()) };
                let minimized: Vec<&str> = window.minimized().map(|layer| layer.layer_id.as_str()).collect();
                let ours = self.minimized_here.iter().rev().find(|id| minimized.contains(&id.as_str()));
                let Some(layer_id) = ours.map(String::as_str).or(minimized.last().copied()) else {
                    return Ok(());
                };
                let layer_id = layer_id.to_owned();
                self.restore(&layer_id, true).await
            }

            // `undoable`, because a person closed it.
            Action::ClosePane => {
                let Some(block_id) = focused else { return Ok(()) };
                if self.view.has_one_block() {
                    return self.close_session().await;
                }
                self.control
                    .call(
                        "block.close",
                        undoable(json!({
                            "session_id": session_id,
                            "block_id": block_id,
                        })),
                    )
                    .await
                    .map(|_| ())
            }

            // The border next to the pane moves one step, through the same
            // method a drag uses. A pane with no split that way has none to
            // move, and nothing is sent.
            Action::ResizePane(direction) => {
                let (axis, sign) = match direction {
                    Direction::Left => (crate::session::Direction::Horizontal, -1.0),
                    Direction::Right => (crate::session::Direction::Horizontal, 1.0),
                    Direction::Up => (crate::session::Direction::Vertical, -1.0),
                    Direction::Down | Direction::Auto => (crate::session::Direction::Vertical, 1.0),
                };
                let Some(block_id) = focused else { return Ok(()) };
                let Some((border, ratio)) = self
                    .view
                    .active_window()
                    .and_then(|window| window.nudge(&block_id, axis, sign, RESIZE_STEP))
                else {
                    return Ok(());
                };
                self.resize_pane(axis, &border.before_block, &border.after_block, ratio).await
            }

            Action::ZoomPane => self
                .control
                .call(
                    "session.zoom_block",
                    json!({ "session_id": session_id, "block_id": target }),
                )
                .await
                .map(|_| ()),

            Action::FocusPane(direction) => {
                let direction = match direction {
                    Direction::Left => "left",
                    Direction::Right => "right",
                    Direction::Up => "up",
                    Direction::Down | Direction::Auto => "down",
                };
                self.control
                    .call(
                        "session.focus_direction",
                        json!({
                            "session_id": session_id,
                            "direction": direction,
                            "wrap": true,
                        }),
                    )
                    .await
                    .map(|_| ())
            }

            Action::FocusNextPane => self
                .control
                .call("session.focus_next_pane", json!({ "session_id": session_id }))
                .await
                .map(|_| ()),
            Action::FocusPreviousPane => self
                .control
                .call("session.focus_previous_pane", json!({ "session_id": session_id }))
                .await
                .map(|_| ()),

            // In the directory of the pane that had focus, as a split is.
            Action::NewTab => {
                let shell = self.shell_beside(focused.as_deref()).await;
                self.control
                    .call(
                        "session.new_window",
                        json!({ "session_id": session_id, "layout": shell, "focus": true }),
                    )
                    .await
                    .map(|_| ())
            }

            Action::CloseTab if self.view.windows.len() == 1 => self.close_session().await,
            Action::CloseTab => self
                .control
                .call(
                    "session.close_window",
                    undoable(json!({
                        "session_id": session_id,
                        "window_id": window_id,
                    })),
                )
                .await
                .map(|_| ()),

            Action::NextTab => self
                .control
                .call("session.focus_next_window", json!({ "session_id": session_id }))
                .await
                .map(|_| ()),
            Action::PreviousTab => self
                .control
                .call(
                    "session.focus_previous_window",
                    json!({ "session_id": session_id }),
                )
                .await
                .map(|_| ()),

            // Tabs count from 1 the way a person does, and -1 is the last.
            Action::GotoTab(index) => {
                let windows = &self.view.windows;
                let at = if index < 0 {
                    windows.len().checked_sub(index.unsigned_abs() as usize)
                } else {
                    index.checked_sub(1).map(|at| at as usize)
                };
                let Some(window) = at.and_then(|at| windows.get(at)) else {
                    return Ok(());
                };
                self.control
                    .call(
                        "session.focus_window",
                        json!({
                            "session_id": session_id,
                            "window_id": window.window_id,
                        }),
                    )
                    .await
                    .map(|_| ())
            }

            Action::UndoClose => {
                // What comes back may be in another session, and the answer
                // names it, so follow it there.
                let reply = self.control.call("client.undo_close", json!({})).await?;
                let session = reply
                    .payload
                    .get("session_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if !session.is_empty() && session != self.session_id {
                    self.select_session(session, output).await?;
                    self.send_sessions(output).await;
                }
                Ok(())
            }

            // A session of one's own, shown at once: a session nobody can see
            // is indistinguishable from nothing having happened.
            Action::NewSession => {
                let view = create_session(&self.control).await?;
                self.show_session(view, output).await?;
                self.send_sessions(output).await;
                Ok(())
            }

            Action::Resync => {
                let Some(block_id) = focused else { return Ok(()) };
                self.resync(&block_id).await?;
                let _ = output.send(Event::Redraw { block_id }).await;
                Ok(())
            }

            // The UI's own: scrolling never leaves the client, pasting needs
            // the system clipboard, a panel is a thing on screen, and a key
            // to forward is sent as a key.
            Action::Scroll(_)
            | Action::Paste
            | Action::Copy
            | Action::SelectAll
            | Action::Find
            | Action::FindNext
            | Action::FindPrevious
            | Action::TogglePalette
            | Action::Settings
            | Action::ToggleSidebar
            | Action::ToggleTabLayout
            | Action::ClearDone
            | Action::ShowWindow
            | Action::ShowInbox
            | Action::ShowSessions
            | Action::TogglePanelIcon
            | Action::Quit
            | Action::FoldSession
            | Action::RenameSession
            | Action::OpenFile
            | Action::ForwardKey => Ok(()),
        }
    }

    /// Puts a new `layout` in half of a pane, and gives it the focus.
    async fn split(&self, anchor: Option<&str>, direction: Direction, layout: Value) -> Result<()> {
        // `auto` is the client's call: split the long way, so panes stay as
        // square as the window allows.
        let direction = match direction {
            Direction::Auto => {
                if self.canvas_is_wide() { Direction::Right } else { Direction::Down }
            }
            other => other,
        };
        let (axis, side) = match direction {
            Direction::Left => ("horizontal", "before"),
            Direction::Right => ("horizontal", "after"),
            Direction::Up => ("vertical", "before"),
            Direction::Down | Direction::Auto => ("vertical", "after"),
        };
        self.control
            .call(
                "session.new_split",
                json!({
                    "session_id": self.session_id,
                    "anchor_id": anchor,
                    "direction": axis,
                    "side": side,
                    "layout": layout,
                    "focus": true,
                }),
            )
            .await
            .map(|_| ())
    }

    /// Makes a block of any kind the server offers, beside the focused pane
    /// and in its directory if the block has an option for one.
    async fn new_block(&self, flavor: &str, beside: Option<&str>) -> Result<()> {
        let mut block = json!({ "flavor": flavor });
        if let (Some(known), Some(beside)) = (self.creators.flavor(flavor), beside)
            && let Some(cwd) = self.pane_cwd(beside).await
            && let Some(options) = known.options_in(&cwd)
        {
            block["options"] = options;
        }
        self.split(beside, Direction::Auto, json!({ "block": block })).await
    }

    fn block_method(&self, block_id: &str, method: &str, args: Value) -> Value {
        json!({ "session_id": self.session_id, "block_id": block_id, "method": method, "args": args })
    }

    /// Asks a block what is under a cell, to be dragged. Nothing being there
    /// is an ordinary answer.
    fn lift(&self, block_id: String, (x, y): (u32, u32), output: &Output) {
        let call = self.block_method(&block_id, "drag", json!({ "at": { "x": x, "y": y } }));
        let control = self.control.clone();
        let mut output = output.clone();
        tokio::spawn(async move {
            let things = match control.call("block.method", call).await {
                Ok(answer) => answer
                    .payload
                    .get("items")
                    .cloned()
                    .and_then(|items| serde_json::from_value::<Option<Vec<Thing>>>(items).ok().flatten())
                    .unwrap_or_default(),
                Err(error) => {
                    let what = "That can't be dragged".to_owned();
                    let _ = output.send(Event::Refused { what, why: reason(&error) }).await;
                    Vec::new()
                }
            };
            let _ = output.send(Event::Lifted { block_id, things }).await;
        });
    }

    /// Drops things on a block. Left to a task: a copy into a folder may take
    /// a while to be answered.
    fn drop_things(
        &self,
        block_id: String,
        host: Option<String>,
        (x, y): (u32, u32),
        things: Vec<Thing>,
        from: Option<String>,
        output: &Output,
    ) {
        let what = match things.as_slice() {
            [only] if !only.name.is_empty() => format!("{} wasn't dropped", only.name),
            _ => "Nothing was dropped".to_owned(),
        };
        let control = self.control.clone();
        let mut output = output.clone();
        let call = |things: Vec<Value>| {
            self.block_method(&block_id, "drop", json!({ "at": { "x": x, "y": y }, "items": things }))
        };
        // Both are made here, since which it is takes a question to settle.
        let give = |same: bool| call(things.iter().map(|thing| thing.to_drop(same)).collect());
        let (with_paths, without) = (give(true), give(false));
        tokio::spawn(async move {
            let from = match from {
                // This machine is the server's, since every endpoint is a
                // socket on it, so its id is the server's to say.
                None => control
                    .call("server.status", json!({}))
                    .await
                    .ok()
                    .and_then(|status| Some(status.payload.get("host_id")?.as_str()?.to_owned())),
                from => from,
            };
            let same = host.is_some() && host == from;
            let why = match control.call("block.method", if same { with_paths } else { without }).await {
                // The block wants the content sent, for something it can't
                // read where it is.
                Ok(answer) if answer.payload["send"].as_array().is_some_and(|send| !send.is_empty()) => {
                    "The pane can't read it from where it is, and chicxulub can't send a copy yet.".to_owned()
                }
                Ok(_) => return,
                Err(error) => reason(&error),
            };
            let _ = output.send(Event::Refused { what, why }).await;
        });
    }

    /// Opens an item in a new pane. Left to a task: a block may take seconds
    /// to accept it, and the server doesn't hold later requests back for it.
    fn open_item(&self, item: Item, opener: Option<String>, with: Option<String>, output: &Output) {
        let mut arguments = json!({
            "session_id": self.session_id,
            "items": [{
                "kind": if item.directory { "directory" } else { "file" },
                "name": item.name(),
                "path": item.path.to_string_lossy(),
            }],
        });
        if let Some(opener) = opener {
            arguments["opener"] = json!(opener);
        }
        if let Some(with) = with {
            arguments["with"] = json!(with);
        }
        let control = self.control.clone();
        let mut output = output.clone();
        tokio::spawn(async move {
            if let Err(error) = control.call("session.open_items", arguments).await {
                let what = format!("{} wasn't opened", item.name());
                let _ = output.send(Event::Refused { what, why: reason(&error) }).await;
            }
        });
    }

    /// A `layout` of one new shell, started in the directory of the pane it
    /// is opened from, when that is known.
    async fn shell_beside(&self, block_id: Option<&str>) -> Value {
        let mut block = json!({ "flavor": SHELL_FLAVOR });
        if let Some(cwd) = match block_id {
            Some(block_id) => self.pane_cwd(block_id).await,
            None => None,
        } {
            block["options"] = json!({ "cwd": cwd });
        }
        json!({ "block": block })
    }

    /// Where a terminal pane's program is now, so a pane opened from it can
    /// start there.
    ///
    /// The foreground process's directory, from the server's own look at the
    /// process table, rather than the OSC 7 one the shell last reported: not
    /// every shell reports one (zsh does not by default), and after an `ssh`
    /// the report is the other machine's, a path that means nothing to a
    /// shell started here. The shell itself stands in when there is no
    /// foreground process to read. Best effort: a directory the server cannot
    /// start in is no failure, it starts the shell at home instead.
    async fn pane_cwd(&self, block_id: &str) -> Option<String> {
        let block = self.view.windows.iter().find_map(|window| window.block(block_id))?;
        if !block.is_terminal() {
            return None;
        }
        let reply = self
            .control
            .call_method("process", &self.session_id, block_id, json!({}))
            .await
            .ok()?;
        process_cwd(&reply.payload)
    }

    /// Puts a floating block back into its window's layout, beside the
    /// largest tiled pane, split the long way. A block that isn't floating,
    /// or a layout with nothing in it to sit beside, is left alone.
    async fn dock(&self, block_id: &str) -> Result<()> {
        let Some(window) = self.view.windows.iter().find(|window| window.layer_of(block_id).is_some())
        else {
            return Ok(());
        };
        if window.layer_of(block_id).is_none_or(|layer| layer.kind != LayerKind::Floating) {
            return Ok(());
        }
        let Some(tiled) = window.layers.iter().find(|layer| layer.kind == LayerKind::Tiled) else {
            return Ok(());
        };
        let Some(layout) = &tiled.layout else { return Ok(()) };
        let Some((anchor, _)) = layout
            .leaves()
            .into_iter()
            .max_by(|(_, a), (_, b)| (a.w * a.h).total_cmp(&(b.w * b.h)))
        else {
            return Ok(());
        };
        let direction = if self.block_is_wide(anchor) {
            crate::session::Direction::Horizontal
        } else {
            crate::session::Direction::Vertical
        };
        self.move_pane(block_id, anchor, direction, crate::session::Side::After).await
    }

    /// Moves a block into a new, even split with `anchor`, on `side` of it.
    async fn move_pane(
        &self,
        block_id: &str,
        anchor: &str,
        direction: crate::session::Direction,
        side: crate::session::Side,
    ) -> Result<()> {
        let direction = match direction {
            crate::session::Direction::Horizontal => "horizontal",
            crate::session::Direction::Vertical => "vertical",
        };
        let side = match side {
            crate::session::Side::Before => "before",
            crate::session::Side::After => "after",
        };
        self.control
            .call(
                "session.move_block",
                json!({
                    "session_id": self.session_id,
                    "block_id": block_id,
                    "anchor_block_id": anchor,
                    "direction": direction,
                    "side": side,
                }),
            )
            .await
            .map(|_| ())
    }

    /// Minimizes a floating layer, and remembers that this client did.
    async fn minimize(&mut self, layer_id: &str) -> Result<()> {
        self.control
            .call(
                "session.set_layer_state",
                json!({ "session_id": self.session_id, "layer_id": layer_id, "state": "minimized" }),
            )
            .await?;
        self.minimized_here.retain(|id| id != layer_id);
        self.minimized_here.push(layer_id.to_owned());
        Ok(())
    }

    /// Returns a layer to normal. With `focus` it is also raised and the pane
    /// last focused in it takes focus, in the same revision.
    async fn restore(&mut self, layer_id: &str, focus: bool) -> Result<()> {
        self.minimized_here.retain(|id| id != layer_id);
        self.control
            .call(
                "session.set_layer_state",
                json!({
                    "session_id": self.session_id,
                    "layer_id": layer_id,
                    "state": "normal",
                    "focus": focus,
                }),
            )
            .await
            .map(|_| ())
    }

    /// Focuses a block. One that is minimized comes back where it was, in
    /// front: the palette, a notice and the sidebar all go to a pane this way.
    /// `focus` on the layer focuses the block last focused in it, so the block
    /// itself is focused after, in case it is another one of that layer's.
    async fn focus_block(&mut self, block_id: &str) -> Result<()> {
        if let Some(layer_id) = self.minimized_layer_of(block_id) {
            self.restore(&layer_id, true).await?;
        }
        self.control
            .call("session.focus_block", json!({ "session_id": self.session_id, "block_id": block_id }))
            .await
            .map(|_| ())
    }

    /// Restore All: every minimized layer in the window being shown comes
    /// back, and the frontmost of them takes focus.
    async fn restore_all(&mut self) -> Result<()> {
        let Some(window) = self.view.active_window() else { return Ok(()) };
        let layers: Vec<String> = window.minimized().map(|layer| layer.layer_id.clone()).collect();
        let Some((front, rest)) = layers.split_last() else { return Ok(()) };
        for layer_id in rest {
            self.restore(layer_id, false).await?;
        }
        self.restore(front, true).await
    }

    /// The minimized layer holding this block, if it is in one. Going to such
    /// a block restores its layer rather than focusing something not drawn.
    fn minimized_layer_of(&self, block_id: &str) -> Option<String> {
        self.view
            .windows
            .iter()
            .find_map(|window| window.layer_of(block_id))
            .filter(|layer| layer.is_minimized())
            .map(|layer| layer.layer_id.clone())
    }

    /// Whether the panes are wider than they are tall, for an `auto` split.
    ///
    /// The UI knows the real pixels; this only sees how many columns and rows
    /// the focused block was last given, which is the same question in cells.
    fn canvas_is_wide(&self) -> bool {
        let focused = self
            .view
            .active_window()
            .and_then(|window| window.focused_block_id.clone());
        focused.is_none_or(|block_id| self.block_is_wide(&block_id))
    }

    /// Whether a block's pane is wider than it is tall, from the columns and
    /// rows it was last given. True when that is not known.
    fn block_is_wide(&self, block_id: &str) -> bool {
        let Some(stream) = self.streams.get(block_id) else {
            return true;
        };
        let Ok(terminal) = stream.shared.terminal.lock() else { return true };
        let (cols, rows) = terminal.size();
        // A cell is about twice as tall as it is wide, so a square pane has
        // roughly twice as many columns as rows.
        cols > rows * 2
    }

    /// Tells the UI who this client is and what the others are called, so a
    /// pane owned by another client can say whose size it follows. Best
    /// effort: without the labels a pane says "another client".
    async fn send_clients(&self, output: &mut Output) {
        let mut labels = HashMap::new();
        if let Ok(reply) = self.control.call("client.list", json!({})).await
            && let Some(clients) = reply.payload.get("clients").and_then(Value::as_array)
        {
            for client in clients {
                let Some(client_id) = client.get("client_id").and_then(Value::as_str) else {
                    continue;
                };
                let info = client.get("info");
                let name = info
                    .and_then(|info| info.get("label"))
                    .and_then(Value::as_str)
                    .filter(|label| !label.is_empty())
                    .or_else(|| info.and_then(|info| info.get("name")).and_then(Value::as_str))
                    .or_else(|| {
                        client
                            .get("principal")
                            .and_then(|principal| principal.get("display"))
                            .and_then(Value::as_str)
                    });
                if let Some(name) = name {
                    labels.insert(client_id.to_owned(), name.to_owned());
                }
            }
        }
        let _ = output.send(Event::Client { id: self.client_id.clone(), labels }).await;
    }

    /// Reads what each key does and tells the UI.
    ///
    /// The request declares the actions this client performs and the keys it
    /// ships with; the server stacks the configuration file and the person's
    /// own shortcuts on top and returns the resolved list. Diagnostics are
    /// the server's way of reporting a binding to an action nothing has, or a
    /// key it couldn't read, so they are worth saying out loud.
    async fn send_keymap(&mut self, output: &mut Output) {
        let reply = match self.control.call("client.keymap", actions::keymap_request()).await
        {
            Ok(reply) => reply.payload,
            Err(error) => {
                eprintln!("chicxulub: reading the keymap: {error:#}");
                return;
            }
        };
        let keymap: Keymap = match serde_json::from_value(reply) {
            Ok(keymap) => keymap,
            Err(error) => {
                eprintln!("chicxulub: reading the keymap: {error}");
                return;
            }
        };
        for problem in &keymap.diagnostics {
            let where_ = problem.source.as_deref().unwrap_or("the keymap");
            eprintln!("chicxulub: {}: {where_}: {}", problem.severity, problem.message);
        }
        self.keymap_hash = keymap.config.hash.clone();
        let _ = output.send(Event::Keymap(Arc::new(keymap))).await;
    }

    /// Tells the UI what the server can make blocks of. Best effort: a server
    /// too old to say has only shells, which need no list.
    async fn send_creators(&mut self, output: &mut Output) {
        let creators = self
            .control
            .call("block_creator.list", json!({}))
            .await
            .and_then(|reply| serde_json::from_value::<Creators>(reply.payload).map_err(Into::into));
        match creators {
            Ok(creators) => {
                self.creators = Arc::new(creators);
                let _ = output.send(Event::Creators(Arc::clone(&self.creators))).await;
            }
            Err(error) => eprintln!("chicxulub: reading the kinds of block: {error:#}"),
        }
    }

    /// Tells the UI every session on the server, and which one it is showing.
    async fn send_sessions(&mut self, output: &mut Output) {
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
        // Sessions the server has dropped take their views with them, and
        // ones this client has not read yet are queued to be.
        self.listed = sessions.iter().map(|s| s.session_id.clone()).collect();
        self.outlines.keep_only(&self.listed);
        self.work.retain(|work| match work {
            Work::View(id) | Work::Info { session_id: id, .. } => self.listed.contains(id),
        });
        self.prune_info();
        for id in self.listed.clone() {
            if id != self.session_id && self.outlines.wants(&id, 0) {
                self.enqueue(Work::View(id));
            }
        }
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

        self.show_session(view, output).await
    }

    /// Shows a session this client has just attached to, in place of the one
    /// it was showing.
    async fn show_session(
        &mut self,
        view: SessionView,
        output: &mut Output,
    ) -> Result<()> {
        let before = std::mem::replace(&mut self.view, Arc::new(view));
        self.session_id = self.view.session_id.clone();
        self.revision = self.view.revision;
        // The session we are leaving is still read, as an outline.
        self.outlines.views.remove(&self.session_id);
        if before.session_id != self.session_id {
            self.outlines.views.insert(before.session_id.clone(), before);
        }
        // Tickets were issued for the session we are leaving.
        self.tickets.clear();
        self.apply_view(output).await
    }

    /// Closes the session being shown, because the last thing in it was closed.
    ///
    /// A session outlives its last window, so closing the last window or pane
    /// would leave an empty session behind that nobody asked to keep. The close
    /// is made on the session rather than on the window or block because the
    /// server can only hold a session for `client.undo_close` while it still
    /// has a window; once the window is gone there is nothing left to hold.
    /// `session_destroyed` follows, and the client leaves for another session
    /// the way it does when anyone else destroys this one.
    async fn close_session(&self) -> Result<()> {
        self.control
            .call(
                "session.destroy",
                undoable(json!({ "session_id": self.session_id })),
            )
            .await
            .map(|_| ())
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
        // Not every last close is this client's own: a shell that exits, or
        // another client, can end the last window too. Those arrive here as a
        // view that had windows and now has none, in the session being shown,
        // and get the same treatment. A session that was empty to begin with
        // never takes this branch, so one another client has just made and is
        // about to fill is left alone.
        let emptied = view.windows.is_empty() && !self.view.windows.is_empty();
        self.revision = view.revision;
        self.view = Arc::new(view);
        if emptied {
            // The session may already be on its way out, and the event that
            // says so is what moves the client on.
            if let Err(error) = self.close_session().await {
                eprintln!("chicxulub: closing the emptied session: {error:#}");
            }
        }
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
                    // Only terminals have a rio-vt grid and a terminal stream,
                    // and one whose plugin is down has no stream to open.
                    .is_some_and(|block| block.is_terminal() && block.is_ready())
            })
            .collect();

        // Stop the streams of blocks that are no longer drawn, and drop those
        // that ended by themselves: a plugin that restarted between two views
        // leaves its block drawn with nothing behind it.
        let gone: Vec<String> = self
            .streams
            .iter()
            .filter(|(block_id, stream)| {
                !visible.contains(block_id) || stream.task.is_finished()
            })
            .map(|(block_id, _)| block_id.clone())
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
            // A block being previewed already has its stream, which is
            // handed over rather than opened twice: the server refuses a
            // second connection to one block.
            if self.preview.as_ref().is_some_and(|(id, _)| id == block_id) {
                if let Some((_, stream)) = self.preview.take() {
                    let shared = Arc::clone(&stream.shared);
                    self.streams.insert(block_id.clone(), stream);
                    let _ = output.send(Event::Preview { block_id: block_id.clone(), shared: None }).await;
                    let _ = output.send(Event::Block { block_id: block_id.clone(), shared }).await;
                }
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

        self.prune_info();
        let session_id = self.session_id.clone();
        for block_id in &known {
            if self.info.contains_key(block_id) {
                continue;
            }
            self.fetch_info(&session_id, block_id, output).await;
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

    /// Opens a block's stream, seeds its grid, and starts reading.
    async fn start_stream(&mut self, block_id: &str, output: Output) -> Result<Stream> {
        // Bootstrap already issued a ticket for every visible terminal, which
        // saves a `data.connect` round trip.
        let ticket = self.tickets.remove(block_id);
        let session_id = self.session_id.clone();
        let stream = self.stream_in(&session_id, block_id, ticket, output).await?;
        self.send_theme(block_id).await;
        Ok(stream)
    }

    /// Tells a block the colours this client draws with.
    ///
    /// The server applies them once this client owns the block, as it does a
    /// size. Without them a block that paints its own background, as a file
    /// browser does, paints the server's built-in one, and a program that
    /// asks for the colours hears the wrong ones.
    async fn send_theme(&self, block_id: &str) {
        if let Err(error) = self
            .control
            .call_method("set_theme", &self.session_id, block_id, theme_args(&Palette::default()))
            .await
        {
            eprintln!("chicxulub: setting the colours of {block_id}: {error:#}");
        }
    }

    /// Opens a block's stream in any session this connection is attached to,
    /// and starts the task that keeps its grid current.
    async fn stream_in(
        &self,
        session_id: &str,
        block_id: &str,
        ticket: Option<String>,
        output: Output,
    ) -> Result<Stream> {
        let attached = attach_stream(
            self.transport.as_ref(),
            &self.control,
            session_id,
            block_id,
            ticket,
        )
        .await?;

        let mut terminal = Terminal::new(80, 24);
        let Attached { data, splitter, screen } = attached;
        screen.apply(&mut terminal);

        let shared = Arc::new(Shared::new(terminal));
        let task = tokio::spawn(stream_task(StreamTask {
            transport: Arc::clone(&self.transport),
            control: self.control.clone(),
            session_id: session_id.to_owned(),
            block_id: block_id.to_owned(),
            shared: Arc::clone(&shared),
            data,
            splitter,
            output,
        }));
        Ok(Stream { shared, task })
    }

    /// Follows one block that is not drawn, for the panel popup's preview:
    /// one stream at a time, opened when it is asked for and closed when the
    /// preview moves on. The block is never claimed or resized, so the
    /// preview shows it at the size it has.
    ///
    /// A data connection needs a real attachment to the block's session, so
    /// a session that is not shown is attached first, as switching to it
    /// would. Nothing detaches it: switching sessions never does either.
    async fn preview(&mut self, target: Option<(String, String)>, output: &mut Output) -> Result<()> {
        let following = self.preview.as_ref().map(|(block_id, _)| block_id.as_str());
        if following == target.as_ref().map(|(_, block_id)| block_id.as_str()) {
            return Ok(());
        }
        if let Some((block_id, stream)) = self.preview.take() {
            stream.task.abort();
            let _ = output.send(Event::Preview { block_id, shared: None }).await;
        }
        let Some((session_id, block_id)) = target else { return Ok(()) };
        if self.streams.contains_key(&block_id) {
            return Ok(());
        }
        if session_id != self.session_id {
            attach_session(&self.control, &session_id).await?;
        }
        let stream = self.stream_in(&session_id, &block_id, None, output.clone()).await?;
        let shared = Arc::clone(&stream.shared);
        self.preview = Some((block_id.clone(), stream));
        let _ = output.send(Event::Preview { block_id, shared: Some(shared) }).await;
        Ok(())
    }

    /// Rebuilds a block's grid from the server's own screen.
    ///
    /// The client's rio-vt grid and the server's Ghostty terminal can read the
    /// same bytes differently, and a stream that had to start over has a hole
    /// in it. Either way this is the way back to the truth.
    async fn resync(&mut self, block_id: &str) -> Result<()> {
        let bytes = seed_bytes(&self.control, &self.session_id, block_id).await?;
        let Some(stream) = self.streams.get(block_id) else {
            return Ok(());
        };
        let Ok(mut terminal) = stream.shared.terminal.lock() else {
            bail!("the block's grid is poisoned");
        };
        terminal.rebuild(&bytes);
        Ok(())
    }

    /// `session.resize_pane`, which the server answers by moving the border
    /// and sending the view.
    async fn resize_pane(
        &mut self,
        direction: crate::session::Direction,
        before: &str,
        after: &str,
        ratio: f32,
    ) -> Result<()> {
        let direction = match direction {
            crate::session::Direction::Horizontal => "horizontal",
            crate::session::Direction::Vertical => "vertical",
        };
        self.control
            .call(
                "session.resize_pane",
                json!({
                    "session_id": self.session_id,
                    "direction": direction,
                    "before_block_id": before,
                    "after_block_id": after,
                    "ratio": ratio,
                }),
            )
            .await
            .map(|_| ())
    }

    /// Starts an action of the server's, and leaves the wait for it to a task.
    ///
    /// An action can stop to ask the person something, and the answer comes
    /// through this client: waiting here would keep the very keys that end
    /// the wait from being sent.
    fn control_action(&self, action: &str, payload: Value, focused: Option<&str>) {
        let control = self.control.clone();
        let performed = self.performed.clone();
        let action = action.to_owned();
        let method = match plugin_method(&action) {
            None => None,
            Some((creator, method)) => {
                let block = focused.and_then(|block_id| {
                    self.view.windows.iter().find_map(|window| window.block(block_id))
                });
                // An action of one kind of block means nothing to another,
                // and a short name could be somebody else's method.
                let Some(block) = block
                    .filter(|block| block.creator_name.as_deref() == Some(creator))
                else {
                    eprintln!("chicxulub: {action}: the focused block has no such action");
                    return;
                };
                Some((method.to_owned(), block.block_id.clone()))
            }
        };

        // Both requests are in line before this returns.
        let Some((method, block_id)) = method else {
            let reply = control.request("client.action", payload);
            tokio::spawn(async move { finish_action(&action, reply.await, &performed) });
            return;
        };
        // A plugin's method can ask for a value with `self:input`, in the
        // block's own pane. `client.action` holds back every later
        // `client.key` on this connection until the method returns, so the
        // answer could never be typed. `block.method` holds nothing back.
        let reply = control.request(
            "block.method",
            json!({
                "session_id": self.session_id,
                "block_id": block_id,
                "method": method,
                "args": payload.get("args").cloned().unwrap_or_else(|| json!({})),
            }),
        );
        tokio::spawn(async move {
            let reply = match reply.await {
                // An action that isn't named after its method: one that runs
                // it with fixed arguments. Only the server knows those.
                Err(error) if is_missing_method(&error) => {
                    control.call("client.action", payload).await
                }
                reply => reply,
            };
            finish_action(&action, reply, &performed);
        });
    }

    async fn on_command(&mut self, command: Command, output: &mut Output) {
        let focused = self
            .view
            .active_window()
            .and_then(|window| window.focused_block_id.clone());

        let result = match command {
            Command::Key { event, prefix } => {
                let mut payload = json!({ "session_id": self.session_id, "key": event });
                // Without a block_id the server uses the session's focused
                // block, which is what we want anyway; naming it keeps the two
                // from disagreeing mid-change.
                if let Some(block_id) = focused {
                    payload["block_id"] = json!(block_id);
                }
                // The keys typed before this one, when it ends a sequence. A
                // key with a prefix reaches only the functions bound to that
                // exact sequence.
                if !prefix.is_empty() {
                    payload["prefix"] = json!(prefix);
                }
                // In line before this returns, so keys keep their order. Not
                // waited for: a key can run a method of the block's, and the
                // answer comes only once that has finished.
                let reply = self.control.request("client.key", payload);
                tokio::spawn(async move {
                    if let Err(error) = reply.await {
                        eprintln!("chicxulub: key: {error:#}");
                    }
                });
                Ok(())
            }

            Command::Paste(text) => match focused {
                Some(block_id) => {
                    self.block_event(&block_id, ClientBlockEvent::Paste { text }).await
                }
                None => Ok(()),
            },

            Command::Wheel { block_id, wheel } => {
                self.block_event(&block_id, ClientBlockEvent::Wheel(wheel)).await
            }
            Command::Mouse { block_id, mouse } => {
                self.block_event(&block_id, ClientBlockEvent::Mouse(mouse)).await
            }

            Command::FocusBlock(block_id) => self.focus_block(&block_id).await,

            Command::RestoreLayer(layer_id) => self.restore(&layer_id, true).await,

            Command::RestoreAll => self.restore_all().await,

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

            Command::CloseWindow(_) if self.view.windows.len() == 1 => self.close_session().await,
            Command::CloseWindow(window_id) => self
                .control
                .call(
                    "session.close_window",
                    undoable(json!({
                        "session_id": self.session_id,
                        "window_id": window_id,
                    })),
                )
                .await
                .map(|_| ()),

            Command::NewTabIn(session_id) => self
                .control
                .call(
                    "session.new_window",
                    json!({
                        "session_id": session_id,
                        "layout": {
                            "block": { "flavor": SHELL_FLAVOR }
                        },
                        "focus": true,
                    }),
                )
                .await
                .map(|_| ()),

            Command::Act(action) => self.act(action, output).await,
            Command::NewBlock(flavor) => {
                let result = self.new_block(&flavor, focused.as_deref()).await;
                if let Err(error) = &result {
                    let title = self.creators.flavor(&flavor).map_or(&*flavor, |known| known.title());
                    let what = format!("{title} wasn't opened");
                    let _ = output.send(Event::Refused { what, why: reason(error) }).await;
                }
                result
            }
            Command::Lift { block_id, at } => {
                self.lift(block_id, at, output);
                Ok(())
            }
            Command::Drop { block_id, host, at, things, from } => {
                self.drop_things(block_id, host, at, things, from, output);
                Ok(())
            }
            Command::OpenItem { item, beside, with } => {
                self.open_item(item, beside.or(focused), with, output);
                Ok(())
            }
            // Nothing is waiting to be cut short while connected.
            Command::RetryNow => Ok(()),
            Command::Preview(target) => self.preview(target, output).await,
            Command::Own(block_id) => self
                .control
                .call(
                    "session.own_block",
                    json!({
                        "session_id": self.session_id,
                        "block_ids": [block_id],
                        "mode": "take",
                    }),
                )
                .await
                .map(|_| ()),
            Command::ActOn { block_id, action } => {
                self.act_on(action, Some(block_id), output).await
            }

            // The strip follows `session_label_changed`, so nothing is
            // refreshed here.
            Command::RenameSession(typed) => self
                .control
                .call(
                    "session.set_label",
                    json!({
                        "session_id": self.session_id,
                        "label": crate::session::clean_label(&typed),
                    }),
                )
                .await
                .map(|_| ()),

            Command::ServerAction { action, args, origin } => {
                let mut payload = json!({
                    "action": action,
                    "origin": origin.as_str(),
                    "session_id": self.session_id,
                });
                if let Some(args) = args {
                    payload["args"] = args;
                }
                self.control_action(&action, payload, focused.as_deref());
                Ok(())
            }

            Command::Reply { call_id, result } => self
                .control
                .call("client.reply", json!({ "call_id": call_id, "result": result }))
                .await
                .map(|_| ()),

            Command::Resync(block_id) => {
                let result = self.resync(&block_id).await;
                if result.is_ok() {
                    // The grid changed without a byte arriving on the stream,
                    // so nothing else will ask for a redraw.
                    let _ = output.send(Event::Redraw { block_id }).await;
                }
                result
            }

            Command::ResizePane { direction, before, after, ratio } => {
                self.resize_pane(direction, &before, &after, ratio).await
            }

            Command::ResizeLayer { layer_id, bounds } => self
                .control
                .call(
                    "session.resize_layer",
                    json!({
                        "session_id": self.session_id,
                        "layer_id": layer_id,
                        "bounds": bounds,
                    }),
                )
                .await
                .map(|_| ()),

            Command::MoveWindow { window_id, before } => {
                let mut args = json!({ "session_id": self.session_id, "window_id": window_id });
                if let Some(before) = before {
                    args["before_window_id"] = json!(before);
                }
                self.control.call("session.move_window", args).await.map(|_| ())
            }

            Command::MovePane { block_id, anchor, direction, side } => {
                self.move_pane(&block_id, &anchor, direction, side).await
            }

            Command::Resize { block_id, cols, rows, cell_width_px, cell_height_px } => {
                // Resize our own grid at once so the view doesn't lag; the
                // server confirms with a `resize` on the block's stream.
                if let Some(stream) = self.streams.get(&block_id)
                    && let Ok(mut terminal) = stream.shared.terminal.lock()
                {
                    terminal.set_cell_size(cell_width_px, cell_height_px);
                    terminal.resize(cols as usize, rows as usize);
                }
                self.control
                    .call_method(
                        "resize",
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

/// The arguments of a close that a person made: the server holds what it closed
/// for a while, so that `client.undo_close` can bring it back.
///
/// `undoable_for_secs` took the place of `undoable` between revisions 31 and
/// 69. Each server ignores the one it doesn't know, so both are sent.
fn undoable(mut close: Value) -> Value {
    close["undoable_for_secs"] = json!(UNDO_SECS);
    close["undoable"] = json!(true);
    close
}

/// A plugin's action, split into its creator and the method's short name.
///
/// `None` for a configuration file's action, whose name has no dot, and for
/// the shell's own, which never ask anything and keep their place among the
/// keys through `client.action`.
fn plugin_method(action: &str) -> Option<(&str, &str)> {
    action
        .rsplit_once('.')
        .filter(|(creator, _)| *creator != crate::session::TERMINAL_CREATOR)
}

/// Why a call failed, as a sentence for the person: the server's own message,
/// which for a refusal is written for them.
fn reason(error: &anyhow::Error) -> String {
    match error.downcast_ref::<proto::ApiError>() {
        Some(error) if !error.message.is_empty() => sentence(&error.message),
        _ => sentence(&format!("{error:#}")),
    }
}

/// The server's messages start in lower case and end without a stop.
fn sentence(message: &str) -> String {
    let mut chars = message.trim().chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

/// Whether a call failed because the block has no method by that name.
fn is_missing_method(error: &anyhow::Error) -> bool {
    error.downcast_ref::<proto::ApiError>().is_some_and(|error| error.code == "method_not_found")
}

/// Reports how an action of the server's went, and hands on what it asked
/// this client to do with `rex.client.queue`.
fn finish_action(
    action: &str,
    reply: Result<CallResult>,
    performed: &mpsc::UnboundedSender<Action>,
) {
    let reply = match reply {
        Ok(reply) => reply.payload,
        Err(error) => {
            eprintln!("chicxulub: {action}: {error:#}");
            return;
        }
    };
    let queued = reply.get("client_actions").and_then(Value::as_array);
    for one in queued.into_iter().flatten() {
        // A name we don't know is ignored, as the reference says to.
        if let Some(action) = one
            .get("action")
            .and_then(Value::as_str)
            .and_then(|name| Action::parse(name, one.get("args")))
        {
            let _ = performed.send(action);
        }
    }
}

/// The server's own screen, as the escape sequences that redraw it.
///
/// This is both the first thing a grid gets and the way back when it drifts:
/// a `rex.data.terminal.v1` stream opens with a snapshot in Ghostty's format,
/// which rio-vt cannot read, so the screen comes from here instead. That makes
/// first attach and resync the same code.
async fn seed_bytes(
    control: &ControlClient,
    session_id: &str,
    block_id: &str,
) -> Result<Vec<u8>> {
    let seed = control
        .call_method(
            "format",
            session_id,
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
    Ok(seed
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .as_bytes()
        .to_vec())
}

/// A stream that is open, with the screen to start its grid from.
struct Attached {
    data: DataConnection,
    /// Already past the stream's opening snapshot, so it must be kept: a
    /// resumed connection carries on mid-sequence.
    splitter: TerminalStream,
    screen: Opening,
}

/// Everything a grid starts from.
#[derive(Default)]
struct Opening {
    /// The server's screen, as escape sequences.
    seed: Vec<u8>,
    /// The pictures on it, which those leave out. Any the snapshot still had
    /// to send come on the stream.
    saved: Vec<Saved>,
    /// What the stream sent while the screen was being read, to apply on top
    /// of it.
    pending: Vec<u8>,
    /// What the stream said about the terminal itself while the screen was
    /// being read: its size, and its colours.
    state: Vec<RexMessage>,
}

impl Opening {
    fn apply(self, terminal: &mut Terminal) {
        apply_state(terminal, &self.state);
        terminal.feed(&self.seed);
        for saved in self.saved {
            terminal.restore(saved);
        }
        terminal.feed(&self.pending);
    }
}

/// Opens a block's stream and reads the screen to start its grid from.
///
/// There is a seam here, and it is worth spelling out. A stream opens with a
/// snapshot in Ghostty's format, which rio-vt cannot read, so the screen has
/// to come from `com.superlogical.terminal.format` instead — two separate
/// reads of the same terminal, with output flowing between them. Only the
/// pictures come from the snapshot, since nothing else has them.
///
/// Reading the screen *first* and then opening the stream loses everything the
/// program prints in between: those bytes are in the snapshot that gets
/// discarded and nowhere else, and the screen stays wrong until something
/// redraws it. So the stream is opened first and the screen read after, and
/// whatever the stream sends meanwhile is kept and applied **on top of** the
/// screen. The server answers the call and forwards the terminal's output
/// independently, so output in that window may be in the screen already, or
/// not, or both — and a line printed twice is a better failure than a line
/// that never appears at all.
///
/// What the stream says about the terminal rather than about its output — a
/// `resize`, a `theme` — is kept too, because the screen's escape sequences
/// don't carry it.
async fn attach_stream(
    transport: &dyn Transport,
    control: &ControlClient,
    session_id: &str,
    block_id: &str,
    ticket: Option<String>,
) -> Result<Attached> {
    let mut data = open_stream(transport, control, session_id, block_id, ticket).await?;
    let mut splitter = TerminalStream::new(data.channel_nonce());
    let mut screen = Opening::default();

    let reading = seed_bytes(control, session_id, block_id);
    tokio::pin!(reading);

    screen.seed = loop {
        tokio::select! {
            // Biased, so a reply that is already there wins over more output.
            biased;
            reply = &mut reading => break reply?,
            item = data.next_item() => match item {
                StreamItem::Bytes(chunk) => {
                    for item in splitter.feed(&chunk) {
                        match item {
                            TerminalItem::Saved(saved) => screen.saved.push(saved),
                            TerminalItem::Vt(bytes) => screen.pending.extend_from_slice(&bytes),
                            TerminalItem::Rex(message) => screen.state.push(message),
                        }
                    }
                }
                StreamItem::End(end) => bail!("the stream ended as it opened: {end}"),
            },
        }
    };

    if std::env::var("CHICXULUB_TRACE").as_deref() == Ok("1") {
        eprintln!(
            "trace attach {block_id}: seed {} bytes, {} saved, {} pending, state {:?}",
            screen.seed.len(),
            screen.saved.len(),
            screen.pending.len(),
            screen.state,
        );
    }
    Ok(Attached { data, splitter, screen })
}

/// Applies what a stream said about a terminal itself: its size, its colours.
fn apply_state(terminal: &mut Terminal, state: &[RexMessage]) {
    for message in state {
        match message {
            RexMessage::Resize(resize) => {
                terminal.set_cell_size(resize.cell_width_px, resize.cell_height_px);
                terminal.resize(resize.cols as usize, resize.rows as usize);
            }
            RexMessage::Theme(theme) => {
                let mut palette = *terminal.palette();
                apply_theme(&mut palette, theme);
                terminal.set_palette(palette);
            }
            RexMessage::ChildExited(_) | RexMessage::Unknown => {}
        }
    }
}

/// Opens a block's terminal stream, with `ticket` if one is already in hand.
///
/// A HELLO uses up its ticket even when refused, so a fresh one is asked for
/// every time rather than retried. The one refusal worth handling is
/// "already connected": this client's own earlier connection to the block has
/// not been noticed as gone yet, which a moment's wait settles.
async fn open_stream(
    transport: &dyn Transport,
    control: &ControlClient,
    session_id: &str,
    block_id: &str,
    mut ticket: Option<String>,
) -> Result<DataConnection> {
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        let ticket = match ticket.take() {
            Some(ticket) => ticket,
            None => connect_ticket(control, session_id, block_id).await?,
        };
        match DataConnection::open(transport, proto::TERMINAL_SUBPROTOCOL, &ticket).await {
            Ok(data) => return Ok(data),
            Err(error) => {
                let retry = error
                    .downcast_ref::<RejectReason>()
                    .is_some_and(|reason| reason.resume_instead());
                if !retry {
                    return Err(error.context("opening the terminal's data stream"));
                }
            }
        }
    }
    bail!("{block_id} already has a data connection that hasn't closed yet")
}

/// A fresh single-use ticket. Tickets work once and expire after a minute.
async fn connect_ticket(
    control: &ControlClient,
    session_id: &str,
    block_id: &str,
) -> Result<String> {
    let reply = control
        .call(
            "data.connect",
            json!({
                "session_id": session_id,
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

/// Everything one block's stream task needs to keep its grid current, and to
/// get itself back when its connection drops.
struct StreamTask {
    transport: Arc<dyn Transport>,
    control: ControlClient,
    session_id: String,
    block_id: String,
    shared: Arc<Shared>,
    data: DataConnection,
    /// Kept across a resume, which continues the stream mid-sequence, and
    /// replaced when a stream starts over with a new snapshot and nonce.
    splitter: TerminalStream,
    output: Output,
}

/// Reads one block's stream until it ends for good, continuing it across
/// dropped connections.
///
/// A dropped data connection is resumed byte-exactly with a RESUME, which
/// needs no ticket and no control connection, so a stream survives a control
/// reconnect on its own. Only a refused resume costs anything: then the stream
/// starts again with a new ticket and the grid is rebuilt from the server's
/// screen, because output was lost in between.
async fn stream_task(mut task: StreamTask) {
    loop {
        let end = pump(&mut task).await;
        if end.is_final() {
            return;
        }

        let resumable = matches!(end, StreamEnd::Interrupted(_));
        let token = task.data.welcome().reconnect_token;
        let received = task.data.received();

        if resumable && resume(&mut task, token, received).await {
            continue;
        }

        // Start over: a new ticket, a new snapshot, and the screen read
        // again, because the stream has a hole in it.
        match attach_stream(
            task.transport.as_ref(),
            &task.control,
            &task.session_id,
            &task.block_id,
            None,
        )
        .await
        {
            Ok(attached) => {
                let Attached { data, splitter, screen } = attached;
                task.data = data;
                task.splitter = splitter;
                {
                    // The lock is never held across an await.
                    let Ok(mut terminal) = task.shared.terminal.lock() else { return };
                    terminal.reset();
                    screen.apply(&mut terminal);
                }
                mark_dirty(&task.shared, &task.block_id, &mut task.output).await;
            }
            Err(error) => {
                report(&task.block_id, &format!("{end}: {error:#}"));
                return;
            }
        }
    }
}

/// Tells the UI a block's grid changed, if it isn't already about to redraw.
///
/// One redraw in flight at a time, so a busy program can't outrun the UI or
/// make a stream task wait on it.
pub(crate) async fn mark_dirty(shared: &Shared, block_id: &str, output: &mut Output) {
    if !shared.dirty.swap(true, Ordering::AcqRel) {
        let _ = output.send(Event::Redraw { block_id: block_id.to_owned() }).await;
    }
}

/// Tries to continue a stream where it left off, within the server's resume
/// grace. Returns whether it worked.
async fn resume(task: &mut StreamTask, token: [u8; data::TOKEN_LEN], received: u64) -> bool {
    for attempt in 0..RESUME_ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(
                500u64.saturating_mul(1 << attempt),
            ))
            .await;
        }
        match DataConnection::resume(
            task.transport.as_ref(),
            proto::TERMINAL_SUBPROTOCOL,
            token,
            received,
        )
        .await
        {
            Ok(data) => {
                task.data = data;
                return true;
            }
            // A resume the server won't take is not worth retrying: the count
            // is wrong, or the stream is already gone.
            Err(error) if error.downcast_ref::<RejectReason>().is_some() => return false,
            // A connection that can't even be opened may just be a server
            // still coming back up.
            Err(_) => continue,
        }
    }
    false
}

/// A stream that can't be got back is not worth an error on screen.
///
/// The usual reason is that the control connection went too, which the
/// reconnect loop handles by starting every stream again; saying so in the UI
/// would only put a message there that is about to be wrong.
fn report(block_id: &str, what: &str) {
    eprintln!("chicxulub: {block_id}: {what}");
}

/// Applies one connection's worth of stream to a grid, and says why it ended.
async fn pump(task: &mut StreamTask) -> StreamEnd {
    let StreamTask { data, block_id, shared, splitter, output, .. } = task;

    loop {
        let chunk = match data.next_item().await {
            StreamItem::Bytes(chunk) => chunk,
            StreamItem::End(end) => return end,
        };

        let changed = {
            // Held only to apply bytes: never across an await.
            let Ok(mut terminal) = shared.terminal.lock() else {
                return StreamEnd::StartOver("the block's grid is poisoned".to_owned());
            };
            let mut changed = false;
            for item in splitter.feed(&chunk) {
                match item {
                    // The snapshot's pixels can outlast the reading of the
                    // screen by a long way.
                    TerminalItem::Saved(saved) => {
                        terminal.restore(saved);
                        changed = true;
                    }
                    TerminalItem::Vt(bytes) => {
                        terminal.feed(&bytes);
                        changed = true;
                    }
                    TerminalItem::Rex(message) => {
                        apply_state(&mut terminal, std::slice::from_ref(&message));
                        changed = true;
                    }
                }
            }
            changed
        };

        if changed {
            mark_dirty(shared, block_id, output).await;
        }
    }
}

/// A palette as `set_theme` takes it. Only the 16 colours a theme chooses are
/// named: the rest of the 256 are the standard ones on both sides.
fn theme_args(palette: &Palette) -> Value {
    let hex = |[red, green, blue]: [u8; 3]| format!("{red:02x}{green:02x}{blue:02x}");
    let ansi: Vec<String> = palette.ansi[..16]
        .iter()
        .enumerate()
        .map(|(index, color)| format!("{index}={}", hex(*color)))
        .collect();
    json!({
        "foreground": hex(palette.foreground),
        "background": hex(palette.background),
        "cursor": hex(palette.cursor),
        "palette": ansi,
    })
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

/// Where a new floating layer goes, as `[x, y, w, h]` window fractions: the
/// middle 70% of the window, each one after the first a step down and to the
/// right of the last, so a second never hides the first exactly. The steps
/// wrap before the layer would leave the window.
fn float_bounds(window: &Window) -> [f64; 4] {
    const SIZE: f64 = 0.7;
    const STEP: f64 = 0.03;
    const CENTRED: f64 = (1.0 - SIZE) / 2.0;
    // How many steps fit between centred and the window's edge, with a hair
    // of slack so float rounding doesn't lose the last one.
    let room = ((1.0 - SIZE - CENTRED) / STEP + 1e-6).floor() as usize + 1;
    let floating = window.layers.iter().filter(|layer| layer.kind == LayerKind::Floating).count();
    let at = (CENTRED + STEP * (floating % room) as f64).min(1.0 - SIZE);
    [at, at, SIZE, SIZE]
}

/// The directory in a `com.superlogical.terminal.process` reply: the
/// foreground process's, or the terminal's own program's when there is no
/// foreground process to read.
fn process_cwd(reply: &Value) -> Option<String> {
    ["foreground", "child"].into_iter().find_map(|which| {
        reply
            .get(which)?
            .get("cwd")?
            .as_str()
            .filter(|cwd| !cwd.is_empty())
            .map(str::to_owned)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_pane_starts_where_the_foreground_process_is() {
        let reply = json!({
            "child": { "pid": 1, "name": "zsh", "cwd": "/home/me" },
            "foreground": { "pid": 2, "name": "vim", "cwd": "/home/me/src" },
        });
        assert_eq!(process_cwd(&reply).as_deref(), Some("/home/me/src"));

        // No foreground to read: the shell itself.
        let reply = json!({ "child": { "pid": 1, "name": "zsh", "cwd": "/home/me" } });
        assert_eq!(process_cwd(&reply).as_deref(), Some("/home/me"));

        // Another user's process, whose directory can't be read.
        let reply = json!({ "foreground": { "pid": 2, "name": "sudo" }, "child": null });
        assert_eq!(process_cwd(&reply), None);
    }

    #[test]
    fn floating_layers_cascade_and_stay_inside_the_window() {
        let window = |floats: usize| -> Window {
            let mut layers = vec![json!({
                "layer_id": "tiled", "kind": "tiled", "bounds": [0, 0, 1, 1],
            })];
            for n in 0..floats {
                layers.push(json!({
                    "layer_id": format!("float{n}"), "kind": "floating", "bounds": [0, 0, 0.5, 0.5],
                }));
            }
            serde_json::from_value(json!({ "window_id": "w", "layers": layers })).unwrap()
        };
        let first = float_bounds(&window(0));
        let second = float_bounds(&window(1));
        assert_ne!(first[..2], second[..2], "a second float doesn't hide the first");
        assert!(second[0] > first[0] && second[1] > first[1]);
        for floats in 0..20 {
            let [x, y, w, h] = float_bounds(&window(floats));
            assert!(x >= 0.0 && y >= 0.0 && x + w <= 1.0 + 1e-9 && y + h <= 1.0 + 1e-9, "{floats}");
        }
    }

    fn pane_resize(before: &str, ratio: f32) -> Command {
        Command::ResizePane {
            direction: crate::session::Direction::Horizontal,
            before: before.into(),
            after: "z".into(),
            ratio,
        }
    }

    #[test]
    fn a_drag_that_piled_up_is_answered_once_with_its_latest_ratio() {
        let queue = vec![
            pane_resize("a", 0.4),
            Command::FocusBlock("x".into()),
            pane_resize("a", 0.5),
            pane_resize("b", 0.3),
            pane_resize("a", 0.6),
            Command::Paste("p".into()),
        ];
        // The older ratios for `a` go; the order of the rest is as sent.
        assert_eq!(
            coalesce(queue),
            vec![
                Command::FocusBlock("x".into()),
                pane_resize("b", 0.3),
                pane_resize("a", 0.6),
                Command::Paste("p".into()),
            ]
        );
    }

    #[test]
    fn a_layer_move_is_never_dropped_for_another_layers() {
        let moved = |layer: &str, x: f64| Command::ResizeLayer {
            layer_id: layer.into(),
            bounds: [x, 0.0, 0.5, 0.5],
        };
        assert_eq!(
            coalesce(vec![moved("l1", 0.1), moved("l2", 0.2), moved("l1", 0.3)]),
            vec![moved("l2", 0.2), moved("l1", 0.3)]
        );
    }

    #[tokio::test]
    async fn retry_now_cuts_the_backoff_short_and_drops_what_else_was_typed() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        tx.send(Command::Paste("stale".into())).unwrap();
        tx.send(Command::RetryNow).unwrap();
        let waited = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            wait_or_retry(std::time::Duration::from_secs(60), &mut rx),
        )
        .await;
        assert_eq!(waited, Ok(true), "it should not wait out a minute");
    }

    #[tokio::test]
    async fn the_backoff_is_waited_out_when_nobody_asks_and_ends_if_the_ui_is_gone() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        assert!(wait_or_retry(std::time::Duration::from_millis(20), &mut rx).await);
        drop(tx);
        assert!(!wait_or_retry(std::time::Duration::from_secs(60), &mut rx).await);
    }

    fn sess(id: &str, label: &str) -> SessionSummary {
        SessionSummary { session_id: id.into(), label: label.into() }
    }

    fn fleet() -> Vec<SessionSummary> {
        vec![
            sess("session:aaaa1111-0000-4000-8000-000000000001", "work"),
            sess("session:aaaa2222-0000-4000-8000-000000000002", "work"),
            sess("session:bbbb3333-0000-4000-8000-000000000003", "demo"),
        ]
    }

    #[test]
    fn a_session_is_found_by_full_id_bare_uuid_or_unique_prefix() {
        let sessions = fleet();
        let demo = Some("session:bbbb3333-0000-4000-8000-000000000003".to_string());
        for ask in [
            "session:bbbb3333-0000-4000-8000-000000000003",
            "bbbb3333-0000-4000-8000-000000000003",
            "bbbb",
            "session:bbbb",
        ] {
            assert_eq!(resolve_session(Some(ask), &sessions), Ok(demo.clone()), "{ask}");
        }
    }

    #[test]
    fn a_session_is_found_by_exact_label() {
        assert_eq!(
            resolve_session(Some("demo"), &fleet()),
            Ok(Some("session:bbbb3333-0000-4000-8000-000000000003".into()))
        );
    }

    #[test]
    fn a_shared_label_is_an_error_naming_both() {
        let error = resolve_session(Some("work"), &fleet()).unwrap_err();
        assert!(error.contains("ambiguous"), "{error}");
        assert!(error.contains("aaaa1111") && error.contains("aaaa2222"), "{error}");
        assert!(!error.contains("bbbb3333"), "{error}");
    }

    #[test]
    fn a_shared_prefix_is_an_error() {
        let error = resolve_session(Some("aaaa"), &fleet()).unwrap_err();
        assert!(error.contains("ambiguous") && error.contains("aaaa1111"), "{error}");
        // A longer prefix settles it.
        assert!(resolve_session(Some("aaaa2"), &fleet()).unwrap().is_some());
    }

    #[test]
    fn nothing_matching_lists_what_exists() {
        let error = resolve_session(Some("nope"), &fleet()).unwrap_err();
        assert!(error.contains("'nope'"), "{error}");
        assert!(error.contains("demo") && error.contains("aaaa1111"), "{error}");
        assert!(resolve_session(Some("x"), &[]).unwrap_err().contains("no sessions"));
    }

    #[test]
    fn session_prefix_marks_an_id_and_blank_matches_nothing() {
        assert!(resolve_session(Some("session:demo"), &fleet()).is_err());
        assert!(resolve_session(Some(""), &fleet()).is_err());
    }

    #[test]
    fn no_request_keeps_the_default_choice() {
        assert_eq!(resolve_session(None, &fleet()), Ok(None));
        assert_eq!(resolve_session(None, &[]), Ok(None));
    }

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


#[cfg(test)]
mod outline_tests {
    use super::*;

    fn view(session_id: &str, revision: u64, block: &str) -> SessionView {
        serde_json::from_value(json!({
            "session_id": session_id,
            "revision": revision,
            "windows": [{
                "window_id": format!("window:{session_id}"),
                "layers": [{
                    "layer_id": "layer", "kind": "tiled", "bounds": [0, 0, 1, 1],
                    "blocks": [{
                        "block_id": block,
                        "creator_name": "com.superlogical.terminal",
                    }],
                }],
            }],
        }))
        .expect("a view")
    }

    #[test]
    fn views_of_several_sessions_are_held_at_once() {
        let mut held = Outlines::default();
        assert!(held.accept(view("session:a", 1, "block:a")).is_some());
        assert!(held.accept(view("session:b", 7, "block:b")).is_some());
        assert_eq!(held.views.len(), 2);
        let mut blocks: Vec<&str> = held.terminals().collect();
        blocks.sort_unstable();
        assert_eq!(blocks, ["block:a", "block:b"]);
    }

    #[test]
    fn a_view_changed_for_a_session_not_shown_replaces_its_view() {
        let mut held = Outlines::default();
        held.accept(view("session:b", 3, "block:old"));
        // `session_view_changed` carries only a revision; a newer one is news.
        assert!(held.wants("session:b", 4));
        let kept = held.accept(view("session:b", 4, "block:new")).expect("newer");
        assert_eq!(kept.revision, 4);
        assert_eq!(held.terminals().collect::<Vec<_>>(), ["block:new"]);
    }

    #[test]
    fn a_stale_or_repeated_revision_is_ignored() {
        let mut held = Outlines::default();
        held.accept(view("session:b", 5, "block:five"));
        assert!(!held.wants("session:b", 5), "a revision already held");
        assert!(!held.wants("session:b", 4), "an older one");
        // A slow reply landing after a newer one must not win.
        assert!(held.accept(view("session:b", 4, "block:four")).is_none());
        assert_eq!(held.terminals().collect::<Vec<_>>(), ["block:five"]);
        // A session never seen is always wanted.
        assert!(held.wants("session:other", 0));
    }

    #[test]
    fn sessions_the_server_dropped_are_forgotten() {
        let mut held = Outlines::default();
        held.accept(view("session:a", 1, "block:a"));
        held.accept(view("session:b", 1, "block:b"));
        held.keep_only(&["session:b".to_owned()]);
        assert_eq!(held.terminals().collect::<Vec<_>>(), ["block:b"]);
    }

    #[test]
    fn the_same_work_is_not_queued_twice() {
        let mut queue: VecDeque<Work> = VecDeque::new();
        let mut enqueue = |work: Work| {
            if !queue.contains(&work) {
                queue.push_back(work);
            }
        };
        enqueue(Work::View("session:a".into()));
        enqueue(Work::View("session:a".into()));
        assert_eq!(queue.len(), 1);
    }
}
