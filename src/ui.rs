//! The iced UI: the sidebar, the control strip, and the shown session's panes.

use crate::backend::{self, Command, Origin, Shared};
use crate::blockinfo::{BlockInfo, State};
use crate::actions::{Action, Direction, Scroll};
use crate::carry::Carry;
use crate::creators::Creators;
use crate::desktop_drag;
use crate::{components, theme};
use crate::keymap::{self, Dispatch, Dispatcher, KeyAction, Pressed};
use crate::matcher;
use crate::menu::{self, Menu, Target};
use crate::notices::{self, Cause, Notices};
use crate::palette::{self, Run};
use crate::paths::{self, Base, Item};
use crate::state;
use crate::panes::{self, Panes, color, state_color};
use crate::prompt::{Answer, Kind, Prompt};
use crate::proto::DeltaMode;
use crate::session::{LayerKind, SessionSummary, SessionView};
use crate::grid::SelectOp;
use crate::terminal::{self, Screen, SelectKind, Terminal};
use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{Key, Modifiers};
use iced::mouse::ScrollDelta;
use iced::widget::{column, row};
use crate::sidebar::{self, Side};
use crate::shelf;
use crate::tabs;
use std::collections::HashSet;
use serde_json::Value;
use iced::{Element, Length, Point, Size, Subscription, Task};
use rio_vt::ansi::CursorShape;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;

/// The top of the pane area, below the control strip.
pub const PANES_TOP: f32 = crate::sidebar::CONTROL_HEIGHT;
/// The expanded sidebar's width, and the collapsed rail's.
pub use crate::sidebar::{RAIL_WIDTH, WIDTH as SIDEBAR_WIDTH};
/// The text field of an open prompt, so it can be given the keyboard.
const PROMPT_FIELD: &str = "prompt";
/// The command palette's search field, which takes the keyboard with it.
const PALETTE_FIELD: &str = "palette";
/// The search bar's field, for the same reason.
const FIND_FIELD: &str = "find";
/// The rename field, for the same reason.
const RENAME_FIELD: &str = "rename";
/// The field for a file to open.
const OPEN_FILE_FIELD: &str = "open-file";
/// The palette's list of matches, so the highlight can be kept in view.
const PALETTE_LIST: &str = "palette-list";
/// The same for a pick prompt's choices.
const PROMPT_LIST: &str = "prompt-list";
/// How wide the search bar is, when its pane is wide enough.
const FIND_WIDTH: f32 = 480.0;
/// How tall the settings table is, under its header.
const SETTINGS_HEIGHT: f32 = 460.0;
/// How tall that list is. Everything that matches is in it; this is how much
/// of it can be seen without scrolling.
const PALETTE_HEIGHT: f32 = 420.0;

pub fn run(endpoint: String) -> iced::Result {
    run_with(endpoint, None, None, false, false, None)
}

/// [`run`], optionally showing a particular session (an id already resolved
/// by [`backend::resolve_session`]) and optionally screenshotting the window
/// and exiting; see [`crate::capture`].
pub fn run_with(
    endpoint: String,
    session: Option<String>,
    capture: Option<crate::capture::Capture>,
    system_chrome: bool,
    debug_overlays: bool,
    state_file: Option<std::path::PathBuf>,
) -> iced::Result {
    // A daemon rather than an application: the client outlives its window
    // while the panel icon is on, and the popup is a second window.
    iced::daemon(
        move || {
            let (main, opened) = iced::window::open(window_settings(system_chrome));
            // The window's scale factor decides how a cell rounds to device
            // pixels, and iced only hands it over as a task, so ask once the
            // window is up.
            let scale = opened.then(window_opened);
            let open = capture.as_ref().and_then(|capture| capture.open.as_deref()).map(open_panel);
            let scale = match open {
                Some(open) => Task::batch([scale, open]),
                None => scale,
            };
            let scale = match &capture {
                Some(capture) => Task::batch([scale, capture.clone().task(Message::Captured)]),
                None => scale,
            };
            // Reading it cannot fail: a bad file is one line on stderr and an
            // empty start.
            let location = state::resolve(
                state_file.clone(),
                capture.is_some(),
                std::env::var_os("XDG_STATE_HOME"),
                std::env::var_os("HOME"),
            );
            let remembered = location.as_ref().map(|at| state::load(&at.path)).unwrap_or_default();
            let mut app = App::new(endpoint.clone())
                .with_state(location, remembered)
                .requesting(session.clone())
                .with_system_chrome(system_chrome)
                .with_debug_overlays(debug_overlays);
            app.main_window = Some(main);
            // A screenshot run is not a session at the desktop: it puts
            // nothing in the panel.
            app.panel_icon_wanted &= capture.is_none();
            (app, scale)
        },
        App::update,
        App::view_window,
    )
        .default_font(crate::theme::FONT_SANS)
        .subscription(App::subscription)
        .title(App::title_window)
        .theme(|_: &App, _| iced::Theme::Dark)
        .antialiasing(true)
        .style(move |_: &App, theme: &iced::Theme| {
            let mut style = iced::theme::Base::base(theme);
            // The window ground is painted by the view, translucent; the
            // surface behind it must start clear.
            if !system_chrome {
                style.background_color = iced::Color::TRANSPARENT;
            }
            style
        })
        .run()
}

/// Whether this key asks for the menu of what has the focus: the menu key, or
/// Shift+F10, which is the same on a keyboard without one.
fn is_menu_key(key: &Key, modifiers: Modifiers) -> bool {
    match key {
        Key::Named(Named::ContextMenu) => true,
        Key::Named(Named::F10) => modifiers.shift() && !modifiers.control() && !modifiers.alt(),
        _ => false,
    }
}

/// What the main window is asked once it is up: how its cells round, and to
/// say what is dragged over it.
fn window_opened(id: iced::window::Id) -> Task<Message> {
    let drags = iced::window::run(id, desktop_drag::Listener::start).then(|listening| match listening {
        Some((listener, events)) => Task::done(Message::DesktopDrags(listener))
            .chain(Task::stream(events).map(Message::DesktopDrag)),
        None => Task::none(),
    });
    Task::batch([iced::window::scale_factor(id).map(Message::Rescaled), drags])
}

/// Opens a panel as the app starts, for `--open`: a way to put the real
/// window in a state and take its screenshot without a key being pressed.
fn open_panel(what: &str) -> Task<Message> {
    let (name, rest) = what.split_once(':').unwrap_or((what, ""));
    let prompt = |payload: Value| {
        let event = crate::proto::Event { name: "client_prompt_requested".to_owned(), payload: Some(payload) };
        Prompt::from_event(&event)
            .map(|prompt| Task::done(Message::Backend(backend::Event::Prompt(Arc::new(prompt)))))
            .unwrap_or_else(Task::none)
    };
    match name {
        "palette" => Task::done(Message::Perform(Action::TogglePalette))
            .chain(Task::done(Message::PaletteTyped(rest.to_owned()))),
        "settings" => Task::done(Message::OpenSettings),
        "rename" => Task::done(Message::Perform(Action::RenameSession)),
        // Once there is a pane to open a file beside.
        "open-file" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::Perform(Action::OpenFile)))
            .chain(Task::done(Message::OpenFileTyped(rest.to_owned()))),
        "pick" => prompt(serde_json::json!({
            "call_id": "demo", "timeout_ms": 600000,
            "prompt": {"kind": "pick", "title": "Open project", "items": [
                {"id": "1", "title": "rex-term", "subtitle": "~/src"},
                {"id": "2", "title": "rex-server", "subtitle": "~/src"},
                {"id": "3", "title": "chicxulub", "subtitle": "~/dev"}]},
        })),
        // Notices, shown as the real causes raise them, a moment after the
        // window is up so the connection coming online does not clear them.
        // `notice`: a restart. `danger`: the connection lost. `notices`: both.
        // `tray`: both, the restart dismissed, and the tray open.
        "notice" | "danger" | "notices" | "tray" => demo_notices(name),
        // The bell pressed, with whatever the window really has raised: an
        // empty tray when nothing is.
        "bell" => Task::done(Message::Notice(notices::Msg::TrayToggle)),
        // A right-click menu, once the window has something to click on:
        // `menu:pane`, `menu:pane-edge` (bottom right, to see it flip),
        // `menu:header`, `menu:session`, `menu:rail`, `menu:window`, and
        // `menu:notice` (after `--open` has raised one, so use it with a
        // server that is down).
        "menu" if rest == "notice" => {
            demo_notices("danger").chain(Task::done(Message::OpenDemoMenu(rest.to_owned())))
        }
        "menu" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::OpenDemoMenu(rest.to_owned()))),
        // A selection in the focused pane: `select:drag`, `select:word`,
        // `select:line`, `select:all`, or `select:menu`, a drag with the pane's
        // menu open over it.
        "select" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::OpenDemoSelect(rest.to_owned()))),
        // A search in the focused pane: `find:QUERY`, then `find:QUERY:next`
        // or `find:QUERY:next:next` to step on.
        "find" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::OpenDemoFind(rest.to_owned()))),
        // A drag's result, asked for without the pointer: `drag:pane`,
        // `drag:pane:0.7`, `drag:layer` or `drag:key`.
        "drag" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::OpenDemoDrag(rest.to_owned()))),
        // A link in the focused pane (the fixture prints it): `link:hover`
        // draws its first link as if the pointer were on it, and `link:menu`
        // does too with the pane's menu open as a right-click on it would.
        "link" => Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
            .discard()
            .chain(Task::done(Message::OpenDemoLink(rest.to_owned()))),
        "input" => prompt(serde_json::json!({
            "call_id": "demo", "timeout_ms": 600000,
            "prompt": {"kind": "input", "title": "Name this layout", "value": "rex-term"},
        })),
        _ => Task::none(),
    }
}

/// The causes `--open notice|danger|notices|tray` raises, through the same
/// events the backend sends.
fn demo_notices(what: &str) -> Task<Message> {
    let restart = || {
        let keymap: crate::keymap::Keymap = serde_json::from_value(serde_json::json!({
            "config": {"instance_id": "demo-restarted-server"},
        }))
        .expect("a keymap that names only its server");
        Task::done(Message::Backend(backend::Event::Keymap(Arc::new(keymap))))
    };
    let lost = || {
        Task::done(Message::Backend(backend::Event::Status(backend::Status::Reconnecting {
            attempt: 3,
            reason: "the control connection closed".to_owned(),
            retry_in: std::time::Duration::from_secs(5),
        })))
    };
    let dismiss_restart = || {
        Task::done(Message::Notice(notices::Msg::Dismiss(Cause::Restart(
            "demo-restarted-server".to_owned(),
        ))))
    };
    let tasks = match what {
        "notice" => vec![restart()],
        "danger" => vec![lost()],
        "notices" => vec![restart(), lost()],
        _ => vec![restart(), lost(), dismiss_restart(), Task::done(Message::Notice(notices::Msg::TrayToggle))],
    };
    Task::future(tokio::time::sleep(std::time::Duration::from_millis(1500)))
        .discard()
        .chain(tasks.into_iter().reduce(|first, next| first.chain(next)).unwrap_or_else(Task::none))
}

/// One block's grid, and the last copy the UI drew.
///
/// `pub(crate)` for [`crate::panes`], which draws them.
pub(crate) struct BlockView {
    pub(crate) shared: Arc<Shared>,
    pub(crate) screen: Screen,
}

/// The whole UI.
///
/// Public, with its fields kept private, so the headless snapshot suite can
/// drive the real widget tree rather than a copy of it: it builds an `App`,
/// feeds it [`backend::Event`]s, and renders [`App::view`] through
/// `iced_test`. Nothing but `run` and the tests constructs one.
pub struct App {
    endpoint: String,
    commands: Option<mpsc::UnboundedSender<Command>>,
    view: Option<Arc<SessionView>>,
    sessions: Vec<SessionSummary>,
    current_session: String,
    blocks: HashMap<String, BlockView>,
    /// What the server knows about each terminal besides its screen. Kept
    /// apart from `blocks` because it can arrive before or after the grid.
    info: HashMap<String, Arc<BlockInfo>>,
    status: String,
    /// Whether the client is following the server right now. A reconnect
    /// leaves everything on screen as stale as the moment it dropped.
    connected: bool,
    /// How far a fractional scroll has pushed each block's grid down, in
    /// pixels, from 0 up to one cell. The whole-line part of the scroll lives
    /// in the block's own grid, which is what pins it as output arrives.
    scroll: HashMap<String, f32>,
    /// The part of a wheel turn not yet sent to each block's program, in
    /// notches, sideways and down. The program is sent one report per whole
    /// notch, so a trackpad's stream of small deltas adds up to a notch
    /// rather than each being one.
    wheel_carry: HashMap<String, (f32, f32)>,
    /// What each key does, and the sequence being typed. The keymap is the
    /// server's, built from this client's own actions and defaults, the
    /// configuration file, and the person's own shortcuts.
    keys: Dispatcher,
    /// The question a Lua action asked this client to put, and the answer so
    /// far. Only one at a time: the server asks another app when this one is
    /// busy.
    prompt: Option<Asking>,
    /// The command palette, the settings or the rename field, over the panes.
    /// One at a time, because whichever is open has the keyboard.
    panel: Option<Panel>,
    /// The link under the last right-click on a grid, with its block, taken
    /// by the menu that click opens. Never kept for a menu a key opens.
    under: Option<Under>,
    /// `--open link:…`: draw the focused pane's first link hovered.
    staged_link_hover: bool,
    /// A pane or a tab is being dragged to a new place, so Escape calls that
    /// off.
    dragging_pane: bool,
    /// A finger was the last thing to point at the window, so what it presses
    /// is drawn larger.
    touch: bool,
    /// The window's size, in pixels. The pane area is what the sidebar and the
    /// control strip leave of it.
    window: Size,
    /// Whether sessions and tabs are in the VerticalTabs sidebar, rather than
    /// in the title bar (HorizontalTabs, the default). Kept per client.
    vertical_tabs: bool,
    /// Whether the sidebar is the tree (true) or the rail. Kept per client.
    sidebar_open: bool,
    /// The title bar tab the pointer is over, which shows its close button.
    tab_hover: Option<String>,
    /// Sessions whose windows are folded away in the tree.
    folded: HashSet<String>,
    /// The latest view of every session, so the tree can list the windows of
    /// the ones this client is not showing. The backend keeps them current.
    views: HashMap<String, Arc<SessionView>>,
    /// The session whose rail item the pointer is over, and the one whose
    /// fly-out it is over. Two, because the pointer leaves one as it enters
    /// the other, and either keeps the fly-out open.
    rail_hover: Option<String>,
    fly_hover: Option<String>,
    /// What to call the machine, for the sidebar's head.
    host: String,
    /// The session `--session` chose, as an id, if one was chosen. Handed to
    /// the backend, which attaches to it at the start and at every reconnect.
    requested: Option<String>,
    /// Keep KWin's own frame (`--system-chrome`) instead of drawing ours.
    system_chrome: bool,
    /// Show development overlays (`--debug-overlays`), such as a pane's
    /// scrollback counter. Off for normal use.
    debug_overlays: bool,
    /// The last size reported per block, so we don't repeat ourselves.
    reported: HashMap<String, (u16, u16)>,
    /// The pane the pointer is over, which is the one whose controls show.
    hover: Option<String>,
    /// This client's own ID, and what every client calls itself.
    client_id: Option<String>,
    client_labels: HashMap<String, String>,
    /// The window's scale factor. 1.0 until iced says otherwise.
    scale: f32,
    /// Every notice whose cause is active, in the corner or only in the tray.
    notices: Notices,
    /// Whether the tray panel is open under the bell.
    tray_open: bool,
    /// Blocks this client has seen *not* blocked at least once. See
    /// [`App::sync_pane_notices`] for what it is for.
    seen_calm: HashSet<String>,
    /// The server process this client last saw, to tell a restart from a
    /// reconnect to the same one.
    instance: Option<String>,
    /// Whether the connection has ever been up, which decides whether losing
    /// it is "lost" or "never reached".
    ever_online: bool,
    /// The open right-click menu.
    menu: Option<Menu>,
    /// Keys whose press something here took by closing, opening or running
    /// (Escape on the tray or a menu, Return on a menu item), so that the
    /// release and any repeats of that press are not the terminal's, nor the
    /// next thing's: a held Return would otherwise go on to submit the field
    /// that its first press opened.
    taken: Vec<Key>,
    /// The selection being dragged, if one is.
    drag: Option<Drag>,
    /// The search bar, and the one pane it is searching.
    find: Option<Finding>,
    /// The palette's matcher, which scores on a thread of its own. The UI
    /// only asks it questions and draws the answers.
    matcher: matcher::Matcher,
    /// The sessions, windows and panes the matcher was last given, so that an
    /// event that changes nothing the palette lists costs no new corpus.
    sent_targets: Option<Vec<palette::Target>>,
    /// The kind of block the commands sent to the matcher were listed for.
    commands_for: Option<String>,
    /// What the server can make blocks of.
    creators: Arc<Creators>,
    /// The server speaks a newer API than this client, so it may hide things
    /// from us, such as a kind of `ui`.
    server_newer: bool,
    /// Return was pressed in the palette before the answer to what was typed
    /// had come back. It runs the first answer that does.
    submit_pending: bool,
    /// What is remembered between runs, as far as this run has changed it.
    state: state::State,
    /// Where it is kept, and whether this run may write it. `None` for an app
    /// that is not to touch the disk, which is every one a test builds. One
    /// value, so that a path and a permission to write it cannot disagree.
    state_location: Option<state::Location>,
    /// Whether `state` has changed since it was last written.
    state_dirty: bool,
    /// The pane last seen with focus, so that moving focus is noticed once.
    last_focused: Option<String>,
    /// The main window, while it is open. `None` while the client runs in
    /// the panel with its window closed, and in an app a test builds.
    main_window: Option<iced::window::Id>,
    /// What is being dragged over the window, from the desktop or from a pane.
    carry: Option<Carry>,
    /// The number of the drag being asked for, and of the last one whose pane
    /// had nothing there to drag.
    lift: Option<u64>,
    nothing_lifted: Option<u64>,
    /// Hears of drags from the desktop, where that takes hearing for oneself.
    desktop_drags: Option<desktop_drag::Listener>,
    /// Whether the panel icon is to be shown: on unless the person turned it
    /// off (remembered per client), and never for a screenshot run.
    panel_icon_wanted: bool,
    /// The panel icon, once it is on the bus. While it is, closing the
    /// window keeps the client running in the panel.
    panel_icon: Option<crate::panel::Handle>,
    /// What the icon was last told to show, so it is told only of changes.
    panel_shown: Option<crate::panel::Shown>,
    /// The window was closed into the panel: no pane is being looked at, so
    /// none is spared a notice for having focus.
    in_panel: bool,
    /// The panel icon's popup, while it is open.
    popup: Option<crate::popup::Popup>,
    /// The grid of the block the popup previews, when the main window does
    /// not draw that block and so it has a stream of its own.
    preview: Option<(String, BlockView)>,
    /// What the backend was last asked to follow for the preview.
    preview_asked: Option<(String, String)>,
}

/// A search of one pane. The pane is named here rather than read from the
/// focus each time: clicking another pane leaves the bar where it was, still
/// searching the pane its title says.
#[derive(Debug, Clone)]
struct Finding {
    block_id: String,
    typed: String,
    case_sensitive: bool,
}

/// A selection being dragged: where the pointer is, so a held-still pointer
/// past the edge can go on scrolling.
#[derive(Debug, Clone)]
struct Drag {
    block_id: String,
    col: usize,
    right: bool,
    overshoot: i32,
}

/// Everything that can happen to the UI. Public for the same reason as
/// [`App`]: a test sends these to put the UI in the state it wants drawn.
#[derive(Debug, Clone)]
pub enum Message {
    Backend(backend::Event),
    KeyPressed {
        physical: Physical,
        key: Key,
        modifiers: Modifiers,
        text: Option<String>,
        repeat: bool,
    },
    KeyReleased {
        physical: Physical,
        key: Key,
        modifiers: Modifiers,
    },
    WindowResized(Size),
    /// The window's scale factor, which cells round to device pixels by.
    Rescaled(f32),
    /// The pointer entered a pane.
    HoverPane(String),
    /// The pointer left a pane. A separate message from entering, because
    /// moving from one pane to the next reports the entry before the exit
    /// when the new one is drawn first, and an exit that cleared whatever was
    /// hovered would then undo the entry.
    UnhoverPane(String),
    /// A drag on the gap between two panes asked for a new ratio.
    ResizePane {
        direction: crate::session::Direction,
        before: String,
        after: String,
        ratio: f32,
    },
    /// A floating layer was let go of, at these bounds.
    ResizeLayer { layer_id: String, bounds: [f64; 4] },
    /// A pane is being dragged by its header, or a tab along its row, or no
    /// longer is.
    DraggingPane(bool),
    /// The window was last pointed at by a finger, or by a pointer.
    Touching(bool),
    /// A tab of the shown session was dropped before another, or at the end.
    MoveTab { window_id: String, before: Option<String> },
    /// A dragged pane was dropped on `side` of `anchor`.
    MovePane {
        block_id: String,
        anchor: String,
        direction: crate::session::Direction,
        side: crate::session::Side,
    },
    /// A minimized layer's shelf entry was clicked: bring it back, raised and
    /// focused.
    RestoreLayer(String),
    /// Restore all panes, from a shelf entry's menu.
    RestoreAllLayers,
    /// One of a pane's own controls: an action on that pane, whether or not
    /// it has focus.
    PaneAction { block_id: String, action: Action },
    /// Take the block's size from this client (`session.own_block`, `take`).
    OwnBlock(String),
    /// The wheel turned over a pane: local scrollback, or the program's own
    /// scrolling while it holds the alternate screen or the mouse. `cell` is
    /// the one under the pointer, and `shift` takes the wheel back from a
    /// program that has the mouse, for the scrollback.
    Wheel {
        block_id: String,
        delta: ScrollDelta,
        cell: (u32, u32),
        shift: bool,
    },
    /// The pointer, for a program in a pane that asked for mouse reports.
    Mouse { block_id: String, mouse: crate::proto::Mouse },
    /// The pointer did something to a block's selection.
    Select { block_id: String, op: SelectOp },
    /// A moment passed with a drag held past the pane's edge: scroll on.
    DragTick,
    /// Copy this pane's selection, from its menu.
    CopyFrom(String),
    /// Select all of this pane, from its menu.
    SelectAllIn(String),
    /// Open the search bar on this pane, from its menu.
    FindIn(String),
    /// The search bar's text changed.
    FindTyped(String),
    /// Ask for a search, for `--open find:…`.
    OpenDemoFind(String),
    FocusBlock(String),
    FocusWindow(String),
    SelectSession(String),
    Pasted(Option<String>),
    /// The text of the prompt being shown changed.
    PromptTyped(String),
    /// An item of a `pick` prompt was chosen, or un-chosen.
    PromptPicked(String),
    /// The prompt was answered, or closed without an answer.
    PromptAnswered(Answer),
    /// What has been typed into the command palette.
    PaletteTyped(String),
    /// The highlight moved by this many rows.
    PaletteMoved(i32),
    /// Run the palette entry with this id (an action's name, for a command)
    /// and close the palette.
    PaletteRan(String),
    /// The palette's matcher: ready, or with an answer.
    Matcher(matcher::Event),
    /// A coarse timer, running only while there is state to write.
    SaveState,
    /// A `--screenshot` run has written its picture and is done.
    Captured,
    /// The window was asked to close, by the compositor or its own frame.
    CloseRequested,
    /// Something that happened in one window: its keys, its size, a request
    /// to close it. Only the main window's reach the rest of the UI.
    InWindow(iced::window::Id, Box<Message>),
    /// A window has gone, however it went.
    WindowClosed(iced::window::Id),
    /// What the panel icon heard.
    Panel(crate::panel::Event),
    /// What the popup's controls asked for.
    Popup(crate::popup::Msg),
    /// A window lost the keyboard. Only the popup cares: it closes, as
    /// Plasma's own popups do.
    WindowUnfocused,
    /// What has been typed into the rename field.
    RenameTyped(String),
    OpenSettings,
    /// Close whichever panel is open.
    PanelClosed,
    /// Switch the sidebar between the tree and the rail.
    ToggleSidebar,
    /// Fold a session's windows away in the tree, or show them again.
    ToggleFold(String),
    /// A new window in this session, which is shown first if it is not.
    NewTabIn(String),
    /// One of this client's own actions, from a control rather than a key.
    Perform(Action),
    /// Show a window, in whichever session it is.
    FocusWindowIn { session_id: String, window_id: String },
    /// The pointer entered or left a rail item. Separate messages, and a
    /// leave only counts for the item it names, as with panes.
    HoverRail(String),
    UnhoverRail(String),
    /// The same for the fly-out panel itself.
    HoverFly(String),
    UnhoverFly(String),
    /// The pointer entered or left a tab in the title bar.
    HoverTab(String),
    UnhoverTab(String),
    /// Close this window of the shown session: a tab's own close button, or a
    /// middle-click on the tab.
    CloseWindow(String),
    /// The window controls and our own window frame.
    WindowMinimize,
    WindowMaximize,
    WindowClose,
    /// A press on a title-bar-like empty space: start moving the window.
    WindowDrag,
    /// A right-click there: the compositor's window menu.
    WindowMenu,
    /// A press on an invisible resize edge or corner.
    WindowResize(iced::window::Direction),
    /// A notice, the bell or the tray.
    Notice(notices::Msg),
    /// The right-click menu: asked for, run, or closed.
    Menu(menu::Msg),
    /// Put this text on the clipboard.
    CopyText(String),
    /// Rename this session, which is shown first if it is not.
    RenameSessionOf(String),
    /// Open a menu of this kind where the real window can be looked at, for
    /// `--open menu:…`.
    OpenDemoMenu(String),
    /// Select something in the focused pane where the real window can be
    /// looked at, for `--open select:…`.
    OpenDemoSelect(String),
    /// Ask for a drag's result, for `--open drag:…`.
    OpenDemoDrag(String),
    /// A right-click landed on a pane's grid, over this link or over none:
    /// what the menu that follows is about.
    /// `text` is what the click could mean if it was on a path.
    LinkUnder { block_id: String, uri: Option<String>, text: Vec<String> },
    /// The pointer pulled at a cell of a block that things can be dragged out
    /// of. `number` tells this try from others, and `at` is in the window.
    Lift { block_id: String, number: u64, cell: (u32, u32), at: Point },
    LiftMoved(Point),
    LiftDropped,
    /// The drag was called off by the finger that was making it.
    LiftLost,
    /// Drags from the desktop can be heard of from here on.
    DesktopDrags(desktop_drag::Listener),
    DesktopDrag(desktop_drag::Event),
    /// Open this file or folder in a new pane beside a block, in a block of
    /// the flavor `with` or of the server's choice.
    OpenItem { block_id: String, item: Item, with: Option<String> },
    /// What has been typed into the field for a file to open.
    OpenFileTyped(String),
    /// Open a link, from its menu item and from nowhere else.
    OpenLink(String),
    /// Stage a link's states where the real window can be looked at, for
    /// `--open link:…`.
    OpenDemoLink(String),
}

/// What the pointer was on in a pane when its menu was asked for.
#[derive(Debug, Clone)]
struct Under {
    block_id: String,
    /// An OSC 8 link's target.
    uri: Option<String>,
    /// What the text there could name, if it is a path.
    text: Vec<String>,
}

/// What is open over the panes.
#[derive(Debug, Clone)]
enum Panel {
    /// Every action, searchable. Rex's own clients call it the command
    /// palette and open it with the same key.
    Palette { query: String, selected: usize },
    /// What this client is attached to, and what every key does.
    Settings { probe: Option<Probed> },
    /// A new name for the session being shown, as far as it has been typed.
    /// Its own panel rather than a prompt: a prompt is a question the server
    /// is waiting on, and nothing is waiting on this.
    Rename { typed: String },
    /// A path to open beside a pane, as far as it has been typed.
    OpenFile { typed: String, block_id: String },
}

/// The last key the settings panel saw, and what the keymap says about it.
///
/// This is the only way to find out what a desktop lets through: a Super
/// chord its compositor took never reaches this client at all, and nothing
/// else here can tell that apart from a key that did nothing.
#[derive(Debug, Clone)]
struct Probed {
    /// The key, spelled the way a binding for it is written.
    spelling: String,
    /// What the key would do outside this panel.
    outcome: String,
}

/// One group of the settings panel's shortcut table.
struct Section {
    category: String,
    shortcuts: Vec<Shortcut>,
}

/// One line of it: the key, what it does, and where it was bound.
struct Shortcut {
    /// As a person reads it, which is what the table sorts by.
    keys: String,
    /// One lowercase label per key, for the chips.
    chips: Vec<String>,
    title: String,
    source: String,
}

/// A question being put to the person, and the answer so far.
#[derive(Debug, Clone)]
struct Asking {
    prompt: Arc<Prompt>,
    /// What has been typed, which starts as the prompt's own `value`.
    typed: String,
    /// The items chosen so far, for a `pick`.
    picked: Vec<String>,
    /// The row of the filtered list the highlight is on.
    cursor: usize,
}

impl App {
    pub fn new(endpoint: String) -> Self {
        Self {
            endpoint,
            commands: None,
            view: None,
            sessions: Vec::new(),
            current_session: String::new(),
            blocks: HashMap::new(),
            info: HashMap::new(),
            status: "connecting…".to_owned(),
            connected: false,
            scroll: HashMap::new(),
            wheel_carry: HashMap::new(),
            under: None,
            staged_link_hover: false,
            dragging_pane: false,
            touch: false,
            keys: Dispatcher::default(),
            prompt: None,
            panel: None,
            window: Size::new(0.0, 0.0),
            vertical_tabs: false,
            sidebar_open: true,
            tab_hover: None,
            folded: HashSet::new(),
            views: HashMap::new(),
            rail_hover: None,
            fly_hover: None,
            host: hostname(),
            requested: None,
            system_chrome: false,
            debug_overlays: false,
            reported: HashMap::new(),
            hover: None,
            client_id: None,
            client_labels: HashMap::new(),
            scale: 1.0,
            notices: Notices::default(),
            tray_open: false,
            seen_calm: HashSet::new(),
            instance: None,
            ever_online: false,
            menu: None,
            taken: Vec::new(),
            drag: None,
            find: None,
            matcher: matcher::Matcher::default(),
            sent_targets: None,
            commands_for: None,
            creators: Arc::default(),
            server_newer: false,
            submit_pending: false,
            state: state::State::default(),
            state_location: None,
            state_dirty: false,
            last_focused: None,
            main_window: None,
            carry: None,
            lift: None,
            nothing_lifted: None,
            desktop_drags: None,
            // Off for an app a test builds: only `run_with` puts one in the
            // panel.
            panel_icon_wanted: false,
            panel_icon: None,
            panel_shown: None,
            in_panel: false,
            popup: None,
            preview: None,
            preview_asked: None,
        }
    }

    /// Start from what was remembered last time, and keep it at `location`.
    /// Only `run` does this: an app built any other way neither reads nor
    /// writes the person's state. A location that is not writable still
    /// opens the app as the person left things; it just never saves.
    pub fn with_state(mut self, location: Option<state::Location>, state: state::State) -> Self {
        self.sidebar_open = !state.sidebar_collapsed;
        self.vertical_tabs = state.vertical_tabs;
        self.panel_icon_wanted = !state.panel_icon_off;
        self.state = state;
        self.state_location = location;
        self
    }

    /// Where the state may be written: the path, unless this run is not to
    /// write. Every write goes through here, so no path can forget the rule.
    fn writable_state_path(&self) -> Option<&std::path::Path> {
        self.state_location.as_ref().filter(|at| at.writable).map(|at| at.path.as_path())
    }

    /// Which session to show at the start, as an id already resolved against
    /// the server's sessions.
    pub fn requesting(mut self, session: Option<String>) -> Self {
        self.requested = session;
        self
    }

    /// Put sessions and tabs in the VerticalTabs sidebar instead of the title
    /// bar, as the person's own choice would.
    pub fn with_vertical_tabs(mut self, vertical: bool) -> Self {
        self.vertical_tabs = vertical;
        self
    }

    /// Keep the compositor's own window frame: no window controls of ours, no
    /// drag or resize handling, an opaque ground.
    pub fn with_system_chrome(mut self, system_chrome: bool) -> Self {
        self.system_chrome = system_chrome;
        self
    }

    /// Show development overlays, which are debugging aids and stay hidden
    /// from the interface unless asked for.
    pub fn with_debug_overlays(mut self, debug_overlays: bool) -> Self {
        self.debug_overlays = debug_overlays;
        self
    }

    /// What every key is bound to, as the palette reads it.
    pub fn keymap(&self) -> &keymap::Keymap {
        self.keys.keymap()
    }

    /// The right-click menu, if one is open.
    /// What the UI last copied out of a block's grid, for a test to read.
    pub fn screen(&self, block_id: &str) -> Option<&Screen> {
        self.blocks.get(block_id).map(|block| &block.screen)
    }

    pub fn menu(&self) -> Option<&Menu> {
        self.menu.as_ref()
    }

    pub fn title(&self) -> String {
        // The focused terminal first: its title is what a program set, and it
        // says more about what is happening than the session's name does.
        let parts: Vec<String> = [self.focused_label(), self.session_label()]
            .into_iter()
            .flatten()
            .collect();
        if parts.is_empty() {
            return "chicxulub".to_owned();
        }
        format!("{} — chicxulub", parts.join(" · "))
    }

    fn session_label(&self) -> Option<String> {
        self.view
            .as_deref()
            .filter(|view| !view.label.is_empty())
            .map(|view| view.label.clone())
    }

    /// What the focused terminal calls itself.
    fn focused_label(&self) -> Option<String> {
        let window = self.view.as_deref()?.active_window()?;
        self.block_label(window.focused_block_id.as_deref()?)
    }

    fn block_label(&self, block_id: &str) -> Option<String> {
        let label = self.info.get(block_id)?.label();
        (!label.is_empty()).then_some(label)
    }

    /// Forgets what a block was doing once no session holds it any more.
    fn prune_info(&mut self) {
        let held: HashSet<&str> =
            self.views.values().flat_map(|view| view.terminals()).collect();
        self.info.retain(|block_id, _| held.contains(block_id.as_str()));
    }

    /// The session and window that hold a terminal, from the views of every
    /// session this client has heard of.
    fn locate(&self, block_id: &str) -> Option<(String, String)> {
        self.views.values().find_map(|view| {
            view.windows
                .iter()
                .find(|window| {
                    window.layers.iter().flat_map(|layer| layer.blocks.iter()).any(|block| block.block_id == block_id)
                })
                .map(|window| (view.session_id.clone(), window.window_id.clone()))
        })
    }

    /// Lets the notices follow which panes are blocked. Only what changes the
    /// answer calls it: a status, a view (focus moves with it), the sessions.
    ///
    /// A pane gets a toast only if this client watched it become blocked, that
    /// is, saw it not blocked first. One that was already blocked the first
    /// time it was seen was blocked before the client started, so it goes to
    /// the tray and the bell without announcing itself. This is deliberately
    /// not a persisted dismissal: a toast means "this just happened", nothing
    /// that was already true at startup did, and so there is no state file, no
    /// key to invalidate and no question of a reused block id. It is decided
    /// per block, not "at startup", because background sessions arrive lazily
    /// and a pane can first be seen long after the window opened.
    fn sync_pane_notices(&mut self) {
        let focused = self.focused_block().filter(|_| !self.in_panel).map(str::to_owned);
        let mut panes = Vec::new();
        // Gone blocks must not be remembered: the set would only grow.
        self.seen_calm.retain(|id| self.info.contains_key(id));
        for (block_id, info) in &self.info {
            let listed = crate::panes::rolled_up(info)
                .filter(|(state, _)| state.wants_attention() || *state == State::Done);
            // Recorded on the pass where it is calm (done counts), so that the
            // pass where it blocks or fails can tell it was watched.
            if !listed.as_ref().is_some_and(|(state, _)| state.wants_attention()) {
                self.seen_calm.insert(block_id.clone());
            }
            let Some((state, status)) = listed else { continue };
            let located = self.locate(block_id);
            let on_screen = located.as_ref().is_some_and(|(session, _)| *session == self.current_session);
            let session = located
                .as_ref()
                .filter(|_| !on_screen)
                .and_then(|(session, _)| self.views.get(session))
                .map(|view| view.label.clone())
                .filter(|label| !label.is_empty());
            panes.push(notices::PaneState {
                block_id: block_id.clone(),
                name: self.block_label(block_id).unwrap_or_else(|| "Terminal".to_owned()),
                session,
                state,
                status,
                focused: focused.as_deref() == Some(block_id.as_str()),
                news: self.seen_calm.contains(block_id),
                reachable: located.is_some(),
            });
        }
        self.notices.sync_panes(&panes);
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let changes_panes = matches!(
            message,
            Message::Backend(
                backend::Event::Info { .. }
                    | backend::Event::View(_)
                    | backend::Event::Outline(_)
                    | backend::Event::Sessions { .. }
            )
        );
        let task = self.step(message);
        // Rows come and go under the popup as causes clear; the selection
        // stays on one that is there.
        if self.popup.is_some() {
            let rows = self.popup_rows().len();
            if let Some(popup) = self.popup.as_mut() {
                popup.clamp(rows);
            }
        }
        self.sync_preview();
        if changes_panes {
            self.sync_pane_notices();
            self.sync_targets();
            // The palette lists the actions of the focused kind of block.
            if self.commands_for.as_deref() != self.focused_type() {
                self.sync_commands();
            }
            self.remember_focus();
            self.forget_gone_panes();
        }
        // However the palette closed (Escape, a row, another panel, a
        // question), the matcher stops answering for it.
        if self.matcher.is_open() && !matches!(self.panel, Some(Panel::Palette { .. })) {
            self.matcher.close();
            self.submit_pending = false;
        }
        // The tray is a popover for the bare window. A panel or a question
        // has the keyboard, so it is not left open behind one.
        // An empty tray stays open: the bell is always there, and a click on
        // it that did nothing would look broken.
        if self.panel.is_some() || self.prompt.is_some() {
            self.tray_open = false;
        }
        // A question or a panel is above the menu and has the keyboard.
        if self.panel.is_some() || self.prompt.is_some() {
            self.menu = None;
        }
        // The panel icon shows what the bell does, so it follows every change.
        Task::batch([task, self.sync_panel_icon()])
    }

    fn step(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Backend(backend::Event::Ready { commands }) => {
                self.commands = Some(commands);
            }
            Message::Backend(backend::Event::Client { id, labels }) => {
                self.client_id = Some(id);
                self.client_labels = labels;
            }
            Message::Backend(backend::Event::Server { revision }) => {
                self.server_newer = revision > crate::proto::API_REVISION;
            }
            Message::Backend(backend::Event::Sessions { sessions, current }) => {
                // A session that is gone takes what we remember of it along.
                self.views.retain(|id, _| sessions.iter().any(|s| s.session_id == *id));
                self.prune_info();
                self.folded.retain(|id| sessions.iter().any(|s| s.session_id == *id));
                self.sessions = sessions;
                self.current_session = current;
            }
            Message::Backend(backend::Event::View(view)) => {
                self.status = String::new();
                // A block the session no longer has is one nothing will ask
                // about again. Its grid goes with `BlockGone`, which only
                // means "no longer drawn", so the two are pruned apart.
                self.views.insert(view.session_id.clone(), view.clone());
                self.view = Some(view);
                self.prune_info();
                self.push_sizes();
            }
            Message::Backend(backend::Event::Outline(view)) => {
                // A session this client is not showing: its structure only,
                // with no grid and no stream behind it.
                self.views.insert(view.session_id.clone(), view);
                self.prune_info();
            }
            Message::Backend(backend::Event::Block { block_id, shared }) => {
                // Its stream has been read since before now, and a redraw it asked
                // for then found no block here. Clear before copying, as for a
                // redraw, or it never asks again.
                shared.clear_dirty();
                let screen = shared
                    .terminal
                    .lock()
                    .map(|terminal| terminal.screen())
                    .unwrap_or_else(|_| blank_screen());
                self.blocks.insert(block_id, BlockView { shared, screen });
                self.push_sizes();
            }
            Message::Backend(backend::Event::BlockGone { block_id }) => {
                // Only the grid: a block that left the screen still has a tab
                // naming it, and still reports what it is doing.
                self.blocks.remove(&block_id);
                self.reported.remove(&block_id);
                if self.find.as_ref().is_some_and(|find| find.block_id == block_id) {
                    self.find = None;
                }
            }
            Message::Backend(backend::Event::Preview { block_id, shared }) => match shared {
                Some(shared) => {
                    shared.clear_dirty();
                    let screen = shared.terminal.lock().map(|terminal| terminal.screen()).unwrap_or_else(|_| blank_screen());
                    self.preview = Some((block_id, BlockView { shared, screen }));
                }
                None => {
                    if self.preview.as_ref().is_some_and(|(id, _)| *id == block_id) {
                        self.preview = None;
                    }
                }
            },
            Message::Backend(backend::Event::Redraw { block_id }) => {
                if let Some((_, block)) = self.preview.as_mut().filter(|(id, _)| *id == block_id) {
                    block.shared.clear_dirty();
                    if let Ok(terminal) = block.shared.terminal.lock() {
                        block.screen = terminal.screen();
                    }
                }
                if let Some(block) = self.blocks.get_mut(&block_id) {
                    // Clear before copying, so a change during the copy sends
                    // another redraw rather than being lost.
                    block.shared.clear_dirty();
                    if let Ok(terminal) = block.shared.terminal.lock() {
                        block.screen = terminal.screen();
                    }
                    trace_screen(&block_id, &block.screen);
                }
            }
            Message::Backend(backend::Event::Info { block_id, info }) => {
                self.info.insert(block_id, info);
            }
            Message::Backend(backend::Event::Clipboard(text)) if !text.is_empty() => {
                // A program copied with OSC 52. The server can be on another
                // machine, so this client is the only thing that can reach
                // the user's clipboard.
                return iced::clipboard::write(text);
            }
            Message::Backend(backend::Event::Clipboard(_)) => {}
            Message::Backend(backend::Event::Status(status)) => {
                // A new connection follows nothing for the preview yet.
                if status == backend::Status::Online {
                    self.preview_asked = None;
                    self.preview = None;
                }
                // A reconnect leaves every grid as stale as the moment the
                // connection dropped, so say so rather than show it as if it
                // were live.
                self.status = status.message().unwrap_or_default();
                self.connected = status == backend::Status::Online;
                match &status {
                    // The cause is over: the notice leaves the corner and the
                    // tray together.
                    backend::Status::Online => {
                        self.ever_online = true;
                        self.notices.clear(&Cause::Connection);
                    }
                    // Every attempt edits the one notice; none adds another.
                    backend::Status::Reconnecting { attempt, reason, retry_in } => {
                        self.notices.post(
                            Cause::Connection,
                            notices::connection_lost(&self.host, self.ever_online, *attempt, *retry_in, reason),
                        );
                    }
                    backend::Status::Connecting => {}
                }
            }
            Message::Backend(backend::Event::Failed(error)) => {
                self.status = error;
            }

            Message::KeyPressed { physical, key, modifiers, text, repeat } => {
                // A key whose press was taken is taken for as long as it is
                // held: the repeats go nowhere, whatever has opened since. A
                // new press is a new key.
                if self.taken.contains(&key) {
                    if repeat {
                        return Task::none();
                    }
                    self.taken.retain(|held| *held != key);
                }
                // Escape calls off a pane's drag. The pane area does that part
                // itself, on the same key; here it is only kept from the
                // program. Once per drag, so that a drag whose end was never
                // reported can't hold on to the key.
                if self.carry.as_ref().is_some_and(|carry| carry.from.is_some())
                    && matches!(key, Key::Named(Named::Escape))
                {
                    self.carry = None;
                    self.taken.push(key);
                    return Task::none();
                }
                if self.dragging_pane && matches!(key, Key::Named(Named::Escape)) {
                    self.dragging_pane = false;
                    self.taken.push(key);
                    return Task::none();
                }
                // A menu takes the keyboard while it is open, and every key
                // is its: none reaches the keymap or the terminal.
                if self.menu.is_some() && self.prompt.is_none() && self.panel.is_none() {
                    return self.menu_key(&key, modifiers);
                }
                // A prompt takes the keyboard while it is open: the question
                // is what the keys are for.
                if self.prompt.is_some() {
                    return self.prompt_key(&key);
                }
                // So does a panel, which is why the settings panel can show
                // what each key arrives as.
                if self.panel.is_some() {
                    let pressed = Pressed::new(physical, &key, modifiers);
                    return self.panel_key(&key, &pressed);
                }
                // The search bar takes the rest of them while it is open, for
                // the same reason: it is what the keys are for, and Escape in
                // it closes it rather than reaching the program.
                if self.find.is_some() {
                    let pressed = Pressed::new(physical, &key, modifiers);
                    return self.find_key(&key, modifiers, &pressed);
                }

                // The tray takes Escape. The listener hears every key whether
                // or not a widget took it, so this is the only place Escape is
                // read: it is answered here and goes no further, not to the
                // keymap and not to the terminal.
                if matches!(key, Key::Named(Named::Escape)) && self.tray_open {
                    self.tray_open = false;
                    self.taken.push(key);
                    return Task::none();
                }

                // Escape ends a selection, and is that selection's alone: a
                // program is not told to escape what it never saw. Without
                // one it is the program's, as ever. A binding of the person's
                // on it comes first, as with the menu key.
                if matches!(key, Key::Named(Named::Escape))
                    && self.keys.keymap().lookup(&Pressed::new(physical, &key, modifiers)).is_none()
                    && self.clear_focused_selection()
                {
                    self.taken.push(key);
                    return Task::none();
                }

                let pressed = Pressed::new(physical, &key, modifiers);
                // The menu key and Shift+F10 open the menu of what has the
                // focus, unless a binding of the person's has them.
                if is_menu_key(&key, modifiers) && self.keys.keymap().lookup(&pressed).is_none() {
                    self.taken.push(key);
                    if let Some(focused) = self.focused_block().map(str::to_owned) {
                        let at = self.pane_corner(&focused);
                        self.open_menu(Target::Pane(focused), at, true);
                    }
                    return Task::none();
                }
                let block_type = self.focused_type().map(str::to_owned);
                self.keys.set_block_type(block_type.as_deref());
                match self.keys.dispatch(&pressed.typing(text.as_deref())) {
                    // Nothing is bound: the key is the program's.
                    Dispatch::Send { prefix } => {
                        // Typing belongs on the live screen: a key sent while
                        // scrolled back answers a prompt you cannot see.
                        if let Some(block_id) = self.focused_block().map(str::to_owned) {
                            self.scroll_to_bottom(&block_id);
                        }
                        let action =
                            if repeat { KeyAction::Repeat } else { KeyAction::Press };
                        let event = keymap::key_event(
                            physical,
                            &key,
                            modifiers,
                            text.as_deref(),
                            action,
                        );
                        self.send(Command::Key { event, prefix });
                    }
                    Dispatch::Perform(action) => return self.act(action),
                    Dispatch::Server { action, args } => {
                        self.send(Command::ServerAction {
                            action,
                            args,
                            origin: Origin::Key,
                        });
                    }
                    // The first keys of a sequence: nothing happens until it
                    // finishes, and the keys never reach the program.
                    Dispatch::Pending => {}
                }
            }
            Message::KeyReleased { physical, key, modifiers } => {
                // The press that closed the tray or the menu was not the
                // terminal's, so neither is its release.
                if let Some(at) = self.taken.iter().position(|held| *held == key) {
                    self.taken.remove(at);
                    return Task::none();
                }
                if self.prompt.is_some() || self.panel.is_some() || self.menu.is_some() || self.find.is_some() {
                    return Task::none();
                }
                // A release belongs to the program, whatever the press did:
                // bindings run on the press, and a program that tracks keys
                // needs the matching release.
                let event =
                    keymap::key_event(physical, &key, modifiers, None, KeyAction::Release);
                self.send(Command::Key { event, prefix: Vec::new() });
            }
            Message::WindowResized(size) => {
                self.window = size;
                self.push_sizes();
            }
            Message::Rescaled(scale) => {
                if scale.is_finite() && scale > 0.0 && scale != self.scale {
                    self.scale = scale;
                    // Cells changed size, so every pane holds a new count.
                    self.reported.clear();
                    self.push_sizes();
                }
            }
            Message::HoverPane(block_id) => self.hover = Some(block_id),
            Message::UnhoverPane(block_id) => {
                if self.hover.as_deref() == Some(block_id.as_str()) {
                    self.hover = None;
                }
            }
            Message::PaneAction { block_id, action } => {
                // Scrolling and the panels are the UI's own and never name a
                // pane, so only what the server does is sent on to one.
                self.send(Command::ActOn { block_id, action });
            }
            Message::ResizePane { direction, before, after, ratio } => {
                self.send(Command::ResizePane { direction, before, after, ratio });
            }
            Message::ResizeLayer { layer_id, bounds } => {
                self.send(Command::ResizeLayer { layer_id, bounds });
            }
            Message::DraggingPane(dragging) => self.dragging_pane = dragging,
            Message::Touching(touch) => self.touch = touch,
            Message::MoveTab { window_id, before } => self.send(Command::MoveWindow { window_id, before }),
            Message::MovePane { block_id, anchor, direction, side } => {
                self.send(Command::MovePane { block_id, anchor, direction, side });
            }
            Message::RestoreLayer(layer_id) => self.send(Command::RestoreLayer(layer_id)),
            Message::RestoreAllLayers => self.send(Command::RestoreAll),
            Message::OwnBlock(block_id) => self.send(Command::Own(block_id)),
            Message::Wheel { block_id, delta, cell, shift } => {
                self.wheel(&block_id, delta, cell, shift);
            }
            Message::Mouse { block_id, mouse } => self.send(Command::Mouse { block_id, mouse }),
            Message::FocusBlock(block_id) => {
                // A click on another pane (or its header) ends a selection.
                self.clear_selections_except(Some(&block_id));
                self.send(Command::FocusBlock(block_id));
            }
            Message::FocusWindow(window_id) => self.send(Command::FocusWindow(window_id)),
            Message::FocusWindowIn { session_id, window_id } => {
                self.go_to(&palette::Place::Window { session_id, window_id });
                self.rail_hover = None;
                self.fly_hover = None;
            }
            Message::ToggleSidebar => return self.act(Action::ToggleSidebar),
            Message::ToggleFold(session_id) => {
                if !self.folded.remove(&session_id) {
                    self.folded.insert(session_id);
                }
            }
            Message::NewTabIn(session_id) => {
                // Another session's tab is made where it is, without going
                // there.
                if session_id == self.current_session {
                    self.send(Command::Act(Action::NewTab));
                } else {
                    self.send(Command::NewTabIn(session_id));
                }
                self.rail_hover = None;
                self.fly_hover = None;
            }
            Message::Perform(action) => return self.act(action),
            Message::HoverTab(window_id) => self.tab_hover = Some(window_id),
            Message::UnhoverTab(window_id) => {
                if self.tab_hover.as_deref() == Some(window_id.as_str()) {
                    self.tab_hover = None;
                }
            }
            Message::CloseWindow(window_id) => self.send(Command::CloseWindow(window_id)),
            Message::HoverRail(session_id) => self.rail_hover = Some(session_id),
            Message::UnhoverRail(session_id) => {
                if self.rail_hover.as_deref() == Some(session_id.as_str()) {
                    self.rail_hover = None;
                }
            }
            Message::HoverFly(session_id) => self.fly_hover = Some(session_id),
            Message::UnhoverFly(session_id) => {
                if self.fly_hover.as_deref() == Some(session_id.as_str()) {
                    self.fly_hover = None;
                }
            }
            // The window controls act on the main window by its id, never on
            // whichever window is newest: that may be the popup.
            Message::WindowMinimize => return self.on_main(|id| iced::window::minimize(id, true)),
            Message::WindowMaximize => return self.on_main(iced::window::toggle_maximize),
            Message::WindowClose => return self.close_main(),
            Message::WindowDrag => return self.on_main(iced::window::drag),
            Message::WindowMenu => return self.on_main(iced::window::show_system_menu),
            Message::WindowResize(direction) => {
                return self.on_main(move |id| iced::window::drag_resize(id, direction));
            }
            Message::InWindow(id, message) => {
                if Some(id) == self.main_window {
                    return self.step(*message);
                }
                if self.popup.as_ref().is_some_and(|popup| popup.window == id) {
                    return self.popup_window_event(*message);
                }
            }
            Message::Popup(message) => return self.popup_message(message),
            Message::WindowUnfocused => {}
            Message::WindowClosed(id) if self.popup.as_ref().is_some_and(|popup| popup.window == id) => {
                self.popup = None;
            }
            Message::WindowClosed(id) => {
                if Some(id) == self.main_window {
                    self.main_window = None;
                    self.in_panel = true;
                    self.sync_pane_notices();
                }
            }
            Message::Panel(event) => return self.panel_event(event),
            Message::SelectSession(session_id) => {
                self.send(Command::SelectSession(session_id));
            }
            Message::Pasted(Some(text)) if !text.is_empty() => {
                self.send(Command::Paste(text));
            }
            Message::Pasted(_) => {}

            Message::Backend(backend::Event::Keymap(keymap)) => {
                // Every attach reads the keymap again, and it names the server
                // process. A different one than last time is a restart; the
                // same one is only a reconnect.
                let id = keymap.config.instance_id.clone();
                if !id.is_empty() {
                    let before = self.instance.replace(id.clone());
                    if before.is_some_and(|before| before != id) {
                        self.notices.post(Cause::Restart(id.clone()), notices::server_restarted(&id));
                    }
                }
                self.keys.set_keymap(keymap);
                self.sync_commands();
            }
            Message::Backend(backend::Event::Creators(creators)) => {
                self.creators = creators;
                self.sync_commands();
            }
            Message::Backend(backend::Event::Refused { what, why }) => {
                self.refuse(&what, &why);
            }
            Message::Matcher(matcher::Event::Ready { jobs }) => {
                // A new worker knows nothing: it is given the whole corpus,
                // and the question the palette is in the middle of asking.
                self.matcher.ready(jobs);
                self.sent_targets = None;
                self.sync_commands();
                self.sync_targets();
                if let Some(Panel::Palette { query, .. }) = &self.panel {
                    self.matcher.ask(query.clone(), self.state.recency());
                }
            }
            Message::Matcher(matcher::Event::Matched(results)) => {
                // An answer to a question the person has typed past is not
                // drawn: it would flicker in, and then be replaced.
                if self.matcher.accept(results) && self.submit_pending {
                    self.submit_pending = false;
                    return self.submit_palette();
                }
            }
            Message::SaveState => {
                self.state_dirty = false;
                let Some(path) = self.writable_state_path().map(std::path::Path::to_path_buf) else {
                    return Task::none();
                };
                let state = self.state.clone();
                // Off the UI thread: a slow disk must not hold a frame.
                return Task::future(async move {
                    let _ = tokio::task::spawn_blocking(move || state::save_or_say(&path, &state)).await;
                })
                .discard();
            }
            // The screenshot is on disk. Leaving goes the same way as closing
            // the window, because exiting straight from the capture task
            // would skip the save and a run given `--state` would write
            // nothing unless it outlived the timer. The save is synchronous
            // and happens before the exit is returned, so the file is whole
            // and reflects the app as it stood at the capture.
            Message::Captured => {
                self.save_state_now();
                return iced::exit();
            }
            Message::CloseRequested => return self.close_main(),
            Message::Backend(backend::Event::Prompt(prompt)) => {
                // The server asks another app when this one is already
                // showing a question, so there should never be two; if there
                // somehow are, the newest is the one still waiting.
                // A question is waiting on an answer and a panel is not, so
                // the question gets the screen and the keyboard.
                self.panel = None;
                self.prompt = Some(Asking {
                    typed: prompt.value.clone(),
                    picked: prompt
                        .items
                        .iter()
                        .filter(|item| item.selected)
                        .map(|item| item.id.clone())
                        .collect(),
                    cursor: 0,
                    prompt,
                });
                // Every prompt has a field now (a pick filters with it), and a
                // field nobody typed in is a question nobody can answer.
                return iced::widget::operation::focus(PROMPT_FIELD);
            }
            Message::Backend(backend::Event::PromptEnded { call_id }) => {
                // Someone else answered it, or it timed out. Close it without
                // answering: a reply now would fail with `not_found`.
                if self.prompt.as_ref().is_some_and(|open| open.prompt.call_id == call_id) {
                    self.prompt = None;
                }
            }

            Message::PromptTyped(text) => {
                if let Some(open) = &mut self.prompt {
                    open.typed = text;
                    // A different list, so the highlight goes back to the top.
                    open.cursor = 0;
                }
            }
            Message::PromptPicked(id) => {
                if let Some(open) = &mut self.prompt {
                    if !open.prompt.multiple {
                        // One choice ends the question.
                        return self.answer(Answer::Ids(vec![id]));
                    }
                    match open.picked.iter().position(|held| *held == id) {
                        Some(at) => {
                            open.picked.remove(at);
                        }
                        None => open.picked.push(id),
                    }
                }
            }
            Message::PromptAnswered(answer) => return self.answer(answer),

            Message::PaletteTyped(text) => {
                if let Some(Panel::Palette { query, selected }) = &mut self.panel {
                    *query = text.clone();
                    // The list is a different list now, so the highlight goes
                    // back to the best match, and the view with it.
                    *selected = 0;
                    // The answer comes back as a message. Until it does the
                    // old list stays up, which is better than a blank one.
                    self.matcher.ask(text, self.state.recency());
                    return self.show_selected(0, 1);
                }
            }
            Message::PaletteMoved(by) => {
                let count = self.matcher.rows().len();
                if let Some(Panel::Palette { selected, .. }) = &mut self.panel
                    && count > 0
                {
                    let last = count - 1;
                    *selected = match by {
                        by if by < 0 => selected.saturating_sub(by.unsigned_abs() as usize),
                        by => (*selected + by as usize).min(last),
                    };
                    let selected = *selected;
                    return self.show_selected(selected, count);
                }
            }
            Message::PaletteRan(id) => return self.run_palette_entry(&id),
            Message::RenameTyped(text) => {
                if let Some(Panel::Rename { typed }) = &mut self.panel {
                    *typed = text;
                }
            }
            Message::OpenSettings => self.panel = Some(Panel::Settings { probe: None }),
            Message::PanelClosed => self.panel = None,
            Message::Notice(message) => self.notice(message),
            Message::Menu(message) => return self.menu_msg(message),
            Message::CopyText(text) => return iced::clipboard::write(text),
            Message::OpenDemoMenu(kind) => self.open_demo_menu(&kind),
            Message::OpenDemoSelect(kind) => self.open_demo_select(&kind),
            Message::OpenDemoDrag(what) => self.open_demo_drag(&what),
            Message::OpenDemoLink(what) => self.open_demo_link(&what),
            Message::LinkUnder { block_id, uri, text } => self.under = Some(Under { block_id, uri, text }),
            Message::Lift { block_id, number, cell, at } => {
                self.carry = Some(Carry { from: Some(block_id.clone()), things: Vec::new(), at, released: false });
                self.lift = Some(number);
                self.send(Command::Lift { block_id, at: cell });
            }
            Message::LiftMoved(at) => {
                if let Some(carry) = self.carry.as_mut().filter(|carry| carry.from.is_some()) {
                    carry.at = at;
                }
            }
            Message::LiftDropped => match &mut self.carry {
                // Its pane hasn't said what it is yet, so it lands once that is known.
                Some(carry) if carry.from.is_some() && carry.things.is_empty() => carry.released = true,
                Some(carry) if carry.from.is_some() => self.land(),
                _ => {}
            },
            Message::LiftLost => {
                self.carry.take_if(|carry| carry.from.is_some());
            }
            Message::Backend(backend::Event::Lifted { block_id, things }) => {
                let Some(carry) = self.carry.as_mut().filter(|carry| carry.from.as_ref() == Some(&block_id)) else {
                    return Task::none();
                };
                if things.is_empty() {
                    self.nothing_lifted = self.lift.take();
                    self.carry = None;
                } else {
                    carry.things = things;
                    if carry.released {
                        self.land();
                    }
                }
            }
            Message::DesktopDrags(listener) => self.desktop_drags = Some(listener),
            Message::DesktopDrag(event) => self.desktop_drag(event),
            Message::OpenItem { block_id, item, with } => {
                self.send(Command::OpenItem { item, beside: Some(block_id), with });
            }
            Message::OpenFileTyped(text) => {
                if let Some(Panel::OpenFile { typed, .. }) = &mut self.panel {
                    *typed = text;
                }
            }
            Message::OpenLink(url) => {
                if let Err(refused) = crate::link::open(&url) {
                    eprintln!("not opening {}: {refused}", crate::link::display(&url, 120));
                }
            }
            Message::Select { block_id, op } => self.select(&block_id, op),
            Message::DragTick => self.drag_tick(),
            Message::CopyFrom(block_id) => return self.copy_selection(&block_id),
            Message::SelectAllIn(block_id) => self.select_all(&block_id),
            Message::FindIn(block_id) => return self.open_find(&block_id, None),
            Message::FindTyped(text) => self.find_typed(text),
            Message::OpenDemoFind(what) => return self.open_demo_find(&what),
            Message::RenameSessionOf(session_id) => {
                // Shown first if it is not, which the backend does in order
                // before it hears the new name.
                let name = self
                    .sessions
                    .iter()
                    .find(|session| session.session_id == session_id)
                    .map(|session| session.label.clone())
                    .unwrap_or_default();
                if session_id != self.current_session {
                    self.send(Command::SelectSession(session_id));
                }
                self.panel = Some(Panel::Rename { typed: name });
                return iced::widget::operation::focus(RENAME_FIELD);
            }
        }
        Task::none()
    }

    /// The keys a panel answers to itself.
    ///
    /// Nothing reaches the terminal while one is open. In the palette the
    /// search field has the rest of them; in the settings panel every key is
    /// the probe's, which is the point of it.
    fn panel_key(&mut self, key: &Key, pressed: &Pressed) -> Task<Message> {
        if matches!(key, Key::Named(Named::Escape)) {
            self.panel = None;
            self.taken.push(key.clone());
            return Task::none();
        }
        match &self.panel {
            Some(Panel::Palette { .. }) => match key {
                // Taken, so that its release, which arrives with the palette
                // closed, is not the program's either.
                Key::Named(Named::Enter) => {
                    self.taken.push(key.clone());
                    self.submit_palette()
                }
                Key::Named(Named::ArrowDown) => self.update(Message::PaletteMoved(1)),
                Key::Named(Named::ArrowUp) => self.update(Message::PaletteMoved(-1)),
                // The field takes the rest, through iced's own focus.
                _ => Task::none(),
            },
            Some(Panel::Rename { typed }) => match key {
                // Whatever is typed goes, an empty field included: that is how
                // the server is asked for the name it generated.
                Key::Named(Named::Enter) => {
                    let typed = typed.clone();
                    self.panel = None;
                    self.send(Command::RenameSession(typed));
                    Task::none()
                }
                _ => Task::none(),
            },
            Some(Panel::OpenFile { typed, block_id }) => match key {
                Key::Named(Named::Enter) => {
                    self.taken.push(key.clone());
                    let (typed, block_id) = (typed.trim().to_owned(), block_id.clone());
                    self.panel = None;
                    self.open_typed(&typed, block_id);
                    Task::none()
                }
                _ => Task::none(),
            },
            Some(Panel::Settings { .. }) => {
                if pressed.is_modifier() {
                    return Task::none();
                }
                let probed = self.probe(pressed);
                if let Some(Panel::Settings { probe }) = &mut self.panel {
                    *probe = Some(probed);
                }
                Task::none()
            }
            None => Task::none(),
        }
    }

    /// What a key would do outside the settings panel, without doing it.
    ///
    /// Read-only on purpose: running it through the dispatcher would start or
    /// break a half-typed sequence, and the question here is only what the
    /// keymap says.
    fn probe(&self, pressed: &Pressed) -> Probed {
        let spelling = pressed.spelling();
        // Both names for it: the one to read, and the one to write in a
        // configuration file, which are not the same string.
        let spelling = format!(
            "{} \u{00b7} {spelling}",
            keymap::describe_keys(std::slice::from_ref(&spelling))
        );
        let outcome = match self.keys.keymap().lookup(pressed) {
            Some(binding) if binding.keys.len() > 1 => format!(
                "starts {}, which waits for another key",
                keymap::describe_keys(&binding.keys)
            ),
            Some(binding) => {
                let title = self.action_title(&binding.action, binding.args.as_ref());
                match &binding.source {
                    Some(source) => format!("{title} \u{2014} from {source}"),
                    None => title,
                }
            }
            None => "nothing is bound to it: it goes to the program".to_owned(),
        };
        Probed { spelling, outcome }
    }

    /// Runs the palette entry with this id and closes the palette.
    fn run_palette_entry(&mut self, id: &str) -> Task<Message> {
        // A click on a row and Return in the field (by way of
        // `submit_palette`) both come here. A palette that isn't open runs
        // nothing.
        if !matches!(self.panel, Some(Panel::Palette { .. })) {
            return Task::none();
        }
        // From what the palette is showing: whatever can be run from a row
        // the person could see is in it.
        let found = self.matcher.rows().iter().find(|row| row.entry.id == id).map(|row| Arc::clone(&row.entry));
        self.panel = None;
        let Some(entry) = found else { return Task::none() };
        match &entry.run {
            Run::Here(action) => {
                self.remember_action(&entry.id);
                self.act(*action)
            }
            Run::There(action) => {
                self.remember_action(&entry.id);
                // `palette` rather than `key`, which is what a configuration
                // file action reads as `ctx.origin`.
                self.send(Command::ServerAction {
                    action: action.clone(),
                    args: None,
                    origin: Origin::Palette,
                });
                Task::none()
            }
            Run::Make(flavor) => {
                self.remember_action(&entry.id);
                self.send(Command::NewBlock(flavor.clone()));
                Task::none()
            }
            Run::Focus(place) => {
                // The focus arriving in a view is what usually records a pane
                // as used, but a pane that already has it sends no view.
                if let palette::Place::Pane { block_id, .. } = place {
                    self.remember_pane(block_id);
                }
                self.go_to(place);
                Task::none()
            }
        }
    }

    /// Shows a session, a window or a pane, and gives it the focus.
    ///
    /// The one way this client goes somewhere on the server's behalf: the
    /// sidebar, the palette and a notice all come here. The backend takes its
    /// commands in order, so each step finds what the one before it showed.
    fn go_to(&mut self, place: &palette::Place) {
        use palette::Place;
        let (session_id, window_id, block_id) = match place {
            Place::Session { session_id } => (session_id, None, None),
            Place::Window { session_id, window_id } => (session_id, Some(window_id), None),
            Place::Pane { session_id, window_id, block_id } => {
                (session_id, Some(window_id), Some(block_id))
            }
        };
        if *session_id != self.current_session {
            self.send(Command::SelectSession(session_id.clone()));
        }
        if let Some(window_id) = window_id {
            self.send(Command::FocusWindow(window_id.clone()));
        }
        if let Some(block_id) = block_id {
            self.send(Command::FocusBlock(block_id.clone()));
        }
    }

    /// Where a terminal is, from the views of every session.
    fn pane_place(&self, block_id: &str) -> Option<palette::Place> {
        let (session_id, window_id) = self.locate(block_id)?;
        Some(palette::Place::Pane { session_id, window_id, block_id: block_id.to_owned() })
    }

    fn remember_action(&mut self, id: &str) {
        self.state_dirty |= self.state.touch_action(id);
    }

    fn remember_pane(&mut self, block_id: &str) {
        self.state_dirty |= self.state.touch_pane(block_id);
    }

    /// Notes the pane that has focus, when it is not the one noted last.
    fn remember_focus(&mut self) {
        let focused = self.focused_block().map(str::to_owned);
        if focused == self.last_focused {
            return;
        }
        if let Some(block_id) = &focused {
            self.remember_pane(block_id);
        }
        self.last_focused = focused;
    }

    /// Forgets recent panes that no longer exist, once every session has been
    /// read so that one that has not arrived yet is not taken for gone.
    fn forget_gone_panes(&mut self) {
        if self.sessions.is_empty()
            || !self.sessions.iter().all(|session| self.views.contains_key(&session.session_id))
        {
            return;
        }
        let held: HashSet<&str> = self
            .views
            .values()
            .flat_map(|view| &view.windows)
            .flat_map(|window| &window.layers)
            .flat_map(|layer| &layer.blocks)
            .map(|block| block.block_id.as_str())
            .collect();
        self.state_dirty |= self.state.forget_panes(|block_id| held.contains(block_id));
    }

    /// Writes the remembered state, if there is a place for it and anything
    /// has changed. Blocking, for the moment the window is closing.
    fn save_state_now(&mut self) {
        if let (true, Some(path)) = (self.state_dirty, self.writable_state_path()) {
            state::save_or_say(path, &self.state);
        }
        self.state_dirty = false;
    }

    /// The commands the palette lists, to the matcher.
    fn sync_commands(&mut self) {
        if self.matcher.is_ready() {
            let focused = self.focused_type().map(str::to_owned);
            let keymap = self.keys.keymap();
            self.matcher.commands(palette::commands(keymap, focused.as_deref(), &self.creators));
            self.commands_for = focused;
        }
    }

    /// The sessions, windows and panes the client holds, to the matcher, when
    /// they are not the ones it was last given.
    ///
    /// Built from the views, whose outlines the backend reads for every
    /// session, and the info it fetches for every terminal in them one at a
    /// time. A terminal whose info has not arrived is not listed: until then
    /// there is nothing to call it.
    fn sync_targets(&mut self) {
        if !self.matcher.is_ready() {
            return;
        }
        let targets = self.targets();
        if self.sent_targets.as_ref() == Some(&targets) {
            return;
        }
        self.matcher.targets(targets.iter().map(palette::Target::entry).collect());
        self.sent_targets = Some(targets);
    }

    fn targets(&self) -> Vec<palette::Target> {
        use palette::{Place, Target};
        let mut targets = Vec::new();
        for summary in &self.sessions {
            let session_id = &summary.session_id;
            targets.push(Target {
                place: Place::Session { session_id: session_id.clone() },
                title: summary.name(),
                directory: String::new(),
                program: String::new(),
            });
            let Some(view) = self.views.get(session_id) else { continue };
            for window in &view.windows {
                targets.push(Target {
                    place: Place::Window {
                        session_id: session_id.clone(),
                        window_id: window.window_id.clone(),
                    },
                    title: sidebar::window_name(window, &self.info),
                    directory: String::new(),
                    program: String::new(),
                });
                let terminals = window
                    .layers
                    .iter()
                    .flat_map(|layer| &layer.blocks)
                    .filter(|block| block.is_terminal());
                for block in terminals {
                    let Some(info) = self.info.get(&block.block_id) else { continue };
                    // What the program is, then what it says it is doing.
                    let program = info
                        .running()
                        .or(info.foreground.as_ref())
                        .or(info.child.as_ref())
                        .map(|process| process.label().to_owned())
                        .unwrap_or_default();
                    let title = if !info.title.is_empty() {
                        info.title.clone()
                    } else if !program.is_empty() {
                        program.clone()
                    } else if !info.name.is_empty() {
                        info.name.clone()
                    } else {
                        "Terminal".to_owned()
                    };
                    targets.push(Target {
                        place: Place::Pane {
                            session_id: session_id.clone(),
                            window_id: window.window_id.clone(),
                            block_id: block.block_id.clone(),
                        },
                        title,
                        directory: info.path(),
                        program,
                    });
                }
            }
        }
        targets
    }

    /// Return in the palette: runs the highlighted row.
    ///
    /// If what is typed has not been answered yet, the list on screen is the
    /// list for the text before it, and running its highlighted row would run
    /// something the person did not choose. So the press waits for the
    /// answer and runs the row that is highlighted in that.
    fn submit_palette(&mut self) -> Task<Message> {
        if !matches!(self.panel, Some(Panel::Palette { .. })) {
            return Task::none();
        }
        if !self.matcher.is_current() {
            self.submit_pending = true;
            return Task::none();
        }
        let chosen = self.matcher.rows().get(self.palette_selected()).map(|row| row.entry.id.clone());
        match chosen {
            Some(id) => self.run_palette_entry(&id),
            None => Task::none(),
        }
    }

    /// Keeps the highlighted row in view.
    ///
    /// The whole list is in the palette, not the first screenful of it — a
    /// list that stops at twelve shows nothing but the first group, which is
    /// how an action ends up looking as though the client doesn't have it.
    /// So the list scrolls, and the arrow keys have to take it with them.
    fn show_selected(&self, selected: usize, count: usize) -> Task<Message> {
        self.show_in(PALETTE_LIST, selected, count)
    }

    /// The same for any scrollable list of rows.
    fn show_in(&self, list: &'static str, selected: usize, count: usize) -> Task<Message> {
        let last = count.saturating_sub(1).max(1) as f32;
        iced::widget::operation::snap_to(
            list,
            iced::widget::scrollable::RelativeOffset {
                x: 0.0,
                y: (selected as f32 / last).clamp(0.0, 1.0),
            },
        )
    }

    fn palette_selected(&self) -> usize {        match &self.panel {
            Some(Panel::Palette { selected, .. }) => *selected,
            _ => 0,
        }
    }

    /// What to call an action: the title the client or the server gave it,
    /// and its arguments when a binding carries any.
    fn action_title(&self, name: &str, args: Option<&Value>) -> String {
        let title = crate::actions::catalogue()
            .into_iter()
            .find(|declared| declared.name == name)
            .map(|declared| declared.title.to_owned())
            .or_else(|| {
                self.keys
                    .keymap()
                    .actions
                    .iter()
                    .find(|action| action.name == name && !action.title.is_empty())
                    .map(|action| action.title.clone())
            })
            .or_else(|| match name {
                // The one action name a client must understand and never
                // perform: the key goes to the server for a Lua function.
                "client.key.forward" => Some("Sent to the server".to_owned()),
                _ => None,
            })
            .unwrap_or_else(|| name.to_owned());

        match args.and_then(|args| args.as_object()) {
            Some(args) if !args.is_empty() => {
                let written: Vec<String> =
                    args.iter().map(|(key, value)| format!("{key} {value}")).collect();
                format!("{title} ({})", written.join(", "))
            }
            _ => title,
        }
    }

    /// Answers the open prompt and closes it.
    fn answer(&mut self, answer: Answer) -> Task<Message> {
        let Some(open) = self.prompt.take() else { return Task::none() };
        self.send(Command::Reply {
            call_id: open.prompt.call_id.clone(),
            result: answer.result(),
        });
        Task::none()
    }

    /// The keys a prompt answers to itself. Everything else types into it.
    ///
    /// Return reaches here and nowhere else: the field has no `on_submit`,
    /// because the key listener hears the same keystroke and the two would
    /// answer twice. (Answering takes the prompt, so a second answer would
    /// find nothing open and stop, but a prompt that needs that guard to be
    /// right is one edit from being wrong.)
    fn prompt_key(&mut self, key: &Key) -> Task<Message> {
        let Some(open) = &self.prompt else { return Task::none() };
        let count = if open.prompt.kind == Kind::Pick {
            open.prompt.visible(&open.typed).len()
        } else {
            0
        };
        match key {
            Key::Named(Named::Escape) => {
                self.taken.push(key.clone());
                self.answer(Answer::Cancelled)
            }
            Key::Named(Named::ArrowDown) | Key::Named(Named::ArrowUp) if count > 0 => {
                let down = matches!(key, Key::Named(Named::ArrowDown));
                if let Some(open) = &mut self.prompt {
                    open.cursor = if down {
                        (open.cursor + 1).min(count - 1)
                    } else {
                        open.cursor.saturating_sub(1)
                    };
                    let cursor = open.cursor;
                    return self.show_in(PROMPT_LIST, cursor, count);
                }
                Task::none()
            }
            // Choosing the highlighted row, in a pick that takes several.
            Key::Named(Named::Tab) if open.prompt.multiple && count > 0 => {
                let id = open.prompt.visible(&open.typed).get(open.cursor).map(|item| item.id.clone());
                match id {
                    Some(id) => self.update(Message::PromptPicked(id)),
                    None => Task::none(),
                }
            }
            Key::Named(Named::Enter) => {
                let highlighted = open
                    .prompt
                    .visible(&open.typed)
                    .get(open.cursor)
                    .map(|item| item.id.clone());
                let answer = match (open.prompt.kind, open.prompt.multiple) {
                    // What was chosen, in the order the prompt listed it; with
                    // nothing chosen yet, the highlighted row.
                    (Kind::Pick, true) => {
                        let mut ids: Vec<String> = open
                            .prompt
                            .items
                            .iter()
                            .filter(|item| open.picked.contains(&item.id))
                            .map(|item| item.id.clone())
                            .collect();
                        if ids.is_empty() {
                            ids.extend(highlighted);
                        }
                        Answer::Ids(ids)
                    }
                    // The highlighted row; when the filter leaves none, typed
                    // text is the answer if the prompt takes it.
                    (Kind::Pick, false) => match highlighted {
                        Some(id) => Answer::Ids(vec![id]),
                        None if open.prompt.allow_other => Answer::Text(open.typed.clone()),
                        // Nothing to answer with. Esc cancels.
                        None => return Task::none(),
                    },
                    _ => Answer::Text(open.typed.clone()),
                };
                self.answer(answer)
            }
            _ => Task::none(),
        }
    }

    /// Performs one of this client's own actions.
    ///
    /// Scrolling and pasting stay here: a block's view of its scrollback is
    /// this client's own and never reaches the server, and the clipboard is
    /// something only the client can read. Everything else is a session
    /// method, which the backend sends in order with the keys around it.
    /// A task on the main window, or none while it is closed.
    fn on_main<T: Send + 'static>(&self, task: impl FnOnce(iced::window::Id) -> Task<T>) -> Task<T> {
        self.main_window.map(task).unwrap_or_else(Task::none)
    }

    /// Closing the main window: what has changed is written first. With the
    /// panel icon on the bus, the window goes and the client stays, live, in
    /// the panel; without it, closing quits, as it always has.
    fn close_main(&mut self) -> Task<Message> {
        self.save_state_now();
        if self.panel_icon.is_none() {
            return iced::exit();
        }
        let Some(id) = self.main_window.take() else { return Task::none() };
        self.desktop_drags = None;
        self.in_panel = true;
        // Nothing that belongs to the window outlives it.
        self.menu = None;
        self.tray_open = false;
        self.drag = None;
        self.hover = None;
        self.sync_pane_notices();
        iced::window::close(id)
    }

    /// Brings the main window back from the panel, at the size it had, or
    /// forward if it is open.
    ///
    /// A window cannot be hidden on Wayland, so one that was closed into the
    /// panel is opened again. A new window is also what KWin lets come
    /// forward: an open one cannot be raised without an activation token,
    /// and iced has no way to hand one over (see the notifications plan).
    fn show_main(&mut self) -> Task<Message> {
        if let Some(id) = self.main_window {
            return iced::window::minimize(id, false).chain(iced::window::gain_focus(id));
        }
        let mut settings = window_settings(self.system_chrome);
        if self.window.width > 0.0 && self.window.height > 0.0 {
            settings.size = self.window;
        }
        let (id, opened) = iced::window::open(settings);
        self.main_window = Some(id);
        self.in_panel = false;
        self.sync_pane_notices();
        opened.then(window_opened)
    }

    /// What the panel icon heard.
    fn panel_event(&mut self, event: crate::panel::Event) -> Task<Message> {
        use crate::panel::Event;
        match event {
            Event::Ready(handle) => {
                self.panel_icon = Some(handle);
                // Told what to show as this update ends.
                self.panel_shown = None;
            }
            Event::Unavailable(why) => {
                eprintln!("chicxulub: no panel icon ({why}); closing the window will quit");
                self.panel_icon = None;
            }
            // Another click on the icon closes the popup, as with Plasma's
            // own.
            Event::Activate if self.popup.is_some() => return self.close_popup(),
            Event::Activate => return self.act(Action::ShowInbox),
            Event::SecondaryActivate => return self.act(Action::ShowWindow),
            // Every menu item is an action. Those that act on the window
            // bring it back first, so their result can be seen.
            Event::Perform(action) => {
                let shown = match action {
                    Action::NewSession | Action::Settings => self.show_main(),
                    _ => Task::none(),
                };
                return Task::batch([shown, self.act(action)]);
            }
        }
        Task::none()
    }

    /// Tells the panel icon what to show, when that has changed.
    fn sync_panel_icon(&mut self) -> Task<Message> {
        let Some(handle) = self.panel_icon.clone() else { return Task::none() };
        let shown = crate::panel::shown(&self.notices, &self.host);
        if self.panel_shown.as_ref() == Some(&shown) {
            return Task::none();
        }
        self.panel_shown = Some(shown.clone());
        Task::future(handle.show(shown)).discard()
    }

    /// Opens the panel icon's popup on `tab`, or shows that tab in the one
    /// that is open. Only one is ever open.
    fn open_popup(&mut self, tab: crate::popup::Tab) -> Task<Message> {
        if let Some(popup) = &mut self.popup {
            popup.show(tab);
            return iced::window::gain_focus(popup.window);
        }
        let (id, opened) = iced::window::open(crate::popup::window_settings());
        self.popup = Some(crate::popup::Popup::new(id, tab));
        opened.discard()
    }

    fn close_popup(&mut self) -> Task<Message> {
        match self.popup.take() {
            Some(popup) => iced::window::close(popup.window),
            None => Task::none(),
        }
    }

    /// Something that happened in the popup's window.
    fn popup_window_event(&mut self, message: Message) -> Task<Message> {
        use iced::keyboard::key::Named;
        match message {
            // Escape, the window's own close, or losing the keyboard closes
            // it, as with Plasma's own popups.
            Message::CloseRequested | Message::WindowUnfocused => self.close_popup(),
            Message::KeyPressed { key, modifiers, .. } => {
                let rows = self.popup_rows().len();
                let Some(popup) = self.popup.as_mut() else { return Task::none() };
                match key.as_ref() {
                    Key::Named(Named::Escape) => return self.close_popup(),
                    Key::Named(Named::Tab) => popup.switch(),
                    Key::Named(Named::ArrowUp) => popup.step(-1, rows),
                    Key::Named(Named::ArrowDown) => popup.step(1, rows),
                    Key::Named(Named::Home) => popup.selected = 0,
                    Key::Named(Named::End) => popup.step(i32::MAX, rows),
                    // Alt+Enter, typing into the preview, is not built: the
                    // preview stays read-only.
                    Key::Named(Named::Enter) if !modifiers.alt() => {
                        let selected = popup.selected;
                        return self.open_row(selected);
                    }
                    Key::Character("c") if modifiers.is_empty() => {
                        let selected = popup.selected;
                        self.clear_row(selected);
                    }
                    _ => {}
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// What the popup's controls asked for.
    fn popup_message(&mut self, message: crate::popup::Msg) -> Task<Message> {
        use crate::popup::Msg;
        let Some(popup) = self.popup.as_mut() else { return Task::none() };
        match message {
            Msg::Tab(tab) => popup.show(tab),
            Msg::Pick(index) if popup.selected == index => return self.open_row(index),
            Msg::Pick(index) => popup.selected = index,
            Msg::Close => return self.close_popup(),
        }
        Task::none()
    }

    /// Enter on a row: go to what it names in the main window, bringing the
    /// window forward, and close the popup.
    fn open_row(&mut self, index: usize) -> Task<Message> {
        use crate::popup::Target;
        let Some(row) = self.popup_rows().into_iter().nth(index) else { return Task::none() };
        let shown = self.show_main();
        let then = match row.target {
            Target::Pane { block_id, .. } => {
                if let Some(place) = self.pane_place(&block_id) {
                    self.go_to(&place);
                }
                Task::none()
            }
            Target::Notice(cause) => {
                self.notices.restore(&cause);
                Task::none()
            }
            Target::Session { session_id, .. } => {
                self.send(Command::SelectSession(session_id));
                Task::none()
            }
            Target::NewSession => self.act(Action::NewSession),
        };
        Task::batch([shown, then, self.close_popup()])
    }

    /// `c` on a row: clears it if it is a done row, and leaves any other.
    fn clear_row(&mut self, index: usize) {
        use crate::popup::Target;
        let Some(row) = self.popup_rows().into_iter().nth(index).filter(crate::popup::Row::clearable) else {
            return;
        };
        if let Target::Pane { cause: Some(cause), .. } = row.target {
            self.notices.clear_done(&cause);
        }
        let rows = self.popup_rows().len();
        if let Some(popup) = self.popup.as_mut() {
            popup.clamp(rows);
        }
    }

    /// The rows of the popup's tab, in order.
    fn popup_rows(&self) -> Vec<crate::popup::Row> {
        use crate::popup::{Group, Row, Tab, Target};
        let session_label = |session_id: &str| {
            self.views
                .get(session_id)
                .map(|view| view.label.clone())
                .filter(|label| !label.is_empty())
                .or_else(|| {
                    self.sessions
                        .iter()
                        .find(|session| session.session_id == session_id)
                        .map(|session| session.label.clone())
                })
                .unwrap_or_default()
        };
        match self.popup.as_ref().map(|popup| popup.tab) {
            None => Vec::new(),
            Some(Tab::Inbox) => self
                .notices
                .tray()
                .map(|notice| {
                    let group = if notice.is_done() { Group::Done } else { Group::NeedsYou };
                    match notice.block_id() {
                        Some(block_id) => {
                            let session_id = self.locate(block_id).map(|(session_id, _)| session_id);
                            let state = match notice.content.kind {
                                notices::Kind::Done => State::Done,
                                notices::Kind::Danger => State::Error,
                                notices::Kind::Default => State::Blocked,
                            };
                            // The program's own title says what it is doing;
                            // without one, what its status says.
                            let title = self.info.get(block_id).map(|info| info.title.clone()).unwrap_or_default();
                            Row {
                                session: session_id.as_deref().map(session_label).unwrap_or_default(),
                                target: Target::Pane {
                                    session_id,
                                    block_id: block_id.to_owned(),
                                    cause: Some(notice.cause.clone()),
                                },
                                group,
                                state: Some(state),
                                danger: false,
                                program: notice.content.lead.clone(),
                                detail: if title.is_empty() { notice.content.detail.clone() } else { title },
                            }
                        }
                        None => Row {
                            target: Target::Notice(notice.cause.clone()),
                            group,
                            state: None,
                            danger: notice.content.kind == notices::Kind::Danger,
                            program: notice.content.lead.clone(),
                            detail: notice.content.text.clone(),
                            session: String::new(),
                        },
                    }
                })
                .collect(),
            Some(Tab::Sessions) => {
                let mut rows: Vec<Row> = self
                    .sessions
                    .iter()
                    .map(|session| {
                        let view = self.views.get(&session.session_id);
                        let block_id = view
                            .and_then(|view| view.active_window())
                            .and_then(|window| window.focused_block_id.clone());
                        let focused = block_id.as_deref().and_then(|id| self.block_label(id)).unwrap_or_default();
                        Row {
                            target: Target::Session { session_id: session.session_id.clone(), block_id },
                            group: Group::None,
                            state: view.and_then(|view| sidebar::session_state(view, &self.info)),
                            danger: false,
                            program: session_label(&session.session_id),
                            detail: focused,
                            session: if session.session_id == self.current_session {
                                "shown".to_owned()
                            } else {
                                String::new()
                            },
                        }
                    })
                    .collect();
                rows.push(Row {
                    target: Target::NewSession,
                    group: Group::None,
                    state: None,
                    danger: false,
                    program: "New session".to_owned(),
                    detail: String::new(),
                    session: String::new(),
                });
                rows
            }
        }
    }

    /// The block the popup previews, and its session when known.
    fn preview_target(&self) -> Option<(Option<String>, String)> {
        let popup = self.popup.as_ref()?;
        let rows = self.popup_rows();
        let row = rows.get(popup.selected)?;
        let (session_id, block_id) = row.target.preview()?;
        Some((session_id.map(str::to_owned), block_id.to_owned()))
    }

    /// Asks the backend to follow the previewed block when the main window
    /// does not already draw it, and to stop once it is not previewed.
    fn sync_preview(&mut self) {
        let wanted = self
            .preview_target()
            .filter(|(_, block_id)| !self.blocks.contains_key(block_id))
            .and_then(|(session_id, block_id)| Some((session_id?, block_id)));
        if wanted != self.preview_asked {
            self.preview_asked = wanted.clone();
            self.send(Command::Preview(wanted));
        }
    }

    fn popup_view<'a>(&'a self, popup: &'a crate::popup::Popup) -> Element<'a, Message> {
        let rows = self.popup_rows();
        let preview = self.preview_target().map(|(_, block_id)| {
            let screen = self
                .blocks
                .get(&block_id)
                .map(|block| &block.screen)
                .or_else(|| self.preview.as_ref().filter(|(id, _)| *id == block_id).map(|(_, block)| &block.screen));
            crate::popup::Preview {
                name: self.block_label(&block_id).unwrap_or_else(|| "Terminal".to_owned()),
                screen,
            }
        });
        crate::popup::view(crate::popup::View {
            popup,
            rows,
            preview,
            host: &self.host,
            connected: self.connected,
            cell: self.cell(),
        })
    }

    /// The popup's window, while it is open: for a test to draw it with
    /// [`App::view_window`].
    pub fn popup_window(&self) -> Option<iced::window::Id> {
        self.popup.as_ref().map(|popup| popup.window)
    }

    /// A window's view, for the daemon: the main window's is [`App::view`].
    pub fn view_window(&self, window: iced::window::Id) -> Element<'_, Message> {
        if Some(window) == self.main_window {
            return self.view();
        }
        match &self.popup {
            Some(popup) if popup.window == window => self.popup_view(popup),
            _ => iced::widget::Space::new().into(),
        }
    }

    /// A window's title, for the daemon: the main window's is [`App::title`].
    pub fn title_window(&self, window: iced::window::Id) -> String {
        if Some(window) == self.main_window { self.title() } else { "chicxulub".to_owned() }
    }

    fn act(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Paste => return iced::clipboard::read().map(Message::Pasted),
            Action::Copy => {
                if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    return self.copy_selection(&block_id);
                }
            }
            Action::SelectAll => {
                if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    self.select_all(&block_id);
                }
            }
            Action::Find => {
                if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    return self.open_find(&block_id, None);
                }
            }
            // With the bar open these walk its matches; with it closed there
            // is nothing to walk, so they open it.
            Action::FindNext | Action::FindPrevious => {
                if self.find.is_some() {
                    self.find_step(matches!(action, Action::FindNext));
                } else if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    return self.open_find(&block_id, None);
                }
            }
            // Scrolling needs a pane to scroll; a session with none is
            // nothing to do here, while opening a tab still is.
            Action::Scroll(scroll) => {
                if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    self.scroll(&block_id, scroll);
                }
            }
            // The panels are the UI's own: nothing on the server knows or
            // cares that they are open.
            Action::TogglePalette => {
                return match self.panel {
                    Some(Panel::Palette { .. }) => {
                        self.panel = None;
                        Task::none()
                    }
                    _ => {
                        self.panel =
                            Some(Panel::Palette { query: String::new(), selected: 0 });
                        self.matcher.open(self.state.recency());
                        // A search field nobody can type in is no search at
                        // all, so it takes the keyboard as it opens.
                        iced::widget::operation::focus(PALETTE_FIELD)
                    }
                };
            }
            Action::Settings => self.panel = Some(Panel::Settings { probe: None }),
            Action::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
                // Remembered per client, as the design system asks.
                self.state.sidebar_collapsed = !self.sidebar_open;
                self.state_dirty = true;
                self.rail_hover = None;
                self.fly_hover = None;
                // The pane area is a different width now.
                self.push_sizes();
            }
            Action::ToggleTabLayout => {
                self.vertical_tabs = !self.vertical_tabs;
                self.state.vertical_tabs = self.vertical_tabs;
                self.state_dirty = true;
                self.rail_hover = None;
                self.fly_hover = None;
                self.tab_hover = None;
                // The pane area is a different shape now.
                self.push_sizes();
            }
            Action::ClearDone => {
                self.notices.clear_all_done();
            }
            Action::ShowWindow => return self.show_main(),
            Action::ShowInbox => return self.open_popup(crate::popup::Tab::Inbox),
            Action::ShowSessions => return self.open_popup(crate::popup::Tab::Sessions),
            Action::TogglePanelIcon => {
                self.panel_icon_wanted = !self.panel_icon_wanted;
                self.state.panel_icon_off = !self.panel_icon_wanted;
                self.state_dirty = true;
                if !self.panel_icon_wanted {
                    // The subscription stops, and takes the item off the bus.
                    self.panel_icon = None;
                    self.panel_shown = None;
                }
            }
            Action::Quit => {
                self.save_state_now();
                return iced::exit();
            }
            Action::FoldSession => {
                let current = self.current_session.clone();
                if !self.folded.remove(&current) {
                    self.folded.insert(current);
                }
            }
            Action::RenameSession => {
                // The name it has now, so a small change is a small edit.
                let current = self
                    .sessions
                    .iter()
                    .find(|session| session.session_id == self.current_session)
                    .map(|session| session.label.clone())
                    .or_else(|| self.session_label())
                    .unwrap_or_default();
                self.panel = Some(Panel::Rename { typed: current });
                // A field nobody can type in is no field; focusing it leaves
                // the caret after the last character.
                return iced::widget::operation::focus(RENAME_FIELD);
            }
            Action::OpenFile => {
                let Some(block_id) = self.focused_block().map(str::to_owned) else {
                    return Task::none();
                };
                self.panel = Some(Panel::OpenFile { typed: String::new(), block_id });
                return iced::widget::operation::focus(OPEN_FILE_FIELD);
            }
            // Not ours: the backend turns it into session methods.
            other => self.send(Command::Act(other)),
        }
        Task::none()
    }

    // --- search ------------------------------------------------------------

    /// Opens the search bar on a pane, which becomes the one pane it searches.
    /// `typed` is what to start with; without it the pane's single-line
    /// selection is, so a word selected and then searched for is one step.
    fn open_find(&mut self, block_id: &str, typed: Option<String>) -> Task<Message> {
        if !self.blocks.contains_key(block_id) || self.prompt.is_some() || self.panel.is_some() {
            return Task::none();
        }
        // One search at a time: the pane it left stops showing matches.
        if let Some(open) = self.find.take()
            && open.block_id != block_id
        {
            self.with_terminal(&open.block_id, Terminal::search_clear);
        }
        let typed = typed
            .or_else(|| {
                self.with_terminal(block_id, |terminal| terminal.selection_text())
                    .flatten()
                    .filter(|text| !text.contains('\n') && text.chars().count() <= 100)
            })
            .unwrap_or_default();
        self.menu = None;
        self.find = Some(Finding { block_id: block_id.to_owned(), typed: typed.clone(), case_sensitive: false });
        self.find_search(&typed);
        iced::widget::operation::focus(FIND_FIELD)
    }

    /// Runs the open search again over what is typed, and shows the result.
    fn find_search(&mut self, typed: &str) {
        let Some(Finding { block_id, case_sensitive, .. }) = self.find.clone() else { return };
        self.with_terminal(&block_id, |terminal| terminal.search_set(typed, case_sensitive));
        // A match lands on a whole line, so the sub-row offset goes.
        self.scroll.remove(&block_id);
    }

    fn find_typed(&mut self, text: String) {
        let Some(open) = &mut self.find else { return };
        open.typed = text.clone();
        self.find_search(&text);
    }

    /// The next match of the open search, or the previous.
    fn find_step(&mut self, forward: bool) {
        let Some(open) = &self.find else { return };
        let block_id = open.block_id.clone();
        self.with_terminal(&block_id, |terminal| terminal.search_step(forward));
        self.scroll.remove(&block_id);
    }

    /// Ends the search: the bar goes, and so does every highlight.
    fn close_find(&mut self) {
        if let Some(open) = self.find.take() {
            self.with_terminal(&open.block_id, Terminal::search_clear);
        }
    }

    /// The keys the search bar answers to itself. The rest type into its field.
    ///
    /// Return is read here and nowhere else: the field has no `on_submit`,
    /// because the key listener hears the same press and the two would step
    /// twice.
    fn find_key(&mut self, key: &Key, modifiers: Modifiers, pressed: &Pressed) -> Task<Message> {
        match key {
            Key::Named(Named::Escape) => {
                // Closing is the end of it: the release and repeats of this
                // Escape are not the program's either.
                self.close_find();
                self.taken.push(key.clone());
            }
            Key::Named(Named::Enter) => self.find_step(!modifiers.shift()),
            Key::Named(Named::ArrowDown) => self.find_step(true),
            Key::Named(Named::ArrowUp) => self.find_step(false),
            // Case is a toggle on the bar; it re-runs the search.
            Key::Character(typed) if modifiers.alt() && typed.eq_ignore_ascii_case("c") => {
                if let Some(open) = &mut self.find {
                    open.case_sensitive = !open.case_sensitive;
                    let typed = open.typed.clone();
                    self.find_search(&typed);
                }
            }
            // The keys the keymap gives next and previous work here too, and
            // Find again brings the field back to the keyboard.
            _ => match self.keys.keymap().lookup(pressed).map(|binding| binding.action.as_str()) {
                Some("pane.find_next") => self.find_step(true),
                Some("pane.find_previous") => self.find_step(false),
                Some("pane.find") => return iced::widget::operation::focus(FIND_FIELD),
                _ => {}
            },
        }
        Task::none()
    }

    /// `--open find:QUERY[:next|:previous]`: a search made without the
    /// keyboard, in the focused pane, stepped on once or twice if asked.
    fn open_demo_find(&mut self, what: &str) -> Task<Message> {
        let mut parts = what.split(':');
        let query = parts.next().unwrap_or_default().to_owned();
        let Some(block_id) = self.focused_block().map(str::to_owned) else { return Task::none() };
        let task = self.open_find(&block_id, Some(query));
        for step in parts {
            self.find_step(step != "previous");
        }
        task
    }

    /// The search bar over the panes: the prompt's shape, with the panel's
    /// shadow because nothing is waiting on an answer.
    fn find_view(&self) -> Option<Element<'_, Message>> {
        let open = self.find.as_ref()?;
        let tokens = components::tokens();
        let marks = self.blocks.get(&open.block_id).and_then(|block| block.screen.search.as_ref());
        let (at, total) = marks.map_or((0, 0), |marks| (marks.current, marks.total));

        let readout = if open.typed.is_empty() {
            String::new()
        } else if total == 0 {
            "no matches".to_owned()
        } else {
            format!("{at} of {total}")
        };
        let field = components::bare_input("Search", &open.typed).on_input(Message::FindTyped).id(FIND_FIELD);
        // Hack's figures all share one width, so the count does not jiggle as
        // it changes; iced cannot ask a proportional face for tabular ones.
        let count = iced::widget::container(components::styled(readout, theme::KBD, theme::color(tokens.muted)))
            .width(Length::Fixed(80.0))
            .align_x(iced::alignment::Horizontal::Right);

        let mut name = self.block_label(&open.block_id).unwrap_or_else(|| "pane".to_owned());
        if name.chars().count() > 18 {
            name = format!("{}\u{2026}", name.chars().take(17).collect::<String>());
        }
        let row = iced::widget::row![field.width(Length::Fill), count]
            .spacing(theme::space::S2)
            .align_y(iced::Alignment::Center);
        let hints = [
            ("enter", "next".to_owned()),
            ("shift+enter", "prev".to_owned()),
            ("alt+c", if open.case_sensitive { "case on" } else { "case" }.to_owned()),
            ("esc", "close".to_owned()),
        ];
        let card = column![
            components::question_row(&format!("Find in {name}"), row.into()),
            components::footer(&hints),
        ];
        // Over the top right of the pane it searches, so what it is about is
        // plain, and the pane's left (where lines begin) stays in the clear.
        // Where the pane is not to be found it floats as the palette does.
        let width = FIND_WIDTH;
        let Some(rect) = self.pane_rect(&open.block_id) else {
            return Some(components::floating(components::dialog_sized(card, tokens.panel_shadow, width)));
        };
        let origin = self.panes_origin();
        let width = width.min((rect.width - 2.0 * theme::space::S2).max(0.0));
        let left = rect.width - width - theme::space::S2;
        let height = components::SEARCH_HEIGHT + components::FOOTER_HEIGHT;
        // The bar must not sit on what it is showing: with the current match
        // under the top corner, it goes to the bottom one instead.
        let below = marks.is_some_and(|marks| self.covers_current(marks, left, height));
        let y = if below {
            rect.y + rect.height - height - 2.0 * theme::space::S2
        } else {
            rect.y + theme::metrics::PANE_HEADER_HEIGHT + theme::space::S2
        };
        let at = Point::new(origin.x + rect.x + left, origin.y + y);
        Some(
            iced::widget::container(components::dialog_sized(card, tokens.panel_shadow, width))
                .padding(iced::Padding { top: at.y, left: at.x.max(0.0), ..iced::Padding::ZERO })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }

    /// Whether the bar, at the top of a pane with its left edge `left` from the
    /// pane's and `height` tall, would sit on the current match.
    fn covers_current(&self, marks: &terminal::SearchMarks, left: f32, height: f32) -> bool {
        let (cell_w, cell_h) = self.cell();
        let cols = marks.cols.max(1);
        let Some(first) = marks.cells.iter().position(|mark| *mark == terminal::MARK_CURRENT) else {
            return false;
        };
        // Cells run from the row above the view, so the first row is 1 down.
        let start = first / cols * cols;
        let last = (start..start + cols).rev().find(|at| marks.cells[*at] == terminal::MARK_CURRENT).unwrap_or(first) - start;
        let top = (first / cols) as f32 * cell_h - cell_h;
        let reaches = (last as f32 + 1.0) * cell_w > left - theme::space::S2;
        reaches && top < theme::space::S2 + height && top + cell_h > theme::space::S2
    }

    /// Where a pane is, in the pane area's own coordinates.
    fn pane_rect(&self, block_id: &str) -> Option<iced::Rectangle> {
        self.view
            .as_deref()?
            .active_window()?
            .panes()
            .into_iter()
            .find(|pane| pane.block_id == block_id)
            .map(|pane| panes::pane_rect(pane.rect, self.pane_area(), self.scale))
    }

    // --- selection ---------------------------------------------------------

    /// Runs `with` on a block's terminal and redraws what it shows.
    fn with_terminal<T>(&mut self, block_id: &str, with: impl FnOnce(&mut Terminal) -> T) -> Option<T> {
        let block = self.blocks.get_mut(block_id)?;
        let mut terminal = block.shared.terminal.lock().ok()?;
        let result = with(&mut terminal);
        let screen = terminal.screen();
        drop(terminal);
        block.screen = screen;
        Some(result)
    }

    /// Whether a block has something selected, which is what a Copy is for.
    fn has_selection(&self, block_id: &str) -> bool {
        self.blocks.get(block_id).is_some_and(|block| {
            block.shared.terminal.lock().is_ok_and(|terminal| terminal.has_selection())
        })
    }

    /// Whether a block is one of the shown session's own. Only the session
    /// being shown may touch the clipboard, as with a program's own copy.
    fn is_shown(&self, block_id: &str) -> bool {
        self.blocks.contains_key(block_id)
            && self.view.as_deref().is_some_and(|view| view.terminals().contains(&block_id))
    }

    /// Clears the selection of every block but this one: a click somewhere
    /// else is the end of a selection.
    fn clear_selections_except(&mut self, keep: Option<&str>) {
        let ids: Vec<String> = self.blocks.keys().filter(|id| Some(id.as_str()) != keep).cloned().collect();
        for id in ids {
            self.with_terminal(&id, |terminal| {
                if terminal.has_selection() {
                    terminal.clear_selection();
                }
            });
        }
    }

    /// What the pointer did to a block's selection.
    fn select(&mut self, block_id: &str, op: SelectOp) {
        match op {
            SelectOp::Start { kind, col, row, right } => {
                self.clear_selections_except(Some(block_id));
                self.with_terminal(block_id, |terminal| terminal.select_start(kind, col, row, right));
                self.drag = Some(Drag { block_id: block_id.to_owned(), col, right, overshoot: 0 });
            }
            SelectOp::Extend { col, row, right } => {
                self.clear_selections_except(Some(block_id));
                self.with_terminal(block_id, |terminal| terminal.select_to(col, row, right));
                self.drag = Some(Drag { block_id: block_id.to_owned(), col, right, overshoot: 0 });
            }
            SelectOp::Drag { col, row, right, overshoot } => {
                self.with_terminal(block_id, |terminal| terminal.select_to(col, row, right));
                self.drag = Some(Drag { block_id: block_id.to_owned(), col, right, overshoot });
            }
            SelectOp::End => {
                self.drag = None;
                // A press with no drag leaves nothing selected, and nothing
                // for a later write to compare against.
                self.with_terminal(block_id, |terminal| {
                    if !terminal.has_selection() {
                        terminal.clear_selection();
                    }
                });
            }
        }
    }

    /// While a drag is held past the top or bottom of the pane, the view
    /// scrolls toward the pointer, faster the further out it is.
    fn drag_tick(&mut self) {
        let Some(drag) = self.drag.clone().filter(|drag| drag.overshoot != 0) else { return };
        let lines = drag.overshoot.clamp(-5, 5);
        self.with_terminal(&drag.block_id, |terminal| {
            let offset = (terminal.display_offset() as i32 + lines).max(0) as usize;
            terminal.scroll_to(offset);
            // The pointer is past the edge, so the moving end is the cell
            // at that edge of what now shows.
            let row = if lines > 0 { 0 } else { terminal.size().1 as i32 - 1 };
            terminal.select_to(drag.col, row, drag.right);
        });
        self.scroll.remove(&drag.block_id);
    }

    /// Puts a pane's selection on the clipboard. With none it does nothing, so
    /// a copy key never costs the person what they had copied before.
    fn copy_selection(&mut self, block_id: &str) -> Task<Message> {
        if !self.is_shown(block_id) {
            return Task::none();
        }
        match self.with_terminal(block_id, |terminal| terminal.selection_text()).flatten() {
            Some(text) => iced::clipboard::write(text),
            None => Task::none(),
        }
    }

    fn select_all(&mut self, block_id: &str) {
        if self.is_shown(block_id) {
            self.clear_selections_except(Some(block_id));
            self.with_terminal(block_id, Terminal::select_all);
        }
    }

    /// Clears the focused pane's selection, if it has one. Whether it did is
    /// whether Escape was for this.
    fn clear_focused_selection(&mut self) -> bool {
        let Some(block_id) = self.focused_block().map(str::to_owned) else { return false };
        self.with_terminal(&block_id, |terminal| {
            let had = terminal.has_selection();
            terminal.clear_selection();
            had
        })
        .unwrap_or(false)
    }

    /// `--open drag:…`: what a drag would ask of the server, asked without the
    /// pointer, so the real window can be looked at once the view comes back.
    /// `drag:pane` (also the default) moves the first border to 30%,
    /// `drag:pane:0.7` to 70%, `drag:layer` moves the first floating layer
    /// 15% of the window to the right, and `drag:key` is one press of the
    /// keyboard step, to the right.
    fn open_demo_drag(&mut self, what: &str) {
        let (kind, argument) = what.split_once(':').unwrap_or((what, ""));
        let Some(window) = self.view.as_deref().and_then(|view| view.active_window()) else { return };
        let (borders, floats) = window.arrangement();
        let message = match kind {
            "layer" => floats.first().map(|float| Message::ResizeLayer {
                layer_id: float.layer_id.clone(),
                bounds: panes::moved_bounds(float.bounds, iced::Vector::new(0.15, 0.0), Size::new(1.0, 1.0)),
            }),
            "key" => Some(Message::Perform(Action::ResizePane(crate::actions::Direction::Right))),
            _ => borders.first().map(|border| Message::ResizePane {
                direction: border.direction,
                before: border.before_block.clone(),
                after: border.after_block.clone(),
                ratio: argument.parse().unwrap_or(0.3),
            }),
        };
        if let Some(message) = message {
            let _ = self.update(message);
        }
    }

    /// `--open select:…`: a selection made without the pointer, in the focused
    /// pane. `drag` (also the default), `word`, `line`, `all`, or `menu`,
    /// which is a drag with the pane's menu opened over it.
    fn open_demo_select(&mut self, kind: &str) {
        let Some(block_id) = self.focused_block().map(str::to_owned) else { return };
        self.with_terminal(&block_id, |terminal| match kind {
            "word" => terminal.select_start(SelectKind::Word, 6, 1, false),
            "line" => terminal.select_start(SelectKind::Line, 6, 1, false),
            "all" => terminal.select_all(),
            _ => {
                terminal.select_start(SelectKind::Simple, 4, 0, false);
                terminal.select_to(20, 2, true);
            }
        });
        if kind == "menu" {
            self.open_demo_menu("pane");
        }
    }

    /// `--open link:…`: the focused pane's first link, hovered (`hover`) and
    /// with the menu a right-click on it opens (`menu`). Nothing is clicked.
    fn open_demo_link(&mut self, kind: &str) {
        let Some(block_id) = self.focused_block().map(str::to_owned) else { return };
        self.staged_link_hover = matches!(kind, "hover" | "menu");
        if kind == "menu" {
            let uri = self.blocks.get(&block_id).and_then(|block| {
                let screen = &block.screen;
                (0..screen.rows as i32)
                    .flat_map(|row| (0..screen.cols).map(move |col| (col, row)))
                    .find_map(|(col, row)| screen.link_at(col, row))
                    .map(|(_, link)| link.uri.clone())
            });
            self.under = Some(Under { block_id, uri, text: Vec::new() });
            self.open_demo_menu("pane");
        }
    }

    // --- the right-click menu ---------------------------------------------

    /// What the menu says and does, and what a click on its scrim does.
    fn menu_msg(&mut self, message: menu::Msg) -> Task<Message> {
        match message {
            menu::Msg::Open { target, at } => self.open_menu(target, at, false),
            menu::Msg::Run(index) => return self.run_menu_item(index),
            menu::Msg::Close => self.menu = None,
            menu::Msg::Keep => {}
        }
        Task::none()
    }

    /// Opens the menu of `target` at `at`, replacing any open. `keyboard` puts
    /// the ring on its first item, as a key that opened it would have.
    fn open_menu(&mut self, target: Target, at: Point, keyboard: bool) {
        // Taken either way, so a link is never carried over to a later menu.
        // One a key opens has no pointer, so no link either.
        let under = self.under.take();
        // A question or a panel has the keyboard, and is above the menu.
        if self.prompt.is_some() || self.panel.is_some() {
            return;
        }
        let under = under.filter(|under| {
            !keyboard && matches!(&target, Target::Pane(id) if *id == under.block_id)
        });
        let Some(mut menu) = self.menu_for(target.clone(), at, under.as_ref()).filter(|menu| !menu.is_empty()) else {
            self.menu = None;
            return;
        };
        if keyboard {
            menu.step(true);
        }
        // What is clicked on is what the menu is about, and its paste and its
        // keys go to the focused pane.
        if let Target::Pane(id) | Target::PaneHeader(id) = &target
            && self.focused_block() != Some(id.as_str())
        {
            self.send(Command::FocusBlock(id.clone()));
        }
        self.menu = Some(menu);
    }

    /// Runs the item at this row and closes the menu. A disabled item does
    /// neither.
    fn run_menu_item(&mut self, index: usize) -> Task<Message> {
        let Some(item) = self.menu.as_ref().and_then(|menu| menu.item(index)).filter(|item| item.enabled)
        else {
            return Task::none();
        };
        let run = item.run.clone();
        let by_key = self.menu.as_ref().is_some_and(|menu| menu.selected == Some(index));
        self.menu = None;
        let task = self.update(run);
        // An item that opens another menu leaves the keyboard in it.
        if let Some(menu) = self.menu.as_mut().filter(|_| by_key) {
            menu.step(true);
        }
        task
    }

    /// Tells the person that something they asked for wasn't done.
    fn refuse(&mut self, what: &str, why: &str) {
        // Cleared first, so that one like it that was dismissed doesn't keep
        // this one out of the corner.
        self.notices.clear(&Cause::Refused);
        self.notices.post(Cause::Refused, notices::refused(what, why));
    }

    /// The pane under a point of the window, and the cell of it.
    fn pane_at(&self, at: Point) -> Option<(&crate::session::BlockInfo, (u32, u32))> {
        let window = self.view.as_deref()?.active_window()?;
        let origin = self.panes_origin();
        let at = Point::new(at.x - origin.x, at.y - origin.y);
        // The last drawn is on top.
        let (pane, rect) = window
            .panes()
            .into_iter()
            .rev()
            .map(|pane| (panes::pane_rect(pane.rect, self.pane_area(), self.scale), pane))
            .map(|(rect, pane)| (pane, rect))
            .find(|(_, rect)| rect.contains(at))?;
        let block = window.block(&pane.block_id)?;
        let within = at - (rect.position() + panes::grid_origin(pane.zoomed));
        let (cell_w, cell_h) = self.cell();
        let (cols, rows) =
            self.blocks.get(&pane.block_id).map_or((1, 1), |block| (block.screen.cols, block.screen.rows));
        let cell = |along: f32, size: f32, count: usize| {
            ((along / size).max(0.0) as usize).min(count.saturating_sub(1)) as u32
        };
        Some((block, (cell(within.x, cell_w, cols), cell(within.y, cell_h, rows))))
    }

    /// The pane that would take what is being dragged if it were let go of
    /// now. None while something lies over the panes.
    fn landing(&self) -> Option<(&crate::session::BlockInfo, (u32, u32))> {
        let carry = self.carry.as_ref()?;
        if self.menu.is_some() || self.panel.is_some() || self.prompt.is_some() || !self.connected {
            return None;
        }
        self.pane_at(carry.at)
            .filter(|(block, _)| block.availability.is_none() && carry.suits(&block.drop))
    }

    /// What was being dragged is let go of. Nothing happens where it isn't
    /// taken, as the pointer has been showing.
    fn land(&mut self) {
        let landing = self.landing().map(|(block, cell)| (block.block_id.clone(), block.host_id.clone(), cell));
        let Some(carry) = self.carry.take() else { return };
        let Some((block_id, host, at)) = landing else { return };
        let from = carry.from.as_ref().and_then(|from| {
            self.view.as_deref()?.active_window()?.block(from)?.host_id.clone()
        });
        self.send(Command::FocusBlock(block_id.clone()));
        self.send(Command::Drop { block_id, host, at, things: carry.things, from });
    }

    fn desktop_drag(&mut self, event: desktop_drag::Event) {
        let from_desktop = |at, things| Carry { from: None, things, at, released: false };
        match event {
            desktop_drag::Event::Moved => {
                // None once it has left or been let go of, which is told next.
                let Some(listener) = self.desktop_drags.clone() else { return };
                if let Some(at) = listener.position() {
                    self.carry = Some(from_desktop(at, Vec::new()));
                    listener.accept(self.landing().is_some());
                }
            }
            desktop_drag::Event::Left => {
                self.carry.take_if(|carry| carry.from.is_none());
            }
            desktop_drag::Event::Dropped { items, .. } if items.is_empty() => {
                self.carry = None;
                self.refuse("Nothing was dropped", "None of it is a file on this computer.");
            }
            desktop_drag::Event::Dropped { at, items } => {
                self.carry = Some(from_desktop(at, items.into_iter().map(Into::into).collect()));
                self.land();
            }
        }
    }

    /// The file or folder a menu asked for on a pane is about: where a link
    /// goes, what is selected, or the path that was clicked on.
    fn item_under(&self, under: &Under) -> Option<Item> {
        if let Some(uri) = &under.uri {
            return Item::at(paths::from_url(uri, &self.host)?);
        }
        let directory = self.info.get(&under.block_id).map(|info| info.path()).unwrap_or_default();
        let home = std::env::var("HOME").ok();
        let base = Base { directory: &directory, home: home.as_deref() };
        let selected = self.selected_text(&under.block_id).filter(|text| !text.contains('\n'));
        base.find(selected.as_deref().map(str::trim).into_iter().chain(under.text.iter().map(String::as_str)))
    }

    fn selected_text(&self, block_id: &str) -> Option<String> {
        self.blocks.get(block_id)?.shared.terminal.lock().ok()?.selection_text()
    }

    /// Opens the path typed into the field. The server says so when nothing is
    /// there.
    fn open_typed(&mut self, typed: &str, block_id: String) {
        if typed.is_empty() {
            return;
        }
        let directory = self.info.get(&block_id).map(|info| info.path()).unwrap_or_default();
        let home = std::env::var("HOME").ok();
        let base = Base { directory: &directory, home: home.as_deref() };
        let path = base.resolve(typed).unwrap_or_else(|| typed.into());
        let item = Item::at(path.clone()).unwrap_or(Item { path, directory: false });
        self.send(Command::OpenItem { item, beside: Some(block_id), with: None });
    }

    /// The items that open a file, for the menu of the pane it was found in.
    fn open_items(&self, block_id: &str, item: &Item, at: Point) -> Vec<menu::Item> {
        let open = Message::OpenItem { block_id: block_id.to_owned(), item: item.clone(), with: None };
        let mut items = vec![menu::Item::new("Open in new pane", open)];
        // With one kind of block to choose, the server chooses it anyway.
        if self.creators.openers(paths::guess_type(item)).len() > 1 {
            let target = Target::OpenWith { block_id: block_id.to_owned(), item: item.clone() };
            items.push(menu::Item::new("Open with\u{2026}", Message::Menu(menu::Msg::Open { target, at })));
        }
        items
    }

    /// The keys a menu answers to itself, which is all of them.
    fn menu_key(&mut self, key: &Key, modifiers: Modifiers) -> Task<Message> {
        let Some(menu) = &mut self.menu else { return Task::none() };
        match key {
            Key::Named(Named::Escape) => {
                self.menu = None;
                self.taken.push(key.clone());
            }
            Key::Named(Named::ArrowDown) => menu.step(true),
            Key::Named(Named::ArrowUp) => menu.step(false),
            Key::Named(Named::Home) => {
                menu.selected = None;
                menu.step(true);
            }
            Key::Named(Named::End) => {
                menu.selected = None;
                menu.step(false);
            }
            Key::Named(Named::Enter) => {
                if let Some(item) = menu.selected_item() {
                    let run = item.run.clone();
                    self.menu = None;
                    // The release is not the terminal's, and a held Return
                    // is not the field this opens.
                    self.taken.push(key.clone());
                    return self.update(run);
                }
            }
            Key::Character(typed) if !modifiers.control() && !modifiers.alt() && !modifiers.logo() => {
                menu.jump(typed.as_str());
            }
            _ => {}
        }
        Task::none()
    }

    /// Where a pane's own menu goes when a key asked for it: just inside the
    /// pane's grid.
    fn pane_corner(&self, block_id: &str) -> Point {
        let origin = self.panes_origin();
        let rect = self
            .view
            .as_deref()
            .and_then(|view| view.active_window())
            .and_then(|window| window.panes().into_iter().find(|pane| pane.block_id == block_id))
            .map(|pane| panes::pane_rect(pane.rect, self.pane_area(), self.scale));
        let rect = rect.unwrap_or_default();
        Point::new(
            origin.x + rect.x + 3.0 * theme::space::S2,
            origin.y + rect.y + theme::metrics::PANE_HEADER_HEIGHT + theme::space::S2,
        )
    }

    /// What a menu on `target` offers right now.
    ///
    /// Every item is an action the client has, with the keys the keymap gives
    /// it. The rest of the design's items need things that do not exist yet
    /// (paths, reordering, closing another session) and
    /// are left out rather than drawn dead.
    ///
    /// `under` is what the pointer was on when a pane's menu was asked for by
    /// it. A link or a path adds its own group above the pane's, and a caption
    /// that spells out where the link really goes, or the whole path.
    fn menu_for(&self, target: Target, at: Point, under: Option<&Under>) -> Option<Menu> {
        let link = under.and_then(|under| under.uri.as_deref());
        let file = under.and_then(|under| self.item_under(under));
        let keymap = self.keys.keymap();
        let item = |label: &str, action: &str, run: Message| {
            let keys = keymap.chips_for(action, None).into_iter().next().unwrap_or_default();
            menu::Item::new(label, run).keys(keys)
        };
        let groups = match &target {
            Target::Pane(id) | Target::PaneHeader(id) => {
                let window = self.view.as_deref()?.active_window()?;
                window.panes().iter().find(|pane| pane.block_id == *id)?;
                let on = |action: Action| Message::PaneAction { block_id: id.clone(), action };
                let mut layout = vec![
                    item("Split right", "pane.split.right", on(Action::Split(Direction::Right))),
                    item("Split down", "pane.split.down", on(Action::Split(Direction::Down))),
                    item("Zoom pane", "pane.zoom", on(Action::ZoomPane)),
                ];
                // A floating pane docks and a tiled one floats, unless it is
                // the last of the layout: the server has no way to put a pane
                // back into a layout that has emptied.
                match window.layer_of(id) {
                    Some(layer) if layer.kind == LayerKind::Floating => {
                        layout.push(item("Dock pane", "pane.dock", on(Action::DockPane)));
                        // Not on the last pane showing, which the server
                        // would refuse to hide.
                        if window.can_minimize(&layer.layer_id) {
                            layout.push(item(
                                "Minimize pane",
                                "pane.minimize_floating",
                                on(Action::MinimizeFloating),
                            ));
                        }
                    }
                    Some(layer) if layer.blocks.len() > 1 => {
                        layout.push(item("Float pane", "pane.float", on(Action::FloatPane)));
                    }
                    _ => {}
                }
                layout.push(item("New floating pane", "pane.new_floating", on(Action::NewFloatingPane)));
                let find = vec![item("Find\u{2026}", "pane.find", Message::FindIn(id.clone()))];
                let close = vec![item("Close pane", "pane.close", on(Action::ClosePane)).danger()];
                match target {
                    Target::Pane(_) => vec![
                        // The link under the pointer, above the pane's own.
                        // Open is there but dead for a target that is not
                        // safe to hand to the desktop; Copy always works.
                        {
                            let mut first =
                                file.as_ref().map_or_else(Vec::new, |item| self.open_items(id, item, at));
                            if let Some(url) = link {
                                let open = menu::Item::new("Open link", Message::OpenLink(url.to_owned()));
                                first.push(if crate::link::check(url).is_ok() { open } else { open.disabled() });
                                first.push(menu::Item::new("Copy link", Message::CopyText(url.to_owned())));
                            } else if let Some(item) = &file {
                                let path = item.path.to_string_lossy().into_owned();
                                first.push(menu::Item::new("Copy path", Message::CopyText(path)));
                            }
                            first
                        },
                        // Copy has something to copy only while something is
                        // selected. Select all is always there.
                        {
                            let mut first = Vec::new();
                            if self.has_selection(id) {
                                first.push(item("Copy", "pane.copy", Message::CopyFrom(id.clone())));
                            }
                            first.push(item("Paste", "pane.paste", Message::Perform(Action::Paste)));
                            first.push(item("Select all", "pane.select_all", Message::SelectAllIn(id.clone())));
                            first
                        },
                        layout,
                        find,
                        close,
                    ],
                    _ => vec![layout, find, close],
                }
            }
            Target::OpenWith { block_id, item } => {
                let openers = self.creators.openers(paths::guess_type(item));
                let items = openers.into_iter().map(|flavor| {
                    let open = Message::OpenItem {
                        block_id: block_id.clone(),
                        item: item.clone(),
                        with: Some(flavor.flavor.clone()),
                    };
                    menu::Item::new(flavor.title(), open)
                });
                let menu = Menu::new(target.clone(), at, vec![items.collect()]);
                return Some(menu.caption(crate::link::display(&item.path.to_string_lossy(), 300)));
            }
            Target::Session(id) => {
                self.sessions.iter().find(|session| session.session_id == *id)?;
                vec![vec![
                    item("New tab", "client.tab.new", Message::NewTabIn(id.clone())),
                    item("Rename\u{2026}", "session.rename", Message::RenameSessionOf(id.clone())),
                ]]
            }
            Target::Window { session_id, window_id } => {
                let shown = *session_id == self.current_session
                    && self.views.get(session_id)?.active_window_id.as_deref() == Some(window_id.as_str());
                let focus = if shown {
                    Vec::new()
                } else {
                    vec![item(
                        "Focus",
                        "",
                        Message::FocusWindowIn {
                            session_id: session_id.clone(),
                            window_id: window_id.clone(),
                        },
                    )]
                };
                // Closing acts on the window being shown, so another window's
                // row has no Close until it is the one shown.
                let close = if shown {
                    vec![item("Close", "client.tab.close", Message::Perform(Action::CloseTab)).danger()]
                } else {
                    Vec::new()
                };
                vec![focus, close]
            }
            Target::Picker => {
                let groups = tabs::picker_items(&self.sessions, &self.current_session, &self.views, &self.info);
                return Some(Menu::new(target, at, groups).min_width(tabs::MENU_MIN_WIDTH));
            }
            Target::MoreTabs(ids) => tabs::more_items(ids, &self.current_session, &self.views, &self.info),
            // The design's Rename… is left out: panes have no names of
            // their own to give yet, as the pane header's menu has none.
            Target::Minimized(layer_id) => {
                let entries = self.shelf_entries();
                let entry = entries.iter().find(|entry| entry.layer_id == *layer_id)?;
                let on = |action: Action| Message::PaneAction { block_id: entry.block_id.clone(), action };
                vec![
                    vec![
                        item("Restore pane", "", Message::RestoreLayer(layer_id.clone())),
                        item("Dock pane", "pane.dock", on(Action::DockPane)),
                        item("Restore all panes", "", Message::RestoreAllLayers),
                    ],
                    vec![item("Close pane", "pane.close", on(Action::ClosePane)).danger()],
                ]
            }
            Target::MoreMinimized(ids) => shelf::more_items(&self.shelf_entries(), ids),
            Target::Notice(cause) => {
                let notice = self.notices.get(cause)?;
                let first: Vec<menu::Item> = notice
                    .content
                    .action
                    .iter()
                    .map(|(label, _)| {
                        menu::Item::new(label.clone(), Message::Notice(notices::Msg::Act(cause.clone())))
                    })
                    .collect();
                let mut rest = Vec::new();
                if notice.shown {
                    rest.push(menu::Item::new("Dismiss", Message::Notice(notices::Msg::Dismiss(cause.clone()))));
                }
                let said = [notice.title(), notice.content.detail.clone()];
                let said: Vec<&str> = said.iter().map(String::as_str).filter(|part| !part.is_empty()).collect();
                rest.push(menu::Item::new("Copy message", Message::CopyText(said.join("\n"))));
                vec![first, rest]
            }
        };
        let menu = Menu::new(target, at, groups);
        Some(match link {
            // What the text says need not be where it goes: this is where.
            Some(url) => menu.caption(match crate::link::check(url) {
                Ok(()) => crate::link::display(url, 300),
                Err(refused) => format!("{} ({refused})", crate::link::display(url, 300)),
            }),
            None => match file {
                Some(item) => menu.caption(crate::link::display(&item.path.to_string_lossy(), 300)),
                None => menu,
            },
        })
    }

    /// `--open menu:…`: a menu on the real window, where a screenshot can see
    /// it. The kinds are `pane`, `pane-edge` (at the bottom right, to see it
    /// flip), `header`, `session`, `picker` (the title bar's session menu),
    /// `rail` (the sidebar collapsed first),
    /// `window` and `notice`.
    fn open_demo_menu(&mut self, kind: &str) {
        let focused = self.focused_block().map(str::to_owned);
        let session = self.current_session.clone();
        let window = self
            .views
            .get(&session)
            .and_then(|view| view.active_window_id.clone())
            .unwrap_or_default();
        let (target, at) = match kind {
            "pane" => match focused {
                Some(id) => {
                    let at = self.pane_corner(&id);
                    (Target::Pane(id), at)
                }
                None => return,
            },
            "pane-edge" => match focused {
                Some(id) => (Target::Pane(id), Point::new(self.window.width - 24.0, self.window.height - 24.0)),
                None => return,
            },
            "header" => match focused {
                Some(id) => {
                    let at = self.pane_corner(&id);
                    (Target::PaneHeader(id), Point::new(at.x, at.y - 24.0))
                }
                None => return,
            },
            "session" => (Target::Session(session), Point::new(96.0, 76.0)),
            // The title bar's session picker, where clicking it puts its menu.
            "picker" => (Target::Picker, Point::new(tabs::PICKER_X, tabs::MENU_Y)),
            "rail" => {
                if self.sidebar_open {
                    let _ = self.act(Action::ToggleSidebar);
                }
                (Target::Session(session), Point::new(sidebar::RAIL_WIDTH - 8.0, 76.0))
            }
            "window" => (
                Target::Window { session_id: session, window_id: window },
                Point::new(96.0, 110.0),
            ),
            "notice" => match self.notices.corner().last() {
                Some(notice) => (
                    Target::Notice(notice.cause.clone()),
                    Point::new(self.window.width - 120.0, self.window.height - 200.0),
                ),
                None => return,
            },
            _ => return,
        };
        self.open_menu(target, at, false);
    }

    /// What a notice, the bell or the tray asked for.
    fn notice(&mut self, message: notices::Msg) {
        use notices::Msg;
        match message {
            Msg::Toggle(cause) => self.notices.toggle(&cause),
            Msg::Dismiss(cause) => self.notices.dismiss(&cause),
            // A done row has no corner to go back to: its title goes to the
            // pane, which is also what sees it.
            Msg::Restore(cause) => match self
                .notices
                .get(&cause)
                .filter(|notice| notice.is_done())
                .map(|notice| notice.block_id().map(str::to_owned))
            {
                Some(block_id) => {
                    if let Some(place) = block_id.and_then(|id| self.pane_place(&id)) {
                        self.go_to(&place);
                    }
                }
                None => self.notices.restore(&cause),
            },
            Msg::Act(cause) => {
                let action = self.notices.get(&cause).and_then(|notice| notice.content.action.clone());
                match action {
                    Some((_, notices::Do::RetryNow)) => self.send(Command::RetryNow),
                    // Seen: as far as this client goes, the cause is over.
                    Some((_, notices::Do::Acknowledge)) => {
                        self.notices.clear(&cause);
                    }
                    // The notice is not cleared here: focus has not moved yet,
                    // and a sync before it does would post it again. It clears
                    // when the view says the pane has focus.
                    Some((_, notices::Do::GoToPane(block_id))) => {
                        if let Some(place) = self.pane_place(&block_id) {
                            self.go_to(&place);
                        }
                    }
                    Some((_, notices::Do::Clear)) => {
                        self.notices.clear_done(&cause);
                    }
                    None => {}
                }
            }
            Msg::TrayToggle => {
                // A panel is closed rather than left open under the tray.
                self.panel = None;
                self.tray_open = !self.tray_open;
            }
            Msg::TrayClose => self.tray_open = false,
            Msg::TrayKeep => {}
        }
    }

    /// Moves a block's view of its scrollback.
    fn scroll(&mut self, block_id: &str, scroll: Scroll) {
        let (_, cell_h) = self.cell();
        let rows = self
            .blocks
            .get(block_id)
            .map(|block| block.screen.rows.max(1))
            .unwrap_or(1) as f32;

        match scroll {
            // Negative counts go back through the scrollback, which is the
            // direction `scroll_by` calls positive.
            Scroll::Lines(count) => self.scroll_by(block_id, -count * cell_h),
            Scroll::Pages(count) => self.scroll_by(block_id, -count * rows * cell_h),
            // These land on a whole line, so the sub-row offset goes.
            Scroll::Top => self.jump(block_id, |terminal| terminal.scroll_to(usize::MAX)),
            Scroll::Bottom => self.jump(block_id, Terminal::scroll_to_bottom),
            Scroll::Prompt { forward } => {
                self.jump(block_id, |terminal| terminal.scroll_to_prompt(forward));
            }
        }
    }

    /// Moves a block's view by whole lines, and redraws what it shows.
    fn jump(&mut self, block_id: &str, moved: impl FnOnce(&mut Terminal)) {
        let Some(block) = self.blocks.get_mut(block_id) else { return };
        let Ok(mut terminal) = block.shared.terminal.lock() else { return };
        moved(&mut terminal);
        let screen = terminal.screen();
        drop(terminal);
        block.screen = screen;
        self.scroll.remove(block_id);
    }

    pub fn view(&self) -> Element<'_, Message> {
        let panes = Panes {
            view: self.view.as_deref(),
            blocks: &self.blocks,
            info: &self.info,
            scroll: &self.scroll,
            hover: self.hover.as_deref(),
            client: self.client_id.as_deref(),
            labels: &self.client_labels,
            status: &self.status,
            scale: self.scale,
            cell: self.cell(),
            staged_link_hover: self.staged_link_hover,
            debug_overlays: self.debug_overlays,
            server_newer: self.server_newer,
            landing: self.landing().map(|(block, _)| block.block_id.as_str()),
            nothing_lifted: self.nothing_lifted,
            area: self.pane_area(),
            touch: self.touch,
        };
        // The window ground shows through the 8px round the panes (right and
        // bottom; the sidebar's own padding is the left) and between them.
        // It is the translucent `window_ground` over the compositor's blur;
        // with the system frame the window is opaque, so `chrome`, the
        // stand-in, takes its place. Panes stay opaque either way.
        let integrated = !self.system_chrome;
        let theme = crate::theme::Theme::dark();
        let ground = if integrated { theme.window_ground_color() } else { theme.chrome_color() };
        let corner = if integrated { crate::theme::metrics::RADIUS_PANE } else { 0.0 };
        let gap = crate::theme::space::S2;
        let palette_key = self.palette_key();
        let has_notices = self.notices.lit();
        fn on_ground(content: Element<'_, Message>, ground: iced::Color, corner: f32) -> Element<'_, Message> {
            iced::widget::container(content)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| iced::widget::container::Style {
                    background: Some(iced::Background::Color(ground)),
                    border: iced::Border { radius: corner.into(), ..Default::default() },
                    ..Default::default()
                })
                .into()
        }
        let fill = |content| on_ground(content, ground, corner);

        // The default: sessions and tabs in the title bar, the panes under it
        // with the gap on every side but the top.
        if !self.vertical_tabs {
            let open = self.menu.as_ref().map(|menu| &menu.target);
            let bar = tabs::Bar {
                sessions: &self.sessions,
                current: &self.current_session,
                views: &self.views,
                info: &self.info,
                host: &self.host,
                clients: self.client_labels.len(),
                connected: self.connected,
                status: &self.status,
                width: self.window.width,
                integrated,
                palette_key: palette_key.clone(),
                has_notices,
                hover: self.tab_hover.as_deref(),
                picker_open: matches!(open, Some(Target::Picker)),
                more_open: matches!(open, Some(Target::MoreTabs(_))),
            };
            let panes = iced::widget::container(self.with_shelf(panes.view()))
                .width(Length::Fill)
                .height(Length::Fill)
                .padding(iced::Padding { top: 0.0, right: gap, bottom: gap, left: gap });
            let window = fill(column![bar.view(), panes].into());
            return self.overlay(window, integrated);
        }

        let main = column![
            sidebar::control_strip(palette_key.as_deref(), integrated, has_notices),
            // Under the panes only, never the sidebar.
            self.with_shelf(panes.view()),
        ]
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(iced::Padding { top: 0.0, right: gap, bottom: gap, left: 0.0 });

        let side = Side {
            sessions: &self.sessions,
            current: &self.current_session,
            views: &self.views,
            info: &self.info,
            folded: &self.folded,
            host: &self.host,
            clients: self.client_labels.len(),
            connected: self.connected,
            status: &self.status,
            fly: if self.sidebar_open {
                None
            } else {
                self.rail_hover.as_deref().or(self.fly_hover.as_deref())
            },
            draggable: integrated,
        };
        let sidebar = if self.sidebar_open { side.expanded() } else { side.rail() };

        let window = fill(row![sidebar, main].into());
        // Collapsed, hovering a session floats its windows over the panes
        // without moving them.
        let screen: Element<'_, Message> = match side.fly() {
            Some(fly) => iced::widget::stack![window, fly].into(),
            None => window,
        };
        self.overlay(screen, integrated)
    }

    /// The pane area, with the shelf under it `pane-gap` below when anything
    /// is minimized: the panes keep the rest, as [`Self::pane_area`] says.
    fn with_shelf<'a>(&'a self, panes: Element<'a, Message>) -> Element<'a, Message> {
        match self.shelf_view() {
            Some(shelf) => column![panes, shelf]
                .spacing(crate::theme::metrics::PANE_GAP)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            None => panes,
        }
    }

    /// Everything that lies over the window in either tab layout, back to
    /// front: the resize edges, notices, the tray, the menu, then a question
    /// or a panel.
    fn overlay<'a>(&'a self, screen: Element<'a, Message>, integrated: bool) -> Element<'a, Message> {
        // Frameless means the resize edges are ours too.
        let screen: Element<'_, Message> = if integrated {
            iced::widget::stack![screen, resize_edges()].into()
        } else {
            screen
        };

        // Always there, empty or not: a layer that came and went would have
        // every widget under it start afresh, and the grid a drag started in
        // forget that the button is held.
        let carried = self.carried_view().unwrap_or_else(|| iced::widget::Space::new().into());
        let screen: Element<'_, Message> = iced::widget::stack![screen, carried].into();

        // Notices float in the corner over the panes, and the tray drops from
        // the bell over those. Both lie under a question or a panel.
        let screen: Element<'_, Message> = match notices::corner(&self.notices, if self.shelf_shows() { shelf::TAKES } else { 0.0 }) {
            Some(corner) => iced::widget::stack![screen, corner].into(),
            None => screen,
        };
        let screen: Element<'_, Message> = if self.tray_open {
            iced::widget::stack![screen, notices::tray(&self.notices, self.bar_height())].into()
        } else {
            screen
        };

        // The menu is over the notices and the tray, and under a question or
        // a panel, which have the keyboard.
        let screen: Element<'_, Message> = match &self.menu {
            Some(open) => iced::widget::stack![screen, menu::view(open, self.touch)].into(),
            None => screen,
        };

        // A question from a Lua action sits over the panes until it is
        // answered: the keyboard is already its while it is open, so it had
        // better be the thing on screen. A panel sits there the same way, and
        // a question beats a panel, because something is waiting on it.
        let screen: Element<'_, Message> = match self.find_view() {
            Some(bar) => iced::widget::stack![screen, bar].into(),
            None => screen,
        };
        if let Some(asking) = self.prompt_view() {
            return iced::widget::stack![screen, asking].into();
        }
        match self.panel_view() {
            Some(panel) => iced::widget::stack![screen, panel].into(),
            None => screen,
        }
    }

    /// What was dragged out of a pane, by the pointer, which shows whether it
    /// can be let go of there. The desktop draws its own.
    fn carried_view(&self) -> Option<Element<'_, Message>> {
        let carry = self.carry.as_ref().filter(|carry| carry.from.is_some())?;
        let label = components::muted(carry.label()?).wrapping(iced::widget::text::Wrapping::None);
        let tokens = components::tokens();
        let chip = iced::widget::container(label)
            .padding(iced::Padding::from([theme::space::S1, theme::space::S2]))
            .max_width(320.0)
            .clip(true)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(components::rgb(tokens.term_bg))),
                border: iced::Border {
                    color: components::rgb(tokens.line),
                    width: 1.0,
                    radius: theme::metrics::RADIUS_PANE.into(),
                },
                ..Default::default()
            });
        // A finger covers what is under it, so there the name goes above.
        let beside = if self.touch {
            Point::new((carry.at.x - 24.0).max(0.0), (carry.at.y - 72.0).max(0.0))
        } else {
            Point::new(carry.at.x + 12.0, carry.at.y + 16.0)
        };
        let interaction = match self.landing() {
            Some(_) => iced::mouse::Interaction::Copy,
            None => iced::mouse::Interaction::NoDrop,
        };
        Some(
            iced::widget::mouse_area(
                iced::widget::container(iced::widget::pin(chip).position(beside))
                    .width(Length::Fill)
                    .height(Length::Fill),
            )
            .interaction(interaction)
            .into(),
        )
    }

    /// Whichever panel is open, over the panes.
    fn panel_view(&self) -> Option<Element<'_, Message>> {
        match self.panel.as_ref()? {
            Panel::Palette { query, selected } => {
                Some(over_panes(self.palette_card(query, *selected)))
            }
            Panel::Settings { probe } => {
                Some(over_panes(self.settings_card(probe.as_ref())))
            }
            Panel::Rename { typed } => Some(over_panes(rename_card(typed))),
            Panel::OpenFile { typed, block_id } => {
                let directory = self.info.get(block_id).map(|info| info.path()).unwrap_or_default();
                Some(over_panes(open_file_card(typed, &directory)))
            }
        }
    }

    /// The command palette: what has been typed, and what it matches.
    fn palette_card(&self, query: &str, selected: usize) -> Element<'_, Message> {
        let tokens = components::tokens();
        let matches = self.matcher.rows();
        // No `on_submit`: Return reaches this field and the key listener
        // both, and the key handler is the one that runs the entry (see
        // `submit_palette`). The field's message is handled first, so with
        // both, the palette would close on it and the listener's Return would
        // then go on to the terminal, or to whatever the entry opened.
        let field = components::bare_input("Search actions, sessions and panes\u{2026}", query)
            .on_input(Message::PaletteTyped)
            .id(PALETTE_FIELD);

        let mut rows = column![];
        // Only once the answer is in: an empty list before it would flash
        // "nothing matches" at every keystroke.
        if matches.is_empty() && self.matcher.is_current() {
            rows = rows.push(
                iced::widget::container(components::muted("nothing matches"))
                    .padding(iced::Padding::from([theme::space::S2, theme::space::S3])),
            );
        }
        for (index, row) in matches.iter().enumerate() {
            rows = rows.push(self.palette_row(row, index == selected));
        }

        components::dialog(
            column![
                components::bottom_bordered(field.into()),
                iced::widget::container(components::scroll(components::list(rows)).id(PALETTE_LIST))
                    .max_height(PALETTE_HEIGHT),
            ],
            // The design system specifies `accent-shadow` for the command
            // palette, as it does for a prompt: both are asked of the
            // person, not panels they opened to look at.
            tokens.accent_shadow,
        )
    }

    /// One row of the palette, from what the matcher found and what the
    /// client knows of the thing now.
    ///
    /// The place a session, window or pane is in, and the status it shows,
    /// are read from the views here rather than frozen into the corpus: a
    /// window is renamed, a program starts working, and a row that said
    /// otherwise would be wrong until the next time the corpus was rebuilt.
    fn palette_row(&self, found: &matcher::Row, selected: bool) -> Element<'_, Message> {
        use components::RowKind;
        use palette::{Field, Place};
        let entry = &found.entry;
        let mut row = components::ListRow::new(
            components::Rows::Palette {
                kind: match entry.kind {
                    palette::Kind::Command => RowKind::Command,
                    palette::Kind::Session => RowKind::Session,
                    palette::Kind::Window => RowKind::Window,
                    palette::Kind::Pane => RowKind::Pane,
                },
            },
            entry.title.clone(),
            Message::PaletteRan(entry.id.clone()),
        );
        row.emphasis = ranges_of(&found.marks(Field::Title));
        row.selected = selected;
        match &entry.run {
            Run::Here(_) | Run::There(_) | Run::Make(_) => {
                row.label = entry.label();
                // The key that runs it, which is the other half of what a
                // palette is for: it teaches the shortcut while you use the
                // list.
                row.keys = entry.chips.first().cloned().unwrap_or_default();
            }
            Run::Focus(Place::Session { session_id }) => {
                row.label = components::place_session(
                    &self.host,
                    self.client_labels.len().max(usize::from(self.connected)),
                );
                if let Some(view) = self.views.get(session_id) {
                    row.status = sidebar::session_state(view, &self.info).unwrap_or(State::Idle);
                }
            }
            Run::Focus(Place::Window { session_id, window_id }) => {
                row.label = components::place_window(&self.session_name(session_id));
                if let Some(window) = self.views.get(session_id).and_then(|view| view.window(window_id)) {
                    row.status = sidebar::window_state(window, &self.info).unwrap_or(State::Idle);
                }
            }
            Run::Focus(Place::Pane { session_id, window_id, block_id }) => {
                let window = self
                    .views
                    .get(session_id)
                    .and_then(|view| view.window(window_id))
                    .map(|window| sidebar::window_name(window, &self.info))
                    .unwrap_or_default();
                row.label = components::place_pane(&self.session_name(session_id), &window);
                // Enter restores it, through the same focus as any pane.
                let minimized = self
                    .views
                    .get(session_id)
                    .and_then(|view| view.window(window_id))
                    .and_then(|window| window.layer_of(block_id))
                    .is_some_and(|layer| layer.is_minimized());
                if minimized {
                    row.label = format!("minimized \u{b7} {}", row.label);
                }
                row.sub = entry.directory.clone();
                row.sub_emphasis = ranges_of(&found.marks(Field::Directory));
                row.status = self
                    .info
                    .get(block_id)
                    .and_then(|info| panes::rolled_up(info))
                    .map_or(State::Idle, |(state, _)| state);
            }
        }
        row.view()
    }

    /// What a session is called, for the place a row lives in.
    fn session_name(&self, session_id: &str) -> String {
        self.sessions
            .iter()
            .find(|session| session.session_id == session_id)
            .map(SessionSummary::name)
            .unwrap_or_else(|| session_id.to_owned())
    }

    /// The settings panel: what this client is attached to, and what every key
    /// does.
    fn settings_card(&self, probe: Option<&Probed>) -> Element<'_, Message> {
        let tokens = components::tokens();
        let keymap = self.keys.keymap();
        let mut body = column![].spacing(theme::space::S2);

        body = body.push(heading("Connection"));
        let session = self
            .session_label()
            .unwrap_or_else(|| self.current_session.clone());
        for (name, value) in [
            ("Server", self.endpoint.clone()),
            (
                "Status",
                if self.connected {
                    "attached".to_owned()
                } else if self.status.is_empty() {
                    "not attached".to_owned()
                } else {
                    self.status.clone()
                },
            ),
            ("Session", session),
            (
                "Configuration file",
                if keymap.config.path.is_empty() {
                    "unknown".to_owned()
                } else if keymap.config.exists {
                    keymap.config.path.clone()
                } else {
                    format!("{} (not there yet)", keymap.config.path)
                },
            ),
        ] {
            body = body.push(field(name, value));
        }

        body = body.push(iced::widget::Space::new().height(Length::Fixed(theme::space::S2)));
        body = body.push(heading("Keyboard"));
        body = body.push(
            components::muted(
                "Shortcuts are on Super, which the server spells cmd and Rex for \
                 Mac puts on Command. A desktop binds Super chords itself and \
                 takes them before this client sees them; the keys below that \
                 don't use Super are the ones it can't take.",
            )
            .wrapping(iced::widget::text::Wrapping::Word),
        );

        // The probe: what the last key arrived as, and what the keymap says
        // about it. A chord that never appears here is one the desktop ate.
        let probed: Element<'_, Message> = match probe {
            Some(probed) => {
                // "Super+D \u{b7} cmd+d": the reading, then the spelling a
                // configuration file would use, as a chip.
                let mut seen = row![].spacing(theme::space::S2).align_y(iced::Alignment::Center);
                match probed.spelling.split_once(" \u{00b7} ") {
                    Some((read, written)) => {
                        seen = seen
                            .push(components::styled(read.to_owned(), theme::BODY, color(tokens.fg)))
                            .push(components::muted("\u{00b7}"))
                            .push(components::kbd(written.to_owned()));
                    }
                    None => {
                        seen = seen.push(components::styled(
                            probed.spelling.clone(),
                            theme::BODY,
                            color(tokens.fg),
                        ));
                    }
                }
                column![
                    seen,
                    components::muted(probed.outcome.clone())
                        .wrapping(iced::widget::text::Wrapping::Word),
                ]
                .spacing(theme::space::S1)
                .into()
            }
            None => components::muted(
                "Press any key to see what this client receives. Esc closes \
                 this panel.",
            )
            .wrapping(iced::widget::text::Wrapping::Word)
            .into(),
        };
        body = body.push(
            iced::widget::container(probed)
                .padding(theme::space::S2)
                .width(Length::Fill)
                .style(move |_| iced::widget::container::Style {
                    border: iced::Border {
                        color: color(tokens.line),
                        width: 1.0,
                        radius: theme::metrics::RADIUS_POP.into(),
                    },
                    ..Default::default()
                }),
        );

        for problem in &keymap.diagnostics {
            let state = if problem.severity == "error" { State::Error } else { State::Blocked };
            let mut line = format!("{}: {}", problem.severity, problem.message);
            if let Some(source) = &problem.source {
                line.push_str(&format!(" ({source})"));
            }
            body = body.push(
                components::styled(line, theme::SMALL, color_of(state))
                    .wrapping(iced::widget::text::Wrapping::Word),
            );
        }

        for section in self.shortcut_sections() {
            body = body.push(iced::widget::Space::new().height(Length::Fixed(theme::space::S2)));
            body = body.push(heading(&section.category));
            for Shortcut { chips, title, source, .. } in section.shortcuts {
                let mut line = row![
                    iced::widget::container(components::kbd_keys(&chips))
                        .width(Length::Fixed(170.0)),
                    components::styled(title, theme::BODY, color(tokens.fg)),
                ]
                .spacing(theme::space::S2)
                .align_y(iced::Alignment::Center);
                if !source.is_empty() {
                    line = line
                        .push(iced::widget::Space::new().width(Length::Fill))
                        .push(components::muted(source));
                }
                body = body.push(line);
            }
        }

        let header = components::bottom_bordered(
            row![
                components::styled("Settings", theme::HEADING, color(tokens.fg)),
                iced::widget::Space::new().width(Length::Fill),
                components::Button::secondary("Close")
                    .small()
                    .on_press(Message::PanelClosed),
            ]
            .align_y(iced::Alignment::Center)
            .into(),
        );
        components::dialog(
            column![
                header,
                components::scroll(iced::widget::container(body).padding(theme::space::S4).width(Length::Fill))
                    .height(Length::Fixed(SETTINGS_HEIGHT)),
            ],
            tokens.panel_shadow,
        )
    }

    /// Every binding the keymap resolved, grouped the way the palette groups
    /// actions, so that the panel reads as "what each key does" rather than as
    /// the order the server tries them in.
    ///
    /// A binding in a mode is left out, because this client enters no modes
    /// and the key would never run.
    fn shortcut_sections(&self) -> Vec<Section> {
        let mut sections: Vec<Section> = Vec::new();
        for binding in &self.keys.keymap().bindings {
            if binding.mode.is_some() {
                continue;
            }
            let shortcut = Shortcut {
                keys: keymap::describe_keys(&binding.keys),
                chips: keymap::chip_keys(&binding.keys),
                title: self.action_title(&binding.action, binding.args.as_ref()),
                source: binding.source.clone().unwrap_or_default(),
            };
            let category = self.action_category(&binding.action);
            match sections.iter_mut().find(|section| section.category == category) {
                Some(section) => section.shortcuts.push(shortcut),
                None => sections.push(Section { category, shortcuts: vec![shortcut] }),
            }
        }
        sections.sort_by(|one, two| {
            palette::category_rank(&one.category)
                .cmp(&palette::category_rank(&two.category))
                .then_with(|| one.category.cmp(&two.category))
        });
        for section in &mut sections {
            section
                .shortcuts
                .sort_by(|one, two| one.title.cmp(&two.title).then_with(|| one.keys.cmp(&two.keys)));
        }
        sections
    }

    /// The group an action belongs to, from whichever side of the keymap
    /// declared it.
    fn action_category(&self, name: &str) -> String {
        if let Some(declared) = crate::actions::catalogue()
            .into_iter()
            .find(|declared| declared.name == name)
        {
            return declared.category.to_owned();
        }
        if let Some(action) =
            self.keys.keymap().actions.iter().find(|action| action.name == name)
        {
            return if action.category.is_empty() {
                "Actions".to_owned()
            } else {
                action.category.clone()
            };
        }
        match name {
            "client.key.forward" => "Keys".to_owned(),
            _ => "Other".to_owned(),
        }
    }

    /// The question a Lua action asked, over the panes.
    ///
    /// The palette's shape with the prompt's shadow: one 44px row holding the
    /// question and the field, for a pick the choices below it, and a footer
    /// of key hints. There are no buttons: Enter answers and Esc cancels, and
    /// both are the key handler's, so the field has no `on_submit` to race it.
    fn prompt_view(&self) -> Option<Element<'_, Message>> {
        let open = self.prompt.as_ref()?;
        let prompt = &open.prompt;
        let tokens = components::tokens();

        let placeholder = if prompt.placeholder.is_empty() && prompt.kind == Kind::Pick {
            "Filter"
        } else {
            prompt.placeholder.as_str()
        };
        let field = components::bare_input(placeholder, &open.typed)
            .on_input(Message::PromptTyped)
            .id(PROMPT_FIELD);

        let mut card = column![components::question_row(&prompt.title, field.into())];

        if prompt.kind == Kind::Pick {
            let visible = prompt.visible(&open.typed);
            let mut rows = column![];
            if visible.is_empty() {
                rows = rows.push(
                    iced::widget::container(components::muted("nothing matches"))
                        .padding(iced::Padding::from([theme::space::S2, theme::space::S3])),
                );
            }
            for (index, item) in visible.iter().enumerate() {
                let (title, emphasis) = emphasis_of(&palette::highlight(item.label(), &open.typed));
                rows = rows.push(
                    components::ListRow {
                        emphasis,
                        label: item.subtitle.clone(),
                        detail: item.detail.clone(),
                        selected: index == open.cursor,
                        ..components::ListRow::new(
                            components::Rows::Pick { marked: open.picked.contains(&item.id) },
                            title,
                            Message::PromptPicked(item.id.clone()),
                        )
                    }
                    .view(),
                );
            }
            card = card.push(
                iced::widget::container(
                    components::scroll(components::list(rows)).id(PROMPT_LIST),
                )
                .max_height(PALETTE_HEIGHT),
            );
        }

        let mut hints = vec![("enter", prompt.confirm_label().to_lowercase())];
        if prompt.multiple {
            hints.insert(0, ("tab", "toggle".to_owned()));
        }
        hints.push(("esc", "cancel".to_owned()));
        card = card.push(components::footer(&hints));

        Some(components::floating(components::dialog(card, tokens.accent_shadow)))
    }

    /// What the palette button's tooltip says its key is: the first binding
    /// the keymap has for the palette, spelled as the settings panel spells
    /// one.
    pub fn palette_key(&self) -> Option<String> {
        self.keys
            .keymap()
            .bindings
            .iter()
            .find(|binding| binding.mode.is_none() && binding.action == "client.palette.toggle")
            .map(|binding| keymap::describe_keys(&binding.keys))
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let backend =
            Subscription::run_with((self.endpoint.clone(), self.requested.clone()), backend_stream)
                .map(Message::Backend);

        // Keys are listened for globally: the canvas has no focus of its own,
        // and every key belongs to the focused terminal.
        let events = iced::event::listen_with(|event, _status, window| match event {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                text,
                repeat,
                ..
            }) => Some(Message::KeyPressed {
                physical: physical_key,
                key,
                modifiers,
                text: text.map(|text| text.to_string()),
                repeat,
            }),
            iced::Event::Keyboard(iced::keyboard::Event::KeyReleased {
                key,
                physical_key,
                modifiers,
                ..
            }) => Some(Message::KeyReleased { physical: physical_key, key, modifiers }),
            iced::Event::Window(iced::window::Event::Rescaled(scale)) => {
                Some(Message::Rescaled(scale))
            }
            iced::Event::Window(iced::window::Event::Resized(size)) => {
                Some(Message::WindowResized(size))
            }
            iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::WindowUnfocused),
            _ => None,
        }
        // Each window's own: the popup's keys and size are not the main
        // window's.
        .map(|message| Message::InWindow(window, Box::new(message))));

        // A drag held past the pane's edge keeps scrolling while the pointer
        // is still, so it needs a clock; nothing else does.
        let dragging = self.drag.as_ref().is_some_and(|drag| drag.overshoot != 0);
        let tick = if dragging {
            iced::time::every(std::time::Duration::from_millis(50)).map(|_| Message::DragTick)
        } else {
            Subscription::none()
        };

        // The palette's matcher, on a thread of its own.
        let matching = Subscription::run(matcher::stream).map(Message::Matcher);

        // A close request is the last chance to write what has changed.
        let closing = Subscription::batch([
            iced::window::close_requests()
                .map(|window| Message::InWindow(window, Box::new(Message::CloseRequested))),
            iced::window::close_events().map(Message::WindowClosed),
        ]);

        // The panel icon, for as long as it is wanted: dropping the
        // subscription takes it off the bus.
        let panel = if self.panel_icon_wanted {
            Subscription::run(crate::panel::stream).map(Message::Panel)
        } else {
            Subscription::none()
        };

        // State that has changed is written on a slow clock, so that a crash
        // loses little and a burst of changes is one write. The clock only
        // runs while there is something to write.
        let saving = if self.state_dirty && self.writable_state_path().is_some() {
            iced::time::every(std::time::Duration::from_secs(30)).map(|_| Message::SaveState)
        } else {
            Subscription::none()
        };

        Subscription::batch([backend, events, tick, matching, closing, saving, panel])
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// The wheel over a pane.
    ///
    /// On the ordinary screen it moves this client's own view of the block's
    /// scrollback, which is local and never reaches the server. On the
    /// alternate screen there is no scrollback to show and the wheel belongs
    /// to the program, so it goes to the server as a `wheel` block event.
    /// A wheel turn over a pane.
    ///
    /// A program that holds the alternate screen, or asked for the mouse, is
    /// sent the turn; Shift keeps it for the scrollback where there is one.
    /// The server sends the program one report per event whatever its size,
    /// so the turn is counted out here in whole notches and sent as that
    /// many one-notch events. A notch of pixels is as far as one notch of a
    /// wheel scrolls the scrollback, so a trackpad moves a program and the
    /// scrollback at the same pace.
    fn wheel(&mut self, block_id: &str, delta: ScrollDelta, (x, y): (u32, u32), shift: bool) {
        let Some(block) = self.blocks.get(block_id) else { return };
        let screen = &block.screen;
        let to_program = screen.alt_screen || (screen.mouse_reporting && !shift);
        if !to_program {
            let rows = screen.rows.max(1);
            self.scroll_by(block_id, scroll_pixels(delta, rows, self.cell().1));
            return;
        }
        let cap = screen.rows.max(1) as i32;
        let cell_h = self.cell().1;
        let carry = self.wheel_carry.entry(block_id.to_owned()).or_default();
        let (across, down) = take_notches(carry, wheel_notches(delta, cell_h), cap);
        let one = |delta_x: f32, delta_y: f32| Command::Wheel {
            block_id: block_id.to_owned(),
            wheel: crate::proto::Wheel {
                delta_x,
                delta_y,
                delta_mode: DeltaMode::Line,
                x: Some(x),
                y: Some(y),
            },
        };
        let mut commands = Vec::new();
        for _ in 0..down.unsigned_abs() {
            commands.push(one(0.0, down.signum() as f32));
        }
        for _ in 0..across.unsigned_abs() {
            commands.push(one(across.signum() as f32, 0.0));
        }
        for command in commands {
            self.send(command);
        }
    }

    /// Moves a block's view `up_px` pixels back through its scrollback.
    ///
    /// The whole-line part goes to the grid and the remainder is kept here, so
    /// a trackpad's small deltas add up instead of being thrown away. The
    /// grid's own offset is the truth: output arriving while the view is
    /// scrolled back moves it to keep the same rows on screen.
    fn scroll_by(&mut self, block_id: &str, up_px: f32) {
        let (_, cell_h) = self.cell();
        let fraction = self.scroll.get(block_id).copied().unwrap_or(0.0);

        let Some(block) = self.blocks.get_mut(block_id) else { return };
        let Ok(mut terminal) = block.shared.terminal.lock() else { return };
        let from = terminal.display_offset() as f32 * cell_h + fraction;
        let to = (from + up_px).clamp(0.0, terminal.history() as f32 * cell_h);
        let lines = (to / cell_h).floor();
        terminal.scroll_to(lines as usize);
        let screen = terminal.screen();
        drop(terminal);
        block.screen = screen;

        let fraction = to - lines * cell_h;
        if fraction > 0.0 {
            self.scroll.insert(block_id.to_owned(), fraction);
        } else {
            self.scroll.remove(block_id);
        }
    }

    /// Puts a block's view back on the live screen, which is where typing
    /// belongs: a key typed while scrolled back answers a prompt you cannot
    /// see.
    fn scroll_to_bottom(&mut self, block_id: &str) {
        let Some(block) = self.blocks.get_mut(block_id) else { return };
        if block.screen.display_offset == 0 {
            return;
        }
        let Ok(mut terminal) = block.shared.terminal.lock() else { return };
        terminal.scroll_to_bottom();
        let screen = terminal.screen();
        drop(terminal);
        block.screen = screen;
        self.scroll.remove(block_id);
    }

    /// The block a key or a client action applies to.
    fn focused_block(&self) -> Option<&str> {
        self.view
            .as_deref()?
            .active_window()?
            .focused_block_id
            .as_deref()
    }

    /// The kind of block that has focus, as its creator's name.
    fn focused_type(&self) -> Option<&str> {
        let window = self.view.as_deref()?.active_window()?;
        window.block(window.focused_block_id.as_deref()?)?.creator_name.as_deref()
    }

    /// One cell, at this window's scale.
    fn cell(&self) -> (f32, f32) {
        crate::grid::cell_size_at(self.scale)
    }

    /// The area the panes are laid out in: the canvas less the window's own
    /// padding.
    fn pane_area(&self) -> Size {
        let pad = crate::theme::space::S2;
        let origin = self.panes_origin();
        let shelf = if self.shelf_shows() { shelf::TAKES } else { 0.0 };
        Size::new(
            (self.window.width - origin.x - pad).max(0.0),
            (self.window.height - origin.y - pad - shelf).max(0.0),
        )
    }

    /// The minimized layers of the window being shown, as the shelf lists
    /// them.
    fn shelf_entries(&self) -> Vec<shelf::Entry> {
        self.view
            .as_deref()
            .and_then(|view| view.active_window())
            .map(|window| shelf::entries(window, &self.info))
            .unwrap_or_default()
    }

    /// Whether the shelf is under the panes: only while the window being shown
    /// has something minimized. It never shows empty.
    fn shelf_shows(&self) -> bool {
        self.view
            .as_deref()
            .and_then(|view| view.active_window())
            .is_some_and(|window| window.minimized().any(|layer| !layer.blocks.is_empty()))
    }

    /// The shelf, when it shows, for the bottom of the pane column.
    fn shelf_view(&self) -> Option<Element<'_, Message>> {
        if !self.shelf_shows() {
            return None;
        }
        let area = self.pane_area();
        let origin = self.panes_origin();
        let top = origin.y + area.height + crate::theme::metrics::PANE_GAP;
        let more_open = matches!(self.menu.as_ref().map(|menu| &menu.target), Some(Target::MoreMinimized(_)));
        let row = shelf::Shelf {
            entries: self.shelf_entries(),
            width: area.width,
            origin: Point::new(origin.x, top),
            more_open,
        };
        Some(row.view())
    }

    /// Where the pane area starts in the window. With the tabs in the title
    /// bar it is under the bar and `pane-gap` in from the left; with them in
    /// the sidebar it is beside the sidebar, whose own padding is the gap, and
    /// under the control strip.
    fn panes_origin(&self) -> Point {
        if self.vertical_tabs {
            let side = if self.sidebar_open { sidebar::WIDTH } else { sidebar::RAIL_WIDTH };
            Point::new(side, sidebar::CONTROL_HEIGHT)
        } else {
            Point::new(crate::theme::space::S2, crate::theme::metrics::TITLEBAR_HEIGHT)
        }
    }

    /// How tall the row the bell is in: the title bar, or the control strip
    /// over the panes.
    fn bar_height(&self) -> f32 {
        self.panes_origin().y
    }

    /// Tells the server how big each visible pane is, as the blocks' owner.
    fn push_sizes(&mut self) {
        let Some(view) = self.view.clone() else { return };
        let Some(window) = view.active_window() else { return };
        if self.window.width <= 0.0 || self.window.height <= 0.0 {
            return;
        }
        let (cell_w, cell_h) = self.cell();
        let area = self.pane_area();

        for pane in window.panes() {
            // A pane whose grid isn't held is one the backend has stopped showing:
            // it announces the blocks that went and arrived before it sends the new
            // view, so after a session switch this view is still the old session's,
            // and the server has no such block in the session we are on now.
            if !self.blocks.contains_key(&pane.block_id) {
                continue;
            }
            // What the grid gets is the pane less its frame, header and inset,
            // and a program told anything bigger draws past its own edge.
            let rect = panes::pane_rect(pane.rect, area, self.scale);
            let Size { width, height } = panes::grid_area(rect, pane.zoomed);
            if width < cell_w || height < cell_h {
                continue;
            }
            let cols = (width / cell_w).floor().max(1.0) as u16;
            let rows = (height / cell_h).floor().max(1.0) as u16;

            if self.reported.get(&pane.block_id) == Some(&(cols, rows)) {
                continue;
            }
            self.reported.insert(pane.block_id.clone(), (cols, rows));
            self.send(Command::Resize {
                block_id: pane.block_id.clone(),
                cols,
                rows,
                cell_width_px: cell_w.round() as u32,
                cell_height_px: cell_h.round() as u32,
            });
        }
    }
}

/// The field for a file to open. `directory` is what a relative path starts
/// from, and is empty when nobody knows.
fn open_file_card<'a>(typed: &str, directory: &str) -> Element<'a, Message> {
    let tokens = components::tokens();
    // No `on_submit`, as for the rename field.
    let field = components::bare_input("Path", typed)
        .on_input(Message::OpenFileTyped)
        .id(OPEN_FILE_FIELD);
    let from = if directory.is_empty() {
        "A whole path, or one that starts with ~.".to_owned()
    } else {
        format!("A whole path, or one from {directory}.")
    };
    components::dialog(
        column![
            components::question_row("Open File", field.into()),
            iced::widget::container(
                components::muted(from).wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            )
            .padding(iced::Padding::from([theme::space::S2, theme::space::S4])),
            components::footer(&[("enter", "open".to_owned()), ("esc", "cancel".to_owned())]),
        ],
        tokens.panel_shadow,
    )
}

/// The rename field: the name so far, and what leaving it empty does.
///
/// The hint is always on screen rather than a placeholder, because the field
/// starts out holding the current name and a placeholder would never show.
fn rename_card(typed: &str) -> Element<'_, Message> {
    let tokens = components::tokens();
    // No `on_submit`: Return reaches this field and the key listener both,
    // and the key handler is the one that answers.
    let field = components::bare_input("Session name", typed)
        .on_input(Message::RenameTyped)
        .id(RENAME_FIELD);
    components::dialog(
        column![
            components::question_row("Rename Session", field.into()),
            iced::widget::container(
                components::muted("Leave it empty to go back to the name the server chose.")
                    .wrapping(iced::widget::text::Wrapping::Word),
            )
            .padding(iced::Padding::from([theme::space::S2, theme::space::S4])),
            components::footer(&[("enter", "rename".to_owned()), ("esc", "cancel".to_owned())]),
        ],
        tokens.panel_shadow,
    )
}

/// The runs of consecutive indices in `marks`, as the half-open character
/// ranges `components::ListRow` takes. `marks` is ascending, as
/// `matcher::Row::marks` gives it.
fn ranges_of(marks: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut ranges: Vec<std::ops::Range<usize>> = Vec::new();
    for &at in marks {
        match ranges.last_mut() {
            Some(last) if last.end == at => last.end += 1,
            _ => ranges.push(at..at + 1),
        }
    }
    ranges
}

/// A highlighted title as the plain text and the character ranges that
/// matched, which is the shape `components::ListRow` takes. The prompt's pick
/// list is the one place left that knows how `palette::highlight` reports a
/// match; the palette's own rows are marked from the matcher's hits.
fn emphasis_of(pieces: &[palette::Piece]) -> (String, Vec<std::ops::Range<usize>>) {
    let mut plain = String::new();
    let mut ranges = Vec::new();
    let mut at = 0;
    for piece in pieces {
        let length = piece.text.chars().count();
        if piece.matched {
            ranges.push(at..at + length);
        }
        plain.push_str(&piece.text);
        at += length;
    }
    (plain, ranges)
}

/// A panel, floating near the top of the window as the palette does.
fn over_panes(card: Element<'_, Message>) -> Element<'_, Message> {
    components::floating(card)
}

/// The name of a group of settings or shortcuts.
fn heading(name: &str) -> Element<'static, Message> {
    components::styled(name.to_owned(), theme::PANE_TITLE, color(components::tokens().fg)).into()
}

/// One named thing and its value, in the settings panel's left column.
fn field(name: &str, value: String) -> Element<'static, Message> {
    let tokens = components::tokens();
    row![
        iced::widget::container(components::muted(name.to_owned())).width(Length::Fixed(170.0)),
        components::styled(value, theme::BODY, color(tokens.fg))
            .wrapping(iced::widget::text::Wrapping::Word),
    ]
    .spacing(theme::space::S2)
    .align_y(iced::Alignment::Center)
    .into()
}

fn color_of(state: State) -> iced::Color {
    color(state_color(state))
}

/// How many rows one notch of a line-based wheel scrolls. What a mouse wheel
/// does everywhere else.
const ROWS_PER_NOTCH: f32 = 3.0;

/// How far back through the scrollback one wheel event reaches, in pixels.
/// Positive goes back in history, which is the direction iced reports as
/// positive too.
fn scroll_pixels(delta: ScrollDelta, rows: usize, cell_h: f32) -> f32 {
    match delta {
        ScrollDelta::Lines { y, .. } => y * ROWS_PER_NOTCH * cell_h,
        ScrollDelta::Pixels { y, .. } => {
            // A pixel delta is in the window's own pixels, and a page of
            // scrolling should never pass a screenful at once.
            y.clamp(-(rows as f32) * cell_h, rows as f32 * cell_h)
        }
    }
}

/// A wheel turn in notches, as Rex's `wheel` block event signs it: down
/// positive and right positive, the opposite of iced on both axes. A notch
/// of pixels is as far as a wheel's notch scrolls the scrollback.
fn wheel_notches(delta: ScrollDelta, cell_h: f32) -> (f32, f32) {
    match delta {
        ScrollDelta::Lines { x, y } => (-x, -y),
        ScrollDelta::Pixels { x, y } => {
            let notch = ROWS_PER_NOTCH * cell_h.max(1.0);
            (-x / notch, -y / notch)
        }
    }
}

/// Adds a turn to what was carried, and takes out the whole notches, at most
/// `cap` each way. A turn the other way drops what was carried first, so
/// half a notch left over going down never eats the start of going up.
fn take_notches(carry: &mut (f32, f32), (x, y): (f32, f32), cap: i32) -> (i32, i32) {
    let axis = |carried: &mut f32, add: f32| {
        if !add.is_finite() {
            return 0;
        }
        if add != 0.0 && carried.signum() != add.signum() {
            *carried = 0.0;
        }
        *carried += add;
        // A hair over, so a sum of small deltas that should land exactly on
        // a notch is not lost to rounding just short of it.
        let whole = (*carried + carried.signum() * 1e-4).trunc();
        *carried -= whole;
        (whole as i32).clamp(-cap, cap)
    };
    (axis(&mut carry.0, x), axis(&mut carry.1, y))
}

/// One cell in pixels. Public because a snapshot test has to know where a
/// cell lands before it can probe the pixels there.
pub fn cell_size() -> (f32, f32) {
    crate::grid::cell_size_at(1.0)
}

fn blank_screen() -> Screen {
    let palette = crate::terminal::Palette::default();
    Screen {
        cols: 0,
        rows: 0,
        cells: Vec::new(),
        cursor: None,
        cursor_shape: CursorShape::Block,
        foreground: palette.foreground,
        background: palette.background,
        display_offset: 0,
        history: 0,
        lead: Vec::new(),
        links: Vec::new(),
        alt_screen: false,
        mouse_reporting: false,
        mouse_motion: false,
        selection: None,
        search: None,
        pictures: Vec::new(),
    }
}


// A reference to a pair is forced: `run_with` takes `fn(&D) -> S`, and `D` is
// the endpoint with the session that was asked for.
fn backend_stream(
    (endpoint, session): &(String, Option<String>),
) -> std::pin::Pin<Box<dyn iced::futures::Stream<Item = backend::Event> + Send>> {
    let (endpoint, session) = (endpoint.clone(), session.clone());
    Box::pin(iced::stream::channel(64, move |output| {
        backend::run(endpoint, session, output)
    }))
}

/// Prints what the UI is about to draw, when `CHICXULUB_TRACE=1`.
///
/// A terminal that looks wrong on screen but right in the model is hard to
/// tell apart from one that is wrong in both, so this reports the grid the
/// renderer was handed.
fn trace_screen(block_id: &str, screen: &Screen) {
    if std::env::var("CHICXULUB_TRACE").as_deref() != Ok("1") {
        return;
    }
    let first = (0..screen.rows)
        .map(|row| screen.row_text(row))
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default();
    eprintln!(
        "trace {} {}x{} cursor={:?} shape={:?} offset={} fg={:?} bg={:?} first={:?}",
        &block_id[..block_id.len().min(14)],
        screen.cols,
        screen.rows,
        screen.cursor,
        screen.cursor_shape,
        screen.display_offset,
        screen.foreground,
        screen.background,
        first.trim_end(),
    );
}

/// What to call this machine: its own hostname, which is as much of a label
/// as a client of a unix socket has.
fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .ok()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .or_else(|| std::env::var("HOSTNAME").ok())
        .unwrap_or_else(|| "localhost".to_owned())
}

/// How thick the invisible resize edges are, and how far a corner reaches.
const EDGE: f32 = 6.0;
const CORNER: f32 = 12.0;

/// The window's settings. Integrated chrome (the default) asks for no
/// server-side decoration, a transparent surface, and blur behind it
/// (`org_kde_kwin_blur` through winit on KDE). `system_chrome` keeps KWin's
/// own frame on an opaque window.
///
/// No drop shadow: KWin draws none for an undecorated window. The future
/// option is `org_kde_kwin_shadow`, which would need raw wayland-client.
fn window_settings(system_chrome: bool) -> iced::window::Settings {
    iced::window::Settings {
        decorations: system_chrome,
        transparent: !system_chrome,
        blur: !system_chrome,
        icon: window_icon(),
        // Closing is ours to finish: state is written first, and with the
        // panel icon on the client goes on running without the window.
        exit_on_close_request: false,
        // The compositor matches the window to chicxulub.desktop by this id
        // (Wayland app_id, or the X11 WM class), which is what puts the icon
        // in the task switcher and attributes notifications.
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "chicxulub".to_string(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// The icon handed to the window itself. X11 uses it directly and a Wayland
/// compositor that ignores it falls back to the desktop entry; the 64px render
/// is large enough for any title bar without a resize.
fn window_icon() -> Option<iced::window::Icon> {
    const PNG: &[u8] = include_bytes!("../assets/icons/hicolor/64x64/apps/chicxulub.png");
    let mut reader = png::Decoder::new(std::io::Cursor::new(PNG)).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    // The asset is RGBA8; anything else would be a bad asset, and a missing
    // icon is better than a garbled one.
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    iced::window::icon::from_rgba(buf, info.width, info.height).ok()
}

/// Invisible strips round the window that start an interactive resize: four
/// edges and four corners, the corners reaching further than the edges are
/// thick so they are easy to hit.
fn resize_edges<'a>() -> Element<'a, Message> {
    use iced::mouse::Interaction as I;
    use iced::widget::{Space, mouse_area};
    use iced::window::Direction as D;
    let zone = |direction: D, width: Length, height: Length, cursor: I| -> Element<'a, Message> {
        mouse_area(Space::new().width(width).height(height))
            .on_press(Message::WindowResize(direction))
            .interaction(cursor)
            .into()
    };
    let (fill, e, c) = (Length::Fill, Length::Fixed(EDGE), Length::Fixed(CORNER));
    let top = iced::widget::row![
        zone(D::NorthWest, c, e, I::ResizingDiagonallyDown),
        zone(D::North, fill, e, I::ResizingVertically),
        zone(D::NorthEast, c, e, I::ResizingDiagonallyUp),
    ];
    let bottom = iced::widget::row![
        zone(D::SouthWest, c, e, I::ResizingDiagonallyUp),
        zone(D::South, fill, e, I::ResizingVertically),
        zone(D::SouthEast, c, e, I::ResizingDiagonallyDown),
    ];
    let middle = iced::widget::row![
        zone(D::West, e, fill, I::ResizingHorizontally),
        Space::new().width(fill).height(fill),
        zone(D::East, e, fill, I::ResizingHorizontally),
    ]
    .height(fill);
    column![top, middle, bottom].width(fill).height(fill).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toggle(app: &mut App) {
        let _ = app.update(Message::Notice(notices::Msg::TrayToggle));
    }

    fn asking() -> Asking {
        Asking {
            prompt: Arc::new(crate::prompt::Prompt {
                call_id: "c".to_owned(),
                action: "a".to_owned(),
                kind: crate::prompt::Kind::Input,
                title: "t".to_owned(),
                placeholder: String::new(),
                value: String::new(),
                confirm: String::new(),
                multiple: false,
                allow_other: false,
                items: Vec::new(),
                timeout_ms: 0,
            }),
            typed: String::new(),
            picked: Vec::new(),
            cursor: 0,
        }
    }

    /// A session that is not the one on screen, holding the given blocks.
    fn background_session(app: &mut App, blocks: &[&str]) {
        let layer_blocks: Vec<_> = blocks
            .iter()
            .map(|id| serde_json::json!({"block_id": id, "creator_name": "com.superlogical.terminal"}))
            .collect();
        let view: SessionView = serde_json::from_value(serde_json::json!({
            "session_id": "s2", "label": "servers", "revision": 1,
            "active_window_id": "w1",
            "windows": [{"window_id": "w1", "layers": [{
                "layer_id": "l1", "kind": "tiled",
                "bounds": [0.0, 0.0, 1.0, 1.0],
                "blocks": layer_blocks,
            }]}],
        }))
        .unwrap();
        app.views.insert("s2".to_owned(), Arc::new(view));
    }

    fn report(app: &mut App, block_id: &str, state: State) {
        let info = BlockInfo {
            status: vec![serde_json::from_value(serde_json::json!({"id": "", "state": state_name(state)})).unwrap()],
            ..BlockInfo::default()
        };
        let _ = app.update(Message::Backend(backend::Event::Info { block_id: block_id.to_owned(), info: Arc::new(info) }));
    }

    fn state_name(state: State) -> &'static str {
        match state {
            State::Blocked => "blocked",
            State::Working => "working",
            State::Done => "done",
            _ => "idle",
        }
    }

    fn toasts(app: &App) -> usize {
        app.notices.corner().count()
    }

    #[test]
    fn a_pane_already_blocked_when_first_seen_is_in_the_tray_without_a_toast() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1"]);
        report(&mut app, "b1", State::Blocked);
        assert_eq!(app.notices.len(), 1, "in the tray, so the bell is lit");
        assert_eq!(toasts(&app), 0);
    }

    #[test]
    fn a_done_pane_is_a_done_row_that_clear_done_takes_away() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1", "b2"]);
        report(&mut app, "b1", State::Working);
        report(&mut app, "b1", State::Done);
        report(&mut app, "b2", State::Blocked);
        assert_eq!(app.notices.done().count(), 1, "listed under Done");
        assert_eq!(toasts(&app), 0, "and never toasted");
        let _ = app.update(Message::Perform(Action::ClearDone));
        assert_eq!(app.notices.done().count(), 0);
        assert!(app.notices.lit(), "the blocked pane is still there");
        report(&mut app, "b1", State::Done);
        assert_eq!(app.notices.done().count(), 0, "cleared until it is done again");
    }

    #[test]
    fn a_pane_seen_calm_and_then_blocked_toasts() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1"]);
        report(&mut app, "b1", State::Working);
        report(&mut app, "b1", State::Blocked);
        assert_eq!(toasts(&app), 1);
    }

    #[test]
    fn a_dismissed_toast_is_not_announced_again_and_a_pane_that_clears_and_blocks_again_is() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1"]);
        report(&mut app, "b1", State::Working);
        report(&mut app, "b1", State::Blocked);
        let _ = app.update(Message::Notice(notices::Msg::Dismiss(Cause::Pane("b1".to_owned()))));
        report(&mut app, "b1", State::Blocked);
        let _ = app.update(Message::Backend(backend::Event::View(
            app.views.get("s2").unwrap().clone(),
        )));
        assert_eq!(toasts(&app), 0);
        assert_eq!(app.notices.len(), 1);
        report(&mut app, "b1", State::Working);
        assert!(app.notices.is_empty());
        report(&mut app, "b1", State::Blocked);
        assert_eq!(toasts(&app), 1, "it was seen calm in between");
    }

    #[test]
    fn a_session_arriving_late_with_a_blocked_pane_does_not_toast() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1", "b2"]);
        report(&mut app, "b1", State::Working);
        report(&mut app, "b2", State::Working);
        // Much later, another session's panes are fetched, one already blocked.
        let view: SessionView = serde_json::from_value(serde_json::json!({
            "session_id": "s3", "label": "late", "revision": 1,
            "windows": [{"window_id": "w9", "layers": [{
                "layer_id": "l9", "kind": "tiled",
                "bounds": [0.0, 0.0, 1.0, 1.0],
                "blocks": [{"block_id": "b3", "creator_name": "com.superlogical.terminal"}],
            }]}],
        }))
        .unwrap();
        let _ = app.update(Message::Backend(backend::Event::Outline(Arc::new(view))));
        report(&mut app, "b3", State::Blocked);
        assert_eq!(app.notices.len(), 1);
        assert_eq!(toasts(&app), 0);
    }

    #[test]
    fn a_blocks_calm_record_goes_when_the_block_does() {
        let mut app = App::new("unix:///none".to_owned());
        background_session(&mut app, &["b1"]);
        report(&mut app, "b1", State::Working);
        assert!(app.seen_calm.contains("b1"));
        app.info.clear();
        app.sync_pane_notices();
        assert!(app.seen_calm.is_empty());
    }

    #[test]
    fn an_empty_tray_opens_on_toggle_and_stays_open() {
        let mut app = App::new("unix:///none".to_owned());
        assert!(app.notices.is_empty());
        toggle(&mut app);
        assert!(app.tray_open, "the bell is always there, so it always answers");
        // Anything else that updates does not close it.
        let _ = app.update(Message::Notice(notices::Msg::TrayKeep));
        assert!(app.tray_open);
        toggle(&mut app);
        assert!(!app.tray_open);
    }

    #[test]
    fn a_panel_or_a_question_still_closes_the_tray() {
        let mut app = App::new("unix:///none".to_owned());
        toggle(&mut app);
        app.panel = Some(Panel::Settings { probe: None });
        let _ = app.update(Message::Notice(notices::Msg::TrayKeep));
        assert!(!app.tray_open);

        let mut app = App::new("unix:///none".to_owned());
        toggle(&mut app);
        app.prompt = Some(asking());
        let _ = app.update(Message::Notice(notices::Msg::TrayKeep));
        assert!(!app.tray_open);
    }

    #[test]
    fn opening_the_tray_closes_a_panel() {
        let mut app = App::new("unix:///none".to_owned());
        app.panel = Some(Panel::Settings { probe: None });
        toggle(&mut app);
        assert!(app.panel.is_none() && app.tray_open);
    }

    // -----------------------------------------------------------------------
    // The palette, with its matcher driven by hand
    // -----------------------------------------------------------------------

    /// An app with a matcher that answers only when told to, so a test can
    /// say what happens between a question and its answer, and a channel that
    /// keeps the commands the app sends.
    struct Rig {
        app: App,
        jobs: std::sync::mpsc::Receiver<matcher::Job>,
        worker: matcher::Worker,
        commands: mpsc::UnboundedReceiver<Command>,
    }

    impl Rig {
        fn new() -> Self {
            let mut app = App::new("unix:///none".to_owned());
            let (command_tx, commands) = mpsc::unbounded_channel();
            app.commands = Some(command_tx);
            let (jobs_tx, jobs) = std::sync::mpsc::channel();
            let _ = app.update(Message::Matcher(matcher::Event::Ready { jobs: jobs_tx }));
            Rig { app, jobs, worker: matcher::Worker::default(), commands }
        }

        /// Two sessions, `main` shown and `servers` read in the background.
        /// `b1` is in `main`'s window `w1`; `b2` is in `servers`' window `w2`;
        /// `b3` has no info yet.
        fn with_sessions() -> Self {
            let mut rig = Self::new();
            let view = |session: &str, label: &str, window: &str, blocks: &[&str]| -> SessionView {
                let blocks: Vec<_> = blocks
                    .iter()
                    .map(|id| serde_json::json!({"block_id": id, "creator_name": "com.superlogical.terminal"}))
                    .collect();
                serde_json::from_value(serde_json::json!({
                    "session_id": session, "label": label, "revision": 1,
                    "active_window_id": window,
                    "windows": [{"window_id": window, "label": "editing", "focused_block_id": blocks[0]["block_id"],
                        "layers": [{"layer_id": "l", "kind": "tiled",
                                    "bounds": [0.0, 0.0, 1.0, 1.0], "blocks": blocks}]}],
                }))
                .unwrap()
            };
            rig.send(Message::Backend(backend::Event::Sessions {
                sessions: vec![
                    SessionSummary { session_id: "s1".to_owned(), label: "main".to_owned() },
                    SessionSummary { session_id: "s2".to_owned(), label: "servers".to_owned() },
                ],
                current: "s1".to_owned(),
            }));
            rig.send(Message::Backend(backend::Event::View(Arc::new(view("s1", "main", "w1", &["b1", "b3"])))));
            rig.send(Message::Backend(backend::Event::Outline(Arc::new(view("s2", "servers", "w2", &["b2"])))));
            for (block, title, pwd) in [("b1", "cargo test", "file://h/home/dan/chicxulub"), ("b2", "", "/srv/www")] {
                let info = BlockInfo { title: title.to_owned(), pwd: pwd.to_owned(), ..BlockInfo::default() };
                rig.send(Message::Backend(backend::Event::Info { block_id: block.to_owned(), info: Arc::new(info) }));
            }
            rig.deliver();
            rig
        }

        fn send(&mut self, message: Message) {
            let _ = self.app.update(message);
        }

        /// The worker reads what it was sent and the app reads its answer.
        fn deliver(&mut self) {
            loop {
                while let Ok(job) = self.jobs.try_recv() {
                    self.worker.apply(job);
                }
                let Some(results) = self.worker.answer() else { break };
                let _ = self.app.update(Message::Matcher(matcher::Event::Matched(results)));
            }
        }

        fn open(&mut self) {
            self.send(Message::Perform(Action::TogglePalette));
            self.deliver();
        }

        fn type_in(&mut self, text: &str) {
            self.send(Message::PaletteTyped(text.to_owned()));
        }

        fn enter(&mut self) {
            self.send(Message::KeyPressed {
                physical: Physical::Code(iced::keyboard::key::Code::Enter),
                key: Key::Named(Named::Enter),
                modifiers: Modifiers::empty(),
                text: None,
                repeat: false,
            });
        }

        fn ids(&self) -> Vec<String> {
            self.app.matcher.rows().iter().map(|row| row.entry.id.clone()).collect()
        }

        fn sent(&mut self) -> Vec<Command> {
            let mut sent = Vec::new();
            while let Ok(command) = self.commands.try_recv() {
                sent.push(command);
            }
            sent
        }
    }

    #[test]
    fn the_corpus_holds_every_session_window_and_named_pane_beside_the_commands() {
        let mut rig = Rig::with_sessions();
        rig.open();
        let ids = rig.ids();
        for wanted in ["session/s1", "session/s2", "window/s1/w1", "window/s2/w2", "pane/b1", "pane/b2"] {
            assert!(ids.iter().any(|id| id == wanted), "{wanted} is not in {ids:?}");
        }
        assert!(ids.iter().any(|id| id == "pane.close"), "and the commands");
        // A terminal nothing is known about has nothing to be called yet.
        assert!(!ids.iter().any(|id| id == "pane/b3"));
        // Its info arriving puts it in, with no other event.
        let info = BlockInfo { title: "htop".to_owned(), ..BlockInfo::default() };
        rig.send(Message::Backend(backend::Event::Info { block_id: "b3".to_owned(), info: Arc::new(info) }));
        rig.deliver();
        assert!(rig.ids().iter().any(|id| id == "pane/b3"), "the palette fills in as info is read");
    }

    #[test]
    fn a_pane_is_found_by_its_directory_and_its_row_knows_its_title_and_place() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("chicxulub");
        rig.deliver();
        let rows = rig.app.matcher.rows();
        assert_eq!(rows[0].entry.id, "pane/b1");
        assert_eq!(rows[0].entry.title, "cargo test");
        assert_eq!(rows[0].entry.directory, "/home/dan/chicxulub");
        assert_eq!(rows[0].marks(palette::Field::Directory).len(), 9);
        // With no title set, a pane is called by its program, and here none is
        // known, so by what it is.
        rig.type_in("www");
        rig.deliver();
        assert_eq!(rig.app.matcher.rows()[0].entry.title, "Terminal");
    }

    #[test]
    fn enter_on_a_pane_in_another_session_selects_it_then_its_window_then_it() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("www");
        rig.deliver();
        rig.enter();
        assert_eq!(
            rig.sent(),
            vec![
                Command::SelectSession("s2".to_owned()),
                Command::FocusWindow("w2".to_owned()),
                Command::FocusBlock("b2".to_owned()),
            ]
        );
        assert!(rig.app.panel.is_none(), "and the palette closes");
    }

    #[test]
    fn return_runs_the_match_and_neither_its_press_nor_its_release_reaches_the_program() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("www");
        rig.deliver();
        rig.sent();
        rig.enter();
        rig.send(Message::KeyReleased {
            physical: Physical::Code(iced::keyboard::key::Code::Enter),
            key: Key::Named(Named::Enter),
            modifiers: Modifiers::empty(),
        });
        let sent = rig.sent();
        assert!(sent.contains(&Command::FocusBlock("b2".to_owned())), "the match runs: {sent:?}");
        assert!(
            !sent.iter().any(|command| matches!(command, Command::Key { .. })),
            "Return was the palette's, not the terminal's: {sent:?}"
        );
    }

    #[test]
    fn going_to_a_place_in_the_session_already_shown_does_not_select_it_again() {
        let mut rig = Rig::with_sessions();
        rig.app.go_to(&palette::Place::Pane {
            session_id: "s1".to_owned(),
            window_id: "w1".to_owned(),
            block_id: "b1".to_owned(),
        });
        assert_eq!(
            rig.sent(),
            vec![Command::FocusWindow("w1".to_owned()), Command::FocusBlock("b1".to_owned())]
        );
        rig.app.go_to(&palette::Place::Session { session_id: "s2".to_owned() });
        rig.app.go_to(&palette::Place::Window { session_id: "s2".to_owned(), window_id: "w2".to_owned() });
        assert_eq!(
            rig.sent(),
            vec![
                Command::SelectSession("s2".to_owned()),
                Command::SelectSession("s2".to_owned()),
                Command::FocusWindow("w2".to_owned()),
            ]
        );
    }

    #[test]
    fn a_notice_goes_to_its_pane_by_the_same_path() {
        let mut rig = Rig::with_sessions();
        let place = rig.app.pane_place("b2").expect("b2 is in a view");
        rig.app.go_to(&place);
        assert_eq!(
            rig.sent(),
            vec![
                Command::SelectSession("s2".to_owned()),
                Command::FocusWindow("w2".to_owned()),
                Command::FocusBlock("b2".to_owned()),
            ]
        );
    }

    #[test]
    fn an_answer_to_a_question_since_overtaken_is_never_shown() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("a");
        rig.type_in("ab");
        // Answers the way a slow worker could land them: the newer first, then
        // the older one on top of it.
        let late = matcher::Results { generation: rig.app.matcher.generation() - 1, rows: Vec::new() };
        rig.deliver();
        let shown = rig.ids();
        assert!(!shown.is_empty());
        let _ = rig.app.update(Message::Matcher(matcher::Event::Matched(late)));
        assert_eq!(rig.ids(), shown, "the older answer must not replace the newer");
    }

    #[test]
    fn return_before_the_answer_runs_the_answers_first_row_not_the_old_lists() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("close pane");
        // No answer yet: the list on screen is the empty query's.
        rig.enter();
        assert!(rig.sent().is_empty(), "nothing is run from a list the person has typed past");
        assert!(rig.app.panel.is_some());
        rig.deliver();
        assert_eq!(rig.sent(), vec![Command::Act(Action::ClosePane)]);
        assert!(rig.app.panel.is_none());
    }

    #[test]
    fn closing_the_palette_tells_the_matcher_however_it_closed() {
        let mut rig = Rig::with_sessions();
        rig.open();
        assert!(rig.app.matcher.is_open());
        rig.send(Message::PanelClosed);
        assert!(!rig.app.matcher.is_open());
        assert!(rig.app.matcher.rows().is_empty(), "so the next time starts from nothing");
        // And a corpus change while it is closed is not answered.
        rig.send(Message::Backend(backend::Event::Info {
            block_id: "b1".to_owned(),
            info: Arc::new(BlockInfo { title: "vim".to_owned(), ..BlockInfo::default() }),
        }));
        rig.deliver();
        assert!(rig.app.matcher.rows().is_empty());
    }

    #[test]
    fn what_was_run_and_where_focus_went_is_what_the_palette_opens_on() {
        let mut rig = Rig::with_sessions();
        rig.open();
        rig.type_in("close pane");
        rig.deliver();
        rig.enter();
        assert_eq!(rig.app.state.recent_actions, vec!["pane.close"]);
        assert!(rig.app.state_dirty);
        // The shown session's focused pane is a recent pane too.
        assert!(rig.app.state.recent_panes.contains(&"b1".to_owned()));

        rig.open();
        let ids = rig.ids();
        // Both lists take turns, newest first, so the two are at the top.
        let top: std::collections::HashSet<&str> = ids[..2].iter().map(String::as_str).collect();
        assert_eq!(top, ["pane.close", "pane/b1"].into());
    }

    #[test]
    fn recent_panes_that_are_gone_are_dropped_once_every_session_is_read() {
        let mut rig = Rig::new();
        rig.app.state.recent_panes = vec!["b2".to_owned(), "gone".to_owned(), "b1".to_owned()];
        let view = |session: &str, block: &str| -> Arc<SessionView> {
            Arc::new(
                serde_json::from_value(serde_json::json!({
                    "session_id": session, "label": session, "revision": 1, "active_window_id": "w",
                    "windows": [{"window_id": "w", "layers": [{"layer_id": "l", "kind": "tiled",
                        "bounds": [0.0, 0.0, 1.0, 1.0],
                        "blocks": [{"block_id": block, "creator_name": "com.superlogical.terminal"}]}]}],
                }))
                .unwrap(),
            )
        };
        rig.send(Message::Backend(backend::Event::Sessions {
            sessions: vec![
                SessionSummary { session_id: "s1".to_owned(), label: String::new() },
                SessionSummary { session_id: "s2".to_owned(), label: String::new() },
            ],
            current: "s1".to_owned(),
        }));
        rig.send(Message::Backend(backend::Event::View(view("s1", "b1"))));
        assert_eq!(
            rig.app.state.recent_panes,
            vec!["b2", "gone", "b1"],
            "s2 has not been read, so b2 may be in it and nothing is dropped yet"
        );
        rig.send(Message::Backend(backend::Event::Outline(view("s2", "b2"))));
        assert_eq!(rig.app.state.recent_panes, vec!["b2", "b1"], "silently, now that every session is known");
    }

    #[test]
    fn the_sidebar_and_recents_are_written_when_the_window_closes_and_read_back() {
        let dir = std::env::temp_dir().join(format!("chicxulub-ui-{}-closing", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("chicxulub").join("state.json");

        let location = |path: &std::path::Path, writable| Some(state::Location { path: path.to_owned(), writable });
        let mut app = App::new("unix:///none".to_owned()).with_state(location(&path, true), state::State::default());
        assert!(app.sidebar_open);
        let _ = app.update(Message::Perform(Action::ToggleSidebar));
        app.remember_action("pane.zoom");
        assert!(!path.exists(), "not written on every change");
        let _ = app.update(Message::CloseRequested);
        assert!(path.exists(), "written when the window is closed");

        let remembered = state::load(&path);
        assert!(remembered.sidebar_collapsed);
        assert_eq!(remembered.recent_actions, vec!["pane.zoom"]);
        let restarted = App::new("unix:///none".to_owned()).with_state(location(&path, true), remembered);
        assert!(!restarted.sidebar_open, "the sidebar comes back as it was left");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Tabs are in the title bar unless the person moved them to the sidebar,
    /// and that choice is kept; the panes start under whichever holds them.
    #[test]
    fn the_tab_layout_defaults_to_the_title_bar_and_is_remembered() {
        let dir = std::env::temp_dir().join(format!("chicxulub-ui-{}-tab-layout", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("chicxulub").join("state.json");
        let location = Some(state::Location { path: path.clone(), writable: true });

        let mut app = App::new("unix:///none".to_owned()).with_state(location.clone(), state::State::default());
        assert!(!app.vertical_tabs, "the title bar by default");
        assert_eq!(app.panes_origin(), Point::new(theme::space::S2, theme::metrics::TITLEBAR_HEIGHT));

        let _ = app.update(Message::Perform(Action::ToggleTabLayout));
        assert!(app.vertical_tabs);
        assert_eq!(app.panes_origin(), Point::new(sidebar::WIDTH, sidebar::CONTROL_HEIGHT));
        let _ = app.update(Message::CloseRequested);

        let remembered = state::load(&path);
        assert!(remembered.vertical_tabs);
        let restarted = App::new("unix:///none".to_owned()).with_state(location, remembered);
        assert!(restarted.vertical_tabs, "the sidebar comes back");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_app_told_not_to_persist_writes_nothing_and_makes_no_directory() {
        let dir = std::env::temp_dir().join(format!("chicxulub-ui-{}-no-persist", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("chicxulub").join("state.json");

        let location = |writable| Some(state::Location { path: path.clone(), writable });
        let mut app = App::new("unix:///none".to_owned()).with_state(location(false), state::State::default());
        let _ = app.update(Message::Perform(Action::ToggleSidebar));
        app.remember_action("pane.zoom");
        assert!(app.state_dirty, "the change is noticed, as in any run");
        assert_eq!(app.writable_state_path(), None, "so there is no clock to write it on either");
        let _ = app.update(Message::CloseRequested);
        assert!(!dir.exists(), "closing writes nothing and creates no directory");
        let _ = app.update(Message::SaveState);
        assert!(!dir.exists(), "nor does the timer");

        // And the same app, allowed to, does write: the test above is not
        // passing for want of a path.
        let mut app = app.with_state(location(true), state::State::default());
        app.remember_action("pane.close");
        let _ = app.update(Message::CloseRequested);
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_finished_screenshot_writes_state_at_once_when_it_may_and_nothing_when_it_may_not() {
        let dir = std::env::temp_dir().join(format!("chicxulub-ui-{}-captured", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("chicxulub").join("state.json");
        let location = |writable| Some(state::Location { path: path.clone(), writable });

        // No timer message is sent: the capture alone must be enough.
        let mut app = App::new("unix:///none".to_owned()).with_state(location(true), state::State::default());
        let _ = app.update(Message::Perform(Action::ToggleSidebar));
        app.remember_action("pane.zoom");
        assert!(!path.exists());
        let _ = app.update(Message::Captured);
        assert!(path.exists(), "written without waiting for the timer");
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&written).is_ok(), "whole, not half a file");
        let remembered = state::load(&path);
        assert!(remembered.sidebar_collapsed);
        assert_eq!(remembered.recent_actions, vec!["pane.zoom"]);
        let _ = std::fs::remove_dir_all(&dir);

        // The default for a screenshot with no --state.
        let mut app = App::new("unix:///none".to_owned()).with_state(location(false), state::State::default());
        let _ = app.update(Message::Perform(Action::ToggleSidebar));
        app.remember_action("pane.zoom");
        let _ = app.update(Message::Captured);
        assert!(!dir.exists(), "writes nothing and creates no directory");
    }

    #[test]
    fn an_app_with_no_state_path_never_writes() {
        let mut app = App::new("unix:///none".to_owned());
        let _ = app.update(Message::Perform(Action::ToggleSidebar));
        assert!(app.state_dirty);
        let _ = app.update(Message::CloseRequested);
        assert!(!app.state_dirty, "and does not keep asking to");
    }

    /// A stream is read from the moment it opens, which is before the UI has
    /// heard of its block. A redraw that arrives that early must not be the
    /// last one.
    #[test]
    fn a_block_that_drew_before_it_was_announced_keeps_redrawing() {
        let mut rig = Rig::with_sessions();
        let shared = Arc::new(backend::Shared::new(crate::terminal::Terminal::new(80, 24)));
        let (mut output, mut events) = iced::futures::channel::mpsc::channel(8);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let mut print = |bytes: &[u8]| {
            shared.terminal.lock().unwrap().feed(bytes);
            runtime.block_on(backend::mark_dirty(&shared, "b1", &mut output));
        };

        print(b"$ ");
        rig.send(Message::Backend(events.try_recv().expect("a redraw")));
        rig.send(Message::Backend(backend::Event::Block { block_id: "b1".to_owned(), shared: Arc::clone(&shared) }));
        print(b"ls");

        rig.send(Message::Backend(events.try_recv().expect("the typing is drawn")));
    }

    /// A block whose program has turned on SGR mouse reporting, on the
    /// primary screen rather than the alternate one.
    fn rig_with_mouse_program() -> Rig {
        let mut rig = Rig::with_sessions();
        let mut terminal = crate::terminal::Terminal::new(80, 24);
        terminal.feed(b"\x1b[?1002h\x1b[?1006h");
        let shared = Arc::new(backend::Shared::new(terminal));
        rig.send(Message::Backend(backend::Event::Block { block_id: "b1".to_owned(), shared }));
        rig.sent();
        rig
    }

    fn wheels(sent: &[Command]) -> Vec<(f32, f32, Option<u32>, Option<u32>)> {
        sent.iter()
            .filter_map(|command| match command {
                Command::Wheel { wheel, .. } => Some((wheel.delta_x, wheel.delta_y, wheel.x, wheel.y)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_trackpad_scrolls_a_mouse_program_a_notch_at_a_time_not_an_event_at_a_time() {
        let mut rig = rig_with_mouse_program();
        let (_, cell_h) = cell_size();
        // A trackpad's swipe back: a stream of small deltas adding up to just
        // under one notch's worth of scrollback.
        let step = cell_h / 4.0;
        let under = (ROWS_PER_NOTCH * 4.0) as usize - 1;
        for _ in 0..under {
            rig.send(Message::Wheel {
                block_id: "b1".to_owned(),
                delta: ScrollDelta::Pixels { x: 0.0, y: step },
                cell: (4, 2),
                shift: false,
            });
        }
        assert_eq!(wheels(&rig.sent()), vec![], "not yet a notch: before this, {under} reports");

        rig.send(Message::Wheel {
            block_id: "b1".to_owned(),
            delta: ScrollDelta::Pixels { x: 0.0, y: step },
            cell: (4, 2),
            shift: false,
        });
        assert_eq!(
            wheels(&rig.sent()),
            vec![(0.0, -1.0, Some(4), Some(2))],
            "one notch up, at the pointer's cell"
        );
    }

    #[test]
    fn a_wheel_notch_is_one_report_and_shift_keeps_the_wheel_for_the_scrollback() {
        let mut rig = rig_with_mouse_program();
        rig.send(Message::Wheel {
            block_id: "b1".to_owned(),
            delta: ScrollDelta::Lines { x: 0.0, y: -3.0 },
            cell: (0, 0),
            shift: false,
        });
        assert_eq!(wheels(&rig.sent()).len(), 3, "three notches down are three reports");

        rig.send(Message::Wheel {
            block_id: "b1".to_owned(),
            delta: ScrollDelta::Lines { x: 0.0, y: 1.0 },
            cell: (0, 0),
            shift: true,
        });
        assert_eq!(wheels(&rig.sent()), vec![], "Shift scrolls this client's own scrollback");
    }

    #[test]
    fn a_turn_back_is_not_eaten_by_what_was_carried_the_other_way() {
        let mut carry = (0.0, 0.0);
        assert_eq!(take_notches(&mut carry, (0.0, 0.9), 10), (0, 0));
        // Reversing starts again from nothing, so the turn up counts in full
        // rather than first paying back the 0.9 down.
        assert_eq!(take_notches(&mut carry, (0.0, -1.0), 10), (0, -1));
        // Whole notches come out at once, up to the cap.
        assert_eq!(take_notches(&mut carry, (0.0, 2.5), 10), (0, 2));
        assert_eq!(take_notches(&mut carry, (0.0, 0.5), 10), (0, 1));
        assert_eq!(take_notches(&mut carry, (0.0, 100.0), 10), (0, 10));
        assert_eq!(take_notches(&mut carry, (f32::NAN, 0.0), 10), (0, 0));
    }

    #[test]
    fn a_pointer_event_goes_to_the_program_as_it_came() {
        let mut rig = rig_with_mouse_program();
        let mouse = crate::proto::Mouse {
            action: crate::proto::MouseAction::Press,
            button: Some(crate::proto::MouseButton::Left),
            buttons: crate::proto::Buttons { left: true, ..Default::default() },
            x: 3,
            y: 1,
        };
        rig.send(Message::Mouse { block_id: "b1".to_owned(), mouse });
        assert_eq!(rig.sent(), vec![Command::Mouse { block_id: "b1".to_owned(), mouse }]);
    }

    #[test]
    fn the_pane_menu_floats_a_tiled_pane_and_docks_a_floating_one() {
        let mut rig = Rig::with_sessions();
        let block = |id: &str| serde_json::json!({"block_id": id, "creator_name": "com.superlogical.terminal"});
        let view: SessionView = serde_json::from_value(serde_json::json!({
            "session_id": "s1", "label": "main", "revision": 2, "active_window_id": "w1",
            "windows": [{"window_id": "w1", "focused_block_id": "b1", "layers": [
                {"layer_id": "l", "kind": "tiled", "bounds": [0, 0, 1, 1],
                 "blocks": [block("b1"), block("b3")],
                 "layout": {"rect": [0, 0, 1, 1], "split": {
                     "split_id": "s", "direction": "horizontal", "ratio": 0.5,
                     "before": {"rect": [0, 0, 0.5, 1], "block_id": "b1"},
                     "after": {"rect": [0.5, 0, 0.5, 1], "block_id": "b3"}}}},
                {"layer_id": "f", "kind": "floating", "bounds": [0.2, 0.2, 0.6, 0.6],
                 "blocks": [block("b4")],
                 "layout": {"rect": [0.2, 0.2, 0.6, 0.6], "block_id": "b4"}}]}],
        }))
        .unwrap();
        rig.send(Message::Backend(backend::Event::View(Arc::new(view))));
        let labels = |app: &App, block: &str| -> Vec<String> {
            app.menu_for(Target::Pane(block.to_owned()), Point::ORIGIN, None)
                .expect("a menu")
                .rows
                .into_iter()
                .filter_map(|row| match row {
                    menu::Row::Item(item) => Some(item.label),
                    menu::Row::Separator => None,
                })
                .collect()
        };
        let tiled = labels(&rig.app, "b1");
        assert!(tiled.iter().any(|label| label == "Float pane"), "{tiled:?}");
        assert!(!tiled.iter().any(|label| label == "Dock pane"), "{tiled:?}");
        assert!(tiled.iter().any(|label| label == "New floating pane"), "{tiled:?}");
        let floating = labels(&rig.app, "b4");
        assert!(floating.iter().any(|label| label == "Dock pane"), "{floating:?}");
        assert!(!floating.iter().any(|label| label == "Float pane"), "{floating:?}");
    }

    /// An app with a main window and the panel icon on the bus.
    fn in_the_panel_ready(app: &mut App) -> iced::window::Id {
        let main = iced::window::Id::unique();
        app.main_window = Some(main);
        let _ = app.update(Message::Panel(crate::panel::Event::Ready(crate::panel::Handle::detached())));
        main
    }

    #[test]
    fn closing_with_the_panel_icon_keeps_the_client_running_in_the_panel() {
        let mut app = App::new("unix:///none".to_owned());
        let main = in_the_panel_ready(&mut app);
        let _ = app.update(Message::InWindow(main, Box::new(Message::CloseRequested)));
        assert_eq!(app.main_window, None, "the window goes");
        assert!(app.in_panel, "and the client stays");
        let _ = app.update(Message::Perform(Action::ShowWindow));
        assert!(app.main_window.is_some_and(|id| id != main), "showing it opens a new window");
        assert!(!app.in_panel);
    }

    #[test]
    fn without_the_panel_icon_closing_quits_as_it_always_has() {
        let mut app = App::new("unix:///none".to_owned());
        let main = iced::window::Id::unique();
        app.main_window = Some(main);
        let _ = app.update(Message::InWindow(main, Box::new(Message::CloseRequested)));
        assert_eq!(app.main_window, Some(main), "nothing is hidden: the client exits");
        assert!(!app.in_panel);
    }

    #[test]
    fn another_windows_close_request_is_not_the_main_windows() {
        let mut app = App::new("unix:///none".to_owned());
        let main = in_the_panel_ready(&mut app);
        let _ = app.update(Message::InWindow(iced::window::Id::unique(), Box::new(Message::CloseRequested)));
        assert_eq!(app.main_window, Some(main));
    }

    #[test]
    fn in_the_panel_no_pane_is_being_looked_at() {
        let mut rig = Rig::with_sessions();
        let main = in_the_panel_ready(&mut rig.app);
        report(&mut rig.app, "b1", State::Working);
        report(&mut rig.app, "b1", State::Blocked);
        assert!(!rig.app.notices.lit(), "the focused pane is being looked at");
        rig.send(Message::InWindow(main, Box::new(Message::CloseRequested)));
        assert!(rig.app.notices.lit(), "until the window is in the panel");
        rig.send(Message::Perform(Action::ShowWindow));
        assert!(!rig.app.notices.lit(), "and back again once it is shown");
    }

    #[test]
    fn the_panel_icon_choice_is_remembered_and_turning_it_off_lets_go_of_the_icon() {
        let mut app = App::new("unix:///none".to_owned()).with_state(None, state::State::default());
        assert!(app.panel_icon_wanted, "on by default");
        let _ = in_the_panel_ready(&mut app);
        let _ = app.update(Message::Perform(Action::TogglePanelIcon));
        assert!(!app.panel_icon_wanted);
        assert!(app.panel_icon.is_none(), "so closing quits again");
        assert!(app.state.panel_icon_off, "and the choice is kept");
        let off = state::State { panel_icon_off: true, ..state::State::default() };
        assert!(!App::new("unix:///none".to_owned()).with_state(None, off).panel_icon_wanted);
    }

    /// A key pressed in the popup's window.
    fn popup_key(rig: &mut Rig, key: Key) {
        let window = rig.app.popup.as_ref().expect("the popup is open").window;
        rig.send(Message::InWindow(
            window,
            Box::new(Message::KeyPressed {
                physical: Physical::Code(iced::keyboard::key::Code::KeyC),
                key,
                modifiers: Modifiers::empty(),
                text: None,
                repeat: false,
            }),
        ));
    }

    fn named(key: Named) -> Key {
        Key::Named(key)
    }

    #[test]
    fn the_icon_opens_the_popup_on_the_inbox_and_another_click_closes_it() {
        let mut rig = Rig::with_sessions();
        rig.send(Message::Panel(crate::panel::Event::Activate));
        let popup = rig.app.popup.clone().expect("open");
        assert_eq!(popup.tab, crate::popup::Tab::Inbox);
        rig.send(Message::Perform(Action::ShowSessions));
        assert_eq!(rig.app.popup.as_ref().unwrap().tab, crate::popup::Tab::Sessions, "the same popup, the other tab");
        assert_eq!(rig.app.popup.as_ref().unwrap().window, popup.window);
        rig.send(Message::Panel(crate::panel::Event::Activate));
        assert!(rig.app.popup.is_none());
    }

    #[test]
    fn the_inbox_lists_what_needs_you_then_done_and_c_clears_only_a_done_row() {
        let mut rig = Rig::with_sessions();
        report(&mut rig.app, "b2", State::Working);
        report(&mut rig.app, "b2", State::Done);
        report(&mut rig.app, "b3", State::Blocked);
        rig.send(Message::Perform(Action::ShowInbox));
        let rows = rig.app.popup_rows();
        let groups: Vec<_> = rows.iter().map(|row| (row.group, row.state)).collect();
        assert_eq!(
            groups,
            [
                (crate::popup::Group::NeedsYou, Some(State::Blocked)),
                (crate::popup::Group::Done, Some(State::Done)),
            ]
        );
        assert_eq!(rows[1].session, "servers");
        popup_key(&mut rig, Key::Character("c".into()));
        assert_eq!(rig.app.popup_rows().len(), 2, "a blocked row is not cleared");
        popup_key(&mut rig, named(Named::ArrowDown));
        popup_key(&mut rig, Key::Character("c".into()));
        assert_eq!(rig.app.popup_rows().len(), 1, "the done row is");
        assert_eq!(rig.app.notices.done().count(), 0, "and under the bell too: one list");
        assert_eq!(rig.app.popup.as_ref().unwrap().selected, 0, "the selection stays on a row");
    }

    #[test]
    fn sessions_mark_the_shown_one_and_end_with_new_session() {
        let mut rig = Rig::with_sessions();
        rig.send(Message::Perform(Action::ShowSessions));
        let rows = rig.app.popup_rows();
        let names: Vec<(&str, &str)> = rows.iter().map(|row| (row.program.as_str(), row.session.as_str())).collect();
        assert_eq!(names, [("main", "shown"), ("servers", ""), ("New session", "")]);
    }

    #[test]
    fn enter_goes_to_the_session_and_closes_the_popup() {
        let mut rig = Rig::with_sessions();
        rig.send(Message::Perform(Action::ShowSessions));
        popup_key(&mut rig, named(Named::ArrowDown));
        rig.sent();
        popup_key(&mut rig, named(Named::Enter));
        assert!(rig.sent().contains(&Command::SelectSession("s2".to_owned())));
        assert!(rig.app.popup.is_none());
    }

    #[test]
    fn the_preview_follows_a_block_the_window_does_not_draw_and_lets_go_when_closed() {
        let mut rig = Rig::with_sessions();
        rig.sent();
        rig.send(Message::Perform(Action::ShowSessions));
        // `main`'s focused pane: its grid is the main window's, so nothing is
        // asked for. (In this rig no grid has arrived, so it is asked for.)
        rig.sent();
        popup_key(&mut rig, named(Named::ArrowDown));
        assert_eq!(rig.sent(), [Command::Preview(Some(("s2".to_owned(), "b2".to_owned())))]);
        popup_key(&mut rig, named(Named::ArrowDown));
        assert_eq!(rig.sent(), [Command::Preview(None)], "New session previews nothing");
        popup_key(&mut rig, named(Named::ArrowUp));
        rig.sent();
        popup_key(&mut rig, named(Named::Escape));
        assert!(rig.app.popup.is_none());
        assert_eq!(rig.sent(), [Command::Preview(None)]);
    }

    #[test]
    fn a_drawn_block_is_previewed_from_its_own_grid() {
        let mut rig = Rig::with_sessions();
        let shared = Arc::new(backend::Shared::new(Terminal::new(10, 4)));
        rig.send(Message::Backend(backend::Event::Block { block_id: "b1".to_owned(), shared }));
        rig.sent();
        rig.send(Message::Perform(Action::ShowSessions));
        assert!(
            !rig.sent().iter().any(|command| matches!(command, Command::Preview(Some(_)))),
            "nothing to follow: the window already draws b1"
        );
    }

    #[test]
    fn the_popup_closes_when_it_loses_the_keyboard() {
        let mut rig = Rig::with_sessions();
        rig.send(Message::Perform(Action::ShowInbox));
        let window = rig.app.popup.as_ref().unwrap().window;
        rig.send(Message::InWindow(window, Box::new(Message::WindowUnfocused)));
        assert!(rig.app.popup.is_none());
    }
}
