//! The iced UI: one session, its windows as tabs, and its panes.

use crate::backend::{self, Command, Shared};
use crate::blockinfo::{BlockInfo, State};
use crate::keymap::{self, KeyAction};
use crate::panes::{Panes, color, state_color};
use crate::proto::DeltaMode;
use crate::session::{SessionSummary, SessionView};
use crate::terminal::Screen;
use iced::keyboard::key::Physical;
use iced::keyboard::{Key, Modifiers};
use iced::mouse::ScrollDelta;
use iced::widget::{button, column, row, scrollable, text};
use iced::{Element, Length, Size, Subscription, Task};
use rio_vt::ansi::CursorShape;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;

const FONT_SIZE: f32 = 14.0;
/// A monospace cell is about this much of the font size. Each glyph is drawn at
/// its own cell origin, so the grid stays aligned even if a font's advance
/// differs a little from this.
const CELL_WIDTH_RATIO: f32 = 0.6;
const CELL_HEIGHT_RATIO: f32 = 1.3;
/// Height of the tab strip, which the panes sit below.
pub const TAB_BAR_HEIGHT: f32 = 32.0;
/// Height of the session strip above the window tabs.
pub const SESSION_BAR_HEIGHT: f32 = 28.0;
/// The top of the pane area, below both strips.
pub const PANES_TOP: f32 = SESSION_BAR_HEIGHT + TAB_BAR_HEIGHT;

pub fn run(endpoint: String) -> iced::Result {
    iced::application(move || App::new(endpoint.clone()), App::update, App::view)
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
    /// The area the panes are drawn in, in pixels.
    canvas: Size,
    /// The last size reported per block, so we don't repeat ourselves.
    reported: HashMap<String, (u16, u16)>,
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
            canvas: Size::new(0.0, 0.0),
            reported: HashMap::new(),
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
                // Ctrl+Shift+V pastes, and never reaches the program.
                if modifiers.control()
                    && modifiers.shift()
                    && physical == Physical::Code(iced::keyboard::key::Code::KeyV)
                {
                    return iced::clipboard::read().map(Message::Pasted);
                }
                // Typing belongs on the live screen: a key sent while
                // scrolled back answers a prompt you cannot see.
                if let Some(block_id) = self.focused_block().map(str::to_owned) {
                    self.scroll_to_bottom(&block_id);
                }
                let action = if repeat { KeyAction::Repeat } else { KeyAction::Press };
                let event =
                    keymap::key_event(physical, &key, modifiers, text.as_deref(), action);
                self.send(Command::Key(event));
            }
            Message::KeyReleased { physical, key, modifiers } => {
                let event =
                    keymap::key_event(physical, &key, modifiers, None, KeyAction::Release);
                self.send(Command::Key(event));
            }
            Message::WindowResized(size) => {
                self.canvas = Size::new(
                    size.width,
                    (size.height - TAB_BAR_HEIGHT - SESSION_BAR_HEIGHT).max(0.0),
                );
                self.push_sizes();
            }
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
        }
        Task::none()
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
            status: &self.status,
        };

        column![
            iced::widget::container(sessions).height(Length::Fixed(SESSION_BAR_HEIGHT)),
            iced::widget::container(tabs).height(Length::Fixed(TAB_BAR_HEIGHT)),
            Element::from(panes)
        ]
        .into()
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
        self.scroll_by(block_id, scroll_pixels(delta, rows));
    }

    /// Moves a block's view `up_px` pixels back through its scrollback.
    ///
    /// The whole-line part goes to the grid and the remainder is kept here, so
    /// a trackpad's small deltas add up instead of being thrown away. The
    /// grid's own offset is the truth: output arriving while the view is
    /// scrolled back moves it to keep the same rows on screen.
    fn scroll_by(&mut self, block_id: &str, up_px: f32) {
        let (_, cell_h) = cell_size();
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

    /// Tells the server how big each visible pane is, as the blocks' owner.
    fn push_sizes(&mut self) {
        let Some(view) = self.view.clone() else { return };
        let Some(window) = view.active_window() else { return };
        if self.canvas.width <= 0.0 || self.canvas.height <= 0.0 {
            return;
        }
        let (cell_w, cell_h) = cell_size();

        for pane in window.panes() {
            let (_, _, width, height) = pane.rect.scale(self.canvas.width, self.canvas.height);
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

/// How many rows one notch of a line-based wheel scrolls. What a mouse wheel
/// does everywhere else.
const ROWS_PER_NOTCH: f32 = 3.0;

/// How far back through the scrollback one wheel event reaches, in pixels.
/// Positive goes back in history, which is the direction iced reports as
/// positive too.
fn scroll_pixels(delta: ScrollDelta, rows: usize) -> f32 {
    let (_, cell_h) = cell_size();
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
    (
        (FONT_SIZE * CELL_WIDTH_RATIO).round().max(1.0),
        (FONT_SIZE * CELL_HEIGHT_RATIO).round().max(1.0),
    )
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
