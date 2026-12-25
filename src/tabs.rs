//! The title bar with sessions and tabs in it: the design system's
//! HorizontalTabs, the default tab layout.
//!
//! One row, left to right: the host dot (settings), the session picker, a
//! divider, the shown session's windows as tabs, the + new-tab button, empty
//! title bar space, then the bell, the palette button and the window controls
//! that the VerticalTabs layout's control strip has too.
//!
//! The tabs are sized to their names, so which of them fit is worked out here
//! from measured text, in [`Bar::plan`]: iced cannot hide a child that would
//! not fit, and the ones that do not fit go into the "+N" button's menu. The
//! sum is never more than the room it is given; if the guess about the rest of
//! the row is a few pixels out, the tab strip clips rather than pushing the
//! window controls off the end.
//!
//! Like [`crate::sidebar`], nothing here holds state: [`Bar`] borrows what the
//! app has, and every control answers with a [`Message`].

use crate::actions::Action;
use crate::blockinfo::{BlockInfo, State};
use crate::icons::{self, Glyph};
use crate::menu::{self, Target};
use crate::panes::urgency;
use crate::session::{SessionSummary, SessionView, Window};
use crate::sidebar::{
    self, dot_face, font, icon_button, label, rgb, session_state, small, status, tip, tokens,
    window_name, window_state, word,
};
use crate::theme::{SMALL, metrics, space};
use crate::touch::{self, Contact, Phase, Step};
use crate::ui::Message;
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay};
use iced::mouse::{self, Cursor};
use iced::widget::text::Wrapping;
use iced::widget::{Space, button, column, container, mouse_area, row, text, tooltip};
use iced::{
    Alignment, Background, Border, Element, Event, Font, Length, Padding, Pixels, Point, Rectangle, Renderer, Size,
    Theme, Vector,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The row's padding at each end.
const PAD: f32 = space::S2;
/// Between the row's parts, and between tabs.
pub(crate) const GAP: f32 = space::S1;
/// The host dot's button.
const DOT: f32 = 24.0;
/// The session picker's height and its widest.
const PICKER_HEIGHT: f32 = 36.0;
pub const PICKER_MAX: f32 = 200.0;
/// The picker's padding: `0 space-1 0 space-2`.
const PICKER_PAD: (f32, f32) = (space::S2, space::S1);
/// The picker's chevron, and the status slot after it.
const CHEVRON: f32 = 12.0;
const SLOT: f32 = 16.0;
/// The divider and the margin either side of it.
const DIVIDER: f32 = 1.0;
const DIVIDER_HEIGHT: f32 = 20.0;
const DIVIDER_BOX: f32 = DIVIDER + 2.0 * space::S1;
/// A tab's narrowest. Past this the tabs fold into "+N" rather than shrink.
pub const TAB_MIN: f32 = 96.0;
/// A tab's padding, `0 space-1 0 space-3`, and its close slot.
const TAB_PAD: (f32, f32) = (space::S3, space::S1);
const CLOSE: f32 = 20.0;
/// A tab's 1px border, on both sides.
const TAB_BORDER: f32 = 2.0;
/// The + button and the "+N" button's height.
const NEW_TAB: f32 = 28.0;
/// The picker menu's narrowest.
pub const MENU_MIN_WIDTH: f32 = 240.0;

/// Where the picker starts in the window, which is where its menu's left edge
/// goes: after the row's padding, the dot and one gap.
pub const PICKER_X: f32 = PAD + DOT + GAP;
/// Where the picker's menu and the "+N" menu open: under the title bar.
pub const MENU_Y: f32 = metrics::TITLEBAR_HEIGHT;

/// How wide this text is in this font, by the renderer's own shaper. Only
/// sizes, never draws, so it works before any window exists.
pub(crate) fn measure(content: &str, size: f32, line_height: f32, font: Font) -> f32 {
    use iced::advanced::text::{
        Alignment as TextAlign, LineHeight, Paragraph as _, Shaping, Text as Measured,
        Wrapping as TextWrap,
    };
    let paragraph = iced::advanced::graphics::text::Paragraph::with_text(Measured {
        content,
        bounds: iced::Size::new(f32::INFINITY, f32::INFINITY),
        size: Pixels(size),
        line_height: LineHeight::Absolute(Pixels(line_height)),
        font,
        align_x: TextAlign::Default,
        align_y: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: TextWrap::None,
    });
    paragraph.min_bounds().width.ceil()
}

/// What a tab needs to show all of a label this wide, with everything round
/// it.
fn tab_need(label_width: f32) -> f32 {
    TAB_BORDER + TAB_PAD.0 + label_width + GAP + SLOT + GAP + CLOSE + TAB_PAD.1
}

/// A tab's natural width: what it needs, between [`TAB_MIN`] and
/// `tab-max-width`.
fn tab_width(label_width: f32) -> f32 {
    tab_need(label_width).clamp(TAB_MIN, metrics::TAB_MAX_WIDTH)
}

/// The "+N" button's width, for a count of this many digits.
pub(crate) fn more_width(hidden: usize) -> f32 {
    let words = measure(&format!("+{hidden}"), 13.0, 16.0, font(400));
    space::S2 + words + GAP + CHEVRON + GAP + SLOT + space::S1
}

/// Which tabs show, and how wide each one is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Fit {
    /// Index into the windows and the width to draw it, in the order drawn.
    pub shown: Vec<(usize, f32)>,
    /// Indexes of the windows that went into "+N", in their order.
    pub hidden: Vec<usize>,
}

/// Lays `widths` (each tab's natural width) into `room`, keeping `active`.
///
/// All of them at their natural width if that fits. Otherwise they shrink
/// together, each in proportion to its width as a flex box does, but none
/// past [`TAB_MIN`]. When even that does not fit, as many as fit stay, the
/// first ones in order, and the rest fold into "+N"; the active tab is always
/// one of those that stay, taking the last place if it would have folded.
/// `more` is how wide the "+N" button is for a count.
pub fn fit(widths: &[f32], active: Option<usize>, room: f32, more: impl Fn(usize) -> f32) -> Fit {
    let all: Vec<usize> = (0..widths.len()).collect();
    if let Some(shown) = shrink(widths, &all, room) {
        return Fit { shown, hidden: Vec::new() };
    }
    // Fewer and fewer, until they fit beside the button that holds the rest.
    for keep in (1..widths.len()).rev() {
        let mut kept: Vec<usize> = (0..keep).collect();
        if let Some(active) = active.filter(|&active| active >= keep) {
            kept[keep - 1] = active;
        }
        let hidden: Vec<usize> = all.iter().copied().filter(|index| !kept.contains(index)).collect();
        let room = room - more(hidden.len()) - GAP;
        if let Some(shown) = shrink(widths, &kept, room) {
            return Fit { shown, hidden };
        }
    }
    // Not even one tab fits: the active one stays, clipped, and the others
    // are in the menu.
    let keep = active.unwrap_or(0).min(widths.len().saturating_sub(1));
    Fit {
        shown: widths.get(keep).map(|_| (keep, TAB_MIN)).into_iter().collect(),
        hidden: all.into_iter().filter(|&index| index != keep).collect(),
    }
}

/// The tabs at `indexes` laid into `room`, `GAP` apart, shrunk if they must
/// be and none narrower than [`TAB_MIN`]; `None` if they cannot fit.
fn shrink(widths: &[f32], indexes: &[usize], room: f32) -> Option<Vec<(usize, f32)>> {
    let gaps = GAP * indexes.len().saturating_sub(1) as f32;
    let room = room - gaps;
    let mut drawn: Vec<f32> = indexes.iter().map(|&index| widths[index]).collect();
    if drawn.iter().sum::<f32>() <= room {
        return Some(indexes.iter().copied().zip(drawn).collect());
    }
    if TAB_MIN * indexes.len() as f32 > room {
        return None;
    }
    // Take the excess from the tabs that can still give, in proportion to
    // their width, until it is gone. Each round pins at least one tab at its
    // narrowest or ends, so this stops.
    loop {
        let excess = drawn.iter().sum::<f32>() - room;
        if excess <= 0.01 {
            break;
        }
        let giving: f32 = drawn.iter().filter(|&&width| width > TAB_MIN).sum();
        if giving <= 0.0 {
            break;
        }
        for width in drawn.iter_mut().filter(|width| **width > TAB_MIN) {
            *width = (*width - excess * *width / giving).max(TAB_MIN);
        }
    }
    Some(indexes.iter().copied().zip(drawn.into_iter().map(f32::floor)).collect())
}

/// What the title bar is drawn from.
pub(crate) struct Bar<'a> {
    pub sessions: &'a [SessionSummary],
    pub current: &'a str,
    /// The latest view of every session, for the picker's statuses and the
    /// tab counts in its menu.
    pub views: &'a HashMap<String, Arc<SessionView>>,
    pub info: &'a HashMap<String, Arc<BlockInfo>>,
    pub host: &'a str,
    pub clients: usize,
    pub connected: bool,
    /// Why the connection is not what it should be, for the dot's tooltip.
    pub status: &'a str,
    /// The window's width, which decides how many tabs fit.
    pub width: f32,
    /// Our own frame: window controls in the row, and its empty space moves
    /// the window. Without it the row sits under KWin's title bar.
    pub integrated: bool,
    pub palette_key: Option<String>,
    pub has_notices: bool,
    /// The tab the pointer is over, which shows its close button.
    pub hover: Option<&'a str>,
    /// The picker's menu is open, so the picker is drawn pressed.
    pub picker_open: bool,
    /// The "+N" menu is open.
    pub more_open: bool,
}

/// How the row is laid out at this width.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// The picker's width, and whether there was room for its host line.
    pub picker: f32,
    pub host_line: bool,
    pub fit: Fit,
}

impl<'a> Bar<'a> {
    fn windows(&self) -> &'a [Window] {
        self.views.get(self.current).map(|view| view.windows.as_slice()).unwrap_or_default()
    }

    fn active_window(&self) -> Option<&'a str> {
        self.views.get(self.current)?.active_window_id.as_deref()
    }

    fn session_name(&self) -> String {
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

    /// The most urgent status among the sessions not being shown, with the
    /// name of the session it is in: what the picker's slot shows, so a
    /// blocked agent elsewhere is seen without opening anything.
    pub fn elsewhere(&self) -> Option<(String, State)> {
        self.sessions
            .iter()
            .filter(|session| session.session_id != self.current)
            .filter_map(|session| {
                let state = session_state(self.views.get(&session.session_id)?, self.info)?;
                Some((session.name(), state))
            })
            .max_by_key(|(_, state)| urgency(*state))
    }

    /// The picker's width with or without its host line.
    fn picker_width(&self, host_line: bool) -> f32 {
        let name = measure(&self.session_name(), 13.0, 16.0, font(600));
        let host = if host_line { measure(&self.host_text(), SMALL.size, SMALL.line_height, SMALL.font) } else { 0.0 };
        let natural = PICKER_PAD.0 + name.max(host) + space::S2 + CHEVRON + space::S2 + SLOT + PICKER_PAD.1;
        natural.min(PICKER_MAX)
    }

    /// How much of the row is left for the tabs and "+N", given the picker's
    /// width: everything but the fixed parts and the + button.
    fn room(&self, picker: f32) -> f32 {
        let fixed = PAD + DOT + GAP + picker + GAP + DIVIDER_BOX + GAP;
        let end = GAP + NEW_TAB + GAP + sidebar::end_width(self.integrated) + PAD;
        (self.width - fixed - end).max(0.0)
    }

    /// Which tabs show at this width, and how the picker is drawn. The host
    /// line is the first thing to go when the row is narrow, before any tab
    /// has to fold.
    pub fn plan(&self) -> Plan {
        let windows = self.windows();
        let names: Vec<String> = windows.iter().map(|window| window_name(window, self.info)).collect();
        let active = windows.iter().position(|window| Some(window.window_id.as_str()) == self.active_window());
        let widths: Vec<f32> = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let weight = if Some(index) == active { 600 } else { 400 };
                tab_width(measure(name, 13.0, 16.0, font(weight)))
            })
            .collect();
        let mut host_line = true;
        let mut picker = self.picker_width(true);
        if !windows.is_empty() && self.room(picker) < TAB_MIN {
            host_line = false;
            picker = self.picker_width(false);
        }
        let fit = fit(&widths, active, self.room(picker), more_width);
        Plan { picker, host_line, fit }
    }

    /// Where the "+N" menu opens: under its button, left edges aligned.
    fn more_at(&self, plan: &Plan) -> Point {
        let tabs: f32 = plan.fit.shown.iter().map(|(_, width)| width + GAP).sum();
        Point::new(PAD + DOT + GAP + plan.picker + GAP + DIVIDER_BOX + GAP + tabs, MENU_Y)
    }

    /// The row.
    pub fn view(&self) -> Element<'a, Message> {
        let tokens = tokens();
        let plan = self.plan();
        let windows = self.windows();

        let mut tabs = Vec::new();
        let mut ids = Vec::new();
        for &(index, width) in &plan.fit.shown {
            tabs.push(self.tab(&windows[index], width));
            ids.push(windows[index].window_id.clone());
        }
        if !plan.fit.hidden.is_empty() {
            let ids: Vec<String> = plan.fit.hidden.iter().map(|&index| windows[index].window_id.clone()).collect();
            let state = plan
                .fit
                .hidden
                .iter()
                .filter_map(|&index| window_state(&windows[index], self.info).map(|state| (index, state)))
                .max_by_key(|(_, state)| urgency(*state));
            tabs.push(self.more(ids, state.map(|(index, state)| (window_name(&windows[index], self.info), state)), &plan));
        }
        let new = tip(
            icon_button(
                NEW_TAB,
                Glyph::Plus,
                icons::GRID,
                rgb(tokens.chrome_muted),
                rgb(tokens.fg),
                Message::NewTabIn(self.current.to_owned()),
            ),
            "New tab".to_owned(),
            tooltip::Position::Bottom,
        );
        tabs.push(new);
        let order = windows.iter().map(|window| window.window_id.clone()).collect();
        let tabs = Element::new(Strip { children: tabs, ids, order });

        let divider = container(
            container(Space::new().width(DIVIDER).height(DIVIDER_HEIGHT)).style(move |_| container::Style {
                background: Some(Background::Color(rgb(tokens.line))),
                ..container::Style::default()
            }),
        )
        .padding(Padding::from([0.0, space::S1]));

        let bar = row![
            self.dot(),
            self.picker(&plan),
            divider,
            // What is left over is title bar: the tabs, then empty space that
            // moves the window like any other.
            // The row's whole height, or the clip would cut the shadow of a
            // tab that is being dragged.
            container(tabs).width(Length::Fill).center_y(Length::Fill).clip(true),
            sidebar::end_controls(self.palette_key.as_deref(), self.integrated, self.has_notices),
        ]
        .spacing(GAP)
        .align_y(Alignment::Center)
        .padding(Padding::from([0.0, PAD]))
        .height(metrics::TITLEBAR_HEIGHT);
        sidebar::drag_handle(bar, self.integrated)
    }

    /// The host dot: its own button, the settings button, as on the rail.
    fn dot(&self) -> Element<'a, Message> {
        let tokens = tokens();
        let face = button(container(dot_face(self.connected)).center_x(Length::Fill).center_y(Length::Fill))
            .padding(0.0)
            .width(DOT)
            .height(DOT)
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                    .then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(tokens.fg),
                border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                ..button::Style::default()
            })
            .on_press(Message::Perform(Action::Settings));
        let settings = format!("Settings \u{b7} {}", self.host_text());
        let words = if self.connected || self.status.is_empty() {
            settings
        } else {
            format!("{}\n{settings}", self.status)
        };
        tip(crate::components::named(face, "Settings"), words, tooltip::Position::Bottom)
    }

    /// The session picker: the session's name, the host under it, a chevron,
    /// and the slot for the most urgent status elsewhere. It opens the menu of
    /// every session.
    fn picker(&self, plan: &Plan) -> Element<'a, Message> {
        let tokens = tokens();
        let open = self.picker_open;
        let mut words = column![label(self.session_name(), 13.0, 16.0, 600)];
        if plan.host_line {
            words = words.push(
                container(small(self.host_text(), rgb(tokens.chrome_muted))).width(Length::Fill).clip(true),
            );
        }
        let elsewhere = self.elsewhere();
        let line = row![
            container(words).width(Length::Fill).clip(true),
            icons::glyph(Glyph::ChevronDown, CHEVRON, rgb(tokens.chrome_muted)),
            status(elsewhere.as_ref().map(|(_, state)| *state), true),
        ]
        .spacing(space::S2)
        .height(Length::Fill)
        .align_y(Alignment::Center);
        let face = button(line)
            .padding(Padding { top: 0.0, right: PICKER_PAD.1, bottom: 0.0, left: PICKER_PAD.0 })
            .width(plan.picker)
            .height(PICKER_HEIGHT)
            .style(move |_, status| {
                let lit = open || matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: lit.then(|| Background::Color(rgb(tokens.raised))),
                    text_color: rgb(tokens.fg),
                    border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                    ..button::Style::default()
                }
            })
            .on_press(Message::Menu(menu::Msg::Open { target: Target::Picker, at: Point::new(PICKER_X, MENU_Y) }));
        let words = match elsewhere {
            Some((name, state)) => format!("Switch session\n{name} \u{b7} {}", word(state)),
            None => "Switch session".to_owned(),
        };
        let face = menu::context(face, Target::Session(self.current.to_owned()));
        tip(crate::components::named(face, "Switch session"), words, tooltip::Position::Bottom)
    }

    /// One tab: its name, its status slot and its close slot.
    fn tab(&self, window: &Window, width: f32) -> Element<'a, Message> {
        let tokens = tokens();
        let id = window.window_id.clone();
        let active = self.active_window() == Some(id.as_str());
        let hovered = self.hover == Some(id.as_str());
        let name = window_name(window, self.info);
        let state = window_state(window, self.info);
        let weight = if active { 600 } else { 400 };
        // Cut short, by the maximum or by shrinking: the tooltip then says it
        // all.
        let truncated = tab_need(measure(&name, 13.0, 16.0, font(weight))) > width + 0.5;

        // The close button shows on the active tab and under the pointer;
        // otherwise its slot is empty, so the label never moves.
        let close: Element<'a, Message> = if active || hovered {
            tip(
                icon_button(
                    CLOSE,
                    Glyph::Close,
                    12.0,
                    rgb(tokens.chrome_muted),
                    rgb(tokens.fg),
                    Message::CloseWindow(id.clone()),
                ),
                "Close tab".to_owned(),
                tooltip::Position::Bottom,
            )
        } else {
            Space::new().width(CLOSE).height(CLOSE).into()
        };
        let line = row![
            container(
                text(name.clone())
                    .size(13.0)
                    .line_height(Pixels(16.0))
                    .font(font(weight))
                    .wrapping(Wrapping::None),
            )
            .width(Length::Fill)
            .clip(true),
            status(state, true),
            close,
        ]
        .spacing(GAP)
        .height(Length::Fill)
        .align_y(Alignment::Center);

        let face = button(line)
            .padding(Padding { top: 0.0, right: TAB_PAD.1, bottom: 0.0, left: TAB_PAD.0 })
            .width(width)
            .height(metrics::TAB_HEIGHT)
            .style(move |_, status| {
                let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: (active || over).then(|| Background::Color(rgb(tokens.raised))),
                    text_color: rgb(if active || over { tokens.fg } else { tokens.chrome_muted }),
                    border: Border {
                        color: if active { rgb(tokens.line) } else { iced::Color::TRANSPARENT },
                        width: 1.0,
                        radius: metrics::RADIUS_POP.into(),
                    },
                    ..button::Style::default()
                }
            })
            .on_press(Message::FocusWindowIn { session_id: self.current.to_owned(), window_id: id.clone() });
        let face: Element<'a, Message> = if truncated {
            let words = match state {
                Some(state) => format!("{name} \u{b7} {}", word(state)),
                None => name,
            };
            tip(face, words, tooltip::Position::Bottom)
        } else {
            face.into()
        };
        let face = mouse_area(face)
            .on_enter(Message::HoverTab(id.clone()))
            .on_exit(Message::UnhoverTab(id.clone()))
            .on_middle_press(Message::CloseWindow(id.clone()));
        menu::context_of_draggable(face, Target::Window { session_id: self.current.to_owned(), window_id: id })
    }

    /// "+N": the tabs that did not fit, with the most urgent status among
    /// them, so a blocked tab is never out of sight.
    fn more(&self, ids: Vec<String>, worst: Option<(String, State)>, plan: &Plan) -> Element<'a, Message> {
        let tokens = tokens();
        let open = self.more_open;
        let count = ids.len();
        let line = row![
            text(format!("+{count}")).size(13.0).line_height(Pixels(16.0)).font(font(400)).wrapping(Wrapping::None),
            icons::glyph(Glyph::ChevronDown, CHEVRON, rgb(if open { tokens.fg } else { tokens.chrome_muted })),
            status(worst.as_ref().map(|(_, state)| *state), true),
        ]
        .spacing(GAP)
        .height(Length::Fill)
        .align_y(Alignment::Center);
        let face = button(line)
            .padding(Padding { top: 0.0, right: space::S1, bottom: 0.0, left: space::S2 })
            .height(NEW_TAB)
            .style(move |_, status| {
                let lit = open || matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: lit.then(|| Background::Color(rgb(tokens.raised))),
                    text_color: rgb(if lit { tokens.fg } else { tokens.chrome_muted }),
                    border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                    ..button::Style::default()
                }
            })
            .on_press(Message::Menu(menu::Msg::Open { target: Target::MoreTabs(ids), at: self.more_at(plan) }));
        let noun = if count == 1 { "tab" } else { "tabs" };
        let words = match worst {
            Some((name, state)) => format!("{count} more {noun} \u{b7} {name} {}", word(state).to_lowercase()),
            None => format!("{count} more {noun}"),
        };
        tip(face, words, tooltip::Position::Bottom)
    }
}

// ---------------------------------------------------------------------------
// The tabs as a row that can be put in another order
// ---------------------------------------------------------------------------

/// How far a pointer goes with a tab held before it is a drag, not a click.
const DRAG_THRESHOLD: f32 = 6.0;
/// How far below or above the row a tab can stray and still be over it.
const STRAY: f32 = 40.0;
/// How long a dropped tab waits where it was dropped for the server to move it.
const DROP_WAIT: Duration = Duration::from_secs(2);
/// The mark where a dragged tab would land.
const MARK: Size = Size { width: 3.0, height: 24.0 };

/// The tabs, `GAP` apart, then whatever follows them ("+N" and the + button).
///
/// A tab is dragged along the row by a pointer, or by a finger that has held
/// it. It follows the pointer while a bar marks where it would land, and the
/// others stay put, so the target never moves from under the pointer.
struct Strip<'a> {
    /// The tabs first, one for each of `ids`.
    children: Vec<Element<'a, Message>>,
    ids: Vec<String>,
    /// Every window of the session in order, those in "+N" included.
    order: Vec<String>,
}

#[derive(Debug, Clone)]
struct Carried {
    id: String,
    from: Point,
    at: Point,
}

#[derive(Debug, Clone)]
struct Settling {
    id: String,
    by: f32,
    /// The order it was dropped in: another means the server has answered.
    order: Vec<String>,
    since: Instant,
}

#[derive(Debug, Default)]
struct Row {
    /// A tab the pointer is down on, which is not a drag until it moves.
    pressed: Option<Carried>,
    finger: Option<(Contact, String)>,
    drag: Option<Carried>,
    settling: Option<Settling>,
}

/// Which window a tab dropped at `x` goes before (`None`: the end), and where
/// the mark for that is. `None` when it would stay where it is.
///
/// `tabs` are the tabs that show, with their left edge and width; `order` is
/// every window, so a tab dropped after the last one showing goes before the
/// first of the folded ones, not after them all.
fn landing(tabs: &[(&str, f32, f32)], order: &[String], id: &str, x: f32) -> Option<(Option<String>, f32)> {
    let mut rest = tabs.iter().filter(|(tab, ..)| *tab != id);
    let after = |tab: &str| {
        let at = order.iter().position(|window| window == tab)?;
        order[at + 1..].iter().find(|window| *window != id).cloned()
    };
    let (before, mark) = match rest.clone().find(|(_, left, width)| x < left + width / 2.0) {
        Some((tab, left, _)) => (Some((*tab).to_owned()), left - GAP / 2.0),
        None => {
            let (tab, left, width) = rest.next_back()?;
            (after(tab), left + width + GAP / 2.0)
        }
    };
    (before != after(id)).then_some((before, mark))
}

impl Strip<'_> {
    fn tab_at(&self, layout: Layout<'_>, point: Point) -> Option<&String> {
        let index = layout.children().position(|child| child.bounds().contains(point))?;
        self.ids.get(index)
    }

    fn landing(&self, layout: Layout<'_>, drag: &Carried) -> Option<(Option<String>, f32)> {
        let bounds = layout.bounds();
        if !(bounds.y - STRAY..=bounds.y + bounds.height + STRAY).contains(&drag.at.y) {
            return None;
        }
        let tabs: Vec<(&str, f32, f32)> = self
            .ids
            .iter()
            .zip(layout.children())
            .map(|(id, child)| (id.as_str(), child.bounds().x, child.bounds().width))
            .collect();
        landing(&tabs, &self.order, &drag.id, drag.at.x)
    }

    fn lift(&self, state: &mut Row, tab: Carried, shell: &mut Shell<'_, Message>) {
        state.settling = None;
        state.drag = Some(tab);
        shell.publish(Message::DraggingPane(true));
        shell.request_redraw();
    }

    /// Ends the drag, and asks for the move if it was dropped somewhere new.
    fn drop(&self, state: &mut Row, layout: Layout<'_>, dropped: bool, shell: &mut Shell<'_, Message>) {
        let Some(drag) = state.drag.take() else { return };
        shell.publish(Message::DraggingPane(false));
        shell.request_redraw();
        if let Some((before, _)) = self.landing(layout, &drag).filter(|_| dropped) {
            let now = Instant::now();
            state.settling = Some(Settling {
                id: drag.id.clone(),
                by: drag.at.x - drag.from.x,
                order: self.order.clone(),
                since: now,
            });
            shell.request_redraw_at(now + DROP_WAIT);
            shell.publish(Message::MoveTab { window_id: drag.id, before });
        }
    }

    /// An event for a drag. What the tabs are to be told in its place, if it
    /// is not theirs.
    fn follow(
        &self,
        state: &mut Row,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        shell: &mut Shell<'_, Message>,
    ) -> Taken {
        if let Some(settling) = &state.settling
            && (settling.order != self.order || settling.since.elapsed() >= DROP_WAIT)
        {
            state.settling = None;
            shell.request_redraw();
        }
        let gone = |position: Point| {
            // What a button takes as "let go, unpressed", whichever pressed it.
            Event::Touch(iced::touch::Event::FingerLost { id: iced::touch::Finger(0), position })
        };

        if let Some((mut contact, id)) = state.finger.take() {
            let step = contact.follow(event, Instant::now());
            if !matches!(step, Step::Lifted(_) | Step::Lost) {
                state.finger = Some((contact, id.clone()));
            }
            return match step {
                Step::None => Taken::No,
                Step::Held => {
                    shell.request_redraw();
                    Taken::No
                }
                Step::Slid { held, first, .. } => {
                    if first && held {
                        self.lift(state, Carried { id, from: contact.from, at: contact.at }, shell);
                    }
                    if let Some(drag) = &mut state.drag {
                        drag.at = contact.at;
                    }
                    shell.request_redraw();
                    if first { Taken::Instead(contact.lost()) } else { Taken::Whole }
                }
                Step::Lifted(phase) => {
                    shell.request_redraw();
                    self.drop(state, layout, true, shell);
                    if matches!(phase, Phase::Sliding { .. }) { Taken::Whole } else { Taken::No }
                }
                Step::Lost => {
                    self.drop(state, layout, false, shell);
                    shell.request_redraw();
                    Taken::Instead(contact.lost())
                }
            };
        }
        if let Some((finger, at)) = touch::pressed_in(event, cursor, layout.bounds())
            && state.drag.is_none()
            && let Some(id) = self.tab_at(layout, at)
        {
            let contact = Contact::new(finger, at, Instant::now());
            shell.request_redraw_at(contact.holds_at());
            state.finger = Some((contact, id.clone()));
            return Taken::No;
        }

        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                state.pressed = cursor.position_over(layout.bounds()).and_then(|at| {
                    Some(Carried { id: self.tab_at(layout, at)?.clone(), from: at, at })
                });
                Taken::No
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(drag) = &mut state.drag {
                    drag.at = *position;
                    shell.request_redraw();
                    return Taken::Whole;
                }
                match state.pressed.take_if(|tab| tab.from.distance(*position) >= DRAG_THRESHOLD) {
                    Some(tab) => {
                        self.lift(state, Carried { at: *position, ..tab }, shell);
                        Taken::Instead(gone(*position))
                    }
                    None => Taken::No,
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                state.pressed = None;
                if state.drag.is_none() {
                    return Taken::No;
                }
                self.drop(state, layout, true, shell);
                Taken::Whole
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) if state.drag.is_some() => {
                // The app hears the same key apart from this, and keeps it
                // from the program because a drag is under way; so that is
                // for it to end.
                state.drag = None;
                shell.request_redraw();
                Taken::Whole
            }
            _ => Taken::No,
        }
    }
}

/// Whether a drag took an event from the tabs.
enum Taken {
    No,
    Whole,
    /// It did, and they are told this in its place.
    Instead(Event),
}

impl Widget<Message, Theme, Renderer> for Strip<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Row>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Row::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        // Every child has a width of its own, worked out before this: what
        // does not fit runs past the end and is clipped, as a row's does.
        let loose = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, limits.max().height));
        let nodes: Vec<layout::Node> = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .map(|(child, tree)| child.as_widget_mut().layout(tree, renderer, &loose))
            .collect();
        let height = nodes.iter().map(|node| node.size().height).fold(0.0, f32::max);
        let mut x = 0.0;
        let nodes: Vec<layout::Node> = nodes
            .into_iter()
            .map(|node| {
                let size = node.size();
                let node = node.move_to(Point::new(x, (height - size.height) / 2.0));
                x += size.width + GAP;
                node
            })
            .collect();
        layout::Node::with_children(Size::new((x - GAP).max(0.0), height), nodes)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, tree), layout) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()) {
                child.as_widget_mut().operate(tree, layout, renderer, operation);
            }
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let taken = self.follow(tree.state.downcast_mut(), event, layout, cursor, shell);
        let event = match &taken {
            Taken::No => event,
            Taken::Whole => {
                shell.capture_event();
                return;
            }
            Taken::Instead(event) => event,
        };
        // None of them is under a pointer that is carrying another.
        let carrying = tree.state.downcast_ref::<Row>().drag.is_some();
        let cursor = if carrying { Cursor::Unavailable } else { cursor };
        for ((child, tree), layout) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()) {
            child.as_widget_mut().update(tree, event, layout, cursor, renderer, clipboard, shell, viewport);
        }
        if matches!(taken, Taken::Instead(_)) {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if tree.state.downcast_ref::<Row>().drag.is_some() {
            return mouse::Interaction::Grabbing;
        }
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, tree), layout)| {
                child.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<Row>();
        // The tab drawn out of its place, how far, and whether it is held.
        let moved = match (&state.drag, &state.finger, &state.settling) {
            (Some(drag), ..) => Some((&drag.id, drag.at.x - drag.from.x, true)),
            (None, Some((contact, id)), _) if contact.is_held() => Some((id, 0.0, true)),
            (None, _, Some(settling)) => Some((&settling.id, settling.by, false)),
            _ => None,
        };
        let lifted = moved.and_then(|(id, by, held)| Some((self.ids.iter().position(|tab| tab == id)?, by, held)));
        let dragging = state.drag.is_some();
        let cursor = if dragging { Cursor::Unavailable } else { cursor };
        for (index, ((child, tree), layout)) in
            self.children.iter().zip(&tree.children).zip(layout.children()).enumerate()
        {
            if lifted.is_none_or(|(lifted, ..)| lifted != index) {
                child.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
            }
        }
        let tokens = tokens();
        if let Some((_, x)) = state.drag.as_ref().and_then(|drag| self.landing(layout, drag)) {
            let row = layout.bounds();
            let bounds = Rectangle::new(
                Point::new(x - MARK.width / 2.0, row.y + (row.height - MARK.height) / 2.0),
                MARK,
            );
            renderer.with_layer(*viewport, |renderer| {
                renderer.fill_quad(
                    Quad { bounds, border: Border { radius: 2.0.into(), ..Border::default() }, ..Quad::default() },
                    rgb(tokens.fg),
                );
            });
        }
        if let Some((index, by, held)) = lifted
            && let Some(at) = layout.children().nth(index)
        {
            renderer.with_layer(*viewport, |renderer| {
                renderer.with_translation(Vector::new(by, 0.0), |renderer| {
                    renderer.fill_quad(
                        Quad {
                            bounds: at.bounds(),
                            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                            shadow: if held { tokens.pop_shadow_lg.to_iced() } else { iced::Shadow::default() },
                            ..Quad::default()
                        },
                        rgb(tokens.raised),
                    );
                    self.children[index].as_widget().draw(
                        &tree.children[index],
                        renderer,
                        theme,
                        style,
                        at,
                        Cursor::Unavailable,
                        &(*viewport - Vector::new(by, 0.0)),
                    );
                });
            });
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        // A tooltip over a tab that is being moved would hang where it was.
        if tree.state.downcast_ref::<Row>().drag.is_some() {
            return None;
        }
        overlay::from_children(&mut self.children, tree, layout, renderer, viewport, translation)
    }
}

/// The picker's menu: one row per session with its tab count and its most
/// urgent status, the current one bold, then New session.
pub(crate) fn picker_items(
    sessions: &[SessionSummary],
    current: &str,
    views: &HashMap<String, Arc<SessionView>>,
    info: &HashMap<String, Arc<BlockInfo>>,
) -> Vec<Vec<menu::Item>> {
    let rows = sessions
        .iter()
        .map(|session| {
            let id = session.session_id.clone();
            let view = views.get(&id);
            let mut item = menu::Item::new(session.name(), Message::SelectSession(id.clone()))
                .bold(id == current)
                .status(view.and_then(|view| session_state(view, info)))
                .context(Target::Session(id));
            if let Some(view) = view {
                let count = view.windows.len();
                item = item.detail(format!("{count} {}", if count == 1 { "tab" } else { "tabs" }));
            }
            item
        })
        .collect();
    let new = menu::Item::new("New session", Message::Perform(Action::NewSession)).glyph(Glyph::Plus);
    vec![rows, vec![new]]
}

/// The "+N" menu: the tabs that did not fit, each with its status.
pub(crate) fn more_items(
    ids: &[String],
    current: &str,
    views: &HashMap<String, Arc<SessionView>>,
    info: &HashMap<String, Arc<BlockInfo>>,
) -> Vec<Vec<menu::Item>> {
    let Some(view) = views.get(current) else { return Vec::new() };
    let rows = ids
        .iter()
        .filter_map(|id| view.windows.iter().find(|window| window.window_id == *id))
        .map(|window| {
            let target = Target::Window { session_id: current.to_owned(), window_id: window.window_id.clone() };
            menu::Item::new(
                window_name(window, info),
                Message::FocusWindowIn { session_id: current.to_owned(), window_id: window.window_id.clone() },
            )
            .status(window_state(window, info))
            .context(target)
        })
        .collect();
    vec![rows]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: usize) -> f32 {
        40.0
    }

    #[test]
    fn tabs_that_fit_keep_their_natural_width() {
        let fit = fit(&[120.0, 100.0, 200.0], Some(0), 1000.0, none);
        assert_eq!(fit.shown, vec![(0, 120.0), (1, 100.0), (2, 200.0)]);
        assert!(fit.hidden.is_empty());
    }

    #[test]
    fn tabs_shrink_together_before_any_folds_and_never_past_the_minimum() {
        // 240 + 240 + 4 is too wide for 400, and 96 + 96 + 4 is not.
        let fit = fit(&[240.0, 240.0], Some(0), 400.0, none);
        assert!(fit.hidden.is_empty());
        let total: f32 = fit.shown.iter().map(|(_, width)| width).sum::<f32>() + GAP;
        assert!(total <= 400.0, "{total}");
        assert!(fit.shown.iter().all(|(_, width)| *width >= TAB_MIN));
        // A narrow tab stays at its minimum while the wide one gives.
        let fit = super::fit(&[96.0, 240.0], None, 300.0, none);
        assert_eq!(fit.shown[0], (0, 96.0));
        assert!(fit.shown[1].1 <= 300.0 - 96.0 - GAP);
    }

    #[test]
    fn what_does_not_fit_at_the_minimum_folds_and_the_active_tab_stays() {
        let widths = [150.0; 6];
        // Room for two tabs at 96 beside the "+N" button.
        let room = 2.0 * TAB_MIN + GAP + 40.0 + GAP;
        let fit = fit(&widths, Some(4), room, none);
        let shown: Vec<usize> = fit.shown.iter().map(|(index, _)| *index).collect();
        assert_eq!(shown, vec![0, 4], "the active tab takes the last place");
        assert_eq!(fit.hidden, vec![1, 2, 3, 5]);
        let fit = super::fit(&widths, Some(1), room, none);
        assert_eq!(fit.shown.iter().map(|(index, _)| *index).collect::<Vec<_>>(), vec![0, 1]);
    }

    #[test]
    fn with_no_room_the_active_tab_alone_is_drawn() {
        let fit = fit(&[150.0, 150.0, 150.0], Some(2), 10.0, none);
        assert_eq!(fit.shown, vec![(2, TAB_MIN)]);
        assert_eq!(fit.hidden, vec![0, 1]);
        assert_eq!(super::fit(&[], None, 10.0, none), Fit { shown: Vec::new(), hidden: Vec::new() });
    }

    #[test]
    fn a_tab_is_sized_to_its_label_between_the_minimum_and_the_maximum() {
        assert_eq!(tab_width(0.0), TAB_MIN);
        assert_eq!(tab_width(10_000.0), metrics::TAB_MAX_WIDTH);
        let middle = tab_width(100.0);
        assert!(middle > TAB_MIN && middle < metrics::TAB_MAX_WIDTH);
    }

    /// The "+N" menu opens under its own button: after the picker, the
    /// divider and every tab that is shown, each with its gap.
    #[test]
    fn the_more_menu_opens_at_its_button() {
        let plan = Plan {
            picker: 150.0,
            host_line: true,
            fit: Fit { shown: vec![(0, 100.0), (3, 120.0)], hidden: vec![1, 2] },
        };
        let bar = Bar {
            sessions: &[],
            current: "",
            views: &HashMap::new(),
            info: &HashMap::new(),
            host: "",
            clients: 0,
            connected: true,
            status: "",
            width: 1024.0,
            integrated: true,
            palette_key: None,
            has_notices: false,
            hover: None,
            picker_open: false,
            more_open: false,
        };
        let at = bar.more_at(&plan);
        assert_eq!(at.x, PICKER_X + 150.0 + GAP + DIVIDER_BOX + GAP + 100.0 + GAP + 120.0 + GAP);
        assert_eq!(at.y, MENU_Y);
    }

    #[test]
    fn a_tab_lands_before_the_one_whose_middle_it_has_not_passed() {
        let order: Vec<String> = ["a", "b", "c", "d"].map(str::to_owned).into();
        // `d` is folded into "+N".
        let tabs = [("a", 0.0, 100.0), ("b", 104.0, 100.0), ("c", 208.0, 100.0)];
        let at = |id: &str, x: f32| landing(&tabs, &order, id, x);
        let before = |id: &str| Some(id.to_owned());
        assert_eq!(at("c", 40.0), Some((before("a"), -2.0)));
        assert_eq!(at("c", 60.0), Some((before("b"), 102.0)));
        assert_eq!(at("a", 200.0), Some((before("c"), 206.0)));
        // Past the last that shows, but not past the folded one.
        assert_eq!(at("a", 300.0), Some((before("d"), 310.0)));
        // Where it already is, on either side of itself.
        assert_eq!(at("b", 60.0), None);
        assert_eq!(at("b", 200.0), None);
        assert_eq!(at("c", 900.0), None);
        // The true end, when nothing is folded.
        assert_eq!(landing(&tabs, &order[..3], "a", 300.0), Some((None, 310.0)));
    }
}
