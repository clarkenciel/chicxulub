//! The iced UI: one session, its windows as tabs, and its panes.

use crate::backend::{self, Command, Origin, Shared};
use crate::blockinfo::{BlockInfo, State};
use crate::actions::{Action, Scroll};
use crate::keymap::{self, Dispatch, Dispatcher, KeyAction, Pressed};
use crate::palette::{self, Run};
use crate::panes::{self, Panes, color, state_color};
use crate::prompt::{Answer, Kind, Prompt};
use crate::proto::DeltaMode;
use crate::session::{SessionSummary, SessionView};
use crate::terminal::{Screen, Terminal};
use iced::keyboard::key::{Named, Physical};
use iced::keyboard::{Key, Modifiers};
use iced::mouse::ScrollDelta;
use iced::widget::{button, column, row, scrollable, text};
use serde_json::Value;
use iced::{Element, Length, Size, Subscription, Task};
use rio_vt::ansi::CursorShape;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Height of the tab strip, which the panes sit below.
pub const TAB_BAR_HEIGHT: f32 = 32.0;
/// Height of the session strip above the window tabs.
pub const SESSION_BAR_HEIGHT: f32 = 28.0;
/// The top of the pane area, below both strips.
pub const PANES_TOP: f32 = SESSION_BAR_HEIGHT + TAB_BAR_HEIGHT;
/// The text field of an open prompt, so it can be given the keyboard.
const PROMPT_FIELD: &str = "prompt";
/// The command palette's search field, which takes the keyboard with it.
const PALETTE_FIELD: &str = "palette";
/// The rename field, for the same reason.
const RENAME_FIELD: &str = "rename";
/// The palette's list of matches, so the highlight can be kept in view.
const PALETTE_LIST: &str = "palette-list";
/// How tall that list is. Everything that matches is in it; this is how much
/// of it can be seen without scrolling.
const PALETTE_HEIGHT: f32 = 420.0;

pub fn run(endpoint: String) -> iced::Result {
    run_with(endpoint, None)
}

/// [`run`], optionally screenshotting the window and exiting; see
/// [`crate::capture`].
pub fn run_with(endpoint: String, capture: Option<crate::capture::Capture>) -> iced::Result {
    // The window's scale factor decides how a cell rounds to device pixels,
    // and iced only hands it over as a task, so ask as the app starts.
    iced::application(
        move || {
            let scale = iced::window::latest()
                .and_then(iced::window::scale_factor)
                .map(Message::Rescaled);
            let scale = match &capture {
                Some(capture) => Task::batch([scale, capture.clone().task()]),
                None => scale,
            };
            (App::new(endpoint.clone()), scale)
        },
        App::update,
        App::view,
    )
        .default_font(crate::theme::FONT_SANS)
        .subscription(App::subscription)
        .title(App::title)
        .theme(|_: &App| iced::Theme::Dark)
        .antialiasing(true)
        .run()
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
    /// The area the panes are drawn in, in pixels.
    canvas: Size,
    /// The last size reported per block, so we don't repeat ourselves.
    reported: HashMap<String, (u16, u16)>,
    /// The pane the pointer is over, which is the one whose controls show.
    hover: Option<String>,
    /// This client's own ID, and what every client calls itself.
    client_id: Option<String>,
    client_labels: HashMap<String, String>,
    /// The window's scale factor. 1.0 until iced says otherwise.
    scale: f32,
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
    /// One of a pane's own controls: an action on that pane, whether or not
    /// it has focus.
    PaneAction { block_id: String, action: Action },
    /// Take the block's size from this client (`session.own_block`, `take`).
    OwnBlock(String),
    /// The wheel turned over a pane: local scrollback, or the program's own
    /// scrolling while it holds the alternate screen.
    Wheel {
        block_id: String,
        delta: ScrollDelta,
    },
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
    /// Run the action of this name and close the palette.
    PaletteRan(String),
    /// What has been typed into the rename field.
    RenameTyped(String),
    OpenSettings,
    /// Close whichever panel is open.
    PanelClosed,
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
    keys: String,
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
            keys: Dispatcher::default(),
            prompt: None,
            panel: None,
            canvas: Size::new(0.0, 0.0),
            reported: HashMap::new(),
            hover: None,
            client_id: None,
            client_labels: HashMap::new(),
            scale: 1.0,
        }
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

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Backend(backend::Event::Ready { commands }) => {
                self.commands = Some(commands);
            }
            Message::Backend(backend::Event::Client { id, labels }) => {
                self.client_id = Some(id);
                self.client_labels = labels;
            }
            Message::Backend(backend::Event::Sessions { sessions, current }) => {
                self.sessions = sessions;
                self.current_session = current;
            }
            Message::Backend(backend::Event::View(view)) => {
                self.status = String::new();
                // A block the session no longer has is one nothing will ask
                // about again. Its grid goes with `BlockGone`, which only
                // means "no longer drawn", so the two are pruned apart.
                let terminals = view.terminals();
                self.info.retain(|block_id, _| terminals.contains(&block_id.as_str()));
                self.view = Some(view);
                self.push_sizes();
            }
            Message::Backend(backend::Event::Block { block_id, shared }) => {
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
            }
            Message::Backend(backend::Event::Redraw { block_id }) => {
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
                // A reconnect leaves every grid as stale as the moment the
                // connection dropped, so say so rather than show it as if it
                // were live.
                self.status = status.message().unwrap_or_default();
                self.connected = status == backend::Status::Online;
            }
            Message::Backend(backend::Event::Failed(error)) => {
                self.status = error;
            }

            Message::KeyPressed { physical, key, modifiers, text, repeat } => {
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

                let pressed = Pressed::new(physical, &key, modifiers);
                match self.keys.dispatch(&pressed) {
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
                if self.prompt.is_some() || self.panel.is_some() {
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
                self.canvas = Size::new(
                    size.width,
                    (size.height - TAB_BAR_HEIGHT - SESSION_BAR_HEIGHT).max(0.0),
                );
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
            Message::OwnBlock(block_id) => self.send(Command::Own(block_id)),
            Message::Wheel { block_id, delta } => self.wheel(&block_id, delta),
            Message::FocusBlock(block_id) => self.send(Command::FocusBlock(block_id)),
            Message::FocusWindow(window_id) => self.send(Command::FocusWindow(window_id)),
            Message::SelectSession(session_id) => {
                self.send(Command::SelectSession(session_id));
            }
            Message::Pasted(Some(text)) if !text.is_empty() => {
                self.send(Command::Paste(text));
            }
            Message::Pasted(_) => {}

            Message::Backend(backend::Event::Keymap(keymap)) => {
                self.keys.set_keymap(keymap);
            }
            Message::Backend(backend::Event::Prompt(prompt)) => {
                // The server asks another app when this one is already
                // showing a question, so there should never be two; if there
                // somehow are, the newest is the one still waiting.
                // A question is waiting on an answer and a panel is not, so
                // the question gets the screen and the keyboard.
                self.panel = None;
                let wants_text = prompt.kind == Kind::Input || prompt.allow_other;
                self.prompt = Some(Asking {
                    typed: prompt.value.clone(),
                    picked: prompt
                        .items
                        .iter()
                        .filter(|item| item.selected)
                        .map(|item| item.id.clone())
                        .collect(),
                    prompt,
                });
                // A field nobody typed in is a question nobody can answer.
                if wants_text {
                    return iced::widget::operation::focus(PROMPT_FIELD);
                }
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
                    *query = text;
                    // The list is a different list now, so the highlight goes
                    // back to the best match, and the view with it.
                    *selected = 0;
                    return self.show_selected(0, 1);
                }
            }
            Message::PaletteMoved(by) => {
                let count = self.palette_matches().len();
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
            Message::PaletteRan(name) => return self.run_action_named(&name),
            Message::RenameTyped(text) => {
                if let Some(Panel::Rename { typed }) = &mut self.panel {
                    *typed = text;
                }
            }
            Message::OpenSettings => self.panel = Some(Panel::Settings { probe: None }),
            Message::PanelClosed => self.panel = None,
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
            return Task::none();
        }
        match &self.panel {
            Some(Panel::Palette { .. }) => match key {
                Key::Named(Named::Enter) => {
                    let name = self
                        .palette_matches()
                        .get(self.palette_selected())
                        .map(|entry| entry.name.clone());
                    match name {
                        Some(name) => self.run_action_named(&name),
                        None => Task::none(),
                    }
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

    /// Runs the palette entry of this name and closes the palette.
    fn run_action_named(&mut self, name: &str) -> Task<Message> {
        // Return arrives here twice: once from the search field's own
        // `on_submit`, and once from the key listener, which hears every key
        // whether or not a widget took it first. Closing the palette is what
        // tells the two apart — the second one finds it already closed, and a
        // palette that isn't open runs nothing.
        if !matches!(self.panel, Some(Panel::Palette { .. })) {
            return Task::none();
        }
        let found = palette::entries(self.keys.keymap())
            .into_iter()
            .find(|entry| entry.name == name);
        self.panel = None;
        match found.map(|entry| entry.run) {
            Some(Run::Here(action)) => self.act(action),
            Some(Run::There(action)) => {
                // `palette` rather than `key`, which is what a configuration
                // file action reads as `ctx.origin`.
                self.send(Command::ServerAction {
                    action,
                    args: None,
                    origin: Origin::Palette,
                });
                Task::none()
            }
            None => Task::none(),
        }
    }

    /// The palette's matches for what has been typed, or nothing when the
    /// palette isn't open.
    fn palette_matches(&self) -> Vec<palette::Entry> {
        let Some(Panel::Palette { query, .. }) = &self.panel else { return Vec::new() };
        let all = palette::entries(self.keys.keymap());
        palette::search(&all, query).into_iter().cloned().collect()
    }

    /// Keeps the highlighted row in view.
    ///
    /// The whole list is in the palette, not the first screenful of it — a
    /// list that stops at twelve shows nothing but the first group, which is
    /// how an action ends up looking as though the client doesn't have it.
    /// So the list scrolls, and the arrow keys have to take it with them.
    fn show_selected(&self, selected: usize, count: usize) -> Task<Message> {
        let last = count.saturating_sub(1).max(1) as f32;
        iced::widget::operation::snap_to(
            PALETTE_LIST,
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
    fn prompt_key(&mut self, key: &Key) -> Task<Message> {
        let Some(open) = &self.prompt else { return Task::none() };
        match key {
            Key::Named(Named::Escape) => self.answer(Answer::Cancelled),
            Key::Named(Named::Enter) => {
                let answer = match (open.prompt.kind, open.prompt.multiple) {
                    (Kind::Pick, true) => Answer::Ids(open.picked.clone()),
                    // A pick that takes typed text answers with it when
                    // nothing is chosen; otherwise the first choice stands.
                    (Kind::Pick, false) if open.prompt.allow_other => {
                        Answer::Text(open.typed.clone())
                    }
                    (Kind::Pick, false) => match open.picked.first() {
                        Some(id) => Answer::Ids(vec![id.clone()]),
                        None => Answer::Cancelled,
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
    fn act(&mut self, action: Action) -> Task<Message> {
        match action {
            Action::Paste => return iced::clipboard::read().map(Message::Pasted),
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
                        // A search field nobody can type in is no search at
                        // all, so it takes the keyboard as it opens.
                        iced::widget::operation::focus(PALETTE_FIELD)
                    }
                };
            }
            Action::Settings => self.panel = Some(Panel::Settings { probe: None }),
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
            // Not ours: the backend turns it into session methods.
            other => self.send(Command::Act(other)),
        }
        Task::none()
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
        let tabs: Element<_> = match self.view.as_deref() {
            Some(view) if !view.windows.is_empty() => {
                let mut strip = row![].spacing(4).padding(4);
                for window in &view.windows {
                    let active = view.active_window_id.as_deref() == Some(&window.window_id);
                    strip = strip.push(
                        button(self.tab_label(window))
                            .style(if active { button::primary } else { button::secondary })
                            .on_press(Message::FocusWindow(window.window_id.clone())),
                    );
                }
                scrollable(strip)
                    .direction(scrollable::Direction::Horizontal(
                        scrollable::Scrollbar::new().width(0).scroller_width(0),
                    ))
                    .into()
            }
            _ => text(self.status.clone()).size(13).into(),
        };

        // The session strip: which session is shown, and the others to switch
        // to. Without it an empty session looks like a broken client.
        let mut strip: iced::widget::Row<'_, Message> = row![].spacing(4).padding(4);
        for session in &self.sessions {
            let active = session.session_id == self.current_session;
            strip = strip.push(
                button(text(session.name()).size(12))
                    .style(if active { button::primary } else { button::text })
                    .on_press(Message::SelectSession(session.session_id.clone())),
            );
        }
        let sessions = scrollable(strip).direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new().width(0).scroller_width(0),
        ));
        // While the client isn't following the server, everything below is as
        // stale as the moment the connection dropped. A pane can't say that
        // about itself, so the strip does.
        let sessions: Element<_> = if self.connected || self.status.is_empty() {
            sessions.into()
        } else {
            row![
                sessions,
                text(self.status.clone())
                    .size(12)
                    .color(color(state_color(State::Blocked)))
            ]
            .spacing(8)
            .padding([0, 6])
            .align_y(iced::Alignment::Center)
            .into()
        };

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
        };
        // The panes sit on the window ground, set back by the window's own
        // padding: that, and the gap between panes, is all the ground that
        // shows. (`chrome`, the opaque stand-in, because this window is not
        // translucent.)
        let ground = crate::theme::Theme::dark().chrome_color();
        let panes = iced::widget::container(panes.view())
            .padding(iced::Padding {
                top: 0.0,
                right: crate::theme::space::S2,
                bottom: crate::theme::space::S2,
                left: crate::theme::space::S2,
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(ground)),
                ..Default::default()
            });

        // A way into the settings without knowing the key for it, which is
        // the one thing the settings panel is there to tell you.
        let bar = row![
            iced::widget::container(sessions).width(Length::Fill),
            button(text("settings").size(11))
                .style(button::text)
                .on_press(Message::OpenSettings),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);

        let screen = column![
            iced::widget::container(bar).height(Length::Fixed(SESSION_BAR_HEIGHT)),
            iced::widget::container(tabs).height(Length::Fixed(TAB_BAR_HEIGHT)),
            Element::from(panes)
        ];

        // A question from a Lua action sits over the panes until it is
        // answered: the keyboard is already its while it is open, so it had
        // better be the thing on screen. A panel sits there the same way, and
        // a question beats a panel, because something is waiting on it.
        if let Some(asking) = self.prompt_view() {
            return iced::widget::stack![screen, asking].into();
        }
        match self.panel_view() {
            Some(panel) => iced::widget::stack![screen, panel].into(),
            None => screen.into(),
        }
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
        }
    }

    /// The command palette: what has been typed, and the actions it matches.
    fn palette_card(&self, query: &str, selected: usize) -> Element<'_, Message> {
        let matches = self.palette_matches();
        let chosen = matches.get(selected).map(|entry| entry.name.clone());

        let mut field = iced::widget::text_input("Run an action\u{2026}", query)
            .on_input(Message::PaletteTyped)
            .padding(8)
            .id(PALETTE_FIELD);
        if let Some(name) = chosen {
            field = field.on_submit(Message::PaletteRan(name));
        }

        let mut rows = column![].spacing(2);
        if matches.is_empty() {
            rows = rows.push(dim(text("no action matches").size(12)));
        }
        for (index, entry) in matches.iter().enumerate() {
            let mut label = column![text(entry.title.clone()).size(13)].spacing(2);
            if !entry.subtitle().is_empty() {
                label = label.push(dim(text(entry.subtitle().to_owned()).size(11)));
            }
            let mut line = row![label]
                .spacing(10)
                .align_y(iced::Alignment::Center)
                .push(iced::widget::Space::new().width(Length::Fill));
            // The key that runs it, which is the other half of what a palette
            // is for: it teaches the shortcut while you use the list.
            if let Some(keys) = entry.keys.first() {
                line = line.push(dim(text(keys.clone()).size(11)));
            }
            rows = rows.push(
                button(line)
                    .width(Length::Fill)
                    .style(if index == selected { button::primary } else { button::text })
                    .on_press(Message::PaletteRan(entry.name.clone())),
            );
        }

        column![
            field,
            scrollable(rows)
                .id(PALETTE_LIST)
                .height(Length::Fixed(PALETTE_HEIGHT)),
        ]
        .spacing(6)
        .padding(16)
        .width(Length::Fixed(620.0))
        .into()
    }

    /// The settings panel: what this client is attached to, and what every key
    /// does.
    fn settings_card(&self, probe: Option<&Probed>) -> Element<'_, Message> {
        let keymap = self.keys.keymap();
        let mut body = column![].spacing(6);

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

        body = body.push(iced::widget::Space::new().height(Length::Fixed(6.0)));
        body = body.push(heading("Keyboard"));
        body = body.push(dim(text(
            "Shortcuts are on Super, which the server spells cmd and Rex for \
             Mac puts on Command. A desktop binds Super chords itself and \
             takes them before this client sees them; the keys below that \
             don't use Super are the ones it can't take.",
        )
        .size(11)));

        // The probe: what the last key arrived as, and what the keymap says
        // about it. A chord that never appears here is one the desktop ate.
        let probed = match probe {
            Some(probed) => column![
                text(probed.spelling.clone()).size(13),
                dim(text(probed.outcome.clone()).size(11)),
            ]
            .spacing(2),
            None => column![dim(text(
                "Press any key to see what this client receives. Esc closes \
                 this panel.",
            )
            .size(11))],
        };
        body = body.push(
            iced::widget::container(probed)
                .padding(8)
                .width(Length::Fill)
                .style(iced::widget::container::bordered_box),
        );

        for problem in &keymap.diagnostics {
            let color = if problem.severity == "error" { State::Error } else { State::Blocked };
            let mut line = format!("{}: {}", problem.severity, problem.message);
            if let Some(source) = &problem.source {
                line.push_str(&format!(" ({source})"));
            }
            body = body.push(text(line).size(11).color(color_of(color)));
        }

        for section in self.shortcut_sections() {
            body = body.push(iced::widget::Space::new().height(Length::Fixed(6.0)));
            body = body.push(heading(&section.category));
            for Shortcut { keys, title, source } in section.shortcuts {
                let mut line = row![
                    iced::widget::container(text(keys).size(12))
                        .width(Length::Fixed(170.0)),
                    text(title).size(12),
                ]
                .spacing(8)
                .align_y(iced::Alignment::Center);
                if !source.is_empty() {
                    line = line
                        .push(iced::widget::Space::new().width(Length::Fill))
                        .push(dim(text(source).size(10)));
                }
                body = body.push(line);
            }
        }

        let card = column![
            row![
                text("Settings").size(16),
                iced::widget::Space::new().width(Length::Fill),
                button(text("Close").size(12))
                    .style(button::secondary)
                    .on_press(Message::PanelClosed),
            ]
            .align_y(iced::Alignment::Center),
            scrollable(body).height(Length::Fill),
        ]
        .spacing(10)
        .padding(16)
        .width(Length::Fixed(760.0))
        .height(Length::Fixed(560.0));
        card.into()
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
    fn prompt_view(&self) -> Option<Element<'_, Message>> {
        let open = self.prompt.as_ref()?;
        let prompt = &open.prompt;

        let mut card = column![].spacing(10).padding(16).max_width(520);
        card = card.push(text(prompt.title.clone()).size(16));
        if !prompt.action.is_empty() {
            card = card.push(
                text(prompt.action.clone())
                    .size(11)
                    .color(color(state_color(State::Idle))),
            );
        }

        // A field for a prompt that takes text: an `input`, or a `pick` that
        // accepts something not on its list.
        if prompt.kind == Kind::Input || prompt.allow_other {
            let mut field = iced::widget::text_input(&prompt.placeholder, &open.typed)
                .on_input(Message::PromptTyped)
                .on_submit(Message::PromptAnswered(Answer::Text(open.typed.clone())))
                .padding(8);
            // The field holds the keyboard, so it takes focus by itself.
            field = field.id(PROMPT_FIELD);
            card = card.push(field);
        }

        for item in &prompt.items {
            let chosen = open.picked.contains(&item.id);
            let mut row = row![].spacing(8).align_y(iced::Alignment::Center);
            if prompt.multiple {
                row = row.push(text(if chosen { "\u{2611}" } else { "\u{2610}" }).size(14));
            }
            let mut label = column![text(item.label().to_owned()).size(13)].spacing(2);
            if !item.subtitle.is_empty() {
                label = label.push(
                    text(item.subtitle.clone())
                        .size(11)
                        .color(color(state_color(State::Idle))),
                );
            }
            row = row.push(label);
            if !item.detail.is_empty() {
                row = row.push(iced::widget::Space::new().width(Length::Fill));
                row = row.push(text(item.detail.clone()).size(11));
            }
            card = card.push(
                button(row)
                    .style(if chosen { button::primary } else { button::secondary })
                    .width(Length::Fill)
                    .on_press(Message::PromptPicked(item.id.clone())),
            );
        }

        let answer = match (prompt.kind, prompt.multiple) {
            (Kind::Pick, true) => Answer::Ids(open.picked.clone()),
            (Kind::Pick, false) if prompt.allow_other => Answer::Text(open.typed.clone()),
            (Kind::Pick, false) => match open.picked.first() {
                Some(id) => Answer::Ids(vec![id.clone()]),
                None => Answer::Cancelled,
            },
            _ => Answer::Text(open.typed.clone()),
        };
        card = card.push(
            row![
                button(text("Cancel").size(13))
                    .style(button::secondary)
                    .on_press(Message::PromptAnswered(Answer::Cancelled)),
                button(text(prompt.confirm_label()).size(13))
                    .style(button::primary)
                    .on_press(Message::PromptAnswered(answer)),
            ]
            .spacing(8),
        );

        Some(
            iced::widget::container(
                iced::widget::container(card).style(iced::widget::container::rounded_box),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(iced::Alignment::Center)
            .align_y(iced::Alignment::Center)
            .into(),
        )
    }

    /// A window tab: a dot for the loudest thing happening in it, then what
    /// to call it.
    ///
    /// A name a person gave the window wins, because that is what a label is
    /// for. Rex labels a *new* window after its own ID — "Window b80f9ead"
    /// names nothing a person would recognise — so in that case the focused
    /// terminal speaks for the window instead.
    fn tab_label(&self, window: &crate::session::Window) -> Element<'_, Message> {
        let chosen =
            (!window.label.is_empty() && !window.has_generated_label()).then(|| window.label.clone());
        let name = chosen
            .or_else(|| {
                window
                    .focused_block_id
                    .as_deref()
                    .and_then(|block_id| self.block_label(block_id))
            })
            .or_else(|| (!window.label.is_empty()).then(|| window.label.clone()))
            .unwrap_or_else(|| "window".to_owned());

        let mut label = row![].spacing(5).align_y(iced::Alignment::Center);
        if let Some(state) = self.window_state(window) {
            label = label.push(text("\u{25cf}").size(11).color(color(state_color(state))));
        }
        label.push(text(name).size(13)).into()
    }

    /// The loudest Program Status state among a window's blocks.
    fn window_state(&self, window: &crate::session::Window) -> Option<State> {
        window
            .layers
            .iter()
            .flat_map(|layer| &layer.blocks)
            .filter_map(|block| self.info.get(&block.block_id))
            .filter_map(|info| info.headline())
            .map(|record| record.state)
            .max_by_key(|state| state.urgency())
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let backend =
            Subscription::run_with(self.endpoint.clone(), backend_stream).map(Message::Backend);

        // Keys are listened for globally: the canvas has no focus of its own,
        // and every key belongs to the focused terminal.
        let events = iced::event::listen_with(|event, _status, _window| match event {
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
            _ => None,
        });

        Subscription::batch([backend, events])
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
    fn wheel(&mut self, block_id: &str, delta: ScrollDelta) {
        let Some(block) = self.blocks.get(block_id) else { return };
        if block.screen.alt_screen {
            let (delta_x, delta_y, delta_mode) = wheel_event(delta);
            self.send(Command::Wheel {
                block_id: block_id.to_owned(),
                delta_x,
                delta_y,
                delta_mode,
            });
            return;
        }
        let rows = block.screen.rows.max(1);
        self.scroll_by(block_id, scroll_pixels(delta, rows, self.cell().1));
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

    /// One cell, at this window's scale.
    fn cell(&self) -> (f32, f32) {
        crate::grid::cell_size_at(self.scale)
    }

    /// The area the panes are laid out in: the canvas less the window's own
    /// padding.
    fn pane_area(&self) -> Size {
        let pad = crate::theme::space::S2;
        Size::new((self.canvas.width - 2.0 * pad).max(0.0), (self.canvas.height - pad).max(0.0))
    }

    /// Tells the server how big each visible pane is, as the blocks' owner.
    fn push_sizes(&mut self) {
        let Some(view) = self.view.clone() else { return };
        let Some(window) = view.active_window() else { return };
        if self.canvas.width <= 0.0 || self.canvas.height <= 0.0 {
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

/// The rename field: the name so far, and what leaving it empty does.
///
/// The hint is always on screen rather than a placeholder, because the field
/// starts out holding the current name and a placeholder would never show.
fn rename_card(typed: &str) -> Element<'_, Message> {
    let field = iced::widget::text_input("Session name", typed)
        .on_input(Message::RenameTyped)
        .padding(8)
        .id(RENAME_FIELD);
    column![
        text("Rename Session").size(16),
        field,
        dim(text(
            "Enter renames, Esc cancels. Leave it empty to go back to the name \
             the server chose.",
        )
        .size(11)),
    ]
    .spacing(8)
    .padding(16)
    .width(Length::Fixed(420.0))
    .into()
}

/// A panel, centred over the panes, as a prompt is.
fn over_panes(card: Element<'_, Message>) -> Element<'_, Message> {
    iced::widget::container(
        iced::widget::container(card).style(iced::widget::container::rounded_box),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(iced::Alignment::Center)
    .align_y(iced::Alignment::Center)
    .into()
}

/// Text the eye skips until it needs it: a subtitle, a source, a hint.
fn dim<'a>(text: iced::widget::Text<'a>) -> Element<'a, Message> {
    text.color(color_of(State::Idle)).into()
}

/// The name of a group of settings or shortcuts.
fn heading(name: &str) -> Element<'static, Message> {
    text(name.to_owned()).size(13).into()
}

/// One named thing and its value, in the settings panel's left column.
fn field(name: &str, value: String) -> Element<'static, Message> {
    row![
        iced::widget::container(dim(text(name.to_owned()).size(12)))
            .width(Length::Fixed(170.0)),
        text(value).size(12),
    ]
    .spacing(8)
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

/// A wheel turn as Rex's `wheel` block event spells it: `delta_y` positive
/// scrolls down and `delta_x` positive scrolls right, which is the opposite of
/// iced's signs on both axes.
fn wheel_event(delta: ScrollDelta) -> (f32, f32, DeltaMode) {
    match delta {
        ScrollDelta::Lines { x, y } => (-x, -y, DeltaMode::Line),
        ScrollDelta::Pixels { x, y } => (-x, -y, DeltaMode::Pixel),
    }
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
        alt_screen: false,
    }
}


// `&String` rather than `&str` is forced: `run_with` takes `fn(&D) -> S` and
// `D` is the `String` endpoint.
#[allow(clippy::ptr_arg)]
fn backend_stream(
    endpoint: &String,
) -> std::pin::Pin<Box<dyn iced::futures::Stream<Item = backend::Event> + Send>> {
    let endpoint = endpoint.clone();
    Box::pin(iced::stream::channel(64, move |output| {
        backend::run(endpoint, output)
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
