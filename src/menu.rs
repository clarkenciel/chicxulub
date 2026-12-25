//! The right-click menu: the design system's ContextMenu.
//!
//! One look everywhere, and what it lists depends on what was clicked. The
//! menu is data ([`Menu`]: a target, a place, and rows) with two halves apart
//! from it: [`view`] draws it, and the app decides what a target offers and
//! what each key does while it is open.
//!
//! Every item is something the client already does, shown with the keys the
//! keymap has for it, so it matches the palette. A row for a thing that does
//! not exist yet is left out rather than drawn dead.

use crate::blockinfo::State;
use crate::components::{self, kbd, kbd_faded};
use crate::icons::{self, Glyph};
use crate::notices::Cause;
use crate::paths::Item as File;
use crate::theme::{self, BODY, Theme as Tokens, metrics, space};
use crate::touch::{self, Contact, Phase, Step};
use crate::ui::Message;
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use iced::mouse::{self, Cursor};
use iced::widget::{Space, button, column, container, mouse_area, row, stack};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Length, Padding, Point, Rectangle,
    Renderer, Size, Theme,
};
use std::time::Instant;

/// `.rt-menu`'s minimum width, padding included.
pub const MIN_WIDTH: f32 = 220.0;
/// `.rt-menu-item`'s height.
pub const ITEM_HEIGHT: f32 = 28.0;
/// The same while a finger is what is choosing.
pub const TOUCH_ITEM_HEIGHT: f32 = 40.0;
/// The gap after an item's label, before its chips.
const LABEL_MARGIN: f32 = space::S4;

/// What was clicked, which decides what the menu lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// The terminal area of a pane.
    Pane(String),
    /// A pane's header.
    PaneHeader(String),
    /// The kinds of block that can open a file, asked for from the menu of the
    /// pane the file was found in.
    OpenWith { block_id: String, item: File },
    /// A session's row in the sidebar, expanded or on the rail.
    Session(String),
    /// A window's row under its session, or its tab in the title bar.
    Window { session_id: String, window_id: String },
    /// The title bar's session picker (HorizontalTabs): every session, then
    /// New session.
    Picker,
    /// The title bar's "+N" button: the tabs of the shown session that did not
    /// fit, by window id, in their order.
    MoreTabs(Vec<String>),
    /// A notice, in the corner or the tray.
    Notice(Cause),
    /// A minimized floating layer's entry on the shelf under the panes, by
    /// layer id.
    Minimized(String),
    /// The shelf's "+N" button: the minimized layers that did not fit, by
    /// layer id, in their order.
    MoreMinimized(Vec<String>),
}

/// One item: a label, the keys it has, and what choosing it does.
#[derive(Debug, Clone)]
pub struct Item {
    pub label: String,
    /// The keys bound to it, as chips: one entry per key of the sequence.
    pub keys: Vec<String>,
    pub enabled: bool,
    /// The one destructive item, in `danger`.
    pub danger: bool,
    pub run: Message,
    /// A word after the label in `small` `muted`, such as a session's tab
    /// count in the picker.
    pub detail: Option<String>,
    /// A fixed 16px status slot at the end, holding this status or nothing.
    /// `None` leaves the slot out altogether.
    pub status: Option<Option<State>>,
    /// The label in bold, as the picker marks the current session.
    pub bold: bool,
    /// A glyph before the label, as New session has its +.
    pub glyph: Option<Glyph>,
    /// What a right-click on the row opens instead, as a session's row in the
    /// picker opens that session's own menu.
    pub context: Option<Target>,
}

impl Item {
    pub fn new(label: impl Into<String>, run: Message) -> Self {
        Self {
            label: label.into(),
            keys: Vec::new(),
            enabled: true,
            danger: false,
            run,
            detail: None,
            status: None,
            bold: false,
            glyph: None,
            context: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn status(mut self, status: Option<State>) -> Self {
        self.status = Some(status);
        self
    }

    pub fn bold(mut self, bold: bool) -> Self {
        self.bold = bold;
        self
    }

    pub fn glyph(mut self, glyph: Glyph) -> Self {
        self.glyph = Some(glyph);
        self
    }

    pub fn context(mut self, target: Target) -> Self {
        self.context = Some(target);
        self
    }

    pub fn keys(mut self, keys: Vec<String>) -> Self {
        self.keys = keys;
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

// A menu has a dozen rows, so the room a separator wastes doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Row {
    Item(Item),
    Separator,
}

/// An open menu.
#[derive(Debug, Clone)]
pub struct Menu {
    pub target: Target,
    /// Where it was asked for, in the window: the pointer, or the thing the
    /// keyboard opened it on. [`view`] puts a corner of the menu here.
    pub at: Point,
    pub rows: Vec<Row>,
    /// The row the keyboard is on. `None` until it first moves, so a menu
    /// opened by the pointer has no ring until a key is pressed.
    pub selected: Option<usize>,
    /// A line over the rows saying what they act on: for a link, where it
    /// really goes. Muted, wrapped to the menu's width, and not an item.
    pub caption: Option<String>,
    /// The card's narrowest, padding included: [`MIN_WIDTH`] unless a menu
    /// asks for more, as the session picker's does.
    pub min_width: f32,
}

impl Menu {
    /// Holds the card to at least this width.
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// Puts a line of muted text over the rows.
    pub fn caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// A menu of groups of items: a separator goes between groups that have
    /// something in them, and never at either end.
    pub fn new(target: Target, at: Point, groups: Vec<Vec<Item>>) -> Self {
        let mut rows = Vec::new();
        for group in groups.into_iter().filter(|group| !group.is_empty()) {
            if !rows.is_empty() {
                rows.push(Row::Separator);
            }
            rows.extend(group.into_iter().map(Row::Item));
        }
        Self { target, at, rows, selected: None, caption: None, min_width: MIN_WIDTH }
    }

    pub fn is_empty(&self) -> bool {
        !self.rows.iter().any(|row| matches!(row, Row::Item(_)))
    }

    /// The item at a row, if that row is an item.
    pub fn item(&self, index: usize) -> Option<&Item> {
        match self.rows.get(index)? {
            Row::Item(item) => Some(item),
            Row::Separator => None,
        }
    }

    /// The items that can be chosen, as row indexes.
    fn choosable(&self) -> Vec<usize> {
        (0..self.rows.len()).filter(|&at| self.item(at).is_some_and(|item| item.enabled)).collect()
    }

    /// Moves the keyboard by one item, past separators and disabled items.
    /// From nothing, down goes to the first and up to the last. It wraps.
    pub fn step(&mut self, down: bool) {
        let choosable = self.choosable();
        if choosable.is_empty() {
            return;
        }
        let at = self.selected.and_then(|row| choosable.iter().position(|&held| held == row));
        let next = match (at, down) {
            (None, true) => 0,
            (None, false) => choosable.len() - 1,
            (Some(at), true) => (at + 1) % choosable.len(),
            (Some(at), false) => (at + choosable.len() - 1) % choosable.len(),
        };
        self.selected = Some(choosable[next]);
    }

    /// Selects the first item whose label starts with this letter.
    pub fn jump(&mut self, letter: &str) {
        let letter = letter.to_lowercase();
        if letter.is_empty() {
            return;
        }
        let found = self.choosable().into_iter().find(|&at| {
            self.item(at).is_some_and(|item| item.label.to_lowercase().starts_with(&letter))
        });
        if found.is_some() {
            self.selected = found;
        }
    }

    /// The item the keyboard is on, if it can be run.
    pub fn selected_item(&self) -> Option<&Item> {
        self.item(self.selected?).filter(|item| item.enabled)
    }
}

/// What the menu and the things that open it say to the app.
#[derive(Debug, Clone)]
pub enum Msg {
    /// A right-click on something, at the pointer.
    Open { target: Target, at: Point },
    /// Run the item at this row.
    Run(usize),
    /// A click outside, or Escape.
    Close,
    /// A press on the menu that no item took, which must not count as one
    /// outside it.
    Keep,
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

fn fade(color: Color) -> Color {
    Color { a: color.a * metrics::OPACITY_DISABLED, ..color }
}

/// `.rt-menu-sep`: 1px of `line`, 4px above and below and 8px in from each
/// side.
fn separator<'a>() -> Element<'a, Message> {
    container(components::rule())
        .padding(Padding { top: space::S1, right: space::S2, bottom: space::S1, left: space::S2 })
        .width(Length::Fill)
        .into()
}

/// What is inside an item: the label, which fills when `fill` (with a 16px
/// margin after it, and never wrapping), then its key chips.
fn content<'a>(item: &Item, ink: Color, fill: bool) -> iced::widget::Row<'a, Message> {
    let tokens = tokens();
    let style = if item.bold {
        theme::TextStyle { font: iced::Font { weight: iced::font::Weight::Bold, ..BODY.font }, ..BODY }
    } else {
        BODY
    };
    // A row with more after its label keeps the picker's narrower margin.
    let margin = if item.detail.is_some() || item.status.is_some() { space::S2 } else { LABEL_MARGIN };
    let label = container(
        components::styled(item.label.clone(), style, ink).wrapping(iced::widget::text::Wrapping::None),
    )
    .width(if fill { Length::Fill } else { Length::Shrink })
    .padding(Padding { right: margin, ..Padding::ZERO })
    .clip(fill);
    let mut line = row![].spacing(space::S1).align_y(Alignment::Center);
    if let Some(glyph) = item.glyph {
        line = line.push(icons::glyph(glyph, icons::GRID, ink));
    }
    line = line.push(label);
    if let Some(detail) = &item.detail {
        line = line.push(
            container(components::styled(detail.clone(), theme::SMALL, rgb(tokens.muted)))
                .padding(Padding { right: space::S1, ..Padding::ZERO }),
        );
    }
    if let Some(state) = item.status {
        let icon = state.and_then(|state| icons::status_badge::<Message>(state, &tokens));
        line = line.push(container(icon.unwrap_or_else(|| Space::new().into())).width(16.0).height(16.0));
    }
    for key in &item.keys {
        line = line.push(if item.enabled {
            kbd(key.clone())
        } else {
            kbd_faded(key.clone(), metrics::OPACITY_DISABLED)
        });
    }
    line
}

/// An item's width and nothing else: its content at its natural size, reported
/// as a box with no height and drawn as nothing. The rows that really draw
/// fill the width of the menu, and iced gives a filling child of a column the
/// width of its widest child that does not; these are those children, one for
/// each item, so the menu is as wide as its widest item.
///
/// (It is not a box told to be 0 tall: a column does not lay out a child that is
/// 0 in either direction, which is why this reports its size another way.)
fn ruler<'a>(item: &Item) -> Element<'a, Message> {
    let line = container(content(item, Color::TRANSPARENT, false)).padding(Padding::from([0.0, space::S2]));
    Element::new(Ruler { inner: line.into() })
}

struct Ruler<'a> {
    inner: Element<'a, Message>,
}

impl<'a> iced::advanced::Widget<Message, Theme, Renderer> for Ruler<'a> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        // Not `Fixed(0)`: a column leaves out a child it takes for void.
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let natural = self.inner.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, limits.max()),
        );
        layout::Node::new(Size::new(natural.size().width, 0.0))
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: Cursor,
        _viewport: &Rectangle,
    ) {
    }
}

/// `.rt-menu-item`.
fn item_view<'a>(at: usize, item: &Item, selected: bool, touch: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let enabled = item.enabled;
    let ink = rgb(if item.danger { tokens.danger } else { tokens.fg });
    let ink = if enabled { ink } else { fade(ink) };

    let line = content(item, ink, true).height(Length::Fill);

    let row = button(line)
        .width(Length::Fill)
        .height(Length::Fixed(if touch { TOUCH_ITEM_HEIGHT } else { ITEM_HEIGHT }))
        .padding(Padding::from([0.0, space::S2]))
        .on_press_maybe(enabled.then(|| Message::Menu(Msg::Run(at))))
        .style(move |_, status| {
            let hovered = enabled && matches!(status, button::Status::Hovered | button::Status::Pressed);
            let lit = hovered || (selected && enabled);
            button::Style {
                background: lit.then(|| Background::Color(rgb(tokens.raised))),
                text_color: ink,
                // The inset ring is a border drawn inside the box.
                border: Border {
                    color: rgb(tokens.fg),
                    width: if selected && enabled { 1.0 } else { 0.0 },
                    radius: metrics::RADIUS_POP.into(),
                },
                ..button::Style::default()
            }
        });
    // A row that stands for something with a menu of its own opens that menu
    // on a right-click, in place of this one.
    match &item.context {
        Some(target) => context(row, target.clone()),
        None => row.into(),
    }
}

/// The menu itself, with nothing round it: `.rt-menu`.
pub fn card<'a>(menu: &Menu, touch: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let mut rows = column![
        // Holds the box to its minimum: the padding takes 4 off each side.
        Space::new().width(Length::Fixed(menu.min_width - 2.0 * space::S1))
    ];
    if let Some(caption) = &menu.caption {
        // Wraps at the card's width, which the items alone decide: the
        // caption is no part of how wide the card is, so a long target
        // wraps rather than stretches it.
        rows = rows.push(
            container(
                components::muted(caption.clone())
                    .wrapping(iced::widget::text::Wrapping::Glyph)
                    .width(Length::Fill),
            )
                .padding(Padding { top: space::S1, right: space::S2, bottom: space::S1, left: space::S2 })
                .width(Length::Fill),
        );
        rows = rows.push(separator());
    }
    for (at, row) in menu.rows.iter().enumerate() {
        rows = rows.push(match row {
            Row::Item(item) => item_view(at, item, menu.selected == Some(at), touch),
            Row::Separator => separator(),
        });
    }
    // After the rows, so that they move none of them.
    for row in &menu.rows {
        if let Row::Item(item) = row {
            rows = rows.push(ruler(item));
        }
    }
    // A column that holds a filling child is taken to fill, whatever it is
    // told; it is told to shrink.
    container(rows.width(Length::Shrink))
        .padding(space::S1)
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.bg))),
            text_color: Some(rgb(tokens.fg)),
            // No border: the hard shadow is what lifts it.
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            shadow: tokens.accent_shadow.to_iced(),
            ..container::Style::default()
        })
        .into()
}

/// The menu over the window: a scrim that closes it, and the card where it
/// was asked for, flipped to stay inside. `touch` gives it rows for a finger.
pub fn view<'a>(menu: &Menu, touch: bool) -> Element<'a, Message> {
    let card = mouse_area(card(menu, touch))
        .on_press(Message::Menu(Msg::Keep))
        .on_right_press(Message::Menu(Msg::Keep));
    let scrim = mouse_area(Space::new().width(Length::Fill).height(Length::Fill))
        .on_press(Message::Menu(Msg::Close))
        .on_right_press(Message::Menu(Msg::Close));
    stack![scrim, Element::new(Anchored { child: card.into(), at: menu.at })].into()
}

// ---------------------------------------------------------------------------
// Placing it
// ---------------------------------------------------------------------------

/// Where a box of `size` goes when asked for at `at`, in a window of
/// `window`: with its top-left corner at the point, unless that would leave it
/// past the right or bottom edge, in which case the box flips, so that the
/// point is its right or its bottom edge. `reach` is how far the shadow
/// extends beyond the box, which has to be inside as well.
pub fn place(at: Point, size: Size, window: Size, reach: f32) -> Point {
    let flip = |at: f32, extent: f32, room: f32| {
        let end = at + extent + reach;
        let start = if end > room { at - extent } else { at };
        // Too big for either side: keep it as far in as it can be.
        start.min(room - extent - reach).max(0.0)
    };
    Point::new(flip(at.x, size.width, window.width), flip(at.y, size.height, window.height))
}

/// Lays its child out where [`place`] says, and fills the window so that the
/// window's size is known.
struct Anchored<'a> {
    child: Element<'a, Message>,
    at: Point,
}

impl<'a> iced::advanced::Widget<Message, Theme, Renderer> for Anchored<'a> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.child)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.child));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let window = limits.max();
        let child = self.child.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, window),
        );
        let [dx, dy] = tokens().accent_shadow.offset;
        let at = place(self.at, child.size(), window, dx.max(dy));
        layout::Node::with_children(window, vec![child.move_to(at)])
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        if let Some(child) = layout.children().next() {
            self.child.as_widget_mut().operate(&mut tree.children[0], child, renderer, operation);
        }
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
        if let Some(child) = layout.children().next() {
            self.child.as_widget_mut().update(
                &mut tree.children[0],
                event,
                child,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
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
        layout
            .children()
            .next()
            .map(|child| {
                self.child.as_widget().mouse_interaction(&tree.children[0], child, cursor, viewport, renderer)
            })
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
        if let Some(child) = layout.children().next() {
            self.child.as_widget().draw(&tree.children[0], renderer, theme, style, child, cursor, viewport);
        }
    }
}

// ---------------------------------------------------------------------------
// Asking for it
// ---------------------------------------------------------------------------

/// Passes a child through unchanged and, on a right-click over it that
/// nothing inside took, asks for the menu of `target` at the pointer. So does
/// a finger that rests on it and is let go.
///
/// Whatever is inside gets the click first, so the innermost thing with a menu
/// of its own wins: a pane's header over the pane that holds it.
struct Contextual<'a> {
    inner: Element<'a, Message>,
    target: Target,
    hold: Hold,
}

/// What a finger's hold does here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// Shows the ring, and opens the menu when let go.
    Ring,
    /// Opens the menu when let go. What is held shows it by lifting, because
    /// it can also be dragged, and whatever drags it draws that.
    Lifts,
    /// Nothing here: the terminal grid answers fingers itself.
    Ignored,
}

/// Wraps `inner` so that a right-click on it opens the menu of `target`.
pub fn context<'a>(inner: impl Into<Element<'a, Message>>, target: Target) -> Element<'a, Message> {
    let hold = if matches!(target, Target::Pane(_)) { Hold::Ignored } else { Hold::Ring };
    Element::new(Contextual { inner: inner.into(), target, hold })
}

/// The same for a pane's body where there is no grid to answer a finger.
pub fn context_of_gridless<'a>(inner: impl Into<Element<'a, Message>>, block_id: &str) -> Element<'a, Message> {
    let target = Target::Pane(block_id.to_owned());
    Element::new(Contextual { inner: inner.into(), target, hold: Hold::Ring })
}

/// The same for something that is dragged once held: a pane's header, or a tab.
/// Its [`Hold`] draws no ring.
pub fn context_of_draggable<'a>(inner: impl Into<Element<'a, Message>>, target: Target) -> Element<'a, Message> {
    Element::new(Contextual { inner: inner.into(), target, hold: Hold::Lifts })
}

impl<'a> iced::advanced::Widget<Message, Theme, Renderer> for Contextual<'a> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<Option<Contact>>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(None::<Contact>)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.inner.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.inner.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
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
        let contact = tree.state.downcast_mut::<Option<Contact>>();
        let mut let_go = None;
        if let Some(finger) = contact {
            match finger.follow(event, Instant::now()) {
                Step::None => {}
                Step::Held => shell.request_redraw(),
                Step::Lifted(phase) => {
                    let_go = (phase == Phase::Held).then_some(*finger);
                    *contact = None;
                    shell.request_redraw();
                }
                Step::Slid { .. } | Step::Lost => {
                    *contact = None;
                    shell.request_redraw();
                }
            }
        } else if self.hold != Hold::Ignored
            && let Some((finger, at)) = touch::pressed_in(event, cursor, layout.bounds())
        {
            let finger = Contact::new(finger, at, Instant::now());
            shell.request_redraw_at(finger.holds_at());
            *contact = Some(finger);
        }
        // What was held is not also pressed: a button inside is told that the
        // finger went, not that it lifted.
        let gone = let_go.map(|finger| finger.lost());
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            gone.as_ref().unwrap_or(event),
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if let Some(finger) = let_go {
            shell.publish(Message::Menu(Msg::Open { target: self.target.clone(), at: finger.at }));
            shell.capture_event();
        }
        if shell.is_event_captured() {
            return;
        }
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) = event
            && let Some(at) = cursor.position_over(layout.bounds())
        {
            shell.publish(Message::Menu(Msg::Open { target: self.target.clone(), at }));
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
        self.inner.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        self.inner.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        if self.hold == Hold::Ring
            && let Some(finger) = tree.state.downcast_ref::<Option<Contact>>()
            && finger.is_held()
        {
            touch::draw_ring(renderer, *viewport, finger.at);
        }
    }
}

/// Wraps a button so that a click or a tap on it opens the menu of `target`
/// under it, left edges aligned. The button has no way to say where it is.
pub fn opener<'a>(inner: impl Into<Element<'a, Message>>, target: Target) -> Element<'a, Message> {
    Element::new(Opener { inner: inner.into(), target })
}

struct Opener<'a> {
    inner: Element<'a, Message>,
    target: Target,
}

impl<'a> iced::advanced::Widget<Message, Theme, Renderer> for Opener<'a> {
    /// Whether it is pressed.
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<bool>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.inner.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.inner.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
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
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let bounds = layout.bounds();
        let pressed = tree.state.downcast_mut::<bool>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
            | Event::Touch(iced::touch::Event::FingerPressed { .. }) => *pressed = cursor.is_over(bounds),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            | Event::Touch(iced::touch::Event::FingerLifted { .. }) => {
                if std::mem::take(pressed) && cursor.is_over(bounds) {
                    let at = Point::new(bounds.x, bounds.y + bounds.height);
                    shell.publish(Message::Menu(Msg::Open { target: self.target.clone(), at }));
                    shell.capture_event();
                }
            }
            Event::Touch(iced::touch::Event::FingerLost { .. }) => *pressed = false,
            _ => {}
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
        self.inner.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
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
        self.inner.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(labels: &[&str]) -> Menu {
        Menu::new(
            Target::Session("s".into()),
            Point::ORIGIN,
            vec![labels.iter().map(|label| Item::new(*label, Message::Menu(Msg::Close))).collect()],
        )
    }

    #[test]
    fn separators_go_between_groups_and_never_at_the_ends() {
        let one = Item::new("One", Message::Menu(Msg::Close));
        let menu = Menu::new(
            Target::Session("s".into()),
            Point::ORIGIN,
            vec![vec![], vec![one.clone()], vec![], vec![one.clone(), one]],
        );
        let shape: Vec<bool> = menu.rows.iter().map(|row| matches!(row, Row::Separator)).collect();
        assert_eq!(shape, [false, true, false, false]);
    }

    #[test]
    fn the_keyboard_skips_separators_and_disabled_items_and_wraps() {
        let item = |label: &str| Item::new(label, Message::Menu(Msg::Close));
        let mut menu = Menu::new(
            Target::Session("s".into()),
            Point::ORIGIN,
            vec![vec![item("A"), item("B").disabled()], vec![item("C")]],
        );
        menu.step(true);
        assert_eq!(menu.selected, Some(0));
        menu.step(true);
        assert_eq!(menu.selected, Some(3), "past the disabled one and the separator");
        menu.step(true);
        assert_eq!(menu.selected, Some(0), "wraps");
        menu.step(false);
        assert_eq!(menu.selected, Some(3));
    }

    #[test]
    fn up_from_nothing_is_the_last_item() {
        let mut menu = menu(&["A", "B", "C"]);
        menu.step(false);
        assert_eq!(menu.selected, Some(2));
    }

    #[test]
    fn a_letter_selects_the_first_item_that_starts_with_it() {
        let mut menu = menu(&["Split right", "Split down", "Zoom pane"]);
        menu.jump("s");
        assert_eq!(menu.selected, Some(0));
        menu.jump("Z");
        assert_eq!(menu.selected, Some(2));
        menu.jump("q");
        assert_eq!(menu.selected, Some(2), "no match leaves it where it was");
    }

    #[test]
    fn a_box_that_fits_goes_where_it_was_asked_for() {
        let at = place(Point::new(100.0, 50.0), Size::new(220.0, 100.0), Size::new(800.0, 600.0), 4.0);
        assert_eq!(at, Point::new(100.0, 50.0));
    }

    #[test]
    fn a_box_that_would_overflow_flips_about_the_point() {
        let size = Size::new(220.0, 100.0);
        let window = Size::new(800.0, 600.0);
        let right = place(Point::new(700.0, 50.0), size, window, 4.0);
        assert_eq!(right, Point::new(480.0, 50.0), "its right edge is at the pointer");
        let bottom = place(Point::new(100.0, 560.0), size, window, 4.0);
        assert_eq!(bottom, Point::new(100.0, 460.0), "its bottom edge is at the pointer");
        let corner = place(Point::new(790.0, 590.0), size, window, 4.0);
        assert_eq!(corner, Point::new(570.0, 490.0));
    }

    #[test]
    fn a_box_that_fits_neither_way_is_held_inside() {
        let at = place(Point::new(50.0, 50.0), Size::new(220.0, 700.0), Size::new(800.0, 600.0), 4.0);
        assert_eq!(at.y, 0.0);
    }
}


