//! Notices and the tray that keeps them: the design system's Notice and
//! NotificationTray.
//!
//! Two halves. [`Notices`] is the state, and knows nothing of drawing: which
//! causes have a notice, which of those are showing in the corner, which are
//! open. The functions after it draw that state as the corner's toasts, the
//! title-bar bell's tray, and nothing else holds a copy of it.
//!
//! # The model
//!
//! A notice is *keyed by its cause*: the connection, one server restart (by
//! its `instance_id`), a pane. Whatever happens to a cause happens to its one
//! notice:
//!
//! - [`Notices::post`] on a cause that has a notice **edits it in place**. It
//!   never adds a second, and it never changes whether the notice is showing
//!   in the corner or open: an update to a dismissed notice stays dismissed.
//! - [`Notices::dismiss`] takes it out of the corner only. It stays in the
//!   tray, because its cause is still active.
//! - A dismissed notice comes back to the corner for exactly two reasons: the
//!   person asks ([`Notices::restore`], from the tray), or its cause *really*
//!   changes. A cause that really changes is a different key (a new restart has
//!   a new `instance_id`) or one that [`Notices::clear`]ed in between (a second
//!   disconnect is a new notice, because the reconnect between them cleared the
//!   first). Nothing reopens on its own otherwise.
//! - [`Notices::clear`] removes it from the corner and the tray together.
//!
//! # Done rows
//!
//! A pane whose program is done is listed too, under its own Done heading
//! after everything that needs the person (the PanelIcon card's "one list,
//! two views"). A done row is never news: it never shows in the corner and
//! never lights the bell. It stays until the pane is focused or the person
//! clears it, and comes back only once the program has done something else
//! and is done again. "Clear" is for done rows alone: a row that needs the
//! person leaves only when its cause does, so the list stays a picture of
//! the present rather than a log.

use crate::blockinfo::State;
use crate::components::{self, Button};
use crate::icons::{self, Glyph};
use crate::menu::{self, Target};
use crate::panes::Swap;
use crate::theme::{
    self, BODY, HardShadow, PANE_TITLE, SMALL, Theme as Tokens, metrics, space,
};
use crate::ui::Message;
use iced::font::Weight;
use iced::widget::{Space, button, column, container, mouse_area, rich_text, row, span, stack, text};
use iced::{Alignment, Background, Border, Color, Element, Font, Length, Padding, Pixels};
use std::collections::HashSet;

/// Why a notice exists. Two notices never share one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Cause {
    /// The connection to the server.
    Connection,
    /// One restart of the server, named by the new `instance_id`.
    Restart(String),
    /// The last thing the person asked for that was refused. The next one takes
    /// its place: an old refusal is of no use once something else was tried.
    Refused,
    /// Something about one pane, named by its block id: that it is blocked
    /// and waiting for the person, that it reported an error, or that its
    /// program is done (see [`Notices::sync_panes`]).
    ///
    /// TODO: the design's "this pane may not match the server" needs a way to
    /// know the grid has drifted, which the client cannot tell today; do not
    /// fabricate it.
    Pane(String),
}

/// What a notice's button does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    /// Stop waiting for the backoff and reconnect now.
    RetryNow,
    /// The person has seen it: the cause is over as far as the client goes.
    Acknowledge,
    /// Go to this block, switching to its session and window first if it is
    /// not on screen. Nothing clears the notice here: it clears once the pane
    /// has focus, which is when the person has actually arrived.
    GoToPane(String),
    /// Take a done row off the list. Only a done row has it.
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Default,
    /// Connection lost, server refused: opens expanded, in `danger`.
    Danger,
    /// A pane whose program is done: listed under Done, never in the corner,
    /// and never a reason for the bell.
    Done,
}

/// What a notice says. Posting the same cause again replaces all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub kind: Kind,
    /// The bold start of the title, if any.
    pub lead: String,
    /// The rest of the title.
    pub text: String,
    pub detail: String,
    pub action: Option<(String, Do)>,
}

/// One notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub cause: Cause,
    pub content: Content,
    /// Showing in the corner. The tray holds it either way.
    pub shown: bool,
    pub expanded: bool,
}

impl Notice {
    /// Whether it is a done row rather than something that needs the person.
    pub fn is_done(&self) -> bool {
        self.content.kind == Kind::Done
    }

    /// The block a pane notice is about.
    pub fn block_id(&self) -> Option<&str> {
        match &self.cause {
            Cause::Pane(id) => Some(id),
            _ => None,
        }
    }

    /// Where it sits in the list: blocked panes, then errors, then every
    /// other notice, then done rows. Lower comes first.
    fn group(&self) -> u8 {
        match (&self.cause, self.content.kind) {
            (_, Kind::Done) => 3,
            (Cause::Pane(_), Kind::Default) => 0,
            (Cause::Pane(_), Kind::Danger) => 1,
            _ => 2,
        }
    }

    /// The title as one line of plain text.
    pub fn title(&self) -> String {
        let Content { lead, text, .. } = &self.content;
        match (lead.is_empty(), text.is_empty()) {
            (false, false) => format!("{lead} {text}"),
            (false, true) => lead.clone(),
            _ => text.clone(),
        }
    }
}

/// Every notice whose cause is active, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Notices {
    items: Vec<Notice>,
    /// Done panes the person has seen, by focusing them or clearing their
    /// row. Each is forgotten once its pane is no longer done, so finishing
    /// again lists it again.
    done_seen: HashSet<String>,
}

impl Notices {
    /// Raises a notice for `cause`, or edits the one it already has.
    pub fn post(&mut self, cause: Cause, content: Content) {
        self.post_as(cause, content, true);
    }

    /// Like [`Notices::post`], but a notice that is *created* here starts out
    /// in the tray only, as if it had been dismissed already. For a cause that
    /// was true before the client looked, which is not news. An existing
    /// notice is edited exactly as `post` does, so this never changes whether
    /// one is showing: it cannot make a dismissed notice announceable, or
    /// hide one the person is looking at.
    pub fn post_quietly(&mut self, cause: Cause, content: Content) {
        self.post_as(cause, content, false);
    }

    fn post_as(&mut self, cause: Cause, content: Content, shown: bool) {
        match self.items.iter_mut().find(|notice| notice.cause == cause) {
            // Only the words change. Whether it is in the corner, and whether
            // it is open, are the person's, and an update is not a reason to
            // undo either.
            Some(notice) => notice.content = content,
            None => self.items.push(Notice {
                cause,
                shown: shown && content.kind != Kind::Done,
                expanded: content.kind == Kind::Danger,
                content,
            }),
        }
    }

    /// The cause is over: the notice leaves the corner and the tray. `true` if
    /// there was one.
    pub fn clear(&mut self, cause: &Cause) -> bool {
        let before = self.items.len();
        self.items.retain(|notice| notice.cause != *cause);
        self.items.len() != before
    }

    /// The `×`: out of the corner, still in the tray.
    pub fn dismiss(&mut self, cause: &Cause) {
        if let Some(notice) = self.get_mut(cause) {
            notice.shown = false;
        }
    }

    /// The chevron.
    pub fn toggle(&mut self, cause: &Cause) {
        if let Some(notice) = self.get_mut(cause) {
            notice.expanded = !notice.expanded;
        }
    }

    /// A tray row's title: back in the corner, expanded. A done row never goes
    /// to the corner.
    pub fn restore(&mut self, cause: &Cause) {
        if let Some(notice) = self.get_mut(cause).filter(|notice| !notice.is_done()) {
            notice.shown = true;
            notice.expanded = true;
        }
    }

    /// Brings the pane notices in line with what the panes are doing.
    ///
    /// The tray holds exactly the panes that are blocked or in error right
    /// now, and the done ones not yet seen, so this is a reconciliation rather
    /// than a stream of events: it is safe to call after any change and does
    /// nothing when nothing changed. A pane is *wanted* when it wants the
    /// person, or is done and unseen, and is not the one the person is looking
    /// at. Every pane notice that is not wanted is cleared (calm again, gone,
    /// or arrived at), and a wanted one is posted only when it is new or its
    /// words changed, so a repeated status neither churns nor reopens a
    /// dismissed notice.
    ///
    /// `panes` must name every pane that is blocked, in error or done: a done
    /// pane left out counts as no longer done.
    pub fn sync_panes(&mut self, panes: &[PaneState]) {
        // A pane that is not done any more is forgotten, so finishing again
        // lists it again, and the one being looked at is seen.
        self.done_seen
            .retain(|id| panes.iter().any(|pane| pane.block_id == *id && pane.state == State::Done));
        for pane in panes.iter().filter(|pane| pane.state == State::Done && pane.focused) {
            self.done_seen.insert(pane.block_id.clone());
        }
        let done_seen = &self.done_seen;
        let wanted: Vec<&PaneState> = panes
            .iter()
            .filter(|pane| !pane.focused)
            .filter(|pane| {
                pane.state.wants_attention()
                    || (pane.state == State::Done && !done_seen.contains(&pane.block_id))
            })
            .collect();
        self.items.retain(|notice| match &notice.cause {
            Cause::Pane(id) => wanted.iter().any(|pane| pane.block_id == *id),
            _ => true,
        });
        for pane in wanted {
            let cause = Cause::Pane(pane.block_id.clone());
            let content = pane_notice(pane);
            if self.get(&cause).is_none_or(|notice| notice.content != content) {
                if pane.news {
                    self.post(cause, content);
                } else {
                    self.post_quietly(cause, content);
                }
            }
        }
    }

    pub fn get(&self, cause: &Cause) -> Option<&Notice> {
        self.items.iter().find(|notice| notice.cause == *cause)
    }

    fn get_mut(&mut self, cause: &Cause) -> Option<&mut Notice> {
        self.items.iter_mut().find(|notice| notice.cause == *cause)
    }

    /// What the corner shows, oldest first: the newest is drawn last, at the
    /// bottom.
    pub fn corner(&self) -> impl Iterator<Item = &Notice> {
        self.items.iter().filter(|notice| notice.shown)
    }

    /// Takes a done row off the list until its pane is done again. `true` if
    /// it was one.
    pub fn clear_done(&mut self, cause: &Cause) -> bool {
        let Some(id) = self.get(cause).filter(|notice| notice.is_done()).and_then(Notice::block_id) else {
            return false;
        };
        self.done_seen.insert(id.to_owned());
        self.clear(cause)
    }

    /// Clear Done: every done row at once. `true` if there were any.
    pub fn clear_all_done(&mut self) -> bool {
        let done: Vec<Cause> = self.done().map(|notice| notice.cause.clone()).collect();
        for cause in &done {
            self.clear_done(cause);
        }
        !done.is_empty()
    }

    /// What the tray lists, in its order: everything that needs the person,
    /// then the done rows.
    pub fn tray(&self) -> impl Iterator<Item = &Notice> {
        self.needs_you().chain(self.done())
    }

    /// The Needs you group: blocked panes, then errors, then every other
    /// notice, newest first within each.
    pub fn needs_you(&self) -> impl Iterator<Item = &Notice> {
        let mut listed: Vec<&Notice> = self.items.iter().rev().filter(|notice| !notice.is_done()).collect();
        // Stable, so newest first holds within each group.
        listed.sort_by_key(|notice| notice.group());
        listed.into_iter()
    }

    /// The done rows, newest first.
    pub fn done(&self) -> impl Iterator<Item = &Notice> {
        self.items.iter().rev().filter(|notice| notice.is_done())
    }

    /// Whether anything needs the person, which is what lights the bell and
    /// the panel icon. Done rows never do. The bell is drawn either way.
    pub fn lit(&self) -> bool {
        self.items.iter().any(|notice| !notice.is_done())
    }

    /// Whether the tray lists nothing at all, done rows included.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }
}

// ---------------------------------------------------------------------------
// What the real causes say
// ---------------------------------------------------------------------------

/// The connection is down and being made again.
///
/// `ever_online` says whether it ever was up: "lost" would be wrong for a
/// server that was never reached.
pub fn connection_lost(
    host: &str,
    ever_online: bool,
    attempt: u32,
    retry_in: std::time::Duration,
    reason: &str,
) -> Content {
    let wait = retry_in.as_secs_f32();
    let wait = if wait >= 1.0 { format!("{}s", wait.round() as u32) } else { format!("{}ms", retry_in.as_millis()) };
    let (lead, text, effect) = if ever_online {
        (
            "Connection lost.",
            format!("Reconnecting to {host}\u{2026}"),
            "Panes stay readable but don't take input until the connection is back.",
        )
    } else {
        (
            "Can't reach the server.",
            format!("Trying {host}\u{2026}"),
            "There is nothing to show until it answers.",
        )
    };
    // There is no attempt limit: the backend retries for as long as it runs.
    // What it can say is which attempt this is and how long it waits next.
    let why = if reason.is_empty() { String::new() } else { format!(" ({reason})") };
    Content {
        kind: Kind::Danger,
        lead: lead.to_owned(),
        text,
        detail: format!("Attempt {attempt}; next try in {wait}{why}. {effect}"),
        action: Some(("Retry now".to_owned(), Do::RetryNow)),
    }
}

/// Something the person asked for was refused: what it was, and why.
pub fn refused(what: &str, why: &str) -> Content {
    Content {
        kind: Kind::Danger,
        lead: String::new(),
        text: what.to_owned(),
        detail: why.to_owned(),
        action: Some(("Got it".to_owned(), Do::Acknowledge)),
    }
}

/// The server is a new process.
///
/// TODO: the design's version counts Program Resume records to review. This
/// client does not read them yet, so it says only what it knows.
pub fn server_restarted(instance_id: &str) -> Content {
    let short: String = instance_id.chars().take(8).collect();
    Content {
        kind: Kind::Default,
        lead: "Server restarted.".to_owned(),
        text: String::new(),
        detail: format!(
            "The server is a new process (instance {short}). Terminals are shown from its \
             current state; programs that were running under the old one may not have survived."
        ),
        action: Some(("Got it".to_owned(), Do::Acknowledge)),
    }
}

/// What the client knows of one pane, for [`Notices::sync_panes`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneState {
    pub block_id: String,
    /// What the sidebar calls it.
    pub name: String,
    /// The session's name, when the pane is not in the one on screen: without
    /// it there is no telling which "zsh" is meant.
    pub session: Option<String>,
    /// Its rolled-up state. `Blocked` and `Error` raise a notice, and `Done`
    /// a done row.
    pub state: State,
    /// The status words, for the detail line.
    pub status: String,
    /// It is the focused pane of the session on screen, so the person is
    /// already looking at it.
    pub focused: bool,
    /// Whether this client watched the pane become blocked, which is what
    /// makes it worth a toast. A pane that was already blocked the first time
    /// it was seen was blocked before the client existed, so it goes to the
    /// tray without one. Only read when the notice is created.
    pub news: bool,
    /// Whether the client can find the pane's session and window. Without
    /// that the action would silently do nothing, so it is left off.
    pub reachable: bool,
}

/// A pane wants the person, or is done. Blocked is `Default`, not `Danger`:
/// it is a question, not an error, and red is for errors. An error is
/// `Danger`. A done row's button clears it; its title goes to the pane.
pub fn pane_notice(pane: &PaneState) -> Content {
    let kind = match pane.state {
        State::Error => Kind::Danger,
        State::Done => Kind::Done,
        _ => Kind::Default,
    };
    let action = if kind == Kind::Done {
        Some(("Clear".to_owned(), Do::Clear))
    } else {
        pane.reachable.then(|| ("Go to pane".to_owned(), Do::GoToPane(pane.block_id.clone())))
    };
    Content {
        kind,
        lead: pane.name.clone(),
        text: pane.session.as_ref().map(|session| format!("in {session}")).unwrap_or_default(),
        detail: pane.status.clone(),
        action,
    }
}

// ---------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------

/// What a notice, the bell or the tray can ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// The chevron.
    Toggle(Cause),
    /// The `×`.
    Dismiss(Cause),
    /// The notice's own button.
    Act(Cause),
    /// A tray row's title.
    Restore(Cause),
    /// The bell.
    TrayToggle,
    /// Escape, or a click outside.
    TrayClose,
    /// A press inside the panel that nothing took, which must not count as one
    /// outside it.
    TrayKeep,
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

fn tokens() -> Tokens {
    components::tokens()
}

fn rgb(value: crate::terminal::Rgb) -> Color {
    theme::color(value)
}

/// The title: the lead at weight 600 (and `danger` on a danger notice), then
/// the rest, on one line cut off by its box.
fn title<'a>(notice: &Notice) -> Element<'a, Message> {
    let tokens = tokens();
    let danger = notice.content.kind == Kind::Danger;
    let lead_color = rgb(if danger { tokens.danger } else { tokens.fg });
    let semibold = Font { weight: Weight::Semibold, ..BODY.font };
    let mut spans: Vec<iced::widget::text::Span<'a, (), Font>> = Vec::new();
    if !notice.content.lead.is_empty() {
        spans.push(
            span(notice.content.lead.clone())
                .font(semibold)
                .size(BODY.size)
                .line_height(Pixels(BODY.line_height))
                .color(lead_color),
        );
    }
    if !notice.content.text.is_empty() {
        let gap = if notice.content.lead.is_empty() { "" } else { " " };
        spans.push(
            span(format!("{gap}{}", notice.content.text))
                .font(BODY.font)
                .size(BODY.size)
                .line_height(Pixels(BODY.line_height))
                .color(rgb(tokens.fg)),
        );
    }
    // TODO: iced's text has no ellipsis, so a long title is cut by the clip.
    let line = components::named(
        rich_text(spans).wrapping(text::Wrapping::None).width(Length::Shrink),
        notice.title(),
    );
    container(line).width(Length::Fill).clip(true).into()
}

/// A 24x24 control in a notice: `muted` until the pointer arrives, `fg` then,
/// with `bg` behind it (not `raised`, which is the notice's own colour).
fn control<'a>(
    rest: Element<'a, Message>,
    hover: Element<'a, Message>,
    name: &str,
    press: Msg,
) -> Element<'a, Message> {
    let tokens = tokens();
    let face = button(Swap { side: 24.0, rest, hover })
        .padding(0.0)
        .width(24.0)
        .height(24.0)
        .style(move |_, status| iced::widget::button::Style {
            background: matches!(status, iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed)
                .then(|| Background::Color(rgb(tokens.bg))),
            text_color: rgb(tokens.fg),
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            ..iced::widget::button::Style::default()
        })
        .on_press(Message::Notice(press));
    components::named(face, name)
}

/// One floating notice.
pub fn notice_view<'a>(notice: &Notice) -> Element<'a, Message> {
    let tokens = tokens();
    let danger = notice.content.kind == Kind::Danger;
    let cause = notice.cause.clone();

    // The chevron turns over while the notice is open, with no animation.
    let chevron = if notice.expanded { Glyph::ChevronUp } else { Glyph::ChevronDown };
    let toggle = control(
        icons::glyph(chevron, 14.0, rgb(tokens.muted)),
        icons::glyph(chevron, 14.0, rgb(tokens.fg)),
        if notice.expanded { "Show less" } else { "Show more" },
        Msg::Toggle(cause.clone()),
    );
    // A typed ×, as the pane's own close control is.
    let cross = |color: Color| -> Element<'a, Message> {
        text("\u{d7}").size(16.0).line_height(Pixels(16.0)).color(color).into()
    };
    let dismiss = control(cross(rgb(tokens.muted)), cross(rgb(tokens.fg)), "Dismiss", Msg::Dismiss(cause.clone()));

    let head = row![title(notice), toggle, dismiss]
        .spacing(space::S1)
        .align_y(Alignment::Center)
        .height(24.0);
    let mut body = column![head].spacing(space::S2);

    if notice.expanded {
        let mut more = column![
            components::styled(notice.content.detail.clone(), BODY, rgb(tokens.muted))
                .wrapping(text::Wrapping::Word)
                .width(Length::Fill)
        ]
        .spacing(space::S2)
        .padding(Padding { right: space::S2, ..Padding::ZERO });
        // At most one action, right-aligned.
        if let Some((label, _)) = &notice.content.action {
            more = more.push(
                row![Space::new().width(Length::Fill), Button::secondary(label.clone()).on_press(Message::Notice(Msg::Act(cause)))]
                    .spacing(space::S2),
            );
        }
        body = body.push(more);
    }

    let shadow: HardShadow = if danger {
        HardShadow { offset: [3.0, 3.0], color: tokens.danger }
    } else {
        tokens.panel_shadow
    };
    let card = container(body)
        .width(Length::Fixed(metrics::NOTICE_WIDTH))
        .padding(Padding { top: space::S2, right: space::S1, bottom: space::S2, left: space::S3 })
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.raised))),
            text_color: Some(rgb(tokens.fg)),
            border: Border { color: rgb(tokens.line), width: 1.0, radius: metrics::RADIUS_POP.into() },
            shadow: shadow.to_iced(),
            ..container::Style::default()
        });
    menu::context(card, Target::Notice(notice.cause.clone()))
}

/// The corner: every notice that is showing, newest at the bottom, floating
/// over whatever is under it. `None` when none is, so nothing is laid over the
/// window at all. It takes no space and catches no pointer outside the
/// notices themselves.
/// `above` is how far up from the window's bottom edge the corner starts:
/// the shelf's height when it shows, so notices sit over it, never on it.
pub fn corner<'a>(notices: &Notices, above: f32) -> Option<Element<'a, Message>> {
    let mut toasts = column![].spacing(space::S3).align_x(Alignment::End);
    let mut any = false;
    for notice in notices.corner() {
        toasts = toasts.push(notice_view(notice));
        any = true;
    }
    any.then(|| {
        container(toasts)
            .padding(Padding { bottom: space::S4 + above, ..Padding::new(space::S4) })
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Alignment::End)
            .align_y(Alignment::End)
            .into()
    })
}

/// The tray's row height.
pub const TRAY_ROW: f32 = 32.0;
/// The tray's header height, border included.
pub const TRAY_HEAD: f32 = 36.0;
/// The Done heading's height.
pub const TRAY_DONE_HEAD: f32 = 24.0;
/// How far the panel's top is above the control strip's bottom: it drops from
/// the bell, not from below it.
const TRAY_TUCK: f32 = 4.0;

fn tray_row<'a>(notice: &Notice) -> Element<'a, Message> {
    let tokens = tokens();
    let cause = notice.cause.clone();
    // The whole row is the hover target and the title's press; the button on
    // the right sits above it and takes its own.
    let ground = button(Space::new())
        .padding(0.0)
        .width(Length::Fill)
        .height(TRAY_ROW)
        .style(move |_, status| iced::widget::button::Style {
            background: matches!(status, iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed)
                .then(|| Background::Color(rgb(tokens.raised))),
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            ..iced::widget::button::Style::default()
        })
        .on_press(Message::Notice(Msg::Restore(cause.clone())));

    let mut line = row![title(notice)].spacing(space::S2).align_y(Alignment::Center).height(TRAY_ROW);
    if let Some((label, _)) = &notice.content.action {
        line = line.push(Button::secondary(label.clone()).small().on_press(Message::Notice(Msg::Act(cause))));
    }
    let row = stack![ground, container(line).padding(Padding { top: 0.0, right: space::S1, bottom: 0.0, left: space::S2 })];
    menu::context(row, Target::Notice(notice.cause.clone()))
}

/// The panel behind the bell: a header and a row for each notice, newest
/// first, over a scrim that closes it.
/// What the tray says when it holds nothing.
pub const EMPTY: &str = "Nothing needs you right now.";

/// The tray under the bell, in a window whose bell sits in a row
/// `bar_height` tall: the title bar, or the control strip over the panes.
pub fn tray<'a>(notices: &Notices, bar_height: f32) -> Element<'a, Message> {
    let tokens = tokens();
    let head = container(components::styled("Notifications", PANE_TITLE, rgb(tokens.fg)))
        .width(Length::Fill)
        .height(TRAY_HEAD - 1.0)
        .padding(Padding::from([0.0, space::S3]))
        .align_y(Alignment::Center);
    // With nothing that needs the person, the panel says so, so the bell
    // answers a click even when there is nothing to show. The design's empty
    // line sits directly in the panel at `space-3` all round, not in the
    // list's own padding.
    let needs_you: Element<'a, Message> = if notices.lit() {
        let mut rows = column![];
        for notice in notices.needs_you() {
            rows = rows.push(tray_row(notice));
        }
        container(rows).padding(space::S1).into()
    } else {
        container(components::styled(EMPTY, BODY, rgb(tokens.muted)))
            .width(Length::Fill)
            .padding(space::S3)
            .into()
    };
    let mut body = column![head, components::rule(), needs_you];
    // Done rows come last, under their own heading.
    if notices.done().next().is_some() {
        let mut rows = column![
            container(components::styled("Done", SMALL, rgb(tokens.muted)))
                .height(TRAY_DONE_HEAD)
                .padding(Padding::from([0.0, space::S2]))
                .align_y(Alignment::Center)
        ];
        for notice in notices.done() {
            rows = rows.push(tray_row(notice));
        }
        body = body.push(components::rule()).push(container(rows).padding(space::S1));
    }
    let panel = components::dialog_sized(
        body,
        tokens.panel_shadow,
        metrics::NOTICE_WIDTH,
    );
    // A press on the panel that no row took is still on the panel.
    let panel = mouse_area(panel).on_press(Message::Notice(Msg::TrayKeep));

    let placed = container(panel)
        .padding(Padding {
            // The bell is centred in its row, so a taller row moves it down by
            // half the difference, and the tray with it.
            top: bar_height - TRAY_TUCK - (bar_height - crate::sidebar::CONTROL_HEIGHT) / 2.0,
            right: space::S2,
            ..Padding::ZERO
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::End)
        .align_y(Alignment::Start);
    let scrim = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Notice(Msg::TrayClose));
    stack![scrim, placed].into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Content {
        Content {
            kind: Kind::Default,
            lead: String::new(),
            text: text.to_owned(),
            detail: String::new(),
            action: None,
        }
    }

    fn danger(text: &str) -> Content {
        Content { kind: Kind::Danger, ..said(text) }
    }

    fn restart(id: &str) -> Cause {
        Cause::Restart(id.to_owned())
    }

    fn corner_causes(notices: &Notices) -> Vec<Cause> {
        notices.corner().map(|notice| notice.cause.clone()).collect()
    }

    fn tray_causes(notices: &Notices) -> Vec<Cause> {
        notices.tray().map(|notice| notice.cause.clone()).collect()
    }

    fn pane(id: &str) -> PaneState {
        PaneState {
            block_id: id.to_owned(),
            name: format!("zsh {id}"),
            session: None,
            state: State::Blocked,
            status: "Blocked \u{b7} question".to_owned(),
            focused: false,
            news: true,
            reachable: true,
        }
    }

    fn old_news(id: &str) -> PaneState {
        PaneState { news: false, ..pane(id) }
    }

    fn pane_cause(id: &str) -> Cause {
        Cause::Pane(id.to_owned())
    }

    #[test]
    fn a_blocked_pane_raises_a_default_notice_with_a_way_there() {
        let mut notices = Notices::default();
        let mut other = pane("a");
        other.session = Some("agents".to_owned());
        notices.sync_panes(&[other]);
        let notice = notices.get(&pane_cause("a")).unwrap();
        assert_eq!(notice.content.kind, Kind::Default);
        assert_eq!(notice.title(), "zsh a in agents");
        assert_eq!(notice.content.detail, "Blocked \u{b7} question");
        assert_eq!(notice.content.action, Some(("Go to pane".to_owned(), Do::GoToPane("a".to_owned()))));
        assert!(notice.shown);
    }

    #[test]
    fn a_pane_in_error_raises_a_danger_notice_until_it_recovers() {
        let mut notices = Notices::default();
        let mut failed = pane("a");
        failed.state = State::Error;
        failed.status = "Error \u{b7} API error".to_owned();
        notices.sync_panes(&[failed]);
        let notice = notices.get(&pane_cause("a")).expect("an error is reported");
        assert_eq!(notice.content.kind, Kind::Danger);
        assert_eq!(notice.content.detail, "Error \u{b7} API error");
        assert!(notice.shown && notice.expanded);
        let mut working = pane("a");
        working.state = State::Working;
        notices.sync_panes(&[working]);
        assert!(notices.is_empty(), "and goes once the program is working again");
    }

    fn finished(id: &str) -> PaneState {
        PaneState { state: State::Done, status: "Done".to_owned(), ..pane(id) }
    }

    fn working(id: &str) -> PaneState {
        PaneState { state: State::Working, status: "Working".to_owned(), ..pane(id) }
    }

    fn focused(state: PaneState) -> PaneState {
        PaneState { focused: true, ..state }
    }

    #[test]
    fn a_done_pane_is_listed_under_done_but_never_toasts_or_lights_the_bell() {
        let mut notices = Notices::default();
        notices.sync_panes(&[finished("a")]);
        let notice = notices.get(&pane_cause("a")).expect("listed");
        assert!(notice.is_done());
        assert!(!notice.shown, "never in the corner");
        assert_eq!(notice.content.action, Some(("Clear".to_owned(), Do::Clear)));
        assert!(!notices.lit(), "and the bell stays grey");
        assert_eq!(notices.done().count(), 1);
        assert_eq!(notices.needs_you().count(), 0);
        // Restoring cannot put it in the corner either.
        notices.restore(&pane_cause("a"));
        assert!(corner_causes(&notices).is_empty());
    }

    #[test]
    fn focusing_a_done_pane_sees_it_until_it_is_done_again() {
        let mut notices = Notices::default();
        notices.sync_panes(&[finished("a")]);
        notices.sync_panes(&[focused(finished("a"))]);
        assert!(notices.is_empty(), "seen by being looked at");
        notices.sync_panes(&[finished("a")]);
        assert!(notices.is_empty(), "and not listed again on looking away");
        // The program works and finishes again: that is new.
        notices.sync_panes(&[working("a")]);
        notices.sync_panes(&[finished("a")]);
        assert_eq!(tray_causes(&notices), [pane_cause("a")]);
    }

    #[test]
    fn clearing_done_rows_leaves_everything_that_needs_the_person() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("lost"));
        notices.sync_panes(&[finished("a"), finished("b"), pane("c")]);
        assert!(!notices.clear_done(&pane_cause("c")), "a blocked row is not cleared by hand");
        assert!(!notices.clear_done(&Cause::Connection));
        assert!(notices.clear_done(&pane_cause("a")));
        assert_eq!(tray_causes(&notices), [pane_cause("c"), Cause::Connection, pane_cause("b")]);
        assert!(notices.clear_all_done());
        assert_eq!(tray_causes(&notices), [pane_cause("c"), Cause::Connection]);
        assert!(!notices.clear_all_done(), "nothing done is left");
        // Cleared rows stay cleared through later syncs.
        notices.sync_panes(&[finished("a"), finished("b"), pane("c")]);
        assert_eq!(notices.done().count(), 0);
    }

    #[test]
    fn the_list_runs_blocked_then_errors_then_notices_then_done() {
        let mut notices = Notices::default();
        let failed = PaneState { state: State::Error, status: "Error".to_owned(), ..pane("e") };
        notices.sync_panes(&[finished("d"), failed.clone()]);
        notices.post(restart("r"), said("restarted"));
        notices.sync_panes(&[finished("d"), failed, pane("b1"), pane("b2")]);
        assert_eq!(
            tray_causes(&notices),
            [pane_cause("b2"), pane_cause("b1"), pane_cause("e"), restart("r"), pane_cause("d")]
        );
    }

    #[test]
    fn a_done_pane_that_blocks_moves_to_needs_you() {
        let mut notices = Notices::default();
        notices.sync_panes(&[finished("a")]);
        notices.sync_panes(&[pane("a")]);
        let notice = notices.get(&pane_cause("a")).unwrap();
        assert!(!notice.is_done());
        assert!(notices.lit());
    }

    #[test]
    fn a_pane_that_cannot_be_found_gets_no_action() {
        let mut notices = Notices::default();
        let mut lost = pane("a");
        lost.reachable = false;
        notices.sync_panes(&[lost]);
        assert_eq!(notices.get(&pane_cause("a")).unwrap().content.action, None);
    }

    #[test]
    fn unblocking_or_losing_the_pane_clears_it() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a"), pane("b")]);
        let mut done = pane("a");
        done.state = State::Working;
        notices.sync_panes(&[done, pane("b")]);
        assert_eq!(tray_causes(&notices), [pane_cause("b")]);
        // The block is gone altogether.
        notices.sync_panes(&[]);
        assert!(notices.is_empty());
    }

    #[test]
    fn syncing_panes_leaves_other_causes_alone() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("lost"));
        notices.sync_panes(&[]);
        assert_eq!(tray_causes(&notices), [Cause::Connection]);
    }

    #[test]
    fn the_pane_being_looked_at_raises_nothing_until_it_loses_focus() {
        let mut notices = Notices::default();
        let mut focused = pane("a");
        focused.focused = true;
        notices.sync_panes(&[focused]);
        assert!(notices.is_empty());
        notices.sync_panes(&[pane("a")]);
        assert_eq!(corner_causes(&notices), [pane_cause("a")]);
    }

    #[test]
    fn arriving_at_a_blocked_pane_clears_its_notice() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        let mut arrived = pane("a");
        arrived.focused = true;
        notices.sync_panes(&[arrived]);
        assert!(notices.is_empty());
    }

    #[test]
    fn a_dismissed_pane_notice_stays_in_the_tray_through_repeated_syncs() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        notices.dismiss(&pane_cause("a"));
        notices.sync_panes(&[pane("a")]);
        let mut reworded = pane("a");
        reworded.status = "Blocked \u{b7} permission".to_owned();
        notices.sync_panes(&[reworded]);
        assert!(corner_causes(&notices).is_empty(), "still dismissed");
        assert_eq!(tray_causes(&notices), [pane_cause("a")]);
        assert_eq!(notices.get(&pane_cause("a")).unwrap().content.detail, "Blocked \u{b7} permission");
    }

    #[test]
    fn a_pane_blocked_before_the_client_looked_goes_to_the_tray_without_a_toast() {
        let mut notices = Notices::default();
        notices.sync_panes(&[old_news("a")]);
        assert!(corner_causes(&notices).is_empty());
        assert_eq!(tray_causes(&notices), [pane_cause("a")]);
        assert!(!notices.is_empty(), "so the bell is lit");
        // Restoring it from the tray still works.
        notices.restore(&pane_cause("a"));
        assert_eq!(corner_causes(&notices), [pane_cause("a")]);
    }

    #[test]
    fn quietness_applies_at_creation_only() {
        // An announced notice is not hidden by a later quiet update...
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        let mut reworded = old_news("a");
        reworded.status = "Blocked \u{b7} auth".to_owned();
        notices.sync_panes(&[reworded]);
        assert_eq!(corner_causes(&notices), [pane_cause("a")]);
        // ...and a quiet one is not announced by a later loud update.
        let mut notices = Notices::default();
        notices.sync_panes(&[old_news("b")]);
        let mut reworded = pane("b");
        reworded.status = "Blocked \u{b7} auth".to_owned();
        notices.sync_panes(&[reworded]);
        assert!(corner_causes(&notices).is_empty());
    }

    #[test]
    fn a_toasted_dismissed_pane_is_not_announced_again_by_later_syncs() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        notices.dismiss(&pane_cause("a"));
        for _ in 0..3 {
            notices.sync_panes(&[pane("a")]);
            notices.sync_panes(&[old_news("a")]);
        }
        assert!(corner_causes(&notices).is_empty());
        assert_eq!(tray_causes(&notices), [pane_cause("a")]);
    }

    #[test]
    fn a_second_blocked_pane_is_a_second_notice() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        notices.sync_panes(&[pane("a"), pane("b")]);
        assert_eq!(notices.len(), 2);
        assert_eq!(tray_causes(&notices), [pane_cause("b"), pane_cause("a")]);
    }

    #[test]
    fn blocking_again_after_clearing_shows_in_the_corner_again() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("a")]);
        notices.dismiss(&pane_cause("a"));
        let mut working = pane("a");
        working.state = State::Working;
        notices.sync_panes(&[working]);
        assert!(notices.is_empty());
        notices.sync_panes(&[pane("a")]);
        assert_eq!(corner_causes(&notices), [pane_cause("a")]);
    }

    #[test]
    fn a_new_notice_shows_and_a_danger_one_opens_expanded() {
        let mut notices = Notices::default();
        notices.post(restart("a"), said("restarted"));
        notices.post(Cause::Connection, danger("lost"));
        assert!(!notices.get(&restart("a")).unwrap().expanded);
        assert!(notices.get(&Cause::Connection).unwrap().expanded);
        assert!(notices.corner().all(|notice| notice.shown));
        assert_eq!(notices.len(), 2);
    }

    #[test]
    fn posting_a_cause_again_edits_it_in_place() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("attempt 1"));
        notices.post(restart("a"), said("restarted"));
        notices.post(Cause::Connection, danger("attempt 2"));
        notices.post(Cause::Connection, danger("attempt 3"));
        assert_eq!(notices.len(), 2, "never a duplicate");
        assert_eq!(notices.get(&Cause::Connection).unwrap().content.text, "attempt 3");
        // And it keeps its place: it was raised first.
        assert_eq!(tray_causes(&notices), [restart("a"), Cause::Connection]);
    }

    #[test]
    fn dismissing_leaves_the_tray_alone() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("lost"));
        notices.dismiss(&Cause::Connection);
        assert!(corner_causes(&notices).is_empty());
        assert_eq!(tray_causes(&notices), [Cause::Connection]);
        assert!(!notices.is_empty(), "so the bell stays");
    }

    #[test]
    fn an_update_never_reopens_a_dismissed_notice_or_closes_an_open_one() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("attempt 1"));
        notices.dismiss(&Cause::Connection);
        for attempt in 2..6 {
            notices.post(Cause::Connection, danger(&format!("attempt {attempt}")));
        }
        assert!(corner_causes(&notices).is_empty(), "still dismissed");
        assert_eq!(notices.get(&Cause::Connection).unwrap().content.text, "attempt 5", "but current");

        // The person's own choice of open or closed survives an update too.
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("a"));
        notices.toggle(&Cause::Connection);
        notices.post(Cause::Connection, danger("b"));
        assert!(!notices.get(&Cause::Connection).unwrap().expanded);
    }

    #[test]
    fn clearing_the_cause_removes_it_from_the_corner_and_the_tray_together() {
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("lost"));
        notices.post(restart("a"), said("restarted"));
        assert!(notices.clear(&Cause::Connection));
        assert_eq!(corner_causes(&notices), [restart("a")]);
        assert_eq!(tray_causes(&notices), [restart("a")]);
        assert!(!notices.clear(&Cause::Connection), "nothing left to clear");

        // Dismissed ones go as well.
        notices.dismiss(&restart("a"));
        assert!(notices.clear(&restart("a")));
        assert!(notices.is_empty());
    }

    #[test]
    fn a_cause_that_clears_and_comes_back_is_a_new_notice() {
        // A second disconnect after a reconnect: the first was cleared, so the
        // second is not an update to a dismissed notice but a new one.
        let mut notices = Notices::default();
        notices.post(Cause::Connection, danger("first"));
        notices.dismiss(&Cause::Connection);
        notices.clear(&Cause::Connection);
        notices.post(Cause::Connection, danger("second"));
        let notice = notices.get(&Cause::Connection).unwrap();
        assert!(notice.shown && notice.expanded);
    }

    #[test]
    fn a_new_restart_is_a_new_cause_and_leaves_the_old_one_alone() {
        let mut notices = Notices::default();
        notices.post(restart("one"), said("one"));
        notices.dismiss(&restart("one"));
        notices.post(restart("two"), said("two"));
        assert_eq!(corner_causes(&notices), [restart("two")]);
        assert_eq!(tray_causes(&notices), [restart("two"), restart("one")]);
    }

    #[test]
    fn restoring_brings_it_back_expanded_and_other_notices_alone() {
        let mut notices = Notices::default();
        notices.post(restart("a"), said("a"));
        notices.post(restart("b"), said("b"));
        notices.dismiss(&restart("a"));
        notices.dismiss(&restart("b"));
        notices.restore(&restart("a"));
        assert_eq!(corner_causes(&notices), [restart("a")]);
        assert!(notices.get(&restart("a")).unwrap().expanded);
        assert!(!notices.get(&restart("b")).unwrap().shown);
    }

    #[test]
    fn the_corner_is_oldest_first_so_the_newest_is_at_the_bottom() {
        let mut notices = Notices::default();
        notices.post(restart("a"), said("a"));
        notices.post(restart("b"), said("b"));
        notices.post(restart("c"), said("c"));
        assert_eq!(corner_causes(&notices), [restart("a"), restart("b"), restart("c")]);
        assert_eq!(tray_causes(&notices), [restart("c"), restart("b"), restart("a")]);
    }

    #[test]
    fn acting_on_a_cause_that_is_gone_does_nothing() {
        let mut notices = Notices::default();
        notices.dismiss(&Cause::Connection);
        notices.toggle(&Cause::Connection);
        notices.restore(&Cause::Connection);
        assert!(notices.is_empty());
    }

    #[test]
    fn the_connection_notice_names_the_host_and_the_real_attempt() {
        let lost = connection_lost("studio", true, 3, std::time::Duration::from_secs(2), "the control connection closed");
        assert_eq!(lost.kind, Kind::Danger);
        assert_eq!(lost.lead, "Connection lost.");
        assert_eq!(lost.text, "Reconnecting to studio\u{2026}");
        assert!(lost.detail.starts_with("Attempt 3; next try in 2s (the control connection closed)."), "{}", lost.detail);
        assert_eq!(lost.action, Some(("Retry now".to_owned(), Do::RetryNow)));
        let never = connection_lost("studio", false, 1, std::time::Duration::from_millis(500), "");
        assert_eq!(never.lead, "Can't reach the server.");
        assert!(never.detail.starts_with("Attempt 1; next try in 500ms."), "{}", never.detail);
    }
}
