//! The iced UI: one session, its windows as tabs, and its panes.

use crate::backend::{self, Command, Shared};
use crate::blockinfo::{BlockInfo, State};
use crate::keymap::{self, KeyAction};
use crate::session::{Pane, SessionSummary, SessionView};
use crate::terminal::{Rgb, Screen};
use iced::keyboard::key::Physical;
use iced::keyboard::{Key, Modifiers};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Stroke, Text};
use iced::widget::{button, column, row, scrollable, text};
use iced::{
    Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Subscription, Task, Vector,
};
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
/// The badges drawn over the top-right of a pane.
const BADGE_FONT_SIZE: f32 = 11.0;
/// A monospace glyph at [`BADGE_FONT_SIZE`] is about this wide.
const BADGE_CHAR_WIDTH: f32 = BADGE_FONT_SIZE * 0.6;
const BADGE_PAD: f32 = 4.0;
const BADGE_MARGIN: f32 = 4.0;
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
struct BlockView {
    shared: Arc<Shared>,
    screen: Screen,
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

        let panes = Canvas::new(SessionCanvas {
            view: self.view.as_deref(),
            blocks: &self.blocks,
            info: &self.info,
            status: &self.status,
        })
        .width(Length::Fill)
        .height(Length::Fill);

        column![
            iced::widget::container(sessions).height(Length::Fixed(SESSION_BAR_HEIGHT)),
            iced::widget::container(tabs).height(Length::Fixed(TAB_BAR_HEIGHT)),
            panes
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
    }
}

fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}

/// Draws the active window: every pane of every drawn layer, back to front.
struct SessionCanvas<'a> {
    view: Option<&'a SessionView>,
    blocks: &'a HashMap<String, BlockView>,
    info: &'a HashMap<String, Arc<BlockInfo>>,
    status: &'a str,
}

impl<'a> SessionCanvas<'a> {
    fn panes(&self) -> Vec<Pane> {
        self.view
            .and_then(|view| view.active_window())
            .map(|window| window.panes())
            .unwrap_or_default()
    }

    /// The pane under a point, searching front to back.
    fn pane_at(&self, bounds: Rectangle, point: Point) -> Option<Pane> {
        let panes = self.panes();
        panes.into_iter().rev().find(|pane| {
            let (x, y, w, h) = pane.rect.scale(bounds.width, bounds.height);
            point.x >= x && point.x < x + w && point.y >= y && point.y < y + h
        })
    }
}

impl canvas::Program<Message> for SessionCanvas<'_> {
    type State = ();

    fn update(
        &self,
        _state: &mut Self::State,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Option<canvas::Action<Message>> {
        // Clicking a pane focuses it, which the server then tells every client.
        if let iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
            iced::mouse::Button::Left,
        )) = event
            && let Some(position) = cursor.position_in(bounds)
            && let Some(pane) = self.pane_at(bounds, position)
            && !pane.focused
        {
            return Some(canvas::Action::publish(Message::FocusBlock(pane.block_id)));
        }
        None
    }

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let fallback = crate::terminal::Palette::default();
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), color(fallback.background));

        let panes = self.panes();
        if panes.is_empty() {
            if !self.status.is_empty() {
                frame.fill_text(Text {
                    content: self.status.to_owned(),
                    position: Point::new(8.0, 8.0),
                    color: color(fallback.foreground),
                    size: FONT_SIZE.into(),
                    font: Font::MONOSPACE,
                    ..Text::default()
                });
            }
            return vec![frame.into_geometry()];
        }

        // With one pane on screen the tab already names it, so its own label
        // would only cover output. With several, nothing else says which is
        // which.
        let named = panes.len() > 1;

        for pane in &panes {
            let (x, y, width, height) = pane.rect.scale(bounds.width, bounds.height);
            let region = Rectangle { x, y, width, height };

            let Some(block) = self.blocks.get(&pane.block_id) else {
                // The view knows about it before its stream has opened.
                frame.fill_rectangle(
                    Point::new(x, y),
                    Size::new(width, height),
                    color(fallback.background),
                );
                continue;
            };

            // Not `with_clip`: in iced 0.14 a mesh drawn inside one never
            // reaches the screen, while text does, which silently loses every
            // background and the cursor. Translating and drawing only the
            // cells that fit keeps the pane's content inside it without one.
            frame.with_save(|frame| {
                frame.translate(Vector::new(region.x, region.y));
                draw_screen(frame, &block.screen, width, height);
                if let Some(info) = self.info.get(&pane.block_id) {
                    draw_badges(frame, info, width, named);
                }
            });

            // A border, brighter on the focused pane, so splits read as panes.
            let border = if pane.focused {
                Color::from_rgb8(0x5b, 0x90, 0xd0)
            } else {
                Color::from_rgb8(0x30, 0x30, 0x38)
            };
            frame.stroke(
                &Path::rectangle(Point::new(x, y), Size::new(width, height)),
                Stroke::default().with_color(border).with_width(1.0),
            );
        }

        vec![frame.into_geometry()]
    }
}

/// Draws one grid at the frame's origin.
///
/// Only the cells that fit in `width` by `height` are drawn, which keeps a
/// pane's content inside it without a clip region.
fn draw_screen(frame: &mut Frame, screen: &Screen, width: f32, height: f32) {
    frame.fill_rectangle(
        Point::ORIGIN,
        Size::new(width, height),
        color(screen.background),
    );
    if screen.cols == 0 || screen.rows == 0 {
        return;
    }
    let (cell_w, cell_h) = cell_size();
    let cols = screen.cols.min((width / cell_w).floor().max(0.0) as usize);
    let rows = screen.rows.min((height / cell_h).floor().max(0.0) as usize);

    // Backgrounds first, as runs of equal colour, so a filled line is one
    // rectangle instead of eighty.
    for row in 0..rows {
        let mut col = 0;
        while col < cols {
            let Some(cell) = screen.cell(col, row) else { break };
            if cell.bg == screen.background {
                col += 1;
                continue;
            }
            let start = col;
            let bg = cell.bg;
            while col < cols && screen.cell(col, row).map(|cell| cell.bg) == Some(bg) {
                col += 1;
            }
            frame.fill_rectangle(
                Point::new(start as f32 * cell_w, row as f32 * cell_h),
                Size::new((col - start) as f32 * cell_w, cell_h),
                color(bg),
            );
        }
    }

    // Then one glyph per cell, each at its own cell origin.
    for row in 0..rows {
        for col in 0..cols {
            let Some(cell) = screen.cell(col, row) else { continue };
            if cell.underline || cell.strikeout {
                draw_lines(frame, cell, col, row, cell_w, cell_h);
            }
            if cell.ch == ' ' || cell.ch == '\0' {
                continue;
            }
            frame.fill_text(Text {
                content: cell.ch.to_string(),
                position: Point::new(col as f32 * cell_w, row as f32 * cell_h),
                color: color(cell.fg),
                size: FONT_SIZE.into(),
                font: Font::MONOSPACE,
                ..Text::default()
            });
        }
    }

    let Some((col, row)) = screen.cursor else { return };
    if col >= cols || row >= rows {
        return;
    }
    let x = col as f32 * cell_w;
    let y = row as f32 * cell_h;
    let cursor = color(screen.foreground);
    match screen.cursor_shape {
        CursorShape::Underline => frame.fill_rectangle(
            Point::new(x, y + cell_h - 2.0),
            Size::new(cell_w, 2.0),
            cursor,
        ),
        CursorShape::Beam => {
            frame.fill_rectangle(Point::new(x, y), Size::new(2.0, cell_h), cursor)
        }
        CursorShape::Hidden => {}
        // Block, and anything a newer rio-vt adds.
        _ => {
            frame.fill_rectangle(Point::new(x, y), Size::new(cell_w, cell_h), cursor);
            if let Some(cell) = screen.cell(col, row)
                && cell.ch != ' '
                && cell.ch != '\0'
            {
                frame.fill_text(Text {
                    content: cell.ch.to_string(),
                    position: Point::new(x, y),
                    color: color(screen.background),
                    size: FONT_SIZE.into(),
                    font: Font::MONOSPACE,
                    ..Text::default()
                });
            }
        }
    }
}

/// What a Program Status state looks like. Ordered the way a person reads
/// them: red stops you, amber asks you something, blue is working, green is
/// finished.
fn state_color(state: State) -> Rgb {
    match state {
        State::Error => [0xc8, 0x4c, 0x4c],
        State::Blocked => [0xd4, 0xa0, 0x4f],
        State::Working => [0x5b, 0x90, 0xd0],
        State::Done => [0x7f, 0xb3, 0x5e],
        State::Idle => [0x5a, 0x5a, 0x62],
    }
}

/// Draws what the server knows about a terminal over the top-right of its
/// pane: what a program says it is doing, what it is listening on, and — when
/// panes are split — what to call this one.
///
/// Nothing is drawn for a quiet terminal, so an idle pane is all output. The
/// frame is already translated to the pane's origin.
fn draw_badges(frame: &mut Frame, info: &BlockInfo, width: f32, named: bool) {
    let mut chips: Vec<(String, Rgb, Rgb)> = Vec::new();

    if let Some(record) = info.headline() {
        let background = state_color(record.state);
        chips.push((record.summary(), background, [0x14, 0x14, 0x18]));
    }
    if !info.ports.is_empty() {
        chips.push((ports_label(info), [0x2a, 0x2a, 0x34], [0xa8, 0xb4, 0xc8]));
    }
    if named {
        let label = info.label();
        if !label.is_empty() {
            chips.push((label, [0x22, 0x22, 0x2a], [0x8a, 0x8a, 0x96]));
        }
    }
    if chips.is_empty() {
        return;
    }

    let line = BADGE_FONT_SIZE + 2.0 * BADGE_PAD;
    // Every chip has to fit the pane with a margin on both sides.
    let room = width - 2.0 * BADGE_MARGIN - 2.0 * BADGE_PAD;
    if room < BADGE_CHAR_WIDTH * 3.0 {
        return;
    }
    let most = (room / BADGE_CHAR_WIDTH).floor() as usize;

    let mut y = BADGE_MARGIN;
    for (label, background, foreground) in chips {
        let label = shorten(&label, most);
        let chip = label.chars().count() as f32 * BADGE_CHAR_WIDTH + 2.0 * BADGE_PAD;
        let x = width - BADGE_MARGIN - chip;

        frame.fill_rectangle(Point::new(x, y), Size::new(chip, line), color(background));
        frame.fill_text(Text {
            content: label,
            position: Point::new(x + BADGE_PAD, y + BADGE_PAD),
            color: color(foreground),
            size: BADGE_FONT_SIZE.into(),
            font: Font::MONOSPACE,
            ..Text::default()
        });
        y += line + 3.0;
        if y + line > frame.height() {
            return;
        }
    }
}

/// The ports a terminal is listening on, shortest useful form first.
fn ports_label(info: &BlockInfo) -> String {
    let mut ports: Vec<u16> = info.ports.iter().map(|port| port.port).collect();
    ports.sort_unstable();
    ports.dedup();
    match ports.as_slice() {
        [] => String::new(),
        [one] => format!(":{one}"),
        [first, rest @ ..] => format!(":{first} +{}", rest.len()),
    }
}

/// Cuts a label to `most` characters, marking that it was cut.
fn shorten(label: &str, most: usize) -> String {
    if label.chars().count() <= most {
        return label.to_owned();
    }
    let kept: String = label.chars().take(most.saturating_sub(1)).collect();
    format!("{kept}…")
}

fn draw_lines(
    frame: &mut Frame,
    cell: &crate::terminal::Cell,
    col: usize,
    row: usize,
    cell_w: f32,
    cell_h: f32,
) {
    let x = col as f32 * cell_w;
    let y = row as f32 * cell_h;
    if cell.underline {
        frame.fill(
            &Path::rectangle(Point::new(x, y + cell_h - 1.5), Size::new(cell_w, 1.0)),
            color(cell.fg),
        );
    }
    if cell.strikeout {
        frame.fill(
            &Path::rectangle(Point::new(x, y + cell_h / 2.0), Size::new(cell_w, 1.0)),
            color(cell.fg),
        );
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
