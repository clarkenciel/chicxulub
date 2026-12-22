//! The sidebar, the control strip and the fly-out: the design system's
//! VerticalTabs, as widgets.
//!
//! The tree's leaves are *windows*, not panes. A session row carries the most
//! urgent status of every pane in every one of its windows; a window row
//! carries the status of that window's focused pane. The two can disagree, on
//! purpose.
//!
//! Nothing here holds state. [`Side`] borrows what the [`crate::ui::App`] has
//! and draws it; every control answers with a [`Message`].

use crate::actions::Action;
use crate::blockinfo::{BlockInfo, State};
use crate::icons::{self, Glyph};
use crate::menu::{self, Target};
use crate::panes::{Swap, rolled_up, urgency};
use crate::session::{SessionSummary, SessionView, Window};
use crate::theme::{self, FONT_SANS, SMALL, Theme as Tokens, metrics, space};
use crate::ui::Message;
use iced::font::Weight;
use iced::widget::text::Wrapping;
use iced::widget::{
    Space, button, column, container, mouse_area, row, text, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Pixels, Rectangle,
    border, mouse,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The expanded sidebar.
pub const WIDTH: f32 = 208.0;
/// The collapsed rail.
pub const RAIL_WIDTH: f32 = 52.0;
/// The strip of controls above the panes.
pub const CONTROL_HEIGHT: f32 = 32.0;
/// A rail item's box.
const RAIL_ITEM: (f32, f32) = (40.0, 32.0);
/// Where the first rail item starts: the rail's padding and its head, then the
/// gap before the item.
const RAIL_TOP: f32 = space::S2 + HEAD_HEIGHT + space::S1;
/// The fly-out's width, and how far from the window's left edge it floats.
const FLY_WIDTH: f32 = 200.0;
const FLY_LEFT: f32 = 56.0;

/// The host dot's box, and where it sits in the window. Both heads honour
/// these, so the dot stays put when the sidebar collapses or expands: moving
/// under the pointer's own click feels jumpy. `DOT_X` is its box's left edge,
/// `HEAD_HEIGHT` is the height of the row it is centred in, which starts at
/// the sidebar's padding.
const DOT_BOX: f32 = 10.0;
const DOT_X: f32 = space::S2 + space::S1;
const HEAD_HEIGHT: f32 = 36.0;

/// Where the dot's box is, in window coordinates, in either state.
#[cfg(test)]
fn dot_rect() -> Rectangle {
    Rectangle { x: DOT_X, y: space::S2 + (HEAD_HEIGHT - DOT_BOX) / 2.0, width: DOT_BOX, height: DOT_BOX }
}

/// Where rail item `index` sits, in window coordinates: centred in the rail,
/// so there is a margin either side of it.
fn rail_item_rect(index: usize) -> Rectangle {
    Rectangle {
        x: (RAIL_WIDTH - RAIL_ITEM.0) / 2.0,
        y: RAIL_TOP + index as f32 * (RAIL_ITEM.1 + space::S1),
        width: RAIL_ITEM.0,
        height: RAIL_ITEM.1,
    }
}

/// The transparent strip that joins rail item `index` to its fly-out.
///
/// The item stops short of the rail's edge and the panel floats clear of the
/// rail, so the pointer crosses empty space on its way over. This strip fills
/// that space, from the item's right edge to the panel's left edge and over
/// exactly the item's height, so that every point the pointer can leave the
/// item's right side from lands on something that keeps the fly-out open. It
/// must not reach into the item: the fly-out is stacked over the window, and
/// anything it covers would stop taking the clicks meant for the rail.
fn fly_bridge_rect(index: usize) -> Rectangle {
    let item = rail_item_rect(index);
    let right = item.x + item.width;
    Rectangle { x: right, y: item.y, width: FLY_LEFT - right, height: item.height }
}

pub(crate) fn tokens() -> Tokens {
    Tokens::dark()
}

pub(crate) fn rgb(value: crate::terminal::Rgb) -> Color {
    theme::color(value)
}

/// The UI font at a CSS weight.
pub(crate) fn font(weight: u16) -> Font {
    Font {
        weight: match weight {
            600 => Weight::Semibold,
            700 => Weight::Bold,
            800 => Weight::ExtraBold,
            _ => Weight::Normal,
        },
        ..FONT_SANS
    }
}

// ---------------------------------------------------------------------------
// Names and statuses
// ---------------------------------------------------------------------------

/// What the sidebar calls a window.
///
/// A name a person gave the window wins, because that is what a label is for.
/// Rex labels a *new* window after its own ID — "Window b80f9ead" names
/// nothing a person would recognise — so then the focused terminal speaks for
/// the window instead.
pub(crate) fn window_name(window: &Window, info: &HashMap<String, Arc<BlockInfo>>) -> String {
    let chosen =
        (!window.label.is_empty() && !window.has_generated_label()).then(|| window.label.clone());
    chosen
        .or_else(|| {
            let block = window.focused_block_id.as_deref()?;
            let label = info.get(block)?.label();
            (!label.is_empty()).then_some(label)
        })
        .or_else(|| (!window.label.is_empty()).then(|| window.label.clone()))
        .unwrap_or_else(|| "window".to_owned())
}

fn state_of(info: &HashMap<String, Arc<BlockInfo>>, block_id: &str) -> Option<State> {
    rolled_up(info.get(block_id)?).map(|(state, _)| state)
}

/// A window's status: that of its focused pane, or of its first pane when
/// none is marked, unless a minimized pane's is more urgent. A minimized pane
/// is out of sight even when its tab is shown, so its tab speaks for it.
pub(crate) fn window_state(window: &Window, info: &HashMap<String, Arc<BlockInfo>>) -> Option<State> {
    let focused = window.focused_block_id.clone();
    let first = || window.panes().first().map(|pane| pane.block_id.clone());
    let shown = focused.or_else(first).and_then(|block_id| state_of(info, &block_id));
    window
        .minimized()
        .flat_map(|layer| &layer.blocks)
        .filter_map(|block| state_of(info, &block.block_id))
        .chain(shown)
        .max_by_key(|state| urgency(*state))
}

/// A session's status: the most urgent of every pane in every window, in the
/// order blocked, error, working, done.
pub(crate) fn session_state(view: &SessionView, info: &HashMap<String, Arc<BlockInfo>>) -> Option<State> {
    view.windows
        .iter()
        .flat_map(|window| window.layers.iter().flat_map(|layer| &layer.blocks))
        .filter_map(|block| state_of(info, &block.block_id))
        .max_by_key(|state| urgency(*state))
}

pub(crate) fn word(state: State) -> &'static str {
    match state {
        State::Blocked => "Blocked",
        State::Error => "Error",
        State::Working => "Working",
        State::Done => "Done",
        State::Idle => "Idle",
    }
}

/// What a session is called on the rail: the first letter of its name,
/// uppercase; two letters when another session shares it; its number when it
/// has no name.
pub fn rail_letters(sessions: &[SessionSummary], index: usize) -> String {
    let session = &sessions[index];
    if session.label.is_empty() {
        return (index + 1).to_string();
    }
    let initial = |name: &str| name.chars().next().map(|c| c.to_uppercase().to_string());
    let mine = initial(&session.label);
    let shared = sessions
        .iter()
        .enumerate()
        .any(|(other, s)| other != index && !s.label.is_empty() && initial(&s.label) == mine);
    let mut letters = mine.unwrap_or_default();
    if shared {
        letters.extend(session.label.chars().nth(1));
    }
    letters
}

// ---------------------------------------------------------------------------
// Small parts
// ---------------------------------------------------------------------------

/// A name that fills the room it is given and is cut off by it. (iced's text
/// has no ellipsis; the same `TODO` as a pane's title.) It takes the colour
/// of whatever holds it, so a button's hover colour reaches it.
pub(crate) fn label<'a>(name: String, size: f32, line: f32, weight: u16) -> Element<'a, Message> {
    container(
        text(name)
            .size(size)
            .line_height(Pixels(line))
            .font(font(weight))
            .wrapping(Wrapping::None),
    )
    .width(Length::Fill)
    .clip(true)
    .into()
}

pub(crate) fn small<'a>(content: String, color: Color) -> Element<'a, Message> {
    text(content)
        .size(SMALL.size)
        .line_height(Pixels(SMALL.line_height))
        .font(SMALL.font)
        .color(color)
        .wrapping(Wrapping::None)
        .into()
}

/// A tooltip in the design's own look.
pub(crate) fn tip<'a>(
    content: impl Into<Element<'a, Message>>,
    words: String,
    position: tooltip::Position,
) -> Element<'a, Message> {
    let tokens = tokens();
    tooltip(
        content,
        container(small(words, rgb(tokens.fg)))
            .padding(Padding::from([space::S1 / 2.0, space::S1 * 2.0]))
            .style(move |_| container::Style {
                background: Some(Background::Color(rgb(tokens.raised))),
                border: Border {
                    color: rgb(tokens.line),
                    width: 1.0,
                    radius: metrics::RADIUS_POP.into(),
                },
                ..container::Style::default()
            }),
        position,
    )
    .gap(space::S1)
    .into()
}

/// A status icon, or a blank of the same size when there is none, so what
/// follows it never moves.
pub(crate) fn status<'a>(state: Option<State>, blank: bool) -> Element<'a, Message> {
    match state.and_then(|state| icons::status_badge::<Message>(state, &tokens())) {
        Some(icon) => icon,
        None if blank => Space::new().width(16.0).height(16.0).into(),
        None => Space::new().into(),
    }
}

/// A square control that draws a glyph in `rest` and in `hover` while the
/// pointer is over it, with `raised` behind it then.
pub(crate) fn icon_button<'a>(
    side: f32,
    glyph: Glyph,
    size: f32,
    rest: Color,
    hover: Color,
    press: Message,
) -> iced::widget::Button<'a, Message> {
    let tokens = tokens();
    button(Swap {
        side,
        rest: icons::glyph(glyph, size, rest),
        hover: icons::glyph(glyph, size, hover),
    })
    .padding(0.0)
    .width(side)
    .height(side)
    .style(move |_, status| button::Style {
        background: matches!(status, button::Status::Hovered | button::Status::Pressed)
            .then(|| Background::Color(rgb(tokens.raised))),
        text_color: rgb(tokens.fg),
        border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
        ..button::Style::default()
    })
    .on_press(press)
}

/// The host dot: solid `fg` while attached, a `danger` ring while the
/// connection is lost. Both sit in a box of the ring's size so the text beside
/// them does not shift when it flips.
pub(crate) fn dot_face<'a>(connected: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let (inner, ring) = if connected { (8.0, 0.0) } else { (6.0, 2.0) };
    let outer = inner + 2.0 * ring;
    let dot = container(Space::new())
        .width(outer)
        .height(outer)
        .style(move |_| container::Style {
            background: connected.then(|| Background::Color(rgb(tokens.fg))),
            border: Border {
                color: rgb(tokens.danger),
                width: ring,
                radius: (outer / 2.0).into(),
            },
            ..container::Style::default()
        });
    container(dot)
        .width(DOT_BOX)
        .height(DOT_BOX)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .into()
}

/// The collapsed rail's host dot, which is the settings button there: the
/// rail has no room for the host's name beside it.
///
/// A button with no padding and the box's own size, so that being one moves
/// nothing. Under the pointer a `line` disc fills the box behind the dot,
/// which is the only room there is to say it can be pressed.
fn host_dot<'a>(connected: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let face = dot_face(connected);
    button(face)
        .padding(0.0)
        .width(DOT_BOX)
        .height(DOT_BOX)
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                .then(|| Background::Color(rgb(tokens.line))),
            text_color: rgb(tokens.fg),
            border: Border { radius: (DOT_BOX / 2.0).into(), ..Border::default() },
            ..button::Style::default()
        })
        .on_press(Message::Perform(Action::Settings))
        .into()
}

/// The expanded sidebar's host block, dot and name together: one 36px button
/// that opens settings, with a `raised` fill under the pointer. Its padding is
/// the design system's `0 space-1`, which with the sidebar's own padding puts
/// the dot at `DOT_X` exactly as the rail does.
fn host_block<'a>(
    connected: bool,
    name: String,
    detail: String,
    tip_words: String,
) -> Element<'a, Message> {
    let tokens = tokens();
    let line = row![
        dot_face(connected),
        column![label(name, 13.0, 16.0, 600), small(detail, rgb(tokens.chrome_muted))],
    ]
    .spacing(space::S2)
    // A button does not centre what it holds, so the row fills the 36px and
    // centres itself, which is what keeps the dot level with the rail's.
    .height(Length::Fill)
    .align_y(Alignment::Center);
    let face = button(line)
        .padding(Padding::from([0.0, space::S1]))
        .height(HEAD_HEIGHT)
        .style(move |_, status| button::Style {
            background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                .then(|| Background::Color(rgb(tokens.raised))),
            text_color: rgb(tokens.fg),
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            ..button::Style::default()
        })
        .on_press(Message::Perform(Action::Settings));
    // Clipped, so a long name cannot push the collapse button away.
    container(tip(crate::components::named(face, "Settings"), tip_words, tooltip::Position::Bottom))
        .width(Length::Fill)
        .clip(true)
        .into()
}

/// How a button's text looks: `active` is `fg`, anything else `chrome_muted`
/// until the pointer arrives. `fill` is what shows behind it on hover.
pub(crate) fn row_style(
    active: bool,
    fill: bool,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    let tokens = tokens();
    move |_, status| {
        let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
        button::Style {
            background: (fill && hovered).then(|| Background::Color(rgb(tokens.raised))),
            text_color: rgb(if active || hovered { tokens.fg } else { tokens.chrome_muted }),
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            ..button::Style::default()
        }
    }
}

// ---------------------------------------------------------------------------
// The sidebar
// ---------------------------------------------------------------------------

/// What the sidebar is drawn from.
pub(crate) struct Side<'a> {
    pub sessions: &'a [SessionSummary],
    pub current: &'a str,
    /// The latest view of every session, the shown one and the rest alike.
    pub views: &'a HashMap<String, Arc<SessionView>>,
    pub info: &'a HashMap<String, Arc<BlockInfo>>,
    pub folded: &'a HashSet<String>,
    pub host: &'a str,
    /// How many clients are connected to the server.
    pub clients: usize,
    pub connected: bool,
    /// Why the connection is not what it should be, for the dot's tooltip.
    pub status: &'a str,
    /// The session whose fly-out is wanted: the pointer is over its rail item
    /// or over the panel.
    pub fly: Option<&'a str>,
    /// Whether the window is ours to move (integrated chrome): the empty top
    /// of the sidebar is then a drag handle, as the title bar was.
    pub draggable: bool,
}

impl<'a> Side<'a> {
    fn windows(&self, session_id: &str) -> &'a [Window] {
        self.views.get(session_id).map(|view| view.windows.as_slice()).unwrap_or_default()
    }

    /// The status of a session, from the latest view and block info held for
    /// it, whether or not it is the one being shown.
    fn state(&self, session_id: &str) -> Option<State> {
        self.views.get(session_id).and_then(|view| session_state(view, self.info))
    }

    fn active_window(&self, session_id: &str) -> Option<&'a str> {
        self.views.get(session_id)?.active_window_id.as_deref()
    }

    fn name(&self, session: &SessionSummary) -> String {
        session.name()
    }

    /// The active session's name: the first line of the host block. The host
    /// itself is the second, with the client count.
    fn active_name(&self) -> String {
        self.sessions
            .iter()
            .find(|session| session.session_id == self.current)
            .map(SessionSummary::name)
            .unwrap_or_else(|| self.host.to_owned())
    }

    fn host_text(&self) -> String {
        let clients = self.clients.max(usize::from(self.connected));
        let noun = if clients == 1 { "client" } else { "clients" };
        format!("{} \u{b7} {clients} {noun}", self.host)
    }

    /// The host control's tooltip. It is "Settings", what the control does;
    /// the rail adds the session and host detail the expanded sidebar already
    /// shows beside the dot, as the design system's rail title does. When the
    /// connection is broken its error comes first, being the more important
    /// half. The accessible name is the bare "Settings" either way.
    fn host_tip(&self, with_detail: bool) -> String {
        let settings = if with_detail {
            format!("Settings \u{b7} {} \u{b7} {}", self.active_name(), self.host_text())
        } else {
            "Settings".to_owned()
        };
        if self.connected || self.status.is_empty() {
            settings
        } else {
            format!("{}\n{settings}", self.status)
        }
    }

    // --- expanded ---------------------------------------------------------

    /// The tree.
    pub fn expanded(&self) -> Element<'a, Message> {
        let tokens = tokens();
        let host = host_block(
            self.connected,
            self.active_name().to_owned(),
            self.host_text(),
            self.host_tip(false),
        );

        let head = row![
            host,
            icon_button(
                24.0,
                Glyph::SidebarPanel,
                14.0,
                rgb(tokens.chrome_muted),
                rgb(tokens.fg),
                Message::ToggleSidebar,
            ),
        ]
        .spacing(space::S1)
        .align_y(Alignment::Center)
        .height(HEAD_HEIGHT);
        let head = drag_handle(head, self.draggable);

        let mut groups = column![].spacing(2.0);
        for session in self.sessions {
            groups = groups.push(self.group(session));
        }
        let list = container(groups)
            .padding(Padding { top: 0.0, right: space::S1, bottom: space::S1, left: 0.0 })
            .width(Length::Fill)
            .height(Length::Fill)
            .clip(true);

        let new = button(label("+ New session".to_owned(), 13.0, 16.0, 400))
            .padding(Padding::from([0.0, space::S2]))
            .width(Length::Fill)
            .height(28.0)
            .style(row_style(false, true))
            .on_press(Message::Perform(Action::NewSession));

        container(column![head, list, new].spacing(space::S2))
            .width(WIDTH)
            .height(Length::Fill)
            .padding(space::S2)
            .into()
    }

    /// One session: its row, then its windows unless it is folded.
    fn group(&self, session: &SessionSummary) -> Element<'a, Message> {
        let tokens = tokens();
        let id = session.session_id.clone();
        let active = session.session_id == self.current;
        let folded = self.folded.contains(&session.session_id);
        let (rest, hover) = (
            rgb(if active { tokens.fg } else { tokens.chrome_muted }),
            rgb(tokens.fg),
        );

        let chevron = if folded { Glyph::ChevronRight } else { Glyph::ChevronDown };
        let fold = icon_button(20.0, chevron, 12.0, rest, hover, Message::ToggleFold(id.clone()));
        let add = tip(
            icon_button(20.0, Glyph::Plus, 12.0, rgb(tokens.chrome_muted), hover, Message::NewTabIn(id.clone())),
            "New tab".to_owned(),
            tooltip::Position::Bottom,
        );

        let line = row![
            fold,
            label(self.name(session), 13.0, 16.0, if active { 700 } else { 400 }),
            add,
            // Always a slot, so the + above does not move when a status comes.
            status(self.state(&session.session_id), true),
        ]
        .spacing(space::S1)
        .align_y(Alignment::Center);

        let head = button(line)
            .padding(Padding { top: 0.0, right: space::S2, bottom: 0.0, left: 0.0 })
            .width(Length::Fill)
            .height(32.0)
            .style(row_style(active, false))
            .on_press(Message::SelectSession(id.clone()));
        let head = menu::context(head, Target::Session(id.clone()));

        let mut group = column![head].spacing(2.0);
        if !folded {
            for window in self.windows(&session.session_id) {
                group = group.push(self.leaf(&session.session_id, window));
            }
        }
        group.into()
    }

    /// One window of a session, indented to line up with the session's name.
    fn leaf(&self, session_id: &str, window: &Window) -> Element<'a, Message> {
        let active = session_id == self.current
            && self.active_window(session_id) == Some(window.window_id.as_str());
        let line = row![
            label(window_name(window, self.info), 12.0, 16.0, if active { 700 } else { 400 }),
            status(window_state(window, self.info), false),
        ]
        .spacing(space::S2)
        .align_y(Alignment::Center);

        let leaf = button(line)
            .padding(Padding::from([0.0, space::S2]))
            .width(Length::Fill)
            .height(24.0)
            .style(row_style(active, false))
            .on_press(Message::FocusWindowIn {
                session_id: session_id.to_owned(),
                window_id: window.window_id.clone(),
            });
        let leaf = menu::context(
            leaf,
            Target::Window { session_id: session_id.to_owned(), window_id: window.window_id.clone() },
        );
        container(leaf)
            .padding(Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 20.0 })
            .into()
    }

    // --- collapsed --------------------------------------------------------

    /// The rail.
    pub fn rail(&self) -> Element<'a, Message> {
        let tokens = tokens();
        let head = row![
            tip(
                crate::components::named(host_dot(self.connected), "Settings"),
                self.host_tip(true),
                tooltip::Position::Right,
            ),
            icon_button(
                24.0,
                Glyph::SidebarPanel,
                14.0,
                rgb(tokens.chrome_muted),
                rgb(tokens.fg),
                Message::ToggleSidebar,
            ),
        ]
        .align_y(Alignment::Center);
        // The dot sits where it does in the expanded sidebar (`DOT_X`, in a
        // row of the same height), so it does not jump when the sidebar
        // toggles; the toggle follows it, ending level with the rail items.
        // The full width stays a window-drag handle.
        let head = container(head)
            .padding(Padding { left: DOT_X, ..Padding::ZERO })
            .width(Length::Fill)
            .height(HEAD_HEIGHT)
            .align_y(Alignment::Center);
        let head = drag_handle(head, self.draggable);

        let mut rail = column![head].spacing(space::S1).align_x(Alignment::Center);
        for (index, session) in self.sessions.iter().enumerate() {
            rail = rail.push(self.rail_item(index, session));
        }
        let new = button(
            container(text("+").size(16.0).line_height(Pixels(16.0)).font(font(400)))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .padding(0.0)
        .width(RAIL_ITEM.0)
        .height(RAIL_ITEM.1)
        .style(row_style(false, true))
        .on_press(Message::Perform(Action::NewSession));
        rail = rail.push(tip(new, "New session".to_owned(), tooltip::Position::Right));

        container(rail)
            .width(RAIL_WIDTH)
            .height(Length::Fill)
            .padding(Padding::from([space::S2, 0.0]))
            .into()
    }

    fn rail_item(&self, index: usize, session: &SessionSummary) -> Element<'a, Message> {
        let id = session.session_id.clone();
        let active = session.session_id == self.current;
        let state = self.state(&session.session_id);
        let name = self.name(session);

        let letters = container(
            text(rail_letters(self.sessions, index))
                .size(13.0)
                .line_height(Pixels(16.0))
                .font(font(if active { 800 } else { 400 }))
                .wrapping(Wrapping::None),
        )
        .width(16.0)
        .center_x(Length::Fill);
        // A slot of its own so the letters stay aligned with or without a
        // status. (The icons are drawn at 16px, so it is 16 wide, not 14.)
        let slot = container(status(state, false)).width(16.0).height(16.0);

        let item = button(
            container(row![letters, slot].spacing(space::S1).align_y(Alignment::Center))
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        )
        .padding(0.0)
        .width(RAIL_ITEM.0)
        .height(RAIL_ITEM.1)
        .style(row_style(active, true))
        .on_press(Message::SelectSession(id.clone()));

        let words = match state {
            Some(state) => format!("{name} \u{b7} {}", word(state)),
            None => name,
        };
        // No tooltip while the fly-out is up for this very item: it would sit
        // on top of the panel.
        let item: Element<_> = if self.fly == Some(session.session_id.as_str()) {
            item.into()
        } else {
            tip(item, words, tooltip::Position::Right)
        };
        let item = mouse_area(item)
            .on_enter(Message::HoverRail(id.clone()))
            .on_exit(Message::UnhoverRail(id.clone()));
        menu::context(item, Target::Session(id))
    }

    // --- the fly-out ------------------------------------------------------

    /// The panel that floats beside the rail, to lay over the whole window in
    /// a stack. `None` unless a rail item is hovered.
    pub fn fly(&self) -> Option<Element<'a, Message>> {
        let tokens = tokens();
        let fly = self.fly?;
        let index = self.sessions.iter().position(|session| session.session_id == fly)?;
        let session = &self.sessions[index];

        let head = row![
            label(self.name(session), 13.0, 16.0, 600),
            tip(
                icon_button(
                    20.0,
                    Glyph::Plus,
                    12.0,
                    rgb(tokens.chrome_muted),
                    rgb(tokens.fg),
                    Message::NewTabIn(fly.to_owned()),
                ),
                "New tab".to_owned(),
                tooltip::Position::Bottom,
            ),
        ]
        .spacing(space::S1)
        .align_y(Alignment::Center)
        .height(32.0)
        .padding(Padding { left: space::S2, ..Padding::ZERO });

        let mut panel = column![head].spacing(2.0);
        for window in self.windows(fly) {
            let active = fly == self.current
                && self.active_window(fly) == Some(window.window_id.as_str());
            let line = row![
                label(window_name(window, self.info), 12.0, 16.0, if active { 700 } else { 400 }),
                status(window_state(window, self.info), false),
            ]
            .spacing(space::S2)
            .align_y(Alignment::Center);
            let row = button(line)
                    .padding(Padding::from([0.0, space::S2]))
                    .width(Length::Fill)
                    .height(28.0)
                    .style(row_style(active, true))
                    .on_press(Message::FocusWindowIn {
                        session_id: fly.to_owned(),
                        window_id: window.window_id.clone(),
                    });
            panel = panel.push(menu::context(
                row,
                Target::Window { session_id: fly.to_owned(), window_id: window.window_id.clone() },
            ));
        }

        let panel = container(panel)
            .width(FLY_WIDTH)
            .padding(Padding { top: space::S1, right: space::S1, bottom: space::S2, left: space::S1 })
            .style(move |_| container::Style {
                background: Some(Background::Color(rgb(tokens.bg))),
                text_color: Some(rgb(tokens.fg)),
                // No border: the hard shadow is what lifts it.
                border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                shadow: tokens.accent_shadow.to_iced(),
                ..container::Style::default()
            });

        // The panel floats clear of the rail item, and the pointer crosses
        // that gap on its way over. A transparent strip of the same mouse
        // area keeps it "over the panel" while it does. The panel starts a
        // little above the item, so the strip is pushed down to the item's
        // own top.
        let bridge = fly_bridge_rect(index);
        let panel_top = rail_item_rect(index).y - space::S1;
        let strip = container(Space::new().width(bridge.width).height(bridge.height))
            .padding(Padding { top: bridge.y - panel_top, ..Padding::ZERO });
        let hover = mouse_area(row![strip, panel])
            .on_enter(Message::HoverFly(fly.to_owned()))
            .on_exit(Message::UnhoverFly(fly.to_owned()))
            // Marks the panel as something the pointer is on, so the panes
            // under it neither light up nor take its clicks.
            .interaction(mouse::Interaction::Idle);

        Some(
            container(hover)
                .padding(Padding { top: panel_top, right: 0.0, bottom: 0.0, left: bridge.x })
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        )
    }
}

// ---------------------------------------------------------------------------
// The control strip
// ---------------------------------------------------------------------------

/// The strip above the panes: the palette button, then the window controls.
///
/// The notification bell goes first in this row and is always there, so the
/// tray can be opened when it is empty. It turns yellow while the tray holds a
/// notice (`has_notices`); that colour is the whole signal, so it has no count.
///
/// With `integrated` (our own window frame) the strip carries the window
/// controls and its empty space moves the window; without it (KWin's own
/// decoration) only the palette button is left.
pub(crate) fn control_strip<'a>(
    palette_key: Option<&str>,
    integrated: bool,
    has_notices: bool,
) -> Element<'a, Message> {
    let strip = row![Space::new().width(Length::Fill), end_controls(palette_key, integrated, has_notices)]
        .spacing(space::S1)
        .align_y(Alignment::Center)
        .height(CONTROL_HEIGHT);
    // The buttons capture their own presses, so only the empty space (and
    // the gaps) start a move.
    drag_handle(strip, integrated)
}

/// A window control's button, and the room each takes in its row with the
/// 2px either side of it.
const WINDOW_CONTROL: f32 = 24.0;
const WINDOW_CONTROL_BOX: f32 = WINDOW_CONTROL + 4.0;
/// The bell's and the palette button's side.
const END_BUTTON: f32 = 28.0;

/// How wide [`end_controls`] is: the bell and the palette button and, with
/// our own frame, the three window controls, `space-1` apart.
pub(crate) fn end_width(integrated: bool) -> f32 {
    let buttons = 2.0 * END_BUTTON + space::S1;
    if integrated { buttons + 3.0 * (space::S1 + WINDOW_CONTROL_BOX) } else { buttons }
}

/// The end of the title bar in either tab layout: the bell, the palette
/// button and, with our own frame, the window controls.
pub(crate) fn end_controls<'a>(
    palette_key: Option<&str>,
    integrated: bool,
    has_notices: bool,
) -> Element<'a, Message> {
    let tokens = tokens();

    let words = match palette_key {
        Some(key) => format!("Command palette ({key})"),
        None => "Command palette".to_owned(),
    };
    let palette = tip(
        icon_button(
            END_BUTTON,
            Glyph::Palette,
            16.0,
            rgb(tokens.chrome_muted),
            rgb(tokens.fg),
            Message::Perform(Action::TogglePalette),
        ),
        words,
        tooltip::Position::Bottom,
    );

    let control = |glyph: Glyph, message: Message, close: bool| -> Element<'a, Message> {
        let on_hover = if close { tokens.bg } else { tokens.fg };
        let button = button(Swap {
            side: WINDOW_CONTROL,
            rest: icons::glyph(glyph, 14.0, rgb(tokens.fg)),
            hover: icons::glyph(glyph, 14.0, rgb(on_hover)),
        })
        .padding(0.0)
        .width(WINDOW_CONTROL)
        .height(WINDOW_CONTROL)
        .style(move |_, status| {
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let fill = match (hovered, close) {
                (true, true) => tokens.danger,
                (true, false) => tokens.line,
                (false, _) => tokens.raised,
            };
            button::Style {
                background: Some(Background::Color(rgb(fill))),
                text_color: rgb(tokens.fg),
                border: Border { radius: border::radius(12.0), ..Border::default() },
                ..button::Style::default()
            }
        })
        .on_press(message);
        container(button).padding(Padding::from([0.0, 2.0])).into()
    };

    let mut strip = row![bell_button(has_notices), palette]
        .spacing(space::S1)
        .align_y(Alignment::Center);
    if integrated {
        strip = strip
            .push(control(Glyph::Minimize, Message::WindowMinimize, false))
            .push(control(Glyph::Maximize, Message::WindowMaximize, false))
            .push(control(Glyph::Close, Message::WindowClose, true));
    }
    container(strip).width(end_width(integrated)).into()
}

/// The bell: a `rt-winctl` button, 28 square, `raised` behind it under the
/// pointer. It is yellow while the tray holds a notice (`lit`) and a quiet
/// `chrome_muted`, brightening to `fg` under the pointer like its neighbours,
/// when it does not. Its name is "Notifications".
fn bell_button<'a>(lit: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let (rest, hover) = if lit {
        (tokens.pop_yellow, tokens.pop_yellow)
    } else {
        (tokens.chrome_muted, tokens.fg)
    };
    let face = button(Swap {
        side: 28.0,
        rest: icons::bell::<Message>(rgb(rest), lit),
        hover: icons::bell::<Message>(rgb(hover), lit),
    })
    .padding(0.0)
    .width(28.0)
    .height(28.0)
    .style(move |_, status| button::Style {
        background: matches!(status, button::Status::Hovered | button::Status::Pressed)
            .then(|| Background::Color(rgb(tokens.raised))),
        text_color: rgb(tokens.chrome_muted),
        border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
        ..button::Style::default()
    })
    .on_press(Message::Notice(crate::notices::Msg::TrayToggle));
    tip(crate::components::named(face, "Notifications"), "Notifications".to_owned(), tooltip::Position::Bottom)
}

/// Makes `content`'s empty space a title bar: a press starts a window move,
/// a double-click toggles maximize, a right-click opens the compositor's
/// window menu. Widgets inside that take presses (buttons) keep them.
pub(crate) fn drag_handle<'a>(
    content: impl Into<Element<'a, Message>>,
    enabled: bool,
) -> Element<'a, Message> {
    let content = content.into();
    if !enabled {
        return content;
    }
    mouse_area(content)
        .on_press(Message::WindowDrag)
        .on_double_click(Message::WindowMaximize)
        .on_right_press(Message::WindowMenu)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sessions(labels: &[&str]) -> Vec<SessionSummary> {
        labels
            .iter()
            .enumerate()
            .map(|(n, label)| SessionSummary {
                session_id: format!("session:{n}"),
                label: (*label).to_owned(),
            })
            .collect()
    }

    /// The pointer leaves a rail item to the right and must land on the
    /// bridge, then on the panel, with no strip belonging to neither.
    #[test]
    fn the_fly_bridge_abuts_the_rail_item_and_the_panel() {
        for index in 0..4 {
            let item = rail_item_rect(index);
            let bridge = fly_bridge_rect(index);
            assert_eq!(bridge.x, item.x + item.width, "starts where the item ends");
            assert_eq!(bridge.x + bridge.width, FLY_LEFT, "ends where the panel starts");
            assert_eq!(bridge.y, item.y, "level with the item's top");
            assert_eq!(bridge.y + bridge.height, item.y + item.height, "and its bottom");
            assert!(bridge.width > 0.0);
            assert!(item.x + item.width <= RAIL_WIDTH, "the item sits inside the rail");
        }
    }

    /// Both heads place the dot from `DOT_X` and `HEAD_HEIGHT`: the expanded
    /// one by the sidebar's padding plus the host block's, the rail's by its
    /// own left padding, and both centre it in a row that starts at the
    /// sidebar's top padding. The first of those is spelled out here so that
    /// changing either padding without the constant fails.
    #[test]
    fn the_host_dot_is_in_the_same_place_collapsed_and_expanded() {
        let dot = dot_rect();
        assert_eq!(dot.x, space::S2 + space::S1, "expanded: sidebar padding plus the host block's");
        assert_eq!(dot.y + dot.height / 2.0, space::S2 + HEAD_HEIGHT / 2.0, "centred in the head row");
        assert!(dot.x >= space::S1, "clear of the window's left edge in the rail");
        // The toggle follows the dot and must still fit in the rail.
        assert!(dot.x + dot.width + 24.0 <= RAIL_WIDTH);
        // The rail's first item starts below the head, so the fly-out stays
        // attached to it.
        assert_eq!(rail_item_rect(0).y, space::S2 + HEAD_HEIGHT + space::S1);
    }

    #[test]
    fn the_rail_items_are_centred_in_the_rail() {
        let item = rail_item_rect(0);
        assert_eq!(item.x, RAIL_WIDTH - (item.x + item.width));
    }

    #[test]
    fn a_rail_letter_is_the_uppercase_initial_and_two_when_shared() {
        let all = sessions(&["editor", "Servers", "Shell", "", "ünder"]);
        let letters: Vec<String> = (0..all.len()).map(|i| rail_letters(&all, i)).collect();
        assert_eq!(letters, ["E", "Se", "Sh", "4", "\u{dc}"]);
    }

    #[test]
    fn initials_are_compared_without_regard_to_case() {
        let all = sessions(&["agents", "Alpha"]);
        assert_eq!(rail_letters(&all, 0), "Ag");
        assert_eq!(rail_letters(&all, 1), "Al");
    }

    /// A blocked pane in a session that is not shown still marks that
    /// session's row: this is what the sidebar is for.
    #[test]
    fn a_blocked_pane_in_a_session_not_shown_is_the_rollup_of_its_row() {
        let view = |block: &str| -> SessionView {
            serde_json::from_value(serde_json::json!({
                "session_id": "session:other", "revision": 1,
                "windows": [{"window_id": "w", "layers": [{
                    "layer_id": "l", "kind": "tiled", "bounds": [0, 0, 1, 1],
                    "blocks": [{"block_id": block, "creator_name": "com.superlogical.terminal"}],
                }]}],
            }))
            .unwrap()
        };
        let reporting = |state: &str| {
            let mut info = BlockInfo::default();
            info.apply_status_change(Some(&serde_json::json!({
                "id": "", "record": {"state": state, "updated_at": "2026-12-05T10:00:00Z"},
            })));
            Arc::new(info)
        };
        let mut info = HashMap::new();
        info.insert("block:b".to_owned(), reporting("blocked"));
        info.insert("block:w".to_owned(), reporting("working"));
        assert_eq!(session_state(&view("block:b"), &info), Some(State::Blocked));
        assert_eq!(session_state(&view("block:w"), &info), Some(State::Working));
        // Nothing read yet: no icon, rather than a wrong one.
        assert_eq!(session_state(&view("block:unread"), &info), None);
    }

    #[test]
    fn a_session_with_no_status_shows_nothing_and_a_blank_slot_is_optional() {
        let none = HashMap::new();
        assert!(session_state(&SessionView {
            session_id: "s".into(),
            label: String::new(),
            revision: 0,
            active_window_id: None,
            windows: Vec::new(),
        }, &none).is_none());
    }
}
