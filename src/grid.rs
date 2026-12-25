//! One block's terminal grid: the widget that draws it, and what a cell is.
//!
//! This is a `Widget` rather than a `Canvas` because a grid has to **clip**.
//! Smooth scrolling moves a grid by a fraction of a row, so the row above the
//! view and the row at the bottom are each cut by the pane's edge, and in iced
//! 0.14 `canvas::Frame::with_clip` clips nothing: tiny-skia throws the drafted
//! frame's clip bounds away when it pastes, and wgpu keeps them only for
//! meshes, in untranslated coordinates. The renderer's own
//! `with_layer` does clip, text included, and only a widget can reach it.

use crate::terminal::{Cell, Link, MARK_CURRENT, MARK_MATCH, Rgb, Screen, SelectKind};
use crate::menu;
use crate::paths;
use crate::pictures::{CellRect, Picture};
use crate::theme::{self, TERMINAL, metrics};
use crate::proto::{Buttons, Mouse, MouseAction, MouseButton};
use crate::touch::{self, Contact, Flick, Phase, Step};
use crate::ui::Message;
use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::image::{self, Renderer as _};
use iced::advanced::renderer::Renderer as _;
use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use iced::keyboard;
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{Frame, Text};
use iced::{Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector};
use rio_vt::ansi::CursorShape;
use rio_vt::ansi::graphics::KITTY_PLACEHOLDER;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Hack's advance, from its own `hmtx` table: 1233 units of a 2048-unit em.
/// Only the fallback, for when the font cannot be measured.
const HACK_ADVANCE_EM: f32 = 1233.0 / 2048.0;

/// The width of one glyph of the terminal font at the terminal size, in
/// logical pixels, as the renderer's own text shaper reports it.
///
/// Measured once, from ten glyphs rather than one so a rounding in the
/// shaper's bounds is spread thin. If the font is missing or the answer is
/// absurd, Hack's published advance stands in.
fn font_advance() -> f32 {
    static ADVANCE: OnceLock<f32> = OnceLock::new();
    *ADVANCE.get_or_init(|| {
        use iced::advanced::text::{
            Alignment, LineHeight, Paragraph as _, Shaping, Text as Measured, Wrapping,
        };
        const GLYPHS: usize = 10;
        let paragraph = iced::advanced::graphics::text::Paragraph::with_text(Measured {
            content: "M".repeat(GLYPHS).as_str(),
            bounds: Size::new(f32::INFINITY, f32::INFINITY),
            size: Pixels(TERMINAL.size),
            line_height: LineHeight::Absolute(Pixels(TERMINAL.line_height)),
            font: TERMINAL.font,
            align_x: Alignment::Default,
            align_y: iced::alignment::Vertical::Top,
            shaping: Shaping::Basic,
            wrapping: Wrapping::None,
        });
        let measured = paragraph.min_bounds().width / GLYPHS as f32;
        let expected = HACK_ADVANCE_EM * TERMINAL.size;
        // Anything far from Hack's own advance is a different font standing
        // in for it, and a grid laid out on that would drift from the glyphs.
        if measured.is_finite() && (measured - expected).abs() < expected * 0.1 {
            measured
        } else {
            expected
        }
    })
}

/// One cell in logical pixels at a window scale factor.
///
/// The height is `TERMINAL`'s 16px, and both sides are rounded to whole
/// *device* pixels, so a fractional scale (125%, 150%) never puts a row or a
/// column between two pixels and blurs the text.
pub fn cell_size_at(scale: f32) -> (f32, f32) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let snap = |logical: f32| (logical * scale).round().max(1.0) / scale;
    (snap(font_advance()), snap(TERMINAL.line_height))
}

/// What the pointer did to a block's selection.
///
/// Cells are in view coordinates: `row` is `-1` for the row above the view,
/// and `right` is which half of the cell the pointer was in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SelectOp {
    /// A press: a drag, a double click or a triple click begins.
    Start { kind: SelectKind, col: usize, row: i32, right: bool },
    /// A Shift-press: the selection there is, taken on to this cell.
    Extend { col: usize, row: i32, right: bool },
    /// The pointer moved with the button down. `overshoot` is how many rows it
    /// is past the top (positive) or bottom (negative) of the pane, which is
    /// how fast the view should scroll to follow it.
    Drag { col: usize, row: i32, right: bool, overshoot: i32 },
    /// The button came up.
    End,
}

/// Two presses this close together, on the same cell, are one multi-click.
const MULTI_CLICK: Duration = Duration::from_millis(400);

/// What the widget remembers between events: the modifiers last seen, whether
/// a drag is under way, and the last press, to count clicks.
#[derive(Default)]
struct State {
    modifiers: keyboard::Modifiers,
    dragging: bool,
    last_press: Option<(Instant, usize, i32, u8)>,
    /// The buttons pressed over this grid and sent on to its program, still
    /// held. While any is, the program has the pointer wherever it goes,
    /// until the last comes up.
    reporting: Buttons,
    /// The cell of the last move sent to the program, so a move within one
    /// cell is not sent again.
    reported_cell: Option<(u32, u32)>,
    lift: Option<Lift>,
    /// The finger on this grid, if one is.
    contact: Option<Contact>,
    /// How fast that finger is sliding, and then the scroll it left going.
    flick: Option<Flick>,
}

/// Draws one block's grid, and turns a click or the wheel over it into
/// messages for its block.
pub(crate) struct GridBody<'a> {
    pub block_id: String,
    pub screen: Option<&'a Screen>,
    /// A screen the grid owns, drawn when `screen` is `None`: the popup's
    /// preview, which is cut from a block's screen as it is drawn.
    pub owned: Option<Screen>,
    /// The sub-row part of the block's scroll, in pixels.
    pub offset: f32,
    pub cell: (f32, f32),
    /// Whether the block already has focus, so a click need not say so again.
    pub focused: bool,
    /// Draw the first link on screen as hovered, with no pointer over it, for
    /// `--open link:hover`: a screenshot has to see the state, and no input
    /// may be injected into the desktop to make it.
    pub staged_hover: bool,
    /// Draw only: no click, wheel or key reaches the block, nor a selection
    /// starts. The popup's preview.
    pub read_only: bool,
    /// Whether the block says things can be dragged out of it.
    pub drags: bool,
    /// The last try at a drag that a block had nothing for, by the number it
    /// was asked with.
    pub nothing_lifted: Option<u64>,
}

/// A press on a block that things can be dragged out of, held back until it is
/// known to be a click or a drag: a program sent the press would act on it.
#[derive(Debug, Clone, Copy)]
struct Lift {
    from: Point,
    /// The number the block was asked with, once the pointer had moved.
    asked: Option<u64>,
}

/// How far the pointer goes with the button held before it is a drag.
const DRAG_STARTS: f32 = 4.0;

/// The next number to ask a block with. One count for the whole client, so an
/// answer is never taken for another pane's.
static LIFTS: AtomicU64 = AtomicU64::new(0);

impl<'a> From<GridBody<'a>> for Element<'a, Message> {
    fn from(grid: GridBody<'a>) -> Self {
        Element::new(grid)
    }
}

impl Widget<Message, Theme, Renderer> for GridBody<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(screen) = self.screen.or(self.owned.as_ref()) else { return };
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let offset = self.offset.clamp(0.0, self.cell.1);
        // Worked out from the pointer as it is now rather than kept from the
        // last move, so a wheel turn under a still pointer, or output that
        // scrolls a link away, is right on the very next frame.
        let hovered = self.hovered_link(cursor, bounds).map_or(0, |(number, _)| number);
        // Two layers, because within one the renderer always puts text over
        // pictures and pictures over shapes: a picture meant to cover the
        // text needs a layer of its own.
        let (over, under): (Vec<_>, Vec<_>) =
            screen.pictures.iter().partition(|picture| picture.z >= 0);
        renderer.with_layer(bounds, |renderer| {
            draw_in(renderer, bounds, |frame| {
                draw_screen(frame, screen, self.cell, bounds.width, bounds.height, offset, hovered);
            });
            for picture in under {
                draw_picture(renderer, picture, self.cell, bounds, offset);
            }
        });
        if !over.is_empty() {
            renderer.with_layer(bounds, |renderer| {
                for picture in over {
                    draw_picture(renderer, picture, self.cell, bounds, offset);
                }
            });
        }
        if let Some(contact) = &tree.state.downcast_ref::<State>().contact
            && contact.is_held()
        {
            touch::draw_ring(renderer, *viewport, contact.at);
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        if self.read_only {
            return;
        }
        let state = tree.state.downcast_mut::<State>();
        // The pointer events carry no modifiers, so they are kept from the
        // keyboard's, which every widget is sent whatever the pointer is over.
        if let Event::Keyboard(
            keyboard::Event::ModifiersChanged(modifiers)
            | keyboard::Event::KeyPressed { modifiers, .. }
            | keyboard::Event::KeyReleased { modifiers, .. },
        ) = event
        {
            state.modifiers = *modifiers;
        }

        let bounds = layout.bounds();
        if self.touched(state, event, cursor, bounds, shell) {
            shell.capture_event();
            return;
        }
        // A press that may be the start of a drag is followed wherever the
        // pointer goes. Once it is known not to be one, it is made after all,
        // where it was, and the event goes on below as for any press.
        if let Some(lift) = &mut state.lift
            && state.contact.is_none()
        {
            let nothing = lift.asked.is_some() && lift.asked == self.nothing_lifted;
            match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) if !nothing => {
                    if lift.asked.is_some() {
                        shell.publish(Message::LiftMoved(*position));
                    } else if position.distance(lift.from) >= DRAG_STARTS {
                        *lift = self.ask_for_lift(lift.from, *position, bounds, shell);
                    }
                    shell.capture_event();
                    return;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if !nothing && lift.asked.is_some() => {
                    state.lift = None;
                    shell.publish(Message::LiftDropped);
                    shell.capture_event();
                    return;
                }
                Event::Mouse(
                    mouse::Event::CursorMoved { .. } | mouse::Event::ButtonReleased(mouse::Button::Left),
                ) => {
                    let from = lift.from;
                    state.lift = None;
                    self.press_left(state, from, bounds, shell);
                }
                _ => {}
            }
        }

        // A button the program was sent goes on being the program's past the
        // pane's edge: its moves and its release go to the program, wherever
        // the pointer is, until the last held button comes up.
        if state.reporting.any() {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    self.report_motion(state, *position, bounds, shell);
                    shell.capture_event();
                    return;
                }
                Event::Mouse(mouse::Event::ButtonReleased(button)) => {
                    if let Some(button) = reported_button(*button)
                        && state.reporting.held(button)
                    {
                        state.reporting.set(button, false);
                        let position = cursor.position().unwrap_or(Point::new(bounds.x, bounds.y));
                        let cell = self.report_cell(position, bounds);
                        state.reported_cell = Some(cell);
                        self.report(shell, MouseAction::Release, Some(button), state.reporting, cell);
                        shell.capture_event();
                        return;
                    }
                }
                _ => {}
            }
        }

        // A drag goes on past the pane's edge: the pointer is followed
        // wherever it is, until the button comes up.
        if state.dragging {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    let (col, row, right, overshoot) = self.locate(*position, bounds);
                    shell.publish(Message::Select {
                        block_id: self.block_id.clone(),
                        op: SelectOp::Drag { col, row, right, overshoot },
                    });
                    shell.capture_event();
                    return;
                }
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                    state.dragging = false;
                    shell.publish(Message::Select {
                        block_id: self.block_id.clone(),
                        op: SelectOp::End,
                    });
                    shell.capture_event();
                    return;
                }
                _ => {}
            }
        }

        if !cursor.is_over(bounds) {
            return;
        }
        match event {
            // A right-click says which link, if any, is under it, ahead of
            // the pane's menu being asked for, so the menu can offer it. The
            // press goes on to that menu: this does not take it.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => {
                if let Some(position) = cursor.position() {
                    self.say_what_is_under(position, bounds, shell);
                }
            }
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                self.focus(shell);
                // A program that asked for the mouse has it, the click that
                // focused the pane included, as tmux and WezTerm do; Shift
                // takes it back for a selection of ours.
                if self.screen.is_none() {
                    return;
                }
                let Some(position) = cursor.position() else { return };
                if self.drags && !state.modifiers.shift() {
                    state.lift = Some(Lift { from: position, asked: None });
                    shell.capture_event();
                    return;
                }
                self.press_left(state, position, bounds, shell);
            }
            // The wheel goes to the pane under the pointer, focused or not,
            // the way every other terminal does it.
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                let cell = cursor
                    .position()
                    .map_or((0, 0), |position| self.report_cell(position, bounds));
                shell.publish(Message::Wheel {
                    block_id: self.block_id.clone(),
                    delta: *delta,
                    cell,
                    shift: state.modifiers.shift(),
                });
                shell.capture_event();
            }
            // The middle button is the program's when it has the mouse; this
            // client does nothing with it otherwise. The right button stays
            // the pane's menu either way, which is the only way to that menu.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Middle))
                if self.program_has_mouse(state) =>
            {
                if let Some(position) = cursor.position() {
                    self.report_press(state, position, bounds, MouseButton::Middle, shell);
                }
            }
            // A move with nothing held, for a program that wants every move
            // (mode 1003). One that wants only presses and drags is not sent
            // them at all.
            Event::Mouse(mouse::Event::CursorMoved { position })
                if self.program_has_mouse(state)
                    && self.screen.is_some_and(|screen| screen.mouse_motion) =>
            {
                self.report_motion(state, *position, bounds, shell);
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if !cursor.is_over(layout.bounds()) {
            return mouse::Interaction::None;
        }
        // A link is under the pointer: the hand. Clicking it does nothing,
        // since opening is the menu's and the person's to ask for.
        if self.hovered_link(cursor, layout.bounds()).is_some() {
            return mouse::Interaction::Pointer;
        }
        let state = tree.state.downcast_ref::<State>();
        let program_has_it = self.screen.is_some_and(|screen| screen.mouse_reporting)
            && !state.modifiers.shift();
        if program_has_it {
            mouse::Interaction::Idle
        } else {
            mouse::Interaction::Text
        }
    }
}

impl GridBody<'_> {
    /// Whether the pointer is the program's: it asked for mouse reports, and
    /// Shift is not held to take the pointer back for a selection.
    fn program_has_mouse(&self, state: &State) -> bool {
        self.screen.is_some_and(|screen| screen.mouse_reporting) && !state.modifiers.shift()
    }

    /// The left button going down at a place in the grid: the program's, or the
    /// start of a selection.
    fn press_left(&self, state: &mut State, position: Point, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        if self.program_has_mouse(state) {
            self.report_press(state, position, bounds, MouseButton::Left, shell);
            return;
        }
        let (col, row, right, _) = self.locate(position, bounds);

        let now = Instant::now();
        let count = match state.last_press {
            Some((at, last_col, last_row, count))
                if now.duration_since(at) < MULTI_CLICK
                    && (last_col, last_row) == (col, row) =>
            {
                count % 3 + 1
            }
            _ => 1,
        };
        state.last_press = Some((now, col, row, count));

        let op = match count {
            1 if state.modifiers.shift() => SelectOp::Extend { col, row, right },
            1 => SelectOp::Start { kind: SelectKind::Simple, col, row, right },
            2 => SelectOp::Start { kind: SelectKind::Word, col, row, right },
            _ => SelectOp::Start { kind: SelectKind::Line, col, row, right },
        };
        state.dragging = true;
        shell.publish(Message::Select { block_id: self.block_id.clone(), op });
        shell.capture_event();
    }

    /// The cell a pointer position is over, as the program counts cells: from
    /// 0 at the top-left of the screen, clamped to it.
    fn report_cell(&self, position: Point, bounds: Rectangle) -> (u32, u32) {
        let (col, row, _, _) = self.locate(position, bounds);
        (col as u32, row.max(0) as u32)
    }

    fn report(
        &self,
        shell: &mut Shell<'_, Message>,
        action: MouseAction,
        button: Option<MouseButton>,
        buttons: Buttons,
        (x, y): (u32, u32),
    ) {
        shell.publish(Message::Mouse {
            block_id: self.block_id.clone(),
            mouse: Mouse { action, button, buttons, x, y },
        });
    }

    /// Clicking or tapping a pane focuses it, which the server then tells
    /// every client.
    fn focus(&self, shell: &mut Shell<'_, Message>) {
        if !self.focused {
            shell.publish(Message::FocusBlock(self.block_id.clone()));
            shell.capture_event();
        }
    }

    /// The left button, or a finger's tap, came up at `position`.
    fn release(&self, state: &mut State, position: Point, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        if state.reporting.held(MouseButton::Left) {
            state.reporting.set(MouseButton::Left, false);
            let cell = self.report_cell(position, bounds);
            state.reported_cell = Some(cell);
            self.report(shell, MouseAction::Release, Some(MouseButton::Left), state.reporting, cell);
        }
        if state.dragging {
            state.dragging = false;
            self.select(SelectOp::End, shell);
        }
    }

    fn select(&self, op: SelectOp, shell: &mut Shell<'_, Message>) {
        shell.publish(Message::Select { block_id: self.block_id.clone(), op });
    }

    /// A finger, and the scroll one left going. Whether the event was theirs.
    ///
    /// A slide scrolls, by the wheel's own path, so a program that takes the
    /// wheel is sent notches of it. A hold and then a slide selects, a hold let
    /// go opens the pane's menu, and a tap is a click.
    fn touched(
        &self,
        state: &mut State,
        event: &Event,
        cursor: Cursor,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event
            && state.contact.is_none()
            && let Some(flick) = &mut state.flick
        {
            match flick.step(*now) {
                Some(by) => {
                    if by != 0.0 {
                        self.scroll(state.modifiers, by, bounds.center(), bounds, shell);
                    }
                    shell.request_redraw();
                }
                None => state.flick = None,
            }
        }

        let Some(mut contact) = state.contact else {
            // The inset round the grid counts as the grid: a finger is no
            // judge of 8px. The header is right above, so not there.
            let inset = metrics::PANE_INSET;
            let reach = Rectangle {
                x: bounds.x - inset,
                y: bounds.y,
                width: bounds.width + 2.0 * inset,
                height: bounds.height + inset,
            };
            let Some((finger, position)) = touch::pressed_in(event, cursor, reach) else { return false };
            let contact = Contact::new(finger, position, Instant::now());
            shell.request_redraw_at(contact.holds_at());
            state.contact = Some(contact);
            // Coming down on a scroll that is still going stops it.
            state.flick = None;
            return true;
        };

        let now = Instant::now();
        let step = contact.follow(event, now);
        state.contact = Some(contact);
        match step {
            // A redraw is everyone's.
            Step::None => return false,
            Step::Held => {
                shell.request_redraw();
                return false;
            }
            Step::Slid { held: false, first, by } => {
                let flick = state.flick.get_or_insert_with(|| Flick::new(now));
                if !first {
                    flick.moved(by.y, now);
                    self.scroll(state.modifiers, by.y, contact.from, bounds, shell);
                }
            }
            Step::Slid { held: true, first, .. } => {
                // Where things can be dragged out, that is what a hold picks
                // up. Text is selected if the block has nothing there.
                if first && self.drags && !state.modifiers.shift() {
                    state.lift = Some(self.ask_for_lift(contact.from, contact.at, bounds, shell));
                    return true;
                }
                let nothing = state.lift.is_some_and(|lift| lift.asked == self.nothing_lifted);
                if state.lift.is_some() && !nothing {
                    shell.publish(Message::LiftMoved(contact.at));
                    return true;
                }
                if state.lift.take().is_some() || first {
                    let (col, row, right, _) = self.locate(contact.from, bounds);
                    self.select(SelectOp::Start { kind: SelectKind::Simple, col, row, right }, shell);
                }
                let (col, row, right, overshoot) = self.locate(contact.at, bounds);
                self.select(SelectOp::Drag { col, row, right, overshoot }, shell);
            }
            Step::Lifted(phase) => {
                state.contact = None;
                if let Some(lift) = state.lift.take() {
                    if lift.asked == self.nothing_lifted {
                        self.open_menu(contact.at, bounds, shell);
                    } else {
                        shell.publish(Message::LiftDropped);
                    }
                    shell.request_redraw();
                    return true;
                }
                match phase {
                    Phase::Down => {
                        self.focus(shell);
                        if self.screen.is_some() {
                            self.press_left(state, contact.at, bounds, shell);
                            self.release(state, contact.at, bounds, shell);
                        }
                    }
                    Phase::Held => self.open_menu(contact.at, bounds, shell),
                    Phase::Sliding { held: true } => {
                        self.select(SelectOp::End, shell);
                        self.open_menu(contact.at, bounds, shell);
                    }
                    Phase::Sliding { held: false } => {
                        // Only this client's own scrollback goes on by
                        // itself: a program would be sent wheel turns nobody
                        // is making.
                        let ours = self.screen.is_some_and(|screen| {
                            !screen.alt_screen && (!screen.mouse_reporting || state.modifiers.shift())
                        });
                        state.flick = state.flick.take().and_then(|flick| flick.let_go(now)).filter(|_| ours);
                    }
                }
                shell.request_redraw();
            }
            Step::Lost => {
                state.contact = None;
                state.flick = None;
                if state.lift.take().is_some() {
                    shell.publish(Message::LiftLost);
                } else if contact.phase == (Phase::Sliding { held: true }) {
                    self.select(SelectOp::End, shell);
                }
                shell.request_redraw();
            }
        }
        true
    }

    /// Scrolls as the wheel does, `down` pixels with the content following.
    fn scroll(
        &self,
        modifiers: keyboard::Modifiers,
        down: f32,
        at: Point,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        shell.publish(Message::Wheel {
            block_id: self.block_id.clone(),
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: down },
            cell: self.report_cell(at, bounds),
            shift: modifiers.shift(),
        });
    }

    /// Says which link is at `at`, and which words there may be a path, for
    /// the menu about to open.
    fn say_what_is_under(&self, at: Point, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        let uri = self.hovered_link(Cursor::Available(at), bounds).map(|(_, link)| link.uri.clone());
        let text = self.screen.map_or_else(Vec::new, |screen| {
            let (col, row, _, _) = self.locate(at, bounds);
            let line = usize::try_from(row).map_or_else(|_| screen.lead_text(), |row| screen.row_text(row));
            paths::candidates_at(&line, col)
        });
        shell.publish(Message::LinkUnder { block_id: self.block_id.clone(), uri, text });
    }

    /// Asks the block what can be dragged from `from`, for a drag now at `at`.
    fn ask_for_lift(&self, from: Point, at: Point, bounds: Rectangle, shell: &mut Shell<'_, Message>) -> Lift {
        let number = LIFTS.fetch_add(1, Ordering::Relaxed);
        shell.publish(Message::Lift {
            block_id: self.block_id.clone(),
            number,
            cell: self.report_cell(from, bounds),
            at,
        });
        Lift { from, asked: Some(number) }
    }

    /// Asks for the pane's menu at `at`, saying first which link is under it,
    /// as a right-click does.
    fn open_menu(&self, at: Point, bounds: Rectangle, shell: &mut Shell<'_, Message>) {
        self.say_what_is_under(at, bounds, shell);
        shell.publish(Message::Menu(menu::Msg::Open { target: menu::Target::Pane(self.block_id.clone()), at }));
    }

    fn report_press(
        &self,
        state: &mut State,
        position: Point,
        bounds: Rectangle,
        button: MouseButton,
        shell: &mut Shell<'_, Message>,
    ) {
        let cell = self.report_cell(position, bounds);
        state.reporting.set(button, true);
        state.reported_cell = Some(cell);
        self.report(shell, MouseAction::Press, Some(button), state.reporting, cell);
        shell.capture_event();
    }

    /// A move, sent only when it reaches another cell.
    fn report_motion(
        &self,
        state: &mut State,
        position: Point,
        bounds: Rectangle,
        shell: &mut Shell<'_, Message>,
    ) {
        let cell = self.report_cell(position, bounds);
        if state.reported_cell == Some(cell) {
            return;
        }
        state.reported_cell = Some(cell);
        self.report(shell, MouseAction::Motion, None, state.reporting, cell);
    }

    /// The link under the pointer, as its number in [`Cell::link`] and the
    /// link itself. Every cell of a link shares the number, so lighting that
    /// number lights the whole link.
    fn hovered_link(&self, cursor: Cursor, bounds: Rectangle) -> Option<(u16, &Link)> {
        let screen = self.screen?;
        if self.staged_hover {
            return (0..screen.rows as i32)
                .flat_map(|row| (0..screen.cols).map(move |col| (col, row)))
                .find_map(|(col, row)| screen.link_at(col, row));
        }
        let position = cursor.position_over(bounds)?;
        let (cell_w, cell_h) = self.cell;
        let x = position.x - bounds.x;
        let y = position.y - bounds.y - self.offset.clamp(0.0, cell_h);
        // `locate` clamps to the grid; a hit has to be inside a cell.
        if x < 0.0 || x >= screen.cols as f32 * cell_w {
            return None;
        }
        let (col, row, _, _) = self.locate(position, bounds);
        if y < -cell_h || y >= screen.rows as f32 * cell_h {
            return None;
        }
        screen.link_at(col, row)
    }

    /// The cell a pointer position is over, as `(col, row, right half, rows
    /// past the pane's edge)`.
    ///
    /// The row is clamped to the view when the pointer is outside it, and the
    /// last number says by how much, so a drag can scroll.
    fn locate(&self, position: Point, bounds: Rectangle) -> (usize, i32, bool, i32) {
        let (cell_w, cell_h) = self.cell;
        let (cols, rows, has_lead) = self
            .screen
            .map_or((1, 1, false), |screen| (screen.cols.max(1), screen.rows.max(1), !screen.lead.is_empty()));
        let offset = self.offset.clamp(0.0, cell_h);

        let x = position.x - bounds.x;
        let col_f = (x / cell_w).max(0.0);
        let col = (col_f as usize).min(cols - 1);
        let right = col_f.fract() >= 0.5 && (col_f as usize) < cols;

        let y = position.y - bounds.y - offset;
        let first = if has_lead && offset > 0.0 { -1 } else { 0 };
        let row = ((y / cell_h).floor() as i32).clamp(first, rows as i32 - 1);

        let overshoot = if position.y < bounds.y {
            ((bounds.y - position.y) / cell_h).ceil() as i32
        } else if position.y > bounds.y + bounds.height {
            -(((position.y - bounds.y - bounds.height) / cell_h).ceil() as i32)
        } else {
            0
        };
        (col, row, right, overshoot)
    }
}

/// Draws into `region`, with the origin at its top-left.
///
/// The caller's `with_layer` is what clips to it: a glyph a fractional scroll
/// cuts in half is drawn past the pane's edge, and the layer stops it there.
fn draw_in(renderer: &mut Renderer, region: Rectangle, draw: impl FnOnce(&mut Frame)) {
    renderer.with_translation(Vector::new(region.x, region.y), |renderer| {
        let mut frame = Frame::new(renderer, region.size());
        draw(&mut frame);
        renderer.draw_geometry(frame.into_geometry());
    });
}

/// Draws the part of a picture that shows in `region`, the pane's grid, pushed
/// down by `offset` like everything else in it.
fn draw_picture(
    renderer: &mut Renderer,
    picture: &Picture,
    (cell_w, cell_h): (f32, f32),
    region: Rectangle,
    offset: f32,
) {
    let place = |rect: CellRect| Rectangle {
        x: region.x + rect.x * cell_w,
        y: region.y + rect.y * cell_h + offset,
        width: rect.width * cell_w,
        height: rect.height * cell_h,
    };
    let Some(shown) = place(picture.shown).intersection(&region) else { return };
    renderer.draw_image(image::Image::new(picture.image.handle.clone()), place(picture.whole), shown);
}

pub(crate) fn color(rgb: Rgb) -> Color {
    theme::color(rgb)
}

/// The rows of a grid that show in a pane `height` tall, as `(row, y)` pairs.
///
/// Row `-1` is the row above the view, which a fractional scroll brings into
/// the gap it opens at the top.
fn drawn_rows(
    screen: &Screen,
    height: f32,
    cell_h: f32,
    offset: f32,
) -> impl Iterator<Item = (i32, f32)> + '_ {
    let first = if screen.lead.is_empty() || offset <= 0.0 { 0 } else { -1 };
    (first..screen.rows as i32).filter_map(move |row| {
        let y = row as f32 * cell_h + offset;
        (y < height && y + cell_h > 0.0).then_some((row, y))
    })
}

/// One row's cells. Row `-1` is the row above the view.
fn row_cells(screen: &Screen, row: i32) -> &[Cell] {
    if row < 0 {
        return &screen.lead;
    }
    let start = row as usize * screen.cols;
    screen.cells.get(start..start + screen.cols).unwrap_or(&[])
}

/// Draws one grid at the frame's origin, pushed down by `offset` pixels for a
/// fractional scroll. The caller's clip keeps it inside the pane.
fn draw_screen(
    frame: &mut Frame,
    screen: &Screen,
    (cell_w, cell_h): (f32, f32),
    width: f32,
    height: f32,
    offset: f32,
    hovered: u16,
) {
    frame.fill_rectangle(Point::ORIGIN, Size::new(width, height), color(screen.background));
    if screen.cols == 0 || screen.rows == 0 {
        return;
    }
    let cols = screen.cols.min((width / cell_w).ceil().max(0.0) as usize);

    // A selected cell is `selection-bg` with the terminal's `fg`, whatever
    // colours it had: the design lets neither the cell's own background nor
    // its own foreground through.
    //
    // Search matches are the same kind of override, and selection wins over
    // them: a selection is something the person did and is about to copy, a
    // match is something found for them. A selected match reads as selected;
    // the current match's ring is the one thing drawn through a selection, so
    // the place the search is at is never lost under one.
    let tokens = theme::Theme::dark();
    let selected_bg = tokens.selection_bg;
    let bg_of = |cells: &[Cell], col: usize, row: i32| -> Option<Rgb> {
        let cell = cells.get(col)?;
        Some(if screen.is_selected(col, row) {
            selected_bg
        } else {
            match screen.search_mark(col, row) {
                MARK_CURRENT => tokens.search_current,
                MARK_MATCH => tokens.search_match,
                _ => cell.bg,
            }
        })
    };

    // Backgrounds first, as runs of equal colour, so a filled line is one
    // rectangle instead of eighty.
    for (row, y) in drawn_rows(screen, height, cell_h, offset) {
        let cells = row_cells(screen, row);
        let mut col = 0;
        while col < cols {
            let Some(bg) = bg_of(cells, col, row) else { break };
            if bg == screen.background {
                col += 1;
                continue;
            }
            let start = col;
            while col < cols && bg_of(cells, col, row) == Some(bg) {
                col += 1;
            }
            frame.fill_rectangle(
                Point::new(start as f32 * cell_w, y),
                Size::new((col - start) as f32 * cell_w, cell_h),
                color(bg),
            );
        }
    }

    // The current match's ring: 1px of `fg`, inside the cells, round the match
    // as a whole rather than each cell of it, so a word reads as one box.
    if screen.search.is_some() {
        let ring = color(screen.foreground);
        let current = |col: i64, row: i32| col >= 0 && screen.search_mark(col as usize, row) == MARK_CURRENT;
        for (row, y) in drawn_rows(screen, height, cell_h, offset) {
            for col in 0..cols {
                if !current(col as i64, row) {
                    continue;
                }
                let x = col as f32 * cell_w;
                let mut edge = |at: Point, size: Size| frame.fill_rectangle(at, size, ring);
                if !current(col as i64, row - 1) {
                    edge(Point::new(x, y), Size::new(cell_w, 1.0));
                }
                if !current(col as i64, row + 1) {
                    edge(Point::new(x, y + cell_h - 1.0), Size::new(cell_w, 1.0));
                }
                if !current(col as i64 - 1, row) {
                    edge(Point::new(x, y), Size::new(1.0, cell_h));
                }
                if !current(col as i64 + 1, row) {
                    edge(Point::new(x + cell_w - 1.0, y), Size::new(1.0, cell_h));
                }
            }
        }
    }

    // Then one glyph per cell, each at its own cell origin.
    for (row, y) in drawn_rows(screen, height, cell_h, offset) {
        let cells = row_cells(screen, row);
        for col in 0..cols {
            let Some(cell) = cells.get(col) else { continue };
            let x = col as f32 * cell_w;
            // A hovered link's text is `accent`. That is the weakest of the
            // overrides: selection and search take the text colour (and the
            // fill) whatever links are under them, so `accent` is never put
            // on `selection-bg` or a match, where it would not read. What
            // stays of a link there is its underline, in the colour the
            // text is drawn in.
            let lit = cell.link != 0 && cell.link == hovered;
            let fg = if screen.is_selected(col, row) {
                screen.foreground
            } else {
                match screen.search_mark(col, row) {
                    MARK_CURRENT => tokens.pop_ink,
                    MARK_MATCH => screen.foreground,
                    _ if lit => tokens.accent,
                    _ => cell.fg,
                }
            };
            if cell.link != 0 && !lit && !cell.underline {
                // At rest: dotted, one pixel on and one off, from the cell's
                // own left edge so the dots run unbroken along the link. On
                // a whole pixel row, so a dot is a dot and not two faint ones.
                let mut dot = 0.0;
                while dot < cell_w {
                    frame.fill_rectangle(
                        Point::new(x + dot, y + cell_h - 2.0),
                        Size::new(1.0, 1.0),
                        color(fg),
                    );
                    dot += 2.0;
                }
            } else if cell.link != 0 {
                // Hovered, or underlined by the program as well: solid.
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 2.0),
                    Size::new(cell_w, 1.0),
                    color(fg),
                );
            } else if cell.underline {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 1.5),
                    Size::new(cell_w, 1.0),
                    color(fg),
                );
            }
            if cell.strikeout {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h / 2.0),
                    Size::new(cell_w, 1.0),
                    color(fg),
                );
            }
            if cell.ch != KITTY_PLACEHOLDER {
                draw_glyph(frame, cell.ch, x, y, cell_h, color(fg));
            }
        }
    }

    draw_missing(frame, screen, (cell_w, cell_h), cols, height, offset);
    draw_cursor(frame, screen, (cell_w, cell_h), cols, height, offset);
}

/// What stands where a picture would be that isn't here to be drawn.
const PICTURE: &str = "Picture not shown";

/// Marks the cells a program left for a picture that never came, or was too
/// big to keep.
///
/// A program can show a picture by printing a placeholder character in every
/// cell it covers, and sending the picture itself beside the text. No font has
/// that character, so without this a lost picture is a field of missing-glyph
/// boxes.
fn draw_missing(
    frame: &mut Frame,
    screen: &Screen,
    (cell_w, cell_h): (f32, f32),
    cols: usize,
    height: f32,
    offset: f32,
) {
    let tokens = theme::Theme::dark();
    // One rectangle for each picture: runs that line up from row to row.
    let mut pictures: Vec<(usize, usize, f32, f32)> = Vec::new();
    for (row, y) in drawn_rows(screen, height, cell_h, offset) {
        let cells = row_cells(screen, row);
        let mut col = 0;
        while col < cols {
            if cells.get(col).is_none_or(|cell| cell.ch != KITTY_PLACEHOLDER) {
                col += 1;
                continue;
            }
            let start = col;
            while col < cols && cells.get(col).is_some_and(|cell| cell.ch == KITTY_PLACEHOLDER) {
                col += 1;
            }
            let above = pictures
                .iter_mut()
                .find(|(from, to, _, bottom)| (*from, *to) == (start, col) && (*bottom - y).abs() < 0.5);
            match above {
                Some((_, _, _, bottom)) => *bottom = y + cell_h,
                None => pictures.push((start, col, y, y + cell_h)),
            }
        }
    }
    for (from, to, top, bottom) in pictures {
        let (x, width) = (from as f32 * cell_w, (to - from) as f32 * cell_w);
        frame.fill_rectangle(Point::new(x, top), Size::new(width, bottom - top), color(tokens.raised));
        // The words only where they fit, on a whole cell so they stay sharp.
        let len = PICTURE.chars().count();
        if to - from < len + 2 {
            continue;
        }
        let row = ((bottom - top) / cell_h / 2.0).ceil() - 1.0;
        let at = x + ((to - from - len) / 2) as f32 * cell_w;
        for (index, ch) in PICTURE.chars().enumerate() {
            draw_glyph(frame, ch, at + index as f32 * cell_w, top + row * cell_h, cell_h, color(tokens.muted));
        }
    }
}

/// The cursor: its rectangle, and the glyph a block cursor draws over.
fn draw_cursor(
    frame: &mut Frame,
    screen: &Screen,
    (cell_w, cell_h): (f32, f32),
    cols: usize,
    height: f32,
    offset: f32,
) {
    let Some((col, row)) = screen.cursor else { return };
    if col >= cols || row >= screen.rows {
        return;
    }
    let x = col as f32 * cell_w;
    let y = row as f32 * cell_h + offset;
    if y >= height || y + cell_h <= 0.0 {
        return;
    }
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
        // Block, and anything a newer rio-vt adds: the cell's own glyph is
        // drawn again over it, in the background's colour.
        _ => {
            frame.fill_rectangle(Point::new(x, y), Size::new(cell_w, cell_h), cursor);
            let ch = screen.cell(col, row).map(|cell| cell.ch).unwrap_or(' ');
            draw_glyph(frame, ch, x, y, cell_h, color(screen.background));
        }
    }
}

fn draw_glyph(frame: &mut Frame, ch: char, x: f32, y: f32, cell_h: f32, color: Color) {
    if ch == ' ' || ch == '\0' {
        return;
    }
    frame.fill_text(Text {
        content: ch.to_string(),
        position: Point::new(x, y),
        color,
        size: TERMINAL.size.into(),
        // The line box is the cell, so a glyph sits where its row is.
        line_height: iced::advanced::text::LineHeight::Absolute(Pixels(cell_h)),
        font: TERMINAL.font,
        ..Text::default()
    });
}

/// The buttons a program can be sent. The right one is the pane's menu.
fn reported_button(button: mouse::Button) -> Option<MouseButton> {
    match button {
        mouse::Button::Left => Some(MouseButton::Left),
        mouse::Button::Middle => Some(MouseButton::Middle),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_is_sixteen_pixels_tall_at_every_scale() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let (width, height) = cell_size_at(scale);
            assert_eq!(height, 16.0 * scale / scale);
            // Whole device pixels both ways.
            let device = |logical: f32| (logical * scale * 1000.0).round() / 1000.0;
            assert_eq!(device(height).fract(), 0.0, "height at {scale}");
            assert_eq!(device(width).fract(), 0.0, "width at {scale}");
        }
    }

    #[test]
    fn the_cell_is_as_wide_as_hacks_advance() {
        let (width, _) = cell_size_at(1.0);
        // 13.33px of a 0.602em advance is 8.03px, which is eight pixels.
        assert_eq!(width, 8.0, "advance measured as {}", font_advance());
    }
}
