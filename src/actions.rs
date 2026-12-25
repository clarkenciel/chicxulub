//! The actions this client performs itself, and the keys it binds them to.
//!
//! Rex keeps the keymap: the client declares the actions it can perform and
//! the keys it ships with, the server stacks the configuration file and the
//! person's own shortcuts on top, and the resolved list comes back from
//! `client.keymap`. So the names here are not ours to invent — they are the
//! ones Rex's own clients use, so that a binding someone wrote in `init.lua`
//! for Rex for Mac means the same thing here.

use serde::Serialize;
use serde_json::{Value, json};

/// Where to put a new pane, or which way to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
    /// Whichever way leaves the better shape. Only for a split.
    Auto,
}

impl Direction {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// How far to move a pane's view of its scrollback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scroll {
    /// Rows. Negative goes back through the scrollback.
    Lines(f32),
    /// Screenfuls, where 0.5 is half a page.
    Pages(f32),
    Top,
    Bottom,
    /// To the previous or next shell prompt, from the OSC 133 marks a shell
    /// with integration leaves behind.
    Prompt { forward: bool },
}

/// One of the client's own actions, with its arguments already read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Split(Direction),
    ClosePane,
    ZoomPane,
    /// Lift the pane out of the layout into a floating layer of its own, or,
    /// for a pane that already floats, put it back. Rex for Mac's Float Pane.
    FloatPane,
    /// Put a floating pane back into the window's layout, beside the largest
    /// tiled pane. Does nothing to a pane that is not floating.
    DockPane,
    /// A new shell in a floating layer of its own, in the focused pane's
    /// directory.
    NewFloatingPane,
    /// Hide a floating pane's layer, leaving its programs running, until it
    /// is restored from the shelf under the panes. Rex for Mac's name.
    MinimizeFloating,
    /// Minimize every floating layer in the window that can go. Rex for
    /// Mac's name.
    MinimizeAllFloating,
    /// Bring back the floating layer this client minimized last, or else the
    /// frontmost minimized one, raised and focused. This client's name.
    RestoreFloating,
    FocusPane(Direction),
    /// Move the focused pane's border one step that way, as a drag on its gap
    /// would. `Auto` is not a way to move.
    ResizePane(Direction),
    FocusNextPane,
    FocusPreviousPane,
    Paste,
    /// Put the focused pane's selection on the clipboard. Does nothing with
    /// none, so a key bound to it never reaches the program as a stray ^C.
    Copy,
    /// Select everything in the focused pane, scrollback included.
    SelectAll,
    /// Open the search bar on the focused pane, or on the pane a menu was
    /// opened on. Rex has no search of its own, so the name is this client's.
    Find,
    /// The next match of the open search, or the bar when none is open.
    FindNext,
    FindPrevious,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    /// Tabs count from 1, and -1 is the last.
    GotoTab(i64),
    Scroll(Scroll),
    UndoClose,
    /// Open a session of this client's own, with one shell in it, and show
    /// it. Rex's own clients call it `session.new`.
    NewSession,
    /// Ask for a new name for the session being shown. Rex's own clients call
    /// it `session.rename`. It only opens the field: the name itself goes to
    /// the server as a command of its own, since an action carries no text.
    RenameSession,
    /// Ask for a file to open beside the focused pane. It only opens the
    /// field, as renaming does. This client's name.
    OpenFile,
    /// Rebuild the focused pane's grid from the server's own screen.
    Resync,
    /// Open the command palette, or close it when it is already open.
    TogglePalette,
    /// Open the settings panel: what this client is attached to, and what
    /// every key does.
    Settings,
    /// Switch the sidebar between the tree and the rail. The UI's own: the
    /// state is remembered per client, and the server never hears of it.
    ToggleSidebar,
    /// Move sessions and tabs between the title bar (HorizontalTabs, the
    /// default) and the sidebar (VerticalTabs). The UI's own, and remembered
    /// per client like the sidebar's shape.
    ToggleTabLayout,
    /// Fold the shown session's windows away in the sidebar, or unfold them.
    FoldSession,
    /// Take every done row off the notification list, until its pane is
    /// done again. The UI's own, like the list.
    ClearDone,
    /// Bring the main window back, from the panel, or forward.
    ShowWindow,
    /// The panel icon's popup on its Inbox tab.
    ShowInbox,
    /// The panel icon's popup on its Sessions tab.
    ShowSessions,
    /// Put the icon in the panel, or take it away. While it is there, closing
    /// the window keeps the client running in the panel. Remembered per
    /// client.
    TogglePanelIcon,
    /// End the client. Sessions live on the server, so they go on.
    Quit,
    /// Send the key that ran this to the server, for a Lua function bound to
    /// it. The server reports every such binding under this name.
    ForwardKey,
}

impl Action {
    /// Reads an action by the name and arguments a binding carries.
    ///
    /// Returns `None` for a name this client doesn't perform, which is then
    /// the server's to run.
    pub fn parse(name: &str, args: Option<&Value>) -> Option<Self> {
        let direction = || {
            args?
                .get("direction")
                .and_then(Value::as_str)
                .and_then(Direction::parse)
        };
        let number = |key: &str, fallback: f32| {
            args.and_then(|args| args.get(key))
                .and_then(Value::as_f64)
                .map(|count| count as f32)
                .unwrap_or(fallback)
        };

        Some(match name {
            "pane.split" => Self::Split(direction()?),
            "pane.split.left" => Self::Split(Direction::Left),
            "pane.split.right" => Self::Split(Direction::Right),
            "pane.split.up" => Self::Split(Direction::Up),
            "pane.split.down" => Self::Split(Direction::Down),
            "pane.split.auto" => Self::Split(Direction::Auto),
            "pane.close" => Self::ClosePane,
            "pane.zoom" => Self::ZoomPane,
            "pane.float" => Self::FloatPane,
            "pane.dock" => Self::DockPane,
            "pane.new_floating" => Self::NewFloatingPane,
            "pane.minimize_floating" => Self::MinimizeFloating,
            "pane.minimize_all_floating" => Self::MinimizeAllFloating,
            "pane.restore_floating" => Self::RestoreFloating,
            "pane.focus" => Self::FocusPane(direction()?),
            "pane.focus.left" => Self::FocusPane(Direction::Left),
            "pane.focus.right" => Self::FocusPane(Direction::Right),
            "pane.focus.up" => Self::FocusPane(Direction::Up),
            "pane.focus.down" => Self::FocusPane(Direction::Down),
            "pane.resize.left" => Self::ResizePane(Direction::Left),
            "pane.resize.right" => Self::ResizePane(Direction::Right),
            "pane.resize.up" => Self::ResizePane(Direction::Up),
            "pane.resize.down" => Self::ResizePane(Direction::Down),
            "pane.focus_next" => Self::FocusNextPane,
            "pane.focus_previous" => Self::FocusPreviousPane,
            "pane.paste" => Self::Paste,
            "pane.copy" => Self::Copy,
            "pane.select_all" => Self::SelectAll,
            "pane.find" => Self::Find,
            "pane.find_next" => Self::FindNext,
            "pane.find_previous" => Self::FindPrevious,
            "client.tab.new" => Self::NewTab,
            "client.tab.close" => Self::CloseTab,
            "client.tab.next" => Self::NextTab,
            "client.tab.previous" => Self::PreviousTab,
            "client.tab.goto" => {
                Self::GotoTab(args?.get("index").and_then(Value::as_i64)?)
            }
            "client.scroll.page_up" => Self::Scroll(Scroll::Pages(-1.0)),
            "client.scroll.page_down" => Self::Scroll(Scroll::Pages(1.0)),
            "client.scroll.lines" => Self::Scroll(Scroll::Lines(number("count", 1.0))),
            "client.scroll.pages" => Self::Scroll(Scroll::Pages(number("count", 1.0))),
            "client.scroll.top" => Self::Scroll(Scroll::Top),
            "client.scroll.bottom" => Self::Scroll(Scroll::Bottom),
            "client.prompt.previous" => Self::Scroll(Scroll::Prompt { forward: false }),
            "client.prompt.next" => Self::Scroll(Scroll::Prompt { forward: true }),
            "client.undo_close" => Self::UndoClose,
            "session.new" => Self::NewSession,
            "session.rename" => Self::RenameSession,
            "client.open_file" => Self::OpenFile,
            "client.resync" => Self::Resync,
            "client.palette.toggle" => Self::TogglePalette,
            "client.settings" => Self::Settings,
            "client.sidebar.toggle" => Self::ToggleSidebar,
            "client.tabs.vertical" => Self::ToggleTabLayout,
            "session.fold" => Self::FoldSession,
            "client.notices.clear_done" => Self::ClearDone,
            "client.window.show" => Self::ShowWindow,
            "client.inbox.show" => Self::ShowInbox,
            "client.sessions.show" => Self::ShowSessions,
            "client.panel_icon.toggle" => Self::TogglePanelIcon,
            "client.quit" => Self::Quit,
            "client.key.forward" => Self::ForwardKey,
            _ => return None,
        })
    }

    /// Whether holding the key down should run it again.
    fn repeats(&self) -> bool {
        matches!(self, Self::Scroll(_) | Self::FocusPane(_))
    }
}

/// One action, as `client.keymap` wants it declared.
///
/// The server keeps the list for `client.inspect` and `client.perform`, and
/// uses it to warn about a binding to an action no client has.
#[derive(Debug, Clone, Serialize)]
pub struct Declared {
    pub name: &'static str,
    pub kind: &'static str,
    pub title: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub category: &'static str,
    /// One sentence to show under the title in the command palette.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub description: &'static str,
    /// More words the palette's search should match, separated by spaces.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub keywords: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub repeats: bool,
}

fn declare(name: &'static str, title: &'static str, category: &'static str) -> Declared {
    Declared {
        name,
        kind: "client",
        title,
        category,
        description: "",
        keywords: "",
        args: None,
        repeats: Action::parse(name, None).is_some_and(|action| action.repeats()),
    }
}

impl Declared {
    /// The same action, with the words the command palette shows under it and
    /// searches by. The server keeps both, and so does the palette here.
    fn about(self, description: &'static str, keywords: &'static str) -> Self {
        Self { description, keywords, ..self }
    }
}

/// The same, for an action that takes arguments.
fn declare_with(
    name: &'static str,
    title: &'static str,
    category: &'static str,
    args: Value,
) -> Declared {
    Declared { args: Some(args), ..declare(name, title, category) }
}

fn one_of(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

/// Every action this client performs, to declare to `client.keymap`.
pub fn catalogue() -> Vec<Declared> {
    let directions = one_of(&["left", "right", "up", "down"]);
    vec![
        declare_with(
            "pane.split",
            "Split Pane",
            "Pane",
            json!({
                "type": "object",
                "properties": {
                    "direction": one_of(&["left", "right", "up", "down", "auto"]),
                },
                "required": ["direction"],
            }),
        ),
        declare("pane.split.left", "Split Pane Left", "Pane"),
        declare("pane.split.right", "Split Pane Right", "Pane"),
        declare("pane.split.up", "Split Pane Up", "Pane"),
        declare("pane.split.down", "Split Pane Down", "Pane"),
        declare("pane.split.auto", "Split Pane Best Fit", "Pane"),
        declare("pane.close", "Close Pane", "Pane"),
        declare("pane.zoom", "Zoom Pane", "Pane"),
        declare("pane.float", "Float Pane", "Pane").about(
            "Lift this pane out of the layout into a window above it, or dock it again if it floats.",
            "float floating layer overlay popup window detach dock anchor",
        ),
        declare("pane.dock", "Dock Pane", "Pane").about(
            "Put this floating pane back into the layout, beside the largest pane.",
            "dock anchor unfloat tile attach floating layer back",
        ),
        declare("pane.new_floating", "New Floating Pane", "Pane").about(
            "Open a shell in a new floating window above the layout, in this pane's directory.",
            "new floating pane overlay popup scratch layer shell",
        ),
        declare("pane.minimize_floating", "Minimize Floating Pane", "Pane").about(
            "Hide this floating pane on the shelf under the panes. Its programs keep running.",
            "minimize hide floating pane shelf stash away tuck",
        ),
        declare("pane.minimize_all_floating", "Minimize All Floating Panes", "Pane").about(
            "Hide every floating pane in this tab on the shelf under the panes.",
            "minimize hide all floating panes shelf stash clear",
        ),
        declare("pane.restore_floating", "Restore Floating Pane", "Pane").about(
            "Bring back the floating pane minimized last, in front and focused.",
            "restore unminimize show floating pane shelf bring back",
        ),
        declare_with(
            "pane.focus",
            "Focus Pane",
            "Pane",
            json!({
                "type": "object",
                "properties": { "direction": directions },
                "required": ["direction"],
            }),
        ),
        declare("pane.focus.left", "Focus Pane Left", "Pane"),
        declare("pane.focus.right", "Focus Pane Right", "Pane"),
        declare("pane.focus.up", "Focus Pane Up", "Pane"),
        declare("pane.focus.down", "Focus Pane Down", "Pane"),
        declare("pane.resize.left", "Move Pane Border Left", "Pane").about(
            "Move the border next to this pane one step to the left.",
            "resize pane border size smaller larger divider",
        ),
        declare("pane.resize.right", "Move Pane Border Right", "Pane").about(
            "Move the border next to this pane one step to the right.",
            "resize pane border size smaller larger divider",
        ),
        declare("pane.resize.up", "Move Pane Border Up", "Pane").about(
            "Move the border next to this pane one step up.",
            "resize pane border size smaller larger divider",
        ),
        declare("pane.resize.down", "Move Pane Border Down", "Pane").about(
            "Move the border next to this pane one step down.",
            "resize pane border size smaller larger divider",
        ),
        declare("pane.focus_next", "Focus Next Pane", "Pane"),
        declare("pane.focus_previous", "Focus Previous Pane", "Pane"),
        declare("pane.paste", "Paste into Pane", "Pane"),
        declare("pane.copy", "Copy", "Pane").about(
            "Copy the selected text in this pane to the clipboard.",
            "copy selection clipboard text",
        ),
        declare("pane.select_all", "Select All", "Pane").about(
            "Select everything in this pane, scrollback included.",
            "select all text selection",
        ),
        declare("pane.find", "Find in Pane", "Pane").about(
            "Search this pane's screen and scrollback for text.",
            "find search match text scrollback",
        ),
        declare("pane.find_next", "Find Next", "Pane").about(
            "Go to the next match of the search in this pane.",
            "find search next match",
        ),
        declare("pane.find_previous", "Find Previous", "Pane").about(
            "Go to the previous match of the search in this pane.",
            "find search previous match",
        ),
        declare("client.tab.new", "New Tab", "Tab"),
        declare("client.tab.close", "Close Tab", "Tab"),
        declare("client.tab.next", "Show Next Tab", "Tab"),
        declare("client.tab.previous", "Show Previous Tab", "Tab"),
        declare_with(
            "client.tab.goto",
            "Go to Tab",
            "Tab",
            json!({
                "type": "object",
                "properties": { "index": { "type": "integer" } },
                "required": ["index"],
            }),
        ),
        declare("client.scroll.page_up", "Scroll Page Up", "View"),
        declare("client.scroll.page_down", "Scroll Page Down", "View"),
        declare_with(
            "client.scroll.lines",
            "Scroll by Lines",
            "View",
            json!({
                "type": "object",
                "properties": { "count": { "type": "integer" } },
                "required": ["count"],
            }),
        ),
        declare_with(
            "client.scroll.pages",
            "Scroll by Pages",
            "View",
            json!({
                "type": "object",
                "properties": { "count": { "type": "number" } },
                "required": ["count"],
            }),
        ),
        declare("client.scroll.top", "Scroll to Top", "View"),
        declare("client.scroll.bottom", "Scroll to Bottom", "View"),
        declare("client.prompt.previous", "Jump to Previous Prompt", "View"),
        declare("client.prompt.next", "Jump to Next Prompt", "View"),
        declare("session.new", "New Session", "Session").about(
            "Open a new session with one shell, and show it.",
            "create session new add",
        ),
        // No key ships for it, as in Rex: renaming is rare enough that the
        // palette is the right way in, and a person who wants one binds it.
        declare("session.rename", "Rename Session\u{2026}", "Session").about(
            "Give the session being shown a new name, or clear it for the one the server chose.",
            "rename session name label title",
        ),
        declare("client.open_file", "Open File\u{2026}", "Pane").about(
            "Show a file or a folder in a new pane.",
            "open file folder directory view viewer path",
        ),
        declare("client.sidebar.toggle", "Toggle Sidebar", "View").about(
            "Switch the session list between the tree and the narrow rail.",
            "sidebar rail collapse expand sessions tabs panel hide show",
        ),
        declare("client.tabs.vertical", "Toggle Vertical Tabs", "View").about(
            "Move sessions and tabs between the title bar and a sidebar.",
            "vertical horizontal tabs sidebar title bar layout sessions",
        ),
        declare("session.fold", "Fold Session", "Session").about(
            "Hide the shown session's windows in the sidebar, or show them again.",
            "fold unfold collapse expand tree sidebar session tabs",
        ),
        declare("client.notices.clear_done", "Clear Done", "App").about(
            "Take every finished program off the notification list.",
            "clear done finished notifications inbox tray bell list",
        ),
        declare("client.window.show", "Raise Window", "App").about(
            "Bring the window back from the panel, or to the front.",
            "raise restore bring back panel tray front",
        ),
        declare("client.inbox.show", "Show Inbox", "App").about(
            "Open the panel icon's popup on everything that needs you.",
            "inbox notifications popup panel tray blocked done",
        ),
        declare("client.sessions.show", "Show Sessions", "App").about(
            "Open the panel icon's popup on the session list.",
            "sessions popup panel tray list switch",
        ),
        declare("client.panel_icon.toggle", "Toggle Panel Icon", "App").about(
            "Show this client in the system tray, where closing the window keeps it running, or take it away.",
            "panel icon tray system status notifier background close hide keep running",
        ),
        declare("client.quit", "Quit", "App").about(
            "End this client. Sessions keep running on the server.",
            "quit exit close end leave",
        ),
        declare("client.undo_close", "Undo Close", "Session").about(
            "Bring back the pane, window or session closed most recently.",
            "undo close reopen restore closed",
        ),
        declare("client.resync", "Resync Terminal", "Pane").about(
            "Rebuild this pane's screen from the server's own copy of it.",
            "resync refresh redraw repair garbled",
        ),
        declare("client.palette.toggle", "Command Palette\u{2026}", "App").about(
            "Search every action this client and this server have, and run one.",
            "command palette search commands actions run",
        ),
        declare("client.settings", "Settings\u{2026}", "App").about(
            "What this client is attached to, and what every key does.",
            "preferences settings options configure shortcuts keys keymap",
        ),
    ]
}

/// A key this client binds out of the box, as `client.keymap`'s `defaults`
/// wants it.
#[derive(Debug, Clone, Serialize)]
pub struct Bound {
    pub keys: Vec<&'static str>,
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

fn bind(key: &'static str, action: &'static str) -> Bound {
    Bound { keys: vec![key], action, args: None }
}

fn bind_with(key: &'static str, action: &'static str, args: Value) -> Bound {
    Bound { keys: vec![key], action, args: Some(args) }
}

/// One of this client's own layers of keys, as `client.keymap`'s `defaults`
/// wants it. Its name becomes the `source` of every binding in it.
#[derive(Debug, Clone, Serialize)]
pub struct Layer {
    pub name: &'static str,
    pub bindings: Vec<Bound>,
}

/// The keys this client ships with, lowest layer first, beneath the
/// configuration file and anything a person set themselves.
///
/// Two layers, because the Super key is not ours alone. Rex for Mac hangs
/// everything off Command, which leaves `ctrl` to the programs in the
/// terminal, and Super is the same key on this platform — so the `super`
/// layer is Rex's own shortcuts, spelled the way the server spells them
/// (`cmd`, whatever the platform calls the key). But a Linux desktop binds
/// Super chords itself and takes them before any application sees them: on
/// KDE, `cmd+1` through `cmd+9` raise taskbar entries, `cmd` with an arrow
/// tiles the window, `cmd+pageup` maximizes it, `cmd+w` opens the overview
/// and `cmd+v` opens the clipboard. The `fallback` layer underneath is one
/// key the desktop can't take for each action whose Rex spelling it usually
/// does — and `ctrl+shift+p`, which opens the command palette, from which
/// everything else can be run.
///
/// Plain `ctrl` is never bound, and `ctrl+shift` carries only that handful:
/// a terminal's job is to leave those keys to the programs running in it,
/// which is the whole reason the primary layer moved to Super.
pub fn layers() -> Vec<Layer> {
    vec![
        Layer { name: "fallback", bindings: fallback_bindings() },
        Layer { name: "super", bindings: super_bindings() },
    ]
}

/// Rex for Mac's own shortcuts, on the Super key.
pub fn super_bindings() -> Vec<Bound> {
    let mut bound = vec![
        bind("cmd+d", "pane.split.right"),
        bind("shift+cmd+d", "pane.split.down"),
        bind("shift+cmd+left", "pane.split.left"),
        bind("shift+cmd+right", "pane.split.right"),
        bind("shift+cmd+up", "pane.split.up"),
        bind("shift+cmd+down", "pane.split.down"),
        bind("cmd+enter", "pane.split.auto"),
        bind("shift+cmd+enter", "pane.zoom"),
        // Rex for Mac's own key for Float Pane.
        bind("alt+cmd+enter", "pane.float"),
        // Rex for Mac's own keys for minimizing floating panes.
        bind("alt+cmd+m", "pane.minimize_floating"),
        bind("alt+shift+cmd+enter", "pane.minimize_all_floating"),
        bind("cmd+w", "pane.close"),
        // Rex's own key for this is `cmd+w` alone, which KDE's overview takes,
        // so there is a second one that nothing else wants.
        bind("shift+cmd+w", "pane.close"),
        bind("alt+cmd+w", "client.tab.close"),
        bind("cmd+n", "session.new"),
        bind("cmd+t", "client.tab.new"),
        bind("shift+cmd+t", "client.undo_close"),
        bind("cmd+]", "pane.focus_next"),
        bind("cmd+[", "pane.focus_previous"),
        bind("shift+cmd+]", "client.tab.next"),
        bind("shift+cmd+[", "client.tab.previous"),
        bind("alt+cmd+left", "pane.focus.left"),
        bind("alt+cmd+right", "pane.focus.right"),
        bind("alt+cmd+up", "pane.focus.up"),
        bind("alt+cmd+down", "pane.focus.down"),
        bind("cmd+pageup", "client.scroll.page_up"),
        bind("cmd+pagedown", "client.scroll.page_down"),
        bind("cmd+home", "client.scroll.top"),
        bind("cmd+end", "client.scroll.bottom"),
        bind("cmd+up", "client.prompt.previous"),
        bind("cmd+down", "client.prompt.next"),
        bind("cmd+v", "pane.paste"),
        bind("cmd+c", "pane.copy"),
        bind("cmd+a", "pane.select_all"),
        bind("cmd+f", "pane.find"),
        bind("cmd+g", "pane.find_next"),
        bind("shift+cmd+g", "pane.find_previous"),
        bind("shift+cmd+p", "client.palette.toggle"),
        bind("cmd+,", "client.settings"),
        bind("shift+cmd+r", "client.resync"),
    ];
    // Tabs by their place, on the physical digit keys as Rex binds them, so
    // they hold on a layout that puts digits elsewhere. 0 is the last tab,
    // which is this client's own addition.
    for (key, index) in [
        ("cmd+[Digit1]", 1),
        ("cmd+[Digit2]", 2),
        ("cmd+[Digit3]", 3),
        ("cmd+[Digit4]", 4),
        ("cmd+[Digit5]", 5),
        ("cmd+[Digit6]", 6),
        ("cmd+[Digit7]", 7),
        ("cmd+[Digit8]", 8),
        ("cmd+[Digit9]", 9),
        ("cmd+[Digit0]", -1),
    ] {
        bound.push(bind_with(key, "client.tab.goto", json!({ "index": index })));
    }
    bound
}

/// One key per action that a desktop's own Super chords commonly swallow,
/// plus the palette, which is the way back to everything else.
pub fn fallback_bindings() -> Vec<Bound> {
    let mut bound = vec![
        bind("ctrl+shift+p", "client.palette.toggle"),
        bind("ctrl+shift+v", "pane.paste"),
        bind("ctrl+shift+c", "pane.copy"),
        bind("ctrl+shift+a", "pane.select_all"),
        bind("ctrl+shift+f", "pane.find"),
        // Rex binds these two itself, outside Command, and so does every
        // other tabbed thing.
        bind("ctrl+tab", "client.tab.next"),
        bind("ctrl+shift+tab", "client.tab.previous"),
        bind("shift+pageup", "client.scroll.page_up"),
        bind("shift+pagedown", "client.scroll.page_down"),
        bind("ctrl+shift+left", "pane.focus.left"),
        bind("ctrl+shift+right", "pane.focus.right"),
        bind("ctrl+shift+up", "pane.focus.up"),
        bind("ctrl+shift+down", "pane.focus.down"),
        bind("ctrl+alt+up", "client.prompt.previous"),
        bind("ctrl+alt+down", "client.prompt.next"),
    ];
    for (key, index) in [
        ("ctrl+shift+1", 1),
        ("ctrl+shift+2", 2),
        ("ctrl+shift+3", 3),
        ("ctrl+shift+4", 4),
        ("ctrl+shift+5", 5),
        ("ctrl+shift+6", 6),
        ("ctrl+shift+7", 7),
        ("ctrl+shift+8", 8),
        ("ctrl+shift+9", 9),
        ("ctrl+shift+0", -1),
    ] {
        bound.push(bind_with(key, "client.tab.goto", json!({ "index": index })));
    }
    bound
}

/// The `client.keymap` request this client makes.
pub fn keymap_request() -> Value {
    json!({
        "actions": catalogue(),
        "defaults": layers(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_names_an_action_we_perform() {
        for layer in layers() {
            for bound in layer.bindings {
                assert!(
                    Action::parse(bound.action, bound.args.as_ref()).is_some(),
                    "{} is bound in the {} layer but not performed",
                    bound.action,
                    layer.name
                );
            }
        }
    }

    #[test]
    fn copy_and_select_all_are_declared_parsed_and_bound_on_both_layers() {
        let declared: Vec<_> = catalogue().into_iter().map(|declared| declared.name).collect();
        for name in ["pane.copy", "pane.select_all"] {
            assert!(declared.contains(&name), "{name} is declared");
        }
        assert_eq!(Action::parse("pane.copy", None), Some(Action::Copy));
        assert_eq!(Action::parse("pane.select_all", None), Some(Action::SelectAll));
        let bound = |bindings: Vec<Bound>, action: &str| bindings.iter().any(|bound| bound.action == action);
        for action in ["pane.copy", "pane.select_all"] {
            assert!(bound(super_bindings(), action), "{action} on the super layer");
            assert!(bound(fallback_bindings(), action), "{action} on the fallback layer");
        }
    }

    #[test]
    fn find_is_declared_parsed_and_bound_on_both_layers() {
        let declared: Vec<_> = catalogue().into_iter().map(|declared| declared.name).collect();
        for name in ["pane.find", "pane.find_next", "pane.find_previous"] {
            assert!(declared.contains(&name), "{name} is declared");
        }
        assert_eq!(Action::parse("pane.find", None), Some(Action::Find));
        assert_eq!(Action::parse("pane.find_next", None), Some(Action::FindNext));
        assert_eq!(Action::parse("pane.find_previous", None), Some(Action::FindPrevious));
        let bound = |bindings: Vec<Bound>, action: &str| bindings.iter().any(|bound| bound.action == action);
        assert!(bound(super_bindings(), "pane.find") && bound(fallback_bindings(), "pane.find"));
    }

    /// A key this client can't read is a key that never fires: the dispatcher
    /// matches nothing and the key goes to the program, silently. So every
    /// key we ship has to survive our own parser — which is what catches
    /// `super+d` written where the server wants `cmd+d`.
    #[test]
    fn every_default_binding_is_spelled_the_way_the_server_spells_keys() {
        use crate::keymap::{KeyRef, KeySpec};

        for layer in layers() {
            for bound in &layer.bindings {
                for key in &bound.keys {
                    let spec = KeySpec::parse(key);
                    assert_ne!(
                        spec.key,
                        KeyRef::Unreadable,
                        "{key}, in the {} layer, is not a spelling this client reads",
                        layer.name
                    );
                }
            }
        }
    }

    /// Two bindings on one key in one layer means the later one hides the
    /// earlier, which is never what a default layer intends.
    #[test]
    fn no_layer_binds_one_key_twice() {
        for layer in layers() {
            let mut seen: Vec<&[&str]> = Vec::new();
            for bound in &layer.bindings {
                let keys: &[&str] = &bound.keys;
                assert!(
                    !seen.contains(&keys),
                    "{keys:?} is bound twice in the {} layer",
                    layer.name
                );
                seen.push(keys);
            }
        }
    }

    /// The whole point of the super layer: a terminal leaves `ctrl` and
    /// `ctrl+shift` to the programs running in it, except where a desktop's
    /// own Super chords would otherwise leave an action unreachable.
    #[test]
    fn the_primary_layer_is_on_the_super_key() {
        for bound in super_bindings() {
            for key in &bound.keys {
                assert!(
                    key.contains("cmd+"),
                    "{key} is in the super layer but doesn't use it"
                );
            }
        }
        // The fallback is small on purpose, and the palette is in it: it is
        // the way back to every action whose key the desktop ate.
        assert!(
            fallback_bindings()
                .iter()
                .any(|bound| bound.action == "client.palette.toggle"),
            "the palette must have a key no desktop takes"
        );
    }

    #[test]
    fn every_declared_action_can_be_read_back() {
        for declared in catalogue() {
            // An action that takes arguments can't be read without them, so
            // give it the ones its schema requires.
            let args = declared.args.as_ref().map(|schema| {
                let mut args = json!({});
                for (field, _) in schema["properties"].as_object().expect("properties") {
                    args[field] = match field.as_str() {
                        "direction" => json!("right"),
                        "index" => json!(2),
                        _ => json!(1),
                    };
                }
                args
            });
            assert!(
                Action::parse(declared.name, args.as_ref()).is_some(),
                "{} is declared but not performed",
                declared.name
            );
        }
    }

    #[test]
    fn an_action_this_client_does_not_have_is_the_servers() {
        // A block method, a block action, and a configuration file action.
        for name in [
            "com.superlogical.terminal.reset",
            "com.superlogical.terminal.write",
            "dev_layout",
        ] {
            assert_eq!(Action::parse(name, None), None, "{name}");
        }
    }

    #[test]
    fn a_border_can_be_moved_each_way_from_the_palette_or_a_key() {
        for (name, direction) in [
            ("pane.resize.left", Direction::Left),
            ("pane.resize.right", Direction::Right),
            ("pane.resize.up", Direction::Up),
            ("pane.resize.down", Direction::Down),
        ] {
            assert_eq!(Action::parse(name, None), Some(Action::ResizePane(direction)));
            let declared = catalogue().into_iter().find(|declared| declared.name == name);
            assert!(declared.is_some_and(|declared| declared.args.is_none()), "{name}");
        }
    }

    #[test]
    fn arguments_are_read_from_the_binding() {
        assert_eq!(
            Action::parse("pane.split", Some(&json!({"direction": "down"}))),
            Some(Action::Split(Direction::Down))
        );
        assert_eq!(
            Action::parse("client.scroll.lines", Some(&json!({"count": -5}))),
            Some(Action::Scroll(Scroll::Lines(-5.0)))
        );
        assert_eq!(
            Action::parse("client.tab.goto", Some(&json!({"index": -1}))),
            Some(Action::GotoTab(-1))
        );
        // An action that needs arguments and has none is not performable.
        assert_eq!(Action::parse("pane.split", None), None);
        assert_eq!(Action::parse("client.tab.goto", None), None);
    }

    #[test]
    fn the_request_carries_the_actions_and_the_default_layer() {
        let request = keymap_request();
        assert!(request["actions"].as_array().is_some_and(|all| all.len() > 20));
        // Lowest layer first: the desktop-proof keys, then the Super ones.
        assert_eq!(request["defaults"][0]["name"], "fallback");
        assert_eq!(request["defaults"][1]["name"], "super");
        assert!(request["defaults"][0]["bindings"].as_array().is_some());
        assert!(request["defaults"][1]["bindings"].as_array().is_some());
        // An action with no description or keywords sends neither.
        let actions = request["actions"].as_array().expect("actions");
        let palette = actions
            .iter()
            .find(|action| action["name"] == "client.palette.toggle")
            .expect("the palette is declared, so a person can bind it");
        assert!(palette["description"].is_string());
        assert!(palette["keywords"].is_string());

        // The server rejects a top-level `bindings` list, and a client_id.
        assert!(request.get("bindings").is_none());
        assert!(request.get("client_id").is_none());
    }
}
