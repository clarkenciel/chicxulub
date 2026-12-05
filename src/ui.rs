//! The iced UI. Milestone 2: one terminal block in one window.

use crate::backend::{self, Command, Shared};
use crate::keymap::{self, KeyAction};
use crate::terminal::{Rgb, Screen};
use iced::keyboard::key::Physical;
use iced::keyboard::{Key, Modifiers};
use iced::widget::canvas::{self, Canvas, Frame, Geometry, Path, Text};
use iced::{Color, Element, Font, Length, Point, Rectangle, Renderer, Size, Subscription, Task};
use rio_vt::ansi::CursorShape;
use std::sync::Arc;
use tokio::sync::mpsc;

const FONT_SIZE: f32 = 14.0;
/// A monospace cell is about this much of the font size. Each glyph is drawn at
/// its own cell origin, so the grid stays aligned even if a font's advance
/// differs a little from this.
const CELL_WIDTH_RATIO: f32 = 0.6;
const CELL_HEIGHT_RATIO: f32 = 1.3;

pub fn run(endpoint: String) -> iced::Result {
    iced::application(move || App::new(endpoint.clone()), App::update, App::view)
        .subscription(App::subscription)
        .title(App::title)
        .theme(|_: &App| iced::Theme::Dark)
        .antialiasing(true)
        .run()
}

struct App {
    endpoint: String,
    commands: Option<mpsc::UnboundedSender<Command>>,
    shared: Option<Arc<Shared>>,
    screen: Screen,
    label: String,
    status: String,
    /// The last size we told the server, so we don't repeat ourselves.
    reported: Option<(u16, u16)>,
    pane: Size,
}

#[derive(Debug, Clone)]
enum Message {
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
    Resized(Size),
    Pasted(Option<String>),
}

impl App {
    fn new(endpoint: String) -> Self {
        Self {
            endpoint,
            commands: None,
            shared: None,
            screen: blank_screen(),
            label: "terminal".to_owned(),
            status: "connecting…".to_owned(),
            reported: None,
            pane: Size::new(0.0, 0.0),
        }
    }

    fn title(&self) -> String {
        format!("{} — chicxulub", self.label)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Backend(backend::Event::Ready { commands, shared }) => {
                self.commands = Some(commands);
                self.shared = Some(shared);
                self.snapshot();
                self.push_size();
            }
            Message::Backend(backend::Event::Attached { label, .. }) => {
                self.label = label;
                self.status = String::new();
                self.push_size();
            }
            Message::Backend(backend::Event::Redraw) => {
                if let Some(shared) = &self.shared {
                    // Clear before copying, so a change during the copy sends
                    // another redraw rather than being lost.
                    shared.clear_dirty();
                }
                self.snapshot();
            }
            Message::Backend(backend::Event::Resized { cols, rows }) => {
                // The server's authoritative size; our grid already followed.
                self.reported = Some((cols, rows));
                self.snapshot();
            }
            Message::Backend(backend::Event::ChildExited { exit_code }) => {
                self.status = format!("program exited with {exit_code}");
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
            Message::Resized(size) => {
                self.pane = size;
                self.push_size();
            }
            Message::Pasted(Some(text)) if !text.is_empty() => {
                self.send(Command::Paste(text));
            }
            Message::Pasted(_) => {}
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let terminal = Canvas::new(TerminalView { screen: &self.screen, status: &self.status })
            .width(Length::Fill)
            .height(Length::Fill);
        terminal.into()
    }

    fn subscription(&self) -> Subscription<Message> {
        let backend =
            Subscription::run_with(self.endpoint.clone(), backend_stream).map(Message::Backend);

        // Keys are listened for globally: the canvas has no focus of its own,
        // and every key belongs to the terminal.
        let keys = iced::event::listen_with(|event, _status, _window| match event {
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
                Some(Message::Resized(size))
            }
            _ => None,
        });

        Subscription::batch([backend, keys])
    }

    fn snapshot(&mut self) {
        if let Some(shared) = &self.shared
            && let Ok(terminal) = shared.terminal.lock()
        {
            self.screen = terminal.screen();
        }
    }

    fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(command);
        }
    }

    /// Tells the server the size our pane can show, as the block's owner.
    fn push_size(&mut self) {
        let (cell_w, cell_h) = cell_size();
        if self.pane.width < cell_w || self.pane.height < cell_h {
            return;
        }
        let cols = (self.pane.width / cell_w).floor().max(1.0) as u16;
        let rows = (self.pane.height / cell_h).floor().max(1.0) as u16;

        if self.reported == Some((cols, rows)) {
            return;
        }
        self.reported = Some((cols, rows));
        self.send(Command::Resize {
            cols,
            rows,
            cell_width_px: cell_w.round() as u32,
            cell_height_px: cell_h.round() as u32,
        });
    }
}

fn cell_size() -> (f32, f32) {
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

/// Draws the visible rows of a grid, the cursor, and nothing else.
struct TerminalView<'a> {
    screen: &'a Screen,
    status: &'a str,
}

impl<Message> canvas::Program<Message> for TerminalView<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let background = color(self.screen.background);
        frame.fill_rectangle(Point::ORIGIN, bounds.size(), background);

        if self.screen.cols == 0 || self.screen.rows == 0 {
            if !self.status.is_empty() {
                frame.fill_text(Text {
                    content: self.status.to_owned(),
                    position: Point::new(8.0, 8.0),
                    color: color(self.screen.foreground),
                    size: FONT_SIZE.into(),
                    font: Font::MONOSPACE,
                    ..Text::default()
                });
            }
            return vec![frame.into_geometry()];
        }

        let (cell_w, cell_h) = cell_size();

        // Backgrounds first, as runs of equal colour, so a filled line is one
        // rectangle instead of eighty.
        for row in 0..self.screen.rows {
            let mut col = 0;
            while col < self.screen.cols {
                let Some(cell) = self.screen.cell(col, row) else { break };
                if cell.bg == self.screen.background {
                    col += 1;
                    continue;
                }
                let start = col;
                let bg = cell.bg;
                while col < self.screen.cols
                    && self.screen.cell(col, row).map(|cell| cell.bg) == Some(bg)
                {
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
        for row in 0..self.screen.rows {
            for col in 0..self.screen.cols {
                let Some(cell) = self.screen.cell(col, row) else { continue };
                if cell.ch == ' ' || cell.ch == '\0' {
                    if cell.underline || cell.strikeout {
                        draw_lines(&mut frame, cell, col, row, cell_w, cell_h);
                    }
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
                if cell.underline || cell.strikeout {
                    draw_lines(&mut frame, cell, col, row, cell_w, cell_h);
                }
            }
        }

        if let Some((col, row)) = self.screen.cursor {
            let x = col as f32 * cell_w;
            let y = row as f32 * cell_h;
            let cursor = color(self.screen.foreground);
            match self.screen.cursor_shape {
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
                    frame.fill_rectangle(
                        Point::new(x, y),
                        Size::new(cell_w, cell_h),
                        cursor,
                    );
                    if let Some(cell) = self.screen.cell(col, row)
                        && cell.ch != ' '
                        && cell.ch != '\0'
                    {
                        frame.fill_text(Text {
                            content: cell.ch.to_string(),
                            position: Point::new(x, y),
                            color: color(self.screen.background),
                            size: FONT_SIZE.into(),
                            font: Font::MONOSPACE,
                            ..Text::default()
                        });
                    }
                }
            }
        }

        vec![frame.into_geometry()]
    }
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

/// The backend, as a stream of its events.
///
/// Written as a named function returning a boxed stream: `run_with` wants a
/// plain `fn(&D) -> S` pointer, so `S` has to be a nameable type rather than
/// an `impl Stream`, and an async closure here trips the higher-ranked lifetime
/// check.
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
