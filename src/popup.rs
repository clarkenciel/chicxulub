//! The PanelIcon's popup: the Inbox and Sessions, in a window of their own,
//! with a live preview of whichever pane is selected.
//!
//! It is the NotificationTray's list, larger: the Inbox lists the same rows
//! in the same order (everything that needs the person, then the done rows),
//! and clearing a row here clears it under the bell too, because both read
//! the one [`crate::notices::Notices`]. The Sessions tab lists every session
//! with its most urgent status. What the rows are is worked out by the UI,
//! which has the sessions and the panes; this module keeps where the popup is
//! (which tab, which row) and draws it.

use crate::blockinfo::State;
use crate::components::{self, kbd, styled};
use crate::icons::{self, Glyph};
use crate::notices::Cause;
use crate::terminal::{Cell, Screen};
use crate::theme::{self, BODY, PANE_TITLE, SMALL, metrics, space};
use crate::ui::Message;
use iced::widget::{Space, button, column, container, mouse_area, row, scrollable, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding, Pixels, Size};

/// The popup's size, from the PanelIcon card.
pub const WIDTH: f32 = 880.0;
pub const HEIGHT: f32 = 520.0;
/// The list's width; the preview takes the rest.
pub const LIST_WIDTH: f32 = 320.0;
/// The key hints along the bottom.
const FOOTER: f32 = 32.0;
/// A row, as in the palette.
const ROW: f32 = 32.0;
/// A group's heading in the Inbox.
const HEADING: f32 = 24.0;

/// Which of the two lists is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Inbox,
    Sessions,
}

impl Tab {
    fn other(self) -> Self {
        match self {
            Tab::Inbox => Tab::Sessions,
            Tab::Sessions => Tab::Inbox,
        }
    }
}

/// The open popup: its window, its tab and its selected row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Popup {
    pub window: iced::window::Id,
    pub tab: Tab,
    pub selected: usize,
}

impl Popup {
    pub fn new(window: iced::window::Id, tab: Tab) -> Self {
        Self { window, tab, selected: 0 }
    }

    /// Moves the selection by `by` rows, stopping at either end.
    pub fn step(&mut self, by: i32, rows: usize) {
        let last = rows.saturating_sub(1) as i64;
        self.selected = (self.selected as i64 + by as i64).clamp(0, last.max(0)) as usize;
    }

    /// Shows the other tab, from its first row.
    pub fn switch(&mut self) {
        self.show(self.tab.other());
    }

    pub fn show(&mut self, tab: Tab) {
        self.tab = tab;
        self.selected = 0;
    }

    /// Keeps the selection on a row that exists, after the rows changed.
    pub fn clamp(&mut self, rows: usize) {
        self.selected = self.selected.min(rows.saturating_sub(1));
    }
}

/// What a row stands for, and so what Enter does with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A pane: go to it. Its notice is named by its cause, so a done row can
    /// be cleared.
    Pane { session_id: Option<String>, block_id: String, cause: Option<Cause> },
    /// A notice that is about no pane (the connection, a restart): show the
    /// window with it in the corner.
    Notice(Cause),
    /// A session: show it.
    Session { session_id: String, block_id: Option<String> },
    /// The last row of Sessions.
    NewSession,
}

impl Target {
    /// The block a preview shows for this row, and its session when known.
    pub fn preview(&self) -> Option<(Option<&str>, &str)> {
        match self {
            Target::Pane { session_id, block_id, .. } => Some((session_id.as_deref(), block_id)),
            Target::Session { session_id, block_id: Some(block_id) } => Some((Some(session_id), block_id)),
            _ => None,
        }
    }
}

/// Which heading a row sits under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    NeedsYou,
    Done,
    /// The Sessions tab has no headings.
    None,
}

/// One row: the status icon, the program in `fg`, its title or message in
/// `muted`, and the session at the right in `small`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub target: Target,
    pub group: Group,
    pub state: Option<State>,
    /// A danger notice keeps its `danger` lead.
    pub danger: bool,
    pub program: String,
    pub detail: String,
    pub session: String,
}

impl Row {
    /// Whether `c` clears it: only a done row.
    pub fn clearable(&self) -> bool {
        self.group == Group::Done
    }
}

/// What the popup's controls ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    Tab(Tab),
    /// A row was clicked: select it, or open it if it already was.
    Pick(usize),
    Close,
}

/// What the preview shows: the selected pane's screen as the server has it,
/// and what to call it.
pub struct Preview<'a> {
    pub name: String,
    pub screen: Option<&'a Screen>,
}

/// Everything the popup draws from.
pub struct View<'a> {
    pub popup: &'a Popup,
    /// Made for this frame, so the view owns them; every row widget copies
    /// what it draws.
    pub rows: Vec<Row>,
    pub preview: Option<Preview<'a>>,
    pub host: &'a str,
    pub connected: bool,
    pub cell: (f32, f32),
}

fn tokens() -> theme::Theme {
    components::tokens()
}

fn rgb(value: crate::terminal::Rgb) -> Color {
    theme::color(value)
}

/// The popup window's settings: undecorated, 880 × 520, the main window's
/// ground and blur. KWin places it: a Wayland client cannot.
pub fn window_settings() -> iced::window::Settings {
    iced::window::Settings {
        size: Size::new(WIDTH, HEIGHT),
        resizable: false,
        decorations: false,
        transparent: true,
        blur: true,
        minimizable: false,
        exit_on_close_request: false,
        platform_specific: iced::window::settings::PlatformSpecific {
            application_id: "chicxulub".to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// How many of the grid's rows fit the preview, which shows the newest rows
/// that do and never scales them.
pub fn rows_that_fit(cell_height: f32) -> usize {
    let body = HEIGHT
        - metrics::TITLEBAR_HEIGHT
        - FOOTER
        - metrics::PANE_HEADER_HEIGHT
        - 2.0 * space::S2
        - 2.0;
    (body / cell_height.max(1.0)).floor().max(1.0) as usize
}

/// The newest `rows` rows of a screen, as a screen of their own: what the
/// preview draws. The cursor moves with them, or goes if it is above them.
pub fn newest_rows(screen: &Screen, rows: usize) -> Screen {
    if rows >= screen.rows {
        return screen.clone();
    }
    let cut = screen.rows - rows;
    let cols = screen.cols;
    let lead: Vec<Cell> = screen.cells[(cut - 1) * cols..cut * cols].to_vec();
    Screen {
        rows,
        cells: screen.cells[cut * cols..].to_vec(),
        cursor: screen.cursor.and_then(|(col, row)| row.checked_sub(cut).map(|row| (col, row))),
        lead,
        selection: None,
        search: None,
        pictures: screen.pictures.iter().map(|picture| picture.up(cut)).collect(),
        ..screen.clone()
    }
}

/// What the preview's header says of how much it shows.
pub fn shown_of(screen: &Screen, rows: usize) -> String {
    if rows >= screen.rows {
        format!("{}\u{d7}{}", screen.cols, screen.rows)
    } else {
        format!("last {rows} rows of {}\u{d7}{}", screen.cols, screen.rows)
    }
}

/// What the Inbox says with nothing in it.
pub const EMPTY: &str = crate::notices::EMPTY;

/// The popup.
pub fn view<'a>(view: View<'a>) -> Element<'a, Message> {
    let tokens = tokens();
    let body = row![list(&view), preview(&view)].height(Length::Fill);
    let content = column![top(&view), body, footer(view.popup.tab)];
    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(tokens.window_ground_color())),
            text_color: Some(rgb(tokens.fg)),
            border: Border { color: rgb(tokens.line), width: 1.0, radius: metrics::RADIUS_PANE.into() },
            ..container::Style::default()
        })
        .into()
}

/// The top row: the two tabs, then the host and a close button.
fn top<'a>(view: &View<'a>) -> Element<'a, Message> {
    let tokens = tokens();
    let tab = |label: &'static str, tab: Tab| -> Element<'a, Message> {
        let active = view.popup.tab == tab;
        let weight = if active { iced::font::Weight::Semibold } else { iced::font::Weight::Normal };
        button(
            container(
                text(label)
                    .size(BODY.size)
                    .line_height(Pixels(16.0))
                    .font(iced::Font { weight, ..BODY.font }),
            )
            .height(Length::Fill)
            .align_y(Alignment::Center),
        )
        .padding(Padding::from([0.0, space::S3]))
        .height(metrics::TAB_HEIGHT)
        .style(move |_, status| {
            let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: (active || over).then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(if active || over { tokens.fg } else { tokens.chrome_muted }),
                border: Border {
                    color: if active { rgb(tokens.line) } else { Color::TRANSPARENT },
                    width: 1.0,
                    radius: metrics::RADIUS_POP.into(),
                },
                ..button::Style::default()
            }
        })
        .on_press(Message::Popup(Msg::Tab(tab)))
        .into()
    };
    let close = components::named(
        crate::sidebar::icon_button(
            28.0,
            Glyph::Close,
            16.0,
            rgb(tokens.chrome_muted),
            rgb(tokens.fg),
            Message::Popup(Msg::Close),
        ),
        "Close",
    );
    let host = row![
        crate::sidebar::dot_face(view.connected),
        styled(view.host.to_owned(), PANE_TITLE, rgb(tokens.fg)),
    ]
    .spacing(space::S1)
    .align_y(Alignment::Center);
    container(
        row![
            tab("Inbox", Tab::Inbox),
            tab("Sessions", Tab::Sessions),
            Space::new().width(Length::Fill),
            host,
            close,
        ]
        .spacing(space::S1)
        .align_y(Alignment::Center),
    )
    .height(metrics::TITLEBAR_HEIGHT)
    .padding(Padding::from([0.0, space::S2]))
    .align_y(Alignment::Center)
    .into()
}

/// The list on `bg`, with a 1px `line` edge.
fn list<'a>(view: &View<'a>) -> Element<'a, Message> {
    let tokens = tokens();
    let mut rows = column![];
    let inbox = view.popup.tab == Tab::Inbox;
    let mut heading: Option<Group> = None;
    if inbox && !view.rows.iter().any(|row| row.group == Group::NeedsYou) {
        rows = rows.push(heading_line("Needs you"));
        rows = rows.push(
            container(styled(EMPTY, BODY, rgb(tokens.muted))).padding(Padding::from([space::S2, space::S2])),
        );
        heading = Some(Group::NeedsYou);
    }
    for (index, item) in view.rows.iter().enumerate() {
        if inbox && heading != Some(item.group) {
            heading = Some(item.group);
            rows = rows.push(heading_line(match item.group {
                Group::Done => "Done",
                _ => "Needs you",
            }));
        }
        rows = rows.push(list_row(item, index, index == view.popup.selected));
    }
    if inbox {
        rows = rows.push(
            container(styled("Working panes are listed under Sessions.", SMALL, rgb(tokens.muted)))
                .padding(Padding::from([space::S2, space::S2])),
        );
    }
    container(scrollable(container(rows).padding(space::S1)).height(Length::Fill))
        .width(LIST_WIDTH)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.bg))),
            border: Border { color: rgb(tokens.line), width: 1.0, radius: 0.0.into() },
            ..container::Style::default()
        })
        .into()
}

fn heading_line<'a>(label: &'static str) -> Element<'a, Message> {
    container(styled(label, SMALL, rgb(tokens().muted)))
        .height(HEADING)
        .padding(Padding::from([0.0, space::S2]))
        .align_y(Alignment::Center)
        .into()
}

/// One 32px row. The selected one is `raised` with a 1px `fg` inset ring and
/// the `accent` arrow.
fn list_row<'a>(item: &Row, index: usize, selected: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let slot: Element<'a, Message> = if selected { icons::pointer(&tokens) } else { Space::new().into() };
    let icon: Element<'a, Message> = match item.target {
        Target::NewSession => icons::glyph(Glyph::Plus, 16.0, rgb(tokens.muted)),
        _ => crate::sidebar::status(item.state, true),
    };
    let program_color = if item.danger { tokens.danger } else { tokens.fg };
    let words = row![
        text(item.program.clone())
            .size(BODY.size)
            .line_height(Pixels(BODY.line_height))
            .font(iced::Font { weight: iced::font::Weight::Semibold, ..BODY.font })
            .color(rgb(program_color))
            .wrapping(text::Wrapping::None),
        styled(item.detail.clone(), BODY, rgb(tokens.muted)).wrapping(text::Wrapping::None),
    ]
    .spacing(space::S2)
    .align_y(Alignment::Center);
    let line = row![
        container(slot).width(components::POINTER_SLOT),
        icon,
        // TODO: iced's text has no ellipsis, so a long line is cut by the clip.
        container(words).width(Length::Fill).clip(true),
        styled(item.session.clone(), SMALL, rgb(tokens.muted)).wrapping(text::Wrapping::None),
    ]
    .spacing(space::S2)
    .align_y(Alignment::Center)
    .height(Length::Fill);
    button(line)
        .width(Length::Fill)
        .height(ROW)
        .padding(Padding { left: space::S1, right: space::S2, ..Padding::ZERO })
        .style(move |_, status| {
            let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: (selected || over).then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(tokens.fg),
                border: Border {
                    color: if selected { rgb(tokens.fg) } else { Color::TRANSPARENT },
                    width: 1.0,
                    radius: metrics::RADIUS_POP.into(),
                },
                ..button::Style::default()
            }
        })
        .on_press(Message::Popup(Msg::Pick(index)))
        .into()
}

/// The read-only pane on the right: the selected item's live screen, its
/// newest rows, at full contrast.
fn preview<'a>(view: &View<'a>) -> Element<'a, Message> {
    let tokens = tokens();
    let Some(preview) = &view.preview else {
        return container(styled("Nothing to preview.", BODY, rgb(tokens.chrome_muted)))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::Center)
            .align_y(Alignment::Center)
            .into();
    };
    let fit = rows_that_fit(view.cell.1);
    let (grid, shown): (Element<'a, Message>, String) = match preview.screen {
        Some(screen) => (
            crate::grid::GridBody {
                block_id: String::new(),
                screen: None,
                owned: Some(newest_rows(screen, fit)),
                offset: 0.0,
                cell: view.cell,
                focused: false,
                staged_hover: false,
                read_only: true,
                drags: false,
                nothing_lifted: None,
            }
            .into(),
            shown_of(screen, fit),
        ),
        None => (
            container(styled("Connecting\u{2026}", BODY, rgb(tokens.muted))).padding(space::S2).into(),
            String::new(),
        ),
    };
    let head = row![
        container(
            styled(preview.name.clone(), PANE_TITLE, rgb(tokens.fg)).wrapping(text::Wrapping::None)
        )
        .width(Length::Fill)
        .clip(true),
        styled(shown, SMALL, rgb(tokens.muted)),
    ]
    .spacing(space::S2)
    .align_y(Alignment::Center);
    let head = container(head)
        .height(metrics::PANE_HEADER_HEIGHT)
        .padding(Padding::from([0.0, space::S3]))
        .align_y(Alignment::Center);
    let body = container(grid).padding(crate::panes::body_padding()).width(Length::Fill).height(Length::Fill);
    let pane = container(column![head, body])
        .width(Length::Fill)
        .height(Length::Fill)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.term_bg))),
            border: Border { color: rgb(tokens.line), width: 1.0, radius: metrics::RADIUS_PANE.into() },
            ..container::Style::default()
        });
    // Read-only: nothing under it takes the pointer.
    container(mouse_area(pane)).padding(space::S2).width(Length::Fill).height(Length::Fill).into()
}

/// The key hints, 32 tall, as `rt-kbd` chips.
fn footer<'a>(tab: Tab) -> Element<'a, Message> {
    let tokens = tokens();
    let enter = match tab {
        Tab::Inbox => "Go to pane",
        Tab::Sessions => "Show session",
    };
    let mut hints: Vec<(&str, &str)> = vec![("\u{2191}\u{2193}", "Move"), ("enter", enter)];
    if tab == Tab::Inbox {
        hints.push(("c", "Clear done"));
    }
    hints.extend([("tab", "Switch"), ("esc", "Close")]);
    let mut line = row![Space::new().width(Length::Fill)].spacing(space::S3).align_y(Alignment::Center);
    for (key, word) in hints {
        line = line.push(
            row![kbd(key.to_owned()), styled(word, SMALL, rgb(tokens.chrome_muted))]
                .spacing(space::S1)
                .align_y(Alignment::Center),
        );
    }
    let bar = container(line)
        .width(Length::Fill)
        .height(FOOTER)
        .padding(Padding::from([0.0, space::S3]))
        .align_y(Alignment::Center);
    stack![bar].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(rows: usize) -> Screen {
        let mut screen = crate::terminal::Terminal::new(4, rows).screen();
        for (index, cell) in screen.cells.iter_mut().enumerate() {
            cell.ch = char::from(b'a' + (index / 4) as u8);
        }
        screen.cursor = Some((1, rows - 1));
        screen
    }

    #[test]
    fn the_preview_shows_the_newest_rows_that_fit_and_says_so() {
        let full = screen(10);
        let cut = newest_rows(&full, 3);
        assert_eq!(cut.rows, 3);
        assert_eq!(cut.cells.len(), 12);
        assert_eq!(cut.cells[0].ch, 'h', "the eighth row is the first shown");
        assert_eq!(cut.lead[0].ch, 'g', "and the row above it leads");
        assert_eq!(cut.cursor, Some((1, 2)), "the cursor moves with its row");
        assert_eq!(shown_of(&full, 3), "last 3 rows of 4\u{d7}10");
        assert_eq!(shown_of(&full, 12), "4\u{d7}10");
        assert_eq!(newest_rows(&full, 12), full, "a screen that fits is shown whole");
    }

    #[test]
    fn a_cursor_above_the_rows_shown_is_not_drawn() {
        let mut full = screen(10);
        full.cursor = Some((0, 2));
        assert_eq!(newest_rows(&full, 3).cursor, None);
    }

    #[test]
    fn the_selection_stops_at_either_end_and_a_tab_starts_at_the_top() {
        let mut popup = Popup::new(iced::window::Id::unique(), Tab::Inbox);
        popup.step(-1, 3);
        assert_eq!(popup.selected, 0);
        popup.step(5, 3);
        assert_eq!(popup.selected, 2);
        popup.switch();
        assert_eq!((popup.tab, popup.selected), (Tab::Sessions, 0));
        popup.step(1, 0);
        assert_eq!(popup.selected, 0, "an empty list has nowhere to go");
    }

    #[test]
    fn rows_that_fit_leave_room_for_the_header_and_never_scale() {
        // 520 - 44 - 32 - 32 - 16 - 2 = 394, at 16 a row.
        assert_eq!(rows_that_fit(16.0), 24);
    }
}
