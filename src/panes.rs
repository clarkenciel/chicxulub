//! The pane area: where each pane goes, and what a pane is made of.
//!
//! [`SplitLayout`] is a widget that only *positions* children, one per pane,
//! each at its pixel rectangle. A pane itself is an ordinary widget subtree —
//! a framed container holding a header row and a [`GridBody`] — so hover,
//! buttons and tooltips are iced's own. The one thing that has to be a custom
//! widget is the grid, which clips; see `src/grid.rs`.
//!
//! The gap between panes is the window ground showing through, and nothing is
//! drawn in it but the shadow of a pane being dragged.

use crate::actions::{Action, Direction};
use crate::blockinfo::{BlockInfo, State, StatusRecord};
use crate::grid::GridBody;
use crate::menu::{self, Target};
use crate::icons::{self, Glyph};
use crate::session::{self, LayerKind, Pane, SessionView};
use crate::theme::{self, BODY, PANE_TITLE, SMALL, Theme as Tokens, metrics, space};
use crate::touch::{self, Contact, Step};
use crate::ui::{BlockView, Message};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::advanced::renderer::Renderer as _;
use iced::mouse::{self, Cursor};
use iced::time::Instant;
use iced::widget::{
    Space, button, column, container, mouse_area, rich_text, row, span, text, tooltip,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Pixels, Point, Rectangle,
    Renderer, Size, Theme, Vector, border,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// An edge this close to the area's edge is an outer edge.
const EDGE_EPSILON: f32 = 0.001;
/// Space inside a pane's border before its header, whatever the border is, so
/// that focusing a pane never moves its content.
const FRAME: f32 = 2.0;
/// The zoomed pane's double border: line, gap, line.
const FRAME_ZOOMED: f32 = 3.0;
/// A pane control's square, and the glyph inside it.
const CONTROL: f32 = 24.0;
const CONTROL_GLYPH: f32 = 14.0;
/// Space between a pane's controls.
const CONTROL_GAP: f32 = 2.0;
/// The same while a finger is what presses them: the header's whole height.
const TOUCH_CONTROL: Size = Size { width: 36.0, height: metrics::PANE_HEADER_HEIGHT };
/// A pane narrower than this keeps only its menu and close controls, so that
/// its name has some room.
const FOLD_WIDTH: f32 = 300.0;
/// How far either side of a gap a finger may be and still take hold of it.
pub const TOUCH_REACH: f32 = 8.0;

fn tokens() -> Tokens {
    Tokens::dark()
}

fn rgb(value: crate::terminal::Rgb) -> Color {
    theme::color(value)
}

pub(crate) use crate::grid::color;

/// What a Program Status state looks like. Ordered the way a person reads
/// them: red stops you, amber asks you something, blue is working, green is
/// finished.
pub(crate) fn state_color(state: State) -> crate::terminal::Rgb {
    let theme = tokens();
    match state {
        State::Error => theme.status_error,
        State::Blocked => theme.status_blocked,
        State::Working => theme.status_working,
        State::Done => theme.status_done,
        State::Idle => theme.muted,
    }
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

/// A pane's pixel rectangle inside the pane area, in the area's own
/// coordinates.
///
/// `rect` × the area, then half a `pane-gap` taken off each *shared* edge —
/// one at fraction 0 or 1 is an outer edge, which the area's own padding
/// already sets back from the window — so neighbours end up exactly a
/// `pane-gap` apart. Every edge is snapped to a whole device pixel at `scale`.
pub fn pane_rect(rect: session::Rect, area: Size, scale: f32) -> Rectangle {
    let half = metrics::PANE_GAP / 2.0;
    let (x, y, width, height) = rect.scale(area.width, area.height);
    let (mut left, mut right) = (x, x + width);
    let (mut top, mut bottom) = (y, y + height);
    if rect.x > EDGE_EPSILON {
        left += half;
    }
    if rect.x + rect.w < 1.0 - EDGE_EPSILON {
        right -= half;
    }
    if rect.y > EDGE_EPSILON {
        top += half;
    }
    if rect.y + rect.h < 1.0 - EDGE_EPSILON {
        bottom -= half;
    }
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let snap = |edge: f32| (edge * scale).round() / scale;
    let (left, right, top, bottom) = (snap(left), snap(right), snap(top), snap(bottom));
    Rectangle {
        x: left,
        y: top,
        width: (right - left).max(0.0),
        height: (bottom - top).max(0.0),
    }
}

/// The padding around a pane's grid: `pane-inset` on the left, right and
/// bottom, and none at the top.
///
/// This is a deliberate departure from the design system's uniform
/// `.rt-pane-body { padding }`. That padding exists so the `radius-pane` corner
/// never clips a glyph, but at the top the header already occupies both
/// rounded corners, so the grid can never reach them and the inset bought only
/// 8px of air. With the header text centred in its 32px that put about 22px
/// between the header text and the first row, against 6.5px between rows.
/// `grid_area` and the body container both read this, so the size the server is
/// told cannot drift from what is drawn.
pub fn body_padding() -> Padding {
    Padding {
        top: 0.0,
        right: metrics::PANE_INSET,
        bottom: metrics::PANE_INSET,
        left: metrics::PANE_INSET,
    }
}

/// Where a pane's grid starts, from the pane's own corner.
pub fn grid_origin(zoomed: bool) -> iced::Vector {
    let frame = if zoomed { FRAME_ZOOMED } else { FRAME };
    let pad = body_padding();
    iced::Vector::new(frame + pad.left, frame + metrics::PANE_HEADER_HEIGHT + pad.top)
}

/// The area a pane's grid gets: its rectangle less the frame, the header and
/// the body padding. What the server has to be told the size is.
pub fn grid_area(rect: Rectangle, zoomed: bool) -> Size {
    let frame = if zoomed { FRAME_ZOOMED } else { FRAME };
    let pad = body_padding();
    Size::new(
        (rect.width - 2.0 * frame - pad.left - pad.right).max(0.0),
        (rect.height - 2.0 * frame - metrics::PANE_HEADER_HEIGHT - pad.top - pad.bottom).max(0.0),
    )
}


// ---------------------------------------------------------------------------
// Dragging: the gap between panes, a floating layer's header, and a tiled
// pane's
// ---------------------------------------------------------------------------

/// The least a pane may be dragged down to, so that a drag can never shrink
/// one to nothing. A fraction of a short split is capped at `MAX_MIN_RATIO`.
const MIN_PANE_PX: f32 = 80.0;
const MAX_MIN_RATIO: f32 = 0.45;

/// The gap between the two halves of a split, in the area's coordinates.
///
/// It is read off the same rectangles [`pane_rect`] gives the panes either
/// side, so the hit area *is* the empty strip between them — the two cannot
/// drift apart — and it runs the full length of the shared edge. `None` when
/// the halves touch, or overlap.
pub fn gap_rect(border: &session::Border, area: Size, scale: f32) -> Option<Rectangle> {
    let before = pane_rect(border.before, area, scale);
    let after = pane_rect(border.after, area, scale);
    let whole = pane_rect(border.rect, area, scale);
    match border.direction {
        session::Direction::Horizontal => {
            let (left, right) = (before.x + before.width, after.x);
            (right > left).then_some(Rectangle {
                x: left,
                y: whole.y,
                width: right - left,
                height: whole.height,
            })
        }
        session::Direction::Vertical => {
            let (top, bottom) = (before.y + before.height, after.y);
            (bottom > top).then_some(Rectangle {
                x: whole.x,
                y: top,
                width: whole.width,
                height: bottom - top,
            })
        }
    }
}

/// How far the pointer is from the middle of the gap along the split's axis.
/// Held from the press, so the border keeps its place under the pointer
/// instead of jumping to centre on it.
pub fn grab_offset(border: &session::Border, gap: Rectangle, pointer: Point) -> f32 {
    match border.direction {
        session::Direction::Horizontal => pointer.x - (gap.x + gap.width / 2.0),
        session::Direction::Vertical => pointer.y - (gap.y + gap.height / 2.0),
    }
}

/// The ratio a drag asks for: the share of the *split's own* rectangle that
/// lies before the pointer, less the grab, kept away from 0 and 1.
pub fn ratio_at(border: &session::Border, area: Size, pointer: Point, grab: f32) -> f32 {
    let (start, length, at) = match border.direction {
        session::Direction::Horizontal => (border.rect.x * area.width, border.rect.w * area.width, pointer.x),
        session::Direction::Vertical => (border.rect.y * area.height, border.rect.h * area.height, pointer.y),
    };
    if !(length > 0.0) {
        return border.ratio;
    }
    let least = (MIN_PANE_PX / length).clamp(session::MIN_RATIO, MAX_MIN_RATIO);
    ((at - grab - start) / length).clamp(least, 1.0 - least)
}

/// The part of a pane's header a press drags it by: all of it but the
/// controls on the right, `controls` wide, which are buttons.
pub fn header_handle(pane: Rectangle, controls: f32) -> Rectangle {
    Rectangle {
        x: pane.x + FRAME,
        y: pane.y + FRAME,
        width: (pane.width - 2.0 * FRAME - space::S1 - controls).max(0.0),
        height: metrics::PANE_HEADER_HEIGHT,
    }
}

/// A layer's bounds after the pointer has moved it by `by` pixels in an
/// area of `area`: fractions of the window, kept wholly inside it, and rounded
/// to a millionth so that `x + w` never comes out a rounding error over 1.
pub fn moved_bounds(bounds: session::Rect, by: Vector, area: Size) -> [f64; 4] {
    const UNIT: f64 = 1_000_000.0;
    let unit = |fraction: f32| (f64::from(fraction) * UNIT).round();
    let place = |start: f32, size: f32, by: f32, extent: f32| {
        let size = unit(size).clamp(1.0, UNIT);
        let by = if extent > 0.0 { f64::from(by / extent) * UNIT } else { 0.0 };
        ((unit(start) + by).round().clamp(0.0, UNIT - size), size)
    };
    let (x, w) = place(bounds.x, bounds.w, by.x, area.width);
    let (y, h) = place(bounds.y, bounds.h, by.y, area.height);
    [x / UNIT, y / UNIT, w / UNIT, h / UNIT]
}

/// What the pointer is over that a drag can take hold of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grip<'a> {
    Gap(&'a session::Border),
    Header(&'a session::Float),
}

/// Which gap or floating header lies under `point`, given each pane's
/// rectangle as laid out (floating layers already moved), all in the area's
/// coordinates.
///
/// A pane drawn over a gap or header hides it, so a floating layer is not
/// also a grab on the borders beneath it. Gaps meet in a T and never overlap,
/// so at most one is under a point.
///
/// `touch` is whether the headers have their controls for a finger, and
/// `reach` how far beyond a gap still counts as the gap: [`TOUCH_REACH`] for a
/// finger. Reaching over a pane's controls does not take them.
pub fn grip_at<'a>(
    borders: &'a [session::Border],
    floats: &'a [session::Float],
    panes: &[Rectangle],
    point: Point,
    area: Size,
    scale: f32,
    touch: bool,
    reach: f32,
) -> Option<Grip<'a>> {
    let covered = |from: usize| panes.iter().skip(from).any(|pane| pane.contains(point));
    for float in floats.iter().rev() {
        let handle = panes[float.panes.clone()]
            .iter()
            .any(|pane| header_handle(*pane, controls_width(pane.width, true, touch)).contains(point));
        if handle && !covered(float.panes.end) {
            return Some(Grip::Header(float));
        }
    }
    let on_controls = panes.iter().any(|pane| {
        let handle = header_handle(*pane, controls_width(pane.width, false, touch));
        let right = pane.x + pane.width;
        (handle.x + handle.width..right).contains(&point.x)
            && (handle.y..handle.y + handle.height).contains(&point.y)
    });
    borders
        .iter()
        .rev()
        .find(|border| {
            gap_rect(border, area, scale).is_some_and(|gap| {
                let near = match border.direction {
                    session::Direction::Horizontal => {
                        Rectangle { x: gap.x - reach, width: gap.width + 2.0 * reach, ..gap }
                    }
                    session::Direction::Vertical => {
                        Rectangle { y: gap.y - reach, height: gap.height + 2.0 * reach, ..gap }
                    }
                };
                gap.contains(point) || (near.contains(point) && !on_controls)
            }) && !covered(border.front)
        })
        .map(Grip::Gap)
}

/// How far the pointer goes with a tiled pane's header held before it is a
/// drag and not a click on the header.
const DRAG_THRESHOLD: f32 = 6.0;

/// The pane whose header lies under `point`, whether or not it can be dragged.
/// `rects` is where each of `panes` is laid out, in the area's coordinates.
pub fn header_at<'a>(panes: &'a [Pane], rects: &[Rectangle], floating: bool, point: Point, touch: bool) -> Option<&'a str> {
    let index = rects.iter().rposition(|rect| rect.contains(point))?;
    let controls = controls_width(rects[index].width, floating, touch);
    header_handle(rects[index], controls).contains(point).then(|| panes.get(index).map(|pane| pane.block_id.as_str()))?
}

/// The tiled pane whose header lies under `point`, if it can be dragged.
pub fn handle_at<'a>(
    window: &session::Window,
    panes: &'a [Pane],
    rects: &[Rectangle],
    point: Point,
    touch: bool,
) -> Option<&'a str> {
    header_at(panes, rects, false, point, touch).filter(|block_id| window.can_drag(block_id))
}

/// Where a dragged pane would land.
#[derive(Debug, Clone, PartialEq)]
pub enum Landing {
    /// Where it already is.
    Stay,
    /// In a new split with `anchor`.
    Beside { anchor: String, direction: session::Direction, side: session::Side },
}

/// Where `block_id` lands if it is dropped at `point`: the half of the pane
/// under the pointer on the side of the edge the pointer is nearest to, as a
/// share of that pane's size. `rects` is where the panes are *at rest*: were it
/// where a preview has slid them, the pane under a still pointer would change
/// with every slide, and the preview would never settle. Over a gap, the pane nearest the pointer counts.
/// `None` outside the area, or when the pane can't be dragged any more.
pub fn landing_at(
    window: &session::Window,
    panes: &[Pane],
    rects: &[Rectangle],
    block_id: &str,
    point: Point,
    area: Size,
) -> Option<Landing> {
    if !Rectangle::with_size(area).contains(point) || !window.can_drag(block_id) {
        return None;
    }
    // Front to back, so of two panes under the pointer the front one counts.
    let (pane, at) = panes
        .iter()
        .zip(rects)
        .rev()
        .min_by(|(_, a), (_, b)| a.distance(point).total_cmp(&b.distance(point)))?;
    if pane.block_id == block_id {
        return Some(Landing::Stay);
    }
    let across = (point.x - at.center_x()) / at.width.max(1.0);
    let down = (point.y - at.center_y()) / at.height.max(1.0);
    let (direction, offset) = if across.abs() >= down.abs() {
        (session::Direction::Horizontal, across)
    } else {
        (session::Direction::Vertical, down)
    };
    let side = if offset < 0.0 { session::Side::Before } else { session::Side::After };
    if window.sits_beside(block_id, &pane.block_id, direction, side) {
        return Some(Landing::Stay);
    }
    Some(Landing::Beside { anchor: pane.block_id.clone(), direction, side })
}

/// How long the panes take to slide to a new arrangement.
const SLIDE: Duration = Duration::from_millis(140);
/// How long the panes stay as a drop left them, waiting for the server's view
/// to say the same. After that the move was refused, and they slide back.
const DROP_WAIT: Duration = Duration::from_secs(2);

/// Panes on their way from one arrangement to another, by block.
#[derive(Debug, Clone)]
struct Slide {
    from: HashMap<String, Rectangle>,
    to: HashMap<String, Rectangle>,
    start: Instant,
}

impl Slide {
    /// Already at `to`, with nowhere to go yet.
    fn resting(to: HashMap<String, Rectangle>, now: Instant) -> Self {
        Slide { from: to.clone(), to, start: now }
    }

    /// Heads for `to` from wherever the panes are, unless it already is.
    fn aim(&mut self, to: HashMap<String, Rectangle>, now: Instant) {
        if self.to != to {
            self.from = self.to.keys().filter_map(|id| Some((id.clone(), self.at(id, now)?))).collect();
            self.to = to;
            self.start = now;
        }
    }

    fn is_done(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.start) >= SLIDE
    }

    /// Where a block is now: fast at first, and settling in.
    fn at(&self, block_id: &str, now: Instant) -> Option<Rectangle> {
        let to = *self.to.get(block_id)?;
        let Some(from) = self.from.get(block_id).filter(|_| !self.is_done(now)) else { return Some(to) };
        let time = now.saturating_duration_since(self.start).as_secs_f32() / SLIDE.as_secs_f32();
        let part = 1.0 - (1.0 - time).powi(3);
        let between = |from: f32, to: f32| from + (to - from) * part;
        Some(Rectangle {
            x: between(from.x, to.x),
            y: between(from.y, to.y),
            width: between(from.width, to.width),
            height: between(from.height, to.height),
        })
    }
}

/// The hard shadow that marks the pane being dragged.
fn draw_drag_shadow(renderer: &mut Renderer, pane: Rectangle) {
    let shadow = tokens().pop_shadow_lg;
    let [dx, dy] = shadow.offset;
    renderer.fill_quad(
        renderer::Quad {
            bounds: pane + Vector::new(dx, dy),
            border: Border { radius: metrics::RADIUS_PANE.into(), ..Border::default() },
            ..renderer::Quad::default()
        },
        rgb(shadow.color),
    );
}

/// How a grip looks under the pointer.
fn grip_cursor(grip: &Grip<'_>) -> mouse::Interaction {
    match grip {
        Grip::Gap(border) if border.direction == session::Direction::Horizontal => {
            mouse::Interaction::ResizingHorizontally
        }
        Grip::Gap(_) => mouse::Interaction::ResizingVertically,
        Grip::Header(_) => mouse::Interaction::Move,
    }
}

// ---------------------------------------------------------------------------
// The layout widget
// ---------------------------------------------------------------------------

/// Puts each child at its pane's rectangle, and takes hold of what no child
/// owns: the gaps between panes, and the headers.
struct SplitLayout<'a> {
    window: Option<&'a session::Window>,
    /// One for each child.
    panes: Vec<Pane>,
    children: Vec<Element<'a, Message>>,
    scale: f32,
    borders: Vec<session::Border>,
    floats: Vec<session::Float>,
    /// Whether a finger was the last thing to point at the window, and so the
    /// headers have their controls for one.
    touch: bool,
}

/// What a drag in progress holds.
#[derive(Debug, Clone)]
enum Drag {
    /// A gap, named by the blocks either side. `sent` is the ratio last asked
    /// for, so that the same one is not asked for twice.
    Gap {
        direction: session::Direction,
        before: String,
        after: String,
        grab: f32,
        sent: f32,
    },
    /// A floating layer, by its header. `by` is how far it has been dragged,
    /// in pixels, already kept inside the window.
    Header { layer_id: String, bounds: session::Rect, from: Point, by: Vector },
    /// A tiled pane, by its header, with the pointer now at `at`.
    Pane { block_id: String, from: Point, at: Point, phase: Going },
}

/// How far along the drag of a tiled pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Going {
    /// Held, and so far only a click.
    Pressed,
    /// Being moved, with the panes showing the outcome.
    Moving,
    /// Called off with Escape, and waiting for the button to come up.
    CalledOff,
}

/// A layer let go of, still where the pointer left it until the server's view
/// puts it somewhere (its bounds then differ from `bounds`).
#[derive(Debug, Clone)]
struct Held {
    layer_id: String,
    bounds: session::Rect,
    by: Vector,
}

/// A pane let go of, with the panes still where the preview had them until the
/// server's view moves them there (they then differ from `before`).
#[derive(Debug, Clone)]
struct Dropped {
    block_id: String,
    landing: Landing,
    before: Vec<(String, session::Rect)>,
    at: Instant,
}

#[derive(Debug, Default)]
struct Hold {
    drag: Option<Drag>,
    held: Option<Held>,
    dropped: Option<Dropped>,
    /// Set from the start of a tiled pane's drag until every pane is at rest.
    slide: Option<Slide>,
    /// The finger on a gap or a header, if one is.
    finger: Option<(Contact, Grasp)>,
}

/// What a finger came down on.
#[derive(Debug, Clone, PartialEq)]
enum Grasp {
    /// A gap, or near enough. It moves as soon as the finger does.
    Gap,
    /// This pane's header, which has to be held first.
    Header(String),
}

/// Whose an event is, once the layout has looked at it for a finger.
enum Fate {
    /// The panes', as it came.
    Pass,
    /// The layout's alone.
    Spent,
    /// The layout's, and the panes are to forget the finger they saw.
    Taken(Event),
}

impl Hold {
    /// Drops what the view has now overtaken.
    fn settle(&mut self, floats: &[session::Float], panes: &[Pane], now: Instant) {
        if let Some(held) = &self.held
            && !floats.iter().any(|float| float.layer_id == held.layer_id && float.bounds == held.bounds)
        {
            self.held = None;
        }
        if let Some(dropped) = &self.dropped
            && (places(panes) != dropped.before || now.saturating_duration_since(dropped.at) >= DROP_WAIT)
        {
            self.dropped = None;
        }
    }

    /// The tiled pane being moved, if one is.
    fn moving(&self) -> Option<&str> {
        match &self.drag {
            Some(Drag::Pane { block_id, phase: Going::Moving, .. }) => Some(block_id),
            _ => None,
        }
    }

    /// The pane drawn lifted: one being moved, or one a finger has held and
    /// not moved yet.
    fn lifted(&self) -> Option<&str> {
        match &self.finger {
            Some((contact, Grasp::Header(block_id))) if contact.is_held() => Some(block_id),
            _ => self.moving(),
        }
    }

    /// How far a layer is drawn from where the view puts it.
    fn shift_of(&self, layer_id: &str) -> Vector {
        match (&self.drag, &self.held) {
            (Some(Drag::Header { layer_id: id, by, .. }), _) if id == layer_id => *by,
            (_, Some(held)) if held.layer_id == layer_id => held.by,
            _ => Vector::ZERO,
        }
    }
}

fn places(panes: &[Pane]) -> Vec<(String, session::Rect)> {
    panes.iter().map(|pane| (pane.block_id.clone(), pane.rect)).collect()
}

/// How many pixels the split's axis is long.
fn axis_len(border: &session::Border, area: Size) -> f32 {
    match border.direction {
        session::Direction::Horizontal => border.rect.w * area.width,
        session::Direction::Vertical => border.rect.h * area.height,
    }
}

impl<'a> SplitLayout<'a> {
    /// Each pane's rectangle as laid out, in the area's own coordinates.
    fn laid_out(layout: Layout<'_>) -> Vec<Rectangle> {
        let origin = layout.bounds().position();
        layout
            .children()
            .map(|child| {
                let at = child.bounds();
                Rectangle { x: at.x - origin.x, y: at.y - origin.y, ..at }
            })
            .collect()
    }

    fn grip(&self, layout: Layout<'_>, cursor: Cursor) -> Option<Grip<'_>> {
        let area = layout.bounds();
        self.grip_near(layout, cursor.position_in(area)?, 0.0)
    }

    fn grip_near(&self, layout: Layout<'_>, point: Point, reach: f32) -> Option<Grip<'_>> {
        let (area, panes) = (layout.bounds().size(), Self::laid_out(layout));
        grip_at(&self.borders, &self.floats, &panes, point, area, self.scale, self.touch, reach)
    }

    /// The tiled pane whose header the pointer is on.
    fn handle(&self, layout: Layout<'_>, cursor: Cursor) -> Option<&str> {
        self.handle_under(layout, cursor.position_in(layout.bounds())?)
    }

    fn handle_under(&self, layout: Layout<'_>, point: Point) -> Option<&str> {
        handle_at(self.window?, &self.panes, &Self::laid_out(layout), point, self.touch)
    }

    /// Where the pane being dragged would land.
    fn landing(&self, state: &Hold, area: Size) -> Option<Landing> {
        let Some(Drag::Pane { block_id, at, phase: Going::Moving, .. }) = &state.drag else { return None };
        let rects: Vec<Rectangle> =
            self.panes.iter().map(|pane| pane_rect(pane.rect, area, self.scale)).collect();
        landing_at(self.window?, &self.panes, &rects, block_id, *at, area)
    }

    /// Where each pane belongs now: where the view has it, or where the drag in
    /// hand, or a drop the server hasn't answered yet, would put it.
    fn arrangement(&self, state: &Hold, area: Size) -> HashMap<String, Rectangle> {
        let landing = self.landing(state, area);
        let to = match (&landing, state.moving(), &state.dropped) {
            (Some(landing), Some(block_id), _) => Some((block_id, landing)),
            (None, None, Some(dropped)) => Some((dropped.block_id.as_str(), &dropped.landing)),
            _ => None,
        };
        let previewed = to.and_then(|(block_id, landing)| match landing {
            Landing::Stay => None,
            Landing::Beside { anchor, direction, side } => {
                self.window?.rects_after_move(block_id, anchor, *direction, *side)
            }
        });
        previewed
            .unwrap_or_else(|| places(&self.panes))
            .into_iter()
            .map(|(block_id, rect)| (block_id, pane_rect(rect, area, self.scale)))
            .collect()
    }

    /// An event for a tiled pane held by its header. Whether it is spent.
    fn drag_pane(
        &self,
        state: &mut Hold,
        event: &Event,
        layout: Layout<'_>,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        let area = layout.bounds().size();
        let landing = self.landing(state, area);
        let Some(Drag::Pane { block_id, from, at, phase }) = &mut state.drag else { return false };
        match event {
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                let origin = layout.bounds().position();
                *at = Point::new(position.x - origin.x, position.y - origin.y);
                if *phase == Going::Pressed && from.distance(*at) >= DRAG_THRESHOLD {
                    *phase = Going::Moving;
                    shell.publish(Message::DraggingPane(true));
                    state.dropped = None;
                    if state.slide.is_none() {
                        let resting = self
                            .panes
                            .iter()
                            .map(|pane| (pane.block_id.clone(), pane_rect(pane.rect, area, self.scale)))
                            .collect();
                        state.slide = Some(Slide::resting(resting, Instant::now()));
                    }
                }
                let spent = *phase != Going::Pressed;
                if self.landing(state, area) != landing {
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
                spent
            }
            Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) if *phase == Going::Moving => {
                *phase = Going::CalledOff;
                shell.invalidate_layout();
                shell.request_redraw();
                true
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let clicked = *phase == Going::Pressed;
                if !clicked {
                    shell.publish(Message::DraggingPane(false));
                }
                if let Some(landing @ Landing::Beside { .. }) = landing {
                    let Landing::Beside { anchor, direction, side } = landing.clone() else { unreachable!() };
                    let block_id = block_id.clone();
                    shell.publish(Message::MovePane { block_id: block_id.clone(), anchor, direction, side });
                    let before = places(&self.panes);
                    state.dropped = Some(Dropped { block_id, landing, before, at: Instant::now() });
                }
                state.drag = None;
                shell.invalidate_layout();
                shell.request_redraw();
                !clicked
            }
            _ => false,
        }
    }

    /// Keeps a slide going from one frame to the next, and ends the wait for a
    /// drop the server never answered.
    fn animate(&self, state: &Hold, now: Instant, shell: &mut Shell<'_, Message>) {
        let Some(slide) = &state.slide else { return };
        if !slide.is_done(now) {
            shell.invalidate_layout();
            shell.request_redraw();
        } else if let Some(dropped) = &state.dropped {
            shell.invalidate_layout();
            let expiry = dropped.at + DROP_WAIT;
            if now < expiry {
                shell.request_redraw_at(expiry);
            } else {
                shell.request_redraw();
            }
        } else {
            shell.invalidate_layout();
        }
    }

    /// Takes hold of what is at `point`, if a drag can. Whether the press that
    /// did it is spent.
    fn grab(&self, state: &mut Hold, layout: Layout<'_>, point: Point, reach: f32) -> bool {
        let size = layout.bounds().size();
        match self.grip_near(layout, point, reach) {
            Some(Grip::Gap(border)) => {
                let Some(gap) = gap_rect(border, size, self.scale) else { return false };
                state.held = None;
                state.drag = Some(Drag::Gap {
                    direction: border.direction,
                    before: border.before_block.clone(),
                    after: border.after_block.clone(),
                    grab: grab_offset(border, gap, point),
                    sent: border.ratio,
                });
                true
            }
            // The pane under the header still takes its own press, to
            // focus itself.
            Some(Grip::Header(float)) => {
                state.held = None;
                state.drag = Some(Drag::Header {
                    layer_id: float.layer_id.clone(),
                    bounds: float.bounds,
                    from: point,
                    by: Vector::ZERO,
                });
                false
            }
            // As above: this may yet be only a click.
            None => {
                if let Some(block_id) = self.handle_under(layout, point) {
                    state.drag = Some(Drag::Pane {
                        block_id: block_id.to_owned(),
                        from: point,
                        at: point,
                        phase: Going::Pressed,
                    });
                }
                false
            }
        }
    }

    /// A finger on a gap or a header. It is turned into the drag a pointer
    /// would make once it slides, a header's only if it was held first. The
    /// menu a held header opens is the header's own to ask for.
    fn fingers(
        &self,
        state: &mut Hold,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        shell: &mut Shell<'_, Message>,
    ) -> Fate {
        let origin = layout.bounds().position();
        let local = |at: Point| Point::new(at.x - origin.x, at.y - origin.y);
        let Some((mut contact, grasp)) = state.finger.take() else {
            let Some((finger, position)) = touch::pressed_in(event, cursor, layout.bounds()) else {
                return Fate::Pass;
            };
            if state.drag.is_some() {
                return Fate::Pass;
            }
            let point = local(position);
            let grasp = if matches!(self.grip_near(layout, point, TOUCH_REACH), Some(Grip::Gap(_))) {
                Grasp::Gap
            } else if let Some(block_id) = self.header_under(layout, point) {
                Grasp::Header(block_id.to_owned())
            } else {
                return Fate::Pass;
            };
            let contact = Contact::new(finger, position, Instant::now());
            shell.request_redraw_at(contact.holds_at());
            let fate = if grasp == Grasp::Gap { Fate::Spent } else { Fate::Pass };
            state.finger = Some((contact, grasp));
            return fate;
        };

        let step = contact.follow(event, Instant::now());
        let lost = contact.lost();
        let at = contact.at;
        let pointer = Cursor::Available(at);
        if !matches!(step, Step::Lifted(_) | Step::Lost) {
            state.finger = Some((contact, grasp.clone()));
        }
        match step {
            Step::None => Fate::Pass,
            Step::Held => {
                shell.request_redraw();
                Fate::Pass
            }
            Step::Slid { held, first, .. } => {
                if first && (held || grasp == Grasp::Gap) {
                    let reach = if grasp == Grasp::Gap { TOUCH_REACH } else { 0.0 };
                    self.grab(state, layout, local(contact.from), reach);
                }
                if state.drag.is_some() {
                    let moved = Event::Mouse(mouse::Event::CursorMoved { position: at });
                    self.drag(state, &moved, layout, pointer, shell);
                }
                shell.request_redraw();
                if first { Fate::Taken(lost) } else { Fate::Spent }
            }
            Step::Lifted(phase) => {
                shell.request_redraw();
                if state.drag.is_some() {
                    let up = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
                    self.drag(state, &up, layout, pointer, shell);
                    return Fate::Spent;
                }
                match (grasp, phase) {
                    (Grasp::Header(_), touch::Phase::Down | touch::Phase::Held) => Fate::Pass,
                    _ => Fate::Spent,
                }
            }
            Step::Lost => {
                // Called off: a tiled pane slides back, a layer goes back,
                // and a border stays where it was last asked to be.
                if let Some(Drag::Pane { phase, .. }) = &mut state.drag {
                    *phase = Going::CalledOff;
                    let up = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
                    self.drag(state, &up, layout, pointer, shell);
                }
                state.drag = None;
                shell.invalidate_layout();
                shell.request_redraw();
                Fate::Taken(lost)
            }
        }
    }

    /// The pane whose header is at `point`, tiled or floating.
    fn header_under(&self, layout: Layout<'_>, point: Point) -> Option<&str> {
        let rects = Self::laid_out(layout);
        let index = rects.iter().rposition(|rect| rect.contains(point))?;
        let floating = self.floats.iter().any(|float| float.panes.contains(&index));
        header_at(&self.panes, &rects, floating, point, self.touch)
    }

    /// A pointer event that is a drag's to take. Whether the event is spent.
    fn drag(
        &self,
        state: &mut Hold,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        shell: &mut Shell<'_, Message>,
    ) -> bool {
        if matches!(state.drag, Some(Drag::Pane { .. })) {
            return self.drag_pane(state, event, layout, shell);
        }
        let area = layout.bounds();
        let size = area.size();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if state.drag.is_none() => {
                cursor.position_in(area).is_some_and(|point| self.grab(state, layout, point, 0.0))
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) if state.drag.is_some() => {
                let point = Point::new(position.x - area.x, position.y - area.y);
                self.drag_to(state, point, size, false, shell);
                true
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if state.drag.is_some() => {
                // Where the pointer let go, or where it last was when the
                // window no longer knows.
                let point = cursor.position_from(area.position()).or(match &state.drag {
                    Some(Drag::Header { from, by, .. }) => Some(Point::new(from.x + by.x, from.y + by.y)),
                    _ => None,
                });
                if let Some(point) = point {
                    self.drag_to(state, point, size, true, shell);
                }
                if let Some(Drag::Header { layer_id, bounds, by, .. }) = state.drag.take()
                    && by != Vector::ZERO
                {
                    state.held = Some(Held { layer_id, bounds, by });
                }
                shell.invalidate_layout();
                shell.request_redraw();
                true
            }
            _ => false,
        }
    }

    /// The pointer is at `point`: ask for what that moves, and for a layer,
    /// on release only, where it ended up.
    fn drag_to(
        &self,
        state: &mut Hold,
        point: Point,
        size: Size,
        release: bool,
        shell: &mut Shell<'_, Message>,
    ) {
        match &mut state.drag {
            Some(Drag::Gap { direction, before, after, grab, sent }) => {
                let Some(border) = self.borders.iter().find(|border| {
                    border.direction == *direction
                        && border.before_block == *before
                        && border.after_block == *after
                }) else {
                    // The layout moved on under the drag: nothing to hold.
                    state.drag = None;
                    return;
                };
                let ratio = ratio_at(border, size, point, *grab);
                // A move that is under a device pixel is not worth a call; the
                // release sends whatever is left.
                let worth = if release { 0.5 } else { 1.0 / self.scale.max(1.0) };
                if (ratio - *sent).abs() * axis_len(border, size) >= worth {
                    *sent = ratio;
                    shell.publish(Message::ResizePane {
                        direction: *direction,
                        before: before.clone(),
                        after: after.clone(),
                        ratio,
                    });
                }
            }
            Some(Drag::Header { layer_id, bounds, from, by }) => {
                let moved = moved_bounds(*bounds, Vector::new(point.x - from.x, point.y - from.y), size);
                let snap = |pixels: f64| {
                    let scale = f64::from(self.scale.max(1.0));
                    ((pixels * scale).round() / scale) as f32
                };
                let to = Vector::new(
                    snap((moved[0] - f64::from(bounds.x)) * f64::from(size.width)),
                    snap((moved[1] - f64::from(bounds.y)) * f64::from(size.height)),
                );
                if to != *by {
                    *by = to;
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
                if release && *by != Vector::ZERO {
                    // Where the pointer took it, not where it was drawn: drawing is
                    // snapped to device pixels, which could leave a layer a pixel
                    // short of the window's edge it was dragged against.
                    let bounds = moved;
                    shell.publish(Message::ResizeLayer { layer_id: layer_id.clone(), bounds });
                }
            }
            Some(Drag::Pane { .. }) | None => {}
        }
    }
}

impl<'a> Widget<Message, Theme, Renderer> for SplitLayout<'a> {
    fn tag(&self) -> iced::advanced::widget::tree::Tag {
        iced::advanced::widget::tree::Tag::of::<Hold>()
    }

    fn state(&self) -> iced::advanced::widget::tree::State {
        iced::advanced::widget::tree::State::new(Hold::default())
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        let area = limits.max();
        // A layer being dragged, or let go of and not yet moved by the
        // server, is drawn where the pointer left it.
        let state = tree.state.downcast_mut::<Hold>();
        let now = Instant::now();
        state.settle(&self.floats, &self.panes, now);
        // A tiled pane's drag slides the panes to what a drop would give.
        // Without one they go straight to where the view has them.
        if state.slide.is_some() {
            let to = self.arrangement(state, area);
            if let Some(slide) = &mut state.slide {
                slide.aim(to, now);
                if slide.is_done(now) && state.dropped.is_none() && !matches!(state.drag, Some(Drag::Pane { .. })) {
                    state.slide = None;
                }
            }
        }
        let mut shift = vec![Vector::ZERO; self.panes.len()];
        for float in &self.floats {
            let by = state.shift_of(&float.layer_id);
            for pane in float.panes.clone() {
                if let Some(slot) = shift.get_mut(pane) {
                    *slot = by;
                }
            }
        }
        let slide = state.slide.clone();
        let slide = slide.as_ref();
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(&self.panes)
            .zip(shift)
            .map(|(((child, tree), pane), shift)| {
                let at = slide
                    .and_then(|slide| slide.at(&pane.block_id, now))
                    .unwrap_or_else(|| pane_rect(pane.rect, area, self.scale));
                let limits = layout::Limits::new(at.size(), at.size());
                child
                    .as_widget_mut()
                    .layout(tree, renderer, &limits)
                    .move_to(at.position() + shift)
            })
            .collect();
        layout::Node::with_children(area, nodes)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            self.children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
                .for_each(|((child, state), layout)| {
                    child.as_widget_mut().operate(state, layout, renderer, operation);
                });
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        mut cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        // A drag is the layout's own, before any pane's.
        let mut state = std::mem::take(tree.state.downcast_mut::<Hold>());
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event {
            self.animate(&state, *now, shell);
        }
        match event {
            Event::Touch(iced::touch::Event::FingerLifted { .. }) if !self.touch => {
                shell.publish(Message::Touching(true));
            }
            Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::ButtonPressed(_)) if self.touch => {
                shell.publish(Message::Touching(false));
            }
            _ => {}
        }
        let fate = match self.fingers(&mut state, event, layout, cursor, shell) {
            Fate::Pass if self.drag(&mut state, event, layout, cursor, shell) => Fate::Spent,
            fate => fate,
        };
        *tree.state.downcast_mut::<Hold>() = state;
        let taken = match fate {
            Fate::Pass => None,
            Fate::Spent => {
                shell.capture_event();
                return;
            }
            Fate::Taken(lost) => Some(lost),
        };
        if let Some(lost) = &taken {
            for ((child, tree), layout) in self.children.iter_mut().zip(&mut tree.children).zip(layout.children()) {
                child.as_widget_mut().update(tree, lost, layout, cursor, renderer, clipboard, shell, viewport);
            }
            shell.capture_event();
            return;
        }

        // Front to back, and a pane the pointer is over hides it from the
        // ones behind, so a floating layer is not also a click on what is
        // under it.
        for ((child, tree), layout) in self
            .children
            .iter_mut()
            .rev()
            .zip(tree.children.iter_mut().rev())
            .zip(layout.children().rev())
        {
            child.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
            if shell.is_event_captured() {
                return;
            }
            if cursor.is_over(layout.bounds()) && !cursor.is_levitating() {
                cursor = cursor.levitate();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        mut cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        // While a drag is held the pointer stays what it took hold of, wherever it
        // has gone.
        match &tree.state.downcast_ref::<Hold>().drag {
            Some(Drag::Gap { direction: session::Direction::Horizontal, .. }) => {
                return mouse::Interaction::ResizingHorizontally;
            }
            Some(Drag::Gap { .. }) => return mouse::Interaction::ResizingVertically,
            Some(Drag::Header { .. }) => return mouse::Interaction::Move,
            Some(Drag::Pane { phase: Going::Moving, .. }) => return mouse::Interaction::Grabbing,
            Some(Drag::Pane { .. }) | None => {}
        }
        let origin = cursor;
        for ((child, tree), layout) in self
            .children
            .iter()
            .rev()
            .zip(tree.children.iter().rev())
            .zip(layout.children().rev())
        {
            let interaction =
                child.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer);
            if interaction != mouse::Interaction::None {
                return interaction;
            }
            if cursor.is_over(layout.bounds()) && !cursor.is_levitating() {
                cursor = cursor.levitate();
            }
        }
        match self.grip(layout, origin) {
            Some(grip) => grip_cursor(&grip),
            None if self.handle(layout, origin).is_some() => mouse::Interaction::Grab,
            None => mouse::Interaction::None,
        }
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
        let window = *viewport;
        let Some(viewport) = layout.bounds().intersection(viewport) else { return };
        // Which pane the pointer is really over: the front-most one holding
        // it. The panes behind it draw without a cursor, so none of them
        // lights up a hover under a layer that floats above.
        let hit = if cursor.is_over(layout.bounds()) {
            layout
                .children()
                .enumerate()
                .filter(|(_, layout)| cursor.is_over(layout.bounds()))
                .map(|(index, _)| index)
                .last()
        } else {
            None
        };

        let state = tree.state.downcast_ref::<Hold>();
        let sliding = state.slide.is_some();
        // The pane being moved, or just dropped, passes in front of the rest.
        let front = state
            .lifted()
            .or(state.dropped.as_ref().map(|dropped| dropped.block_id.as_str()))
            .and_then(|block_id| self.panes.iter().position(|pane| pane.block_id == block_id));
        let mut order: Vec<_> =
            self.children.iter().zip(&tree.children).zip(layout.children()).enumerate().collect();
        order.sort_by_key(|(index, _)| Some(*index) == front);

        for (index, ((child, tree), layout)) in order {
            let cursor =
                if sliding || hit.is_some_and(|hit| index < hit) { Cursor::Unavailable } else { cursor };
            if state.lifted().is_some() && Some(index) == front {
                // The window's own viewport: at the area's edge the shadow
                // falls in the padding around it.
                renderer.with_layer(window, |renderer| draw_drag_shadow(renderer, layout.bounds()));
            }
            // A layer apiece: a renderer paints a layer's quads before its
            // geometry, so a floating pane drawn into its neighbour's layer
            // would sit *under* that neighbour's grid.
            renderer.with_layer(viewport, |renderer| {
                child.as_widget().draw(tree, renderer, theme, style, layout, cursor, &viewport);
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
        overlay::from_children(&mut self.children, tree, layout, renderer, viewport, translation)
    }
}

impl<'a> From<SplitLayout<'a>> for Element<'a, Message> {
    fn from(layout: SplitLayout<'a>) -> Self {
        Element::new(layout)
    }
}

// ---------------------------------------------------------------------------
// A control that changes its look under the pointer
// ---------------------------------------------------------------------------

/// A fixed square holding one of two looks, centred: the second while the
/// pointer is over the square.
///
/// A button styles its own background on hover, but not what it holds, and a
/// glyph is drawn in one colour for good. This is the other half.
pub(crate) struct Swap<'a> {
    pub(crate) side: f32,
    pub(crate) rest: Element<'a, Message>,
    pub(crate) hover: Element<'a, Message>,
}

impl<'a> Widget<Message, Theme, Renderer> for Swap<'a> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.rest), Tree::new(&self.hover)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.rest, &self.hover]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.side), Length::Fixed(self.side))
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, _limits: &layout::Limits) -> layout::Node {
        let side = Size::new(self.side, self.side);
        let inner = layout::Limits::new(Size::ZERO, side);
        let mut rest = self.rest.as_widget_mut().layout(&mut tree.children[0], renderer, &inner);
        let mut hover = self.hover.as_widget_mut().layout(&mut tree.children[1], renderer, &inner);
        for node in [&mut rest, &mut hover] {
            let at = Point::new((side.width - node.size().width) / 2.0, (side.height - node.size().height) / 2.0);
            *node = node.clone().move_to(at);
        }
        layout::Node::with_children(side, vec![rest, hover])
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
        let hovered = cursor.is_over(layout.bounds());
        let index = usize::from(hovered);
        let element = if hovered { &self.hover } else { &self.rest };
        let child = layout.children().nth(index).expect("both looks are laid out");
        element.as_widget().draw(&tree.children[index], renderer, theme, style, child, cursor, viewport);
    }
}

impl<'a> From<Swap<'a>> for Element<'a, Message> {
    fn from(swap: Swap<'a>) -> Self {
        Element::new(swap)
    }
}

// ---------------------------------------------------------------------------
// Building the pane area
// ---------------------------------------------------------------------------

/// What the panes are drawn from.
pub(crate) struct Panes<'a> {
    pub view: Option<&'a SessionView>,
    pub blocks: &'a HashMap<String, BlockView>,
    pub info: &'a HashMap<String, Arc<BlockInfo>>,
    /// The sub-row part of each block's scroll, in pixels.
    pub scroll: &'a HashMap<String, f32>,
    /// The pane the pointer is over.
    pub hover: Option<&'a str>,
    /// The pane that would take what is being dragged, were it let go of.
    pub landing: Option<&'a str>,
    /// The try at a drag that its pane had nothing for.
    pub nothing_lifted: Option<u64>,
    /// This client's own ID, and what each client calls itself.
    pub client: Option<&'a str>,
    pub labels: &'a HashMap<String, String>,
    pub status: &'a str,
    pub scale: f32,
    pub cell: (f32, f32),
    /// Draw the focused pane's first link as hovered, for `--open link:…`.
    pub staged_link_hover: bool,
    /// Show the development overlays (`--debug-overlays`).
    pub debug_overlays: bool,
    /// The pane area's size, which decides which headers fold their controls.
    pub area: Size,
    /// Whether a finger was the last thing to point at the window.
    pub touch: bool,
    /// The server is newer than this client.
    pub server_newer: bool,
}

/// What a pane says instead of drawing its block: a line, and a quieter one
/// under it. `None` for a block that is drawn.
pub(crate) fn instead_of(block: &session::BlockInfo, server_newer: bool) -> Option<(String, String)> {
    let name = match block.name() {
        "" => "This block",
        name => name,
    };
    // A block that is down says so first: what it would look like doesn't
    // matter until it is back.
    if let Some(down) = &block.availability {
        if down.is_starting() {
            return Some((format!("{name} is starting\u{2026}"), String::new()));
        }
        let why = if down.message.is_empty() { down.reason.replace('_', " ") } else { down.message.clone() };
        let mut letters = why.chars();
        let why = letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        });
        return Some((format!("{name} isn't available"), why));
    }
    if block.renderer().is_some() {
        return None;
    }
    let why = if server_newer {
        "The Rex server is newer than chicxulub. Updating chicxulub may help.".to_owned()
    } else {
        block.flavor.clone().unwrap_or_default()
    };
    Some((format!("chicxulub can't show {name} blocks yet"), why))
}

/// A pane's body when there is no block to draw in it.
fn notice<'a>(block_id: &str, (what, why): (String, String)) -> Element<'a, Message> {
    let tokens = tokens();
    let line = |content: String, color| {
        text(content)
            .font(BODY.font)
            .size(BODY.size)
            .line_height(Pixels(BODY.line_height))
            .color(rgb(color))
            .align_x(iced::Alignment::Center)
    };
    let mut lines = column![line(what, tokens.fg)].spacing(space::S1).align_x(iced::Alignment::Center);
    if !why.is_empty() {
        lines = lines.push(line(why, tokens.muted));
    }
    let body = container(lines)
        .padding(space::S3)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .clip(true);
    // There is no grid here to take the click that focuses a pane, or a hold.
    let body = mouse_area(body).on_press(Message::FocusBlock(block_id.to_owned()));
    menu::context_of_gridless(body, block_id)
}

impl<'a> Panes<'a> {
    /// The whole pane area, which fills whatever it is put in.
    pub(crate) fn view(self) -> Element<'a, Message> {
        let window = self.view.and_then(|view| view.active_window());
        let panes = window.map(|window| window.panes()).unwrap_or_default();
        let tokens = tokens();

        if panes.is_empty() {
            let message: Element<_> = if self.status.is_empty() {
                Space::new().into()
            } else {
                text(self.status.to_owned()).size(BODY.size).color(rgb(tokens.fg)).into()
            };
            return container(message)
                .padding(space::S2)
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        let children = panes
            .iter()
            .map(|pane| {
                let floating = !pane.zoomed
                    && window
                        .and_then(|window| window.layer_of(&pane.block_id))
                        .is_some_and(|layer| layer.kind != LayerKind::Tiled);
                self.pane(pane, floating, window)
            })
            .collect();
        let (borders, floats) = window.map(|window| window.arrangement()).unwrap_or_default();
        SplitLayout { window, panes, children, scale: self.scale, borders, floats, touch: self.touch }.into()
    }

    /// One pane: its frame, header and grid.
    fn pane(&self, pane: &Pane, floating: bool, window: Option<&session::Window>) -> Element<'a, Message> {
        let tokens = tokens();
        let id = pane.block_id.clone();
        let quiet = BlockInfo::default();
        let info = self.info.get(&pane.block_id).map(Arc::as_ref).unwrap_or(&quiet);
        let block = self.blocks.get(&pane.block_id);

        let owner = window
            .and_then(|window| window.block(&pane.block_id))
            .and_then(|block| block.owner.as_deref())
            .filter(|owner| self.client.is_some_and(|me| me != *owner))
            .map(|owner| {
                self.labels
                    .get(owner)
                    .cloned()
                    .unwrap_or_else(|| "another client".to_owned())
            });
        // Only a floating pane minimizes, and never the last one showing.
        let minimize = window
            .and_then(|window| Some(window.can_minimize(&window.layer_of(&pane.block_id)?.layer_id)))
            .unwrap_or(false);
        let head = header(
            pane,
            info,
            owner,
            block.map_or(0, |block| block.screen.display_offset),
            Controls {
                visible: pane.focused || self.hover == Some(pane.block_id.as_str()),
                minimize,
                touch: self.touch,
                folded: self.touch || pane_rect(pane.rect, self.area, self.scale).width < FOLD_WIDTH,
            },
            self.debug_overlays,
        );
        // A click on the header focuses the pane; one on the grid does the
        // same from the grid's own widget.
        let head: Element<_> = if pane.focused {
            head
        } else {
            mouse_area(head).on_press(Message::FocusBlock(id.clone())).into()
        };
        let head = menu::context_of_draggable(head, Target::PaneHeader(id.clone()));

        let described = window.and_then(|window| window.block(&pane.block_id));
        let instead = described.and_then(|block| instead_of(block, self.server_newer));
        let body: Element<_> = match instead {
            Some(lines) => notice(&pane.block_id, lines),
            None => GridBody {
                block_id: pane.block_id.clone(),
                screen: block.map(|block| &block.screen),
                offset: self.scroll.get(&pane.block_id).copied().unwrap_or(0.0),
                cell: self.cell,
                focused: pane.focused,
                staged_hover: self.staged_link_hover && pane.focused,
                owned: None,
                read_only: false,
                drags: described.is_some_and(|block| block.drag),
                nothing_lifted: self.nothing_lifted,
            }
            .into(),
        };
        let body = container(body)
            .padding(body_padding())
            .width(Length::Fill)
            .height(Length::Fill);

        let content = column![head, body].width(Length::Fill).height(Length::Fill);
        let landing = self.landing == Some(pane.block_id.as_str());
        let framed: Element<_> = if pane.zoomed {
            // `border-style: double`, which iced has no such thing as: two
            // 1px `fg` lines with a 1px gap between, as two nested borders.
            let line = if landing { tokens.accent } else { tokens.fg };
            let inner = container(content)
                .padding(1.0)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border { color: rgb(line), width: 1.0, radius: 7.0.into() },
                    ..container::Style::default()
                });
            container(inner)
                .padding(2.0)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(rgb(tokens.term_bg))),
                    border: Border {
                        color: rgb(line),
                        width: 1.0,
                        radius: metrics::RADIUS_PANE.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        } else {
            let (color, width) = if landing {
                (tokens.accent, 2.0)
            } else if pane.focused || floating {
                (tokens.fg, 2.0)
            } else {
                (tokens.line, 1.0)
            };
            container(content)
                .padding(FRAME)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(rgb(tokens.term_bg))),
                    border: Border { color: rgb(color), width, radius: metrics::RADIUS_PANE.into() },
                    shadow: if floating {
                        tokens.panel_shadow.to_iced()
                    } else {
                        iced::Shadow::default()
                    },
                    ..container::Style::default()
                })
                .into()
        };

        let framed = mouse_area(framed)
            .on_enter(Message::HoverPane(id.clone()))
            .on_exit(Message::UnhoverPane(id.clone()));
        menu::context(framed, Target::Pane(id))
    }
}

// ---------------------------------------------------------------------------
// The header
// ---------------------------------------------------------------------------

/// The state a header's one icon shows, and what its tooltip says.
///
/// When several records are rolled up, the most urgent wins: blocked, error,
/// working, done. (The most urgent *for a tab* is a different order, which
/// `State::urgency` keeps.)
pub(crate) fn rolled_up(info: &BlockInfo) -> Option<(State, String)> {
    let rank = urgency;
    let record = info
        .status
        .iter()
        .filter(|record| record.state != State::Idle)
        .max_by(|a, b| {
            rank(a.state)
                .cmp(&rank(b.state))
                .then_with(|| a.updated_at.cmp(&b.updated_at))
        })?;
    Some((record.state, status_words(record)))
}

/// How urgent a state is in the order a person reads them: blocked, error,
/// working, done. Higher is louder.
pub(crate) fn urgency(state: State) -> u8 {
    match state {
        State::Blocked => 4,
        State::Error => 3,
        State::Working => 2,
        State::Done => 1,
        State::Idle => 0,
    }
}

/// The word, and the record's detail after it.
fn status_words(record: &StatusRecord) -> String {
    let word = match record.state {
        State::Blocked => "Blocked",
        State::Error => "Error",
        State::Working => "Working",
        State::Done => "Done",
        State::Idle => "Idle",
    };
    let detail = match (record.state, record.kind) {
        (State::Blocked, Some(kind)) => kind.label(),
        _ => record.msg.as_str(),
    };
    if detail.is_empty() { word.to_owned() } else { format!("{word} \u{b7} {detail}") }
}

/// The ports a terminal is listening on, shortest useful form first.
pub(crate) fn ports_label(info: &BlockInfo) -> String {
    let mut ports: Vec<u16> = info.ports.iter().map(|port| port.port).collect();
    ports.sort_unstable();
    ports.dedup();
    match ports.as_slice() {
        [] => String::new(),
        [one] => format!(":{one}"),
        [first, rest @ ..] => format!(":{first} +{}", rest.len()),
    }
}

fn small<'a>(content: String, color: Color) -> Element<'a, Message> {
    text(content)
        .size(SMALL.size)
        .line_height(Pixels(SMALL.line_height))
        .font(SMALL.font)
        .color(color)
        .wrapping(iced::widget::text::Wrapping::None)
        .into()
}

fn header<'a>(
    pane: &Pane,
    info: &BlockInfo,
    owner: Option<String>,
    scrolled: usize,
    controls: Controls,
    debug_overlays: bool,
) -> Element<'a, Message> {
    let tokens = tokens();
    let id = pane.block_id.clone();

    // The name, then the directory after it, on one line. A title is what a
    // program said and the directory is where it is, so they only repeat each
    // other when the label was made *from* the directory.
    let label = info.label();
    let directory = info.directory().to_owned();
    let mut spans = vec![
        span::<(), _>(label.clone())
            .font(PANE_TITLE.font)
            .size(PANE_TITLE.size)
            .line_height(Pixels(PANE_TITLE.line_height))
            .color(rgb(if pane.focused { tokens.fg } else { tokens.muted })),
    ];
    if !directory.is_empty() && !label.ends_with(&directory) {
        spans.push(
            span(format!("  {directory}"))
                .font(BODY.font)
                .size(BODY.size)
                .line_height(Pixels(PANE_TITLE.line_height))
                .color(rgb(tokens.muted)),
        );
    }
    // TODO: iced's text has no ellipsis, so a title too long for the row is
    // cut off by the container's clip rather than ending in "…".
    let title = container(
        rich_text(spans)
            .wrapping(iced::widget::text::Wrapping::None)
            .width(Length::Shrink),
    )
    .width(Length::Fill)
    .clip(true);

    let mut head = row![title]
        .spacing(space::S2)
        .align_y(iced::Alignment::Center)
        .height(Length::Fixed(metrics::PANE_HEADER_HEIGHT));

    if let Some(owner) = owner {
        // TODO: the design draws this border dashed; iced 0.14's `Border`
        // has no dash style, so it is solid `line` here.
        head = head.push(
            button(small(format!("Size from {owner}"), rgb(tokens.muted)))
                .padding(Padding::from([0.0, space::S1]))
                .style(move |_, _| button::Style {
                    background: None,
                    text_color: rgb(tokens.muted),
                    border: Border {
                        color: rgb(tokens.line),
                        width: 1.0,
                        radius: metrics::RADIUS_POP.into(),
                    },
                    ..button::Style::default()
                })
                .on_press(Message::OwnBlock(id.clone())),
        );
    }
    // The scrollback counter is a debugging aid, so it is drawn only when
    // `--debug-overlays` is passed. Nothing else on screen indicates that a
    // pane is scrolled back.
    if debug_overlays && scrolled > 0 {
        head = head.push(small(format!("\u{2191}{scrolled}"), rgb(tokens.muted)));
    }
    let ports = ports_label(info);
    if !ports.is_empty() {
        head = head.push(small(ports, rgb(tokens.muted)));
    }
    if let Some((state, words)) = rolled_up(info)
        && let Some(icon) = icons::status_badge::<Message>(state, &tokens)
    {
        head = head.push(
            tooltip(
                icon,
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
                tooltip::Position::Bottom,
            )
            .gap(space::S1),
        );
    }
    head = head.push(controls_row(&id, controls));

    container(head)
        .padding(Padding { top: 0.0, right: space::S1, bottom: 0.0, left: space::S3 })
        .width(Length::Fill)
        .height(Length::Fixed(metrics::PANE_HEADER_HEIGHT))
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.bg))),
            // The frame's own corner, less what the frame takes.
            border: Border {
                radius: border::top(metrics::RADIUS_PANE - FRAME),
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Which controls a header has, and how.
#[derive(Debug, Clone, Copy)]
struct Controls {
    visible: bool,
    /// A floating pane that can be minimized.
    minimize: bool,
    /// Sized for a finger.
    touch: bool,
    /// Only the menu and close: the menu has the rest.
    folded: bool,
}

/// Split right, split down, zoom, then minimize on a floating pane that can be,
/// then the pane's menu, then close. When they are not to show they are spaces
/// of the same size, so the row never changes width.
fn controls_row<'a>(block_id: &str, show: Controls) -> Element<'a, Message> {
    let tokens = tokens();
    let (muted, fg) = (rgb(tokens.muted), rgb(tokens.fg));
    let mut controls = row![].spacing(CONTROL_GAP);
    let size = if show.touch { TOUCH_CONTROL } else { Size::new(CONTROL, CONTROL) };

    if !show.visible {
        let count = if show.folded { 2 } else { 5 + usize::from(show.minimize) };
        for _ in 0..count {
            controls = controls.push(Space::new().width(size.width).height(size.height));
        }
        return controls.into();
    }

    let glyph = |kind: Glyph, color: Color| icons::glyph::<Message>(kind, CONTROL_GLYPH, color);
    let on = |action: Action| Message::PaneAction { block_id: block_id.to_owned(), action };
    let item = |rest: Element<'a, Message>, hover: Element<'a, Message>, press: Message| {
        button(container(Swap { side: CONTROL, rest, hover }).center(Length::Fill))
            .padding(0.0)
            .width(size.width)
            .height(size.height)
            .style(move |_, status| button::Style {
                background: matches!(status, button::Status::Hovered | button::Status::Pressed)
                    .then(|| Background::Color(rgb(tokens.raised))),
                text_color: fg,
                border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                ..button::Style::default()
            })
            .on_press(press)
    };
    // The close control is a typed ×, as in the design's own markup; only the
    // split and zoom controls are drawn.
    let cross = |color: Color| -> Element<'a, Message> {
        text("\u{d7}").size(16.0).line_height(Pixels(16.0)).color(color).into()
    };

    if !show.folded {
        controls = controls
            .push(item(
                glyph(Glyph::SplitRight, muted),
                glyph(Glyph::SplitRight, fg),
                on(Action::Split(Direction::Right)),
            ))
            .push(item(
                glyph(Glyph::SplitDown, muted),
                glyph(Glyph::SplitDown, fg),
                on(Action::Split(Direction::Down)),
            ))
            .push(item(glyph(Glyph::Zoom, muted), glyph(Glyph::Zoom, fg), on(Action::ZoomPane)));
        if show.minimize {
            controls = controls.push(item(
                glyph(Glyph::MinimizePane, muted),
                glyph(Glyph::MinimizePane, fg),
                on(Action::MinimizeFloating),
            ));
        }
    }
    // It opens on a click by itself: the button only looks pressed.
    let more = item(glyph(Glyph::Kebab, muted), glyph(Glyph::Kebab, fg), Message::Menu(menu::Msg::Keep));
    controls = controls.push(menu::opener(
        crate::components::named(more, "Pane menu"),
        Target::PaneHeader(block_id.to_owned()),
    ));
    controls = controls.push(item(cross(muted), cross(fg), on(Action::ClosePane)));
    controls.into()
}

/// The width the five controls take, hidden or not. A tiled pane's header is a
/// drag handle up to here.
pub const CONTROLS_WIDTH: f32 = 5.0 * CONTROL + 4.0 * CONTROL_GAP;
/// A floating pane's six, with Minimize. Its header is a drag handle up to
/// here, even on the one pane that can't be minimized and so shows five.
pub const FLOATING_CONTROLS_WIDTH: f32 = 6.0 * CONTROL + 5.0 * CONTROL_GAP;

/// The width the controls take on a pane this wide.
pub fn controls_width(pane: f32, floating: bool, touch: bool) -> f32 {
    if touch {
        2.0 * TOUCH_CONTROL.width + CONTROL_GAP
    } else if pane < FOLD_WIDTH {
        2.0 * CONTROL + CONTROL_GAP
    } else if floating {
        FLOATING_CONTROLS_WIDTH
    } else {
        CONTROLS_WIDTH
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Rect;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn neighbours_end_up_one_gap_apart_and_outer_edges_take_no_inset() {
        let area = Size::new(1000.0, 600.0);
        let left = pane_rect(rect(0.0, 0.0, 0.5, 1.0), area, 1.0);
        let right = pane_rect(rect(0.5, 0.0, 0.5, 1.0), area, 1.0);
        assert_eq!(left.x, 0.0);
        assert_eq!(left.y, 0.0);
        assert_eq!(left.height, 600.0);
        assert_eq!(right.x + right.width, 1000.0);
        assert_eq!(right.x - (left.x + left.width), metrics::PANE_GAP);
    }

    #[test]
    fn edges_are_snapped_to_device_pixels() {
        let area = Size::new(1001.0, 601.0);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let at = pane_rect(rect(0.333, 0.5, 0.333, 0.5), area, scale);
            for edge in [at.x, at.y, at.x + at.width, at.y + at.height] {
                let device = edge * scale;
                assert!((device - device.round()).abs() < 1e-3, "{edge} at {scale}");
            }
        }
    }

    #[test]
    fn the_grid_loses_the_frame_header_and_inset_but_not_at_the_top() {
        let size = grid_area(Rectangle::new(Point::ORIGIN, Size::new(500.0, 400.0)), false);
        assert_eq!(size, Size::new(500.0 - 4.0 - 16.0, 400.0 - 4.0 - 32.0 - 8.0));
        let zoomed = grid_area(Rectangle::new(Point::ORIGIN, Size::new(500.0, 400.0)), true);
        assert_eq!(zoomed, Size::new(500.0 - 6.0 - 16.0, 400.0 - 6.0 - 32.0 - 8.0));
        assert_eq!(body_padding().top, 0.0);
    }

    #[test]
    fn a_state_is_rolled_up_in_urgency_order() {
        let record = |state| StatusRecord {
            id: String::new(),
            state,
            kind: None,
            progress: None,
            app: String::new(),
            effective_app: String::new(),
            title: String::new(),
            msg: String::new(),
            updated_at: String::new(),
        };
        let info = |states: &[State]| BlockInfo {
            status: states.iter().map(|state| record(*state)).collect(),
            ..BlockInfo::default()
        };
        let top = |states: &[State]| rolled_up(&info(states)).map(|(state, _)| state);
        assert_eq!(top(&[State::Done, State::Working, State::Error, State::Blocked]), Some(State::Blocked));
        assert_eq!(top(&[State::Done, State::Working, State::Error]), Some(State::Error));
        assert_eq!(top(&[State::Done, State::Working]), Some(State::Working));
        assert_eq!(top(&[State::Idle]), None);
        assert_eq!(top(&[]), None);
    }

    // --- dragging ---------------------------------------------------------

    /// A tiled layer split side by side, the right half split top and bottom,
    /// and a floating layer over the middle.
    fn nested() -> session::Window {
        serde_json::from_value(serde_json::json!({
            "window_id": "window:1",
            "layers": [
                {
                    "layer_id": "layer:tiled", "kind": "tiled", "bounds": [0, 0, 1, 1],
                    "layout": {"rect": [0, 0, 1, 1], "split": {
                        "split_id": "s1", "direction": "horizontal", "ratio": 0.5,
                        "before": {"rect": [0, 0, 0.5, 1], "block_id": "a"},
                        "after": {"rect": [0.5, 0, 0.5, 1], "split": {
                            "split_id": "s2", "direction": "vertical", "ratio": 0.25,
                            "before": {"rect": [0.5, 0, 0.5, 0.25], "block_id": "b"},
                            "after": {"rect": [0.5, 0.25, 0.5, 0.75], "block_id": "c"}
                        }}
                    }}
                },
                {
                    "layer_id": "layer:float", "kind": "floating", "bounds": [0.2, 0.3, 0.4, 0.3],
                    "layout": {"rect": [0.2, 0.3, 0.4, 0.3], "block_id": "d"}
                }
            ]
        }))
        .expect("a window")
    }

    const AREA: Size = Size { width: 1000.0, height: 600.0 };

    #[test]
    fn the_gap_is_exactly_what_the_panes_leave() {
        let window = nested();
        let (borders, _) = window.arrangement();
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let panes: Vec<(String, Rectangle)> = window
                .panes()
                .iter()
                .map(|pane| (pane.block_id.clone(), pane_rect(pane.rect, AREA, scale)))
                .collect();
            let rect_of = |id: &str| panes.iter().find(|(name, _)| name == id).unwrap().1;

            // Between `a` and the right half: the full height, one gap wide.
            let gap = gap_rect(&borders[0], AREA, scale).expect("a gap");
            let (a, b, c) = (rect_of("a"), rect_of("b"), rect_of("c"));
            assert_eq!(gap.x, a.x + a.width);
            assert_eq!(gap.x + gap.width, b.x);
            assert_eq!(gap.x + gap.width, c.x);
            assert_eq!(gap.width, metrics::PANE_GAP, "scale {scale}");
            assert_eq!((gap.y, gap.height), (0.0, AREA.height));

            // Between `b` and `c`: the right half's width, no more.
            let gap = gap_rect(&borders[1], AREA, scale).expect("a gap");
            assert_eq!(gap.y, b.y + b.height);
            assert_eq!(gap.y + gap.height, c.y);
            assert_eq!((gap.x, gap.width), (b.x, b.width));
        }
    }

    #[test]
    fn a_point_in_a_gap_finds_its_split_and_the_blocks_either_side() {
        let window = nested();
        let (borders, floats) = window.arrangement();
        // Only the tiled layer's panes are in the way; the float's is far off.
        let panes: Vec<Rectangle> = window.panes().iter().map(|p| pane_rect(p.rect, AREA, 1.0)).collect();
        let at = |x, y| grip_at(&borders, &floats, &panes, Point::new(x, y), AREA, 1.0, false, 0.0);

        // Left of the right half, high up: the outer split.
        let Some(Grip::Gap(outer)) = at(500.0, 20.0) else { panic!("no gap at the outer border") };
        assert_eq!(
            (outer.direction, outer.before_block.as_str(), outer.after_block.as_str()),
            (session::Direction::Horizontal, "a", "b")
        );
        // Between `b` and `c`: the nested one, top over bottom.
        let Some(Grip::Gap(inner)) = at(800.0, 150.0) else { panic!("no gap at the inner border") };
        assert_eq!(
            (inner.direction, inner.before_block.as_str(), inner.after_block.as_str()),
            (session::Direction::Vertical, "b", "c")
        );
        // They meet in a T and never overlap, so the outer one holds its whole
        // length. A pane is no grip; nor is
        // the pixel just outside a gap.
        assert!(matches!(at(500.0, 150.0), Some(Grip::Gap(border)) if border.direction == session::Direction::Horizontal));
        assert!(at(200.0, 100.0).is_none());
        assert!(at(495.9, 20.0).is_none());
        assert!(at(504.1, 20.0).is_none());
    }

    #[test]
    fn a_floating_layer_hides_the_gap_beneath_it() {
        let window = nested();
        let (borders, floats) = window.arrangement();
        let panes: Vec<Rectangle> = window.panes().iter().map(|p| pane_rect(p.rect, AREA, 1.0)).collect();
        // The float spans x 200..600 and y 180..360, over the outer gap at 496..504.
        assert!(matches!(
            grip_at(&borders, &floats, &panes, Point::new(500.0, 250.0), AREA, 1.0, false, 0.0),
            None
        ));
        assert!(matches!(
            grip_at(&borders, &floats, &panes, Point::new(500.0, 100.0), AREA, 1.0, false, 0.0),
            Some(Grip::Gap(_))
        ));
    }

    #[test]
    fn a_floating_header_is_a_handle_except_for_its_controls() {
        let window = nested();
        let (borders, floats) = window.arrangement();
        let panes: Vec<Rectangle> = window.panes().iter().map(|p| pane_rect(p.rect, AREA, 1.0)).collect();
        let float = panes[3];
        let at = |x, y| grip_at(&borders, &floats, &panes, Point::new(x, y), AREA, 1.0, false, 0.0);
        let header_y = float.y + FRAME + metrics::PANE_HEADER_HEIGHT / 2.0;
        assert!(matches!(at(float.x + 40.0, header_y), Some(Grip::Header(layer)) if layer.layer_id == "layer:float"));
        // On the controls, below the header, and a tiled pane's header: no.
        assert!(at(float.x + float.width - 20.0, header_y).is_none());
        assert!(at(float.x + 40.0, float.y + 60.0).is_none());
        assert!(at(20.0, 16.0).is_none());
    }

    #[test]
    fn a_pane_lands_on_the_side_of_the_edge_nearest_the_pointer() {
        use session::{Direction, Side};
        let window = nested();
        let panes = window.panes();
        let rects: Vec<Rectangle> = panes.iter().map(|p| pane_rect(p.rect, AREA, 1.0)).collect();
        let at = |block: &str, x, y| landing_at(&window, &panes, &rects, block, Point::new(x, y), AREA);
        let beside = |block: &str, x, y| match at(block, x, y).expect("somewhere to land") {
            Landing::Beside { anchor, direction, side } => Some((anchor, direction, side)),
            Landing::Stay => None,
        };

        // `b` over each edge of `a`, clear of the floating layer.
        assert_eq!(beside("b", 10.0, 300.0), Some(("a".into(), Direction::Horizontal, Side::Before)));
        assert_eq!(beside("b", 250.0, 10.0), Some(("a".into(), Direction::Vertical, Side::Before)));
        assert_eq!(beside("b", 250.0, 590.0), Some(("a".into(), Direction::Vertical, Side::After)));
        assert_eq!(beside("b", 490.0, 400.0), Some(("a".into(), Direction::Horizontal, Side::After)));
        // The floating pane is in front, so over it, it is the one to split.
        assert_eq!(beside("b", 210.0, 270.0), Some(("d".into(), Direction::Horizontal, Side::Before)));
        // Over a gap, the nearer pane counts: there is no dead strip.
        assert_eq!(beside("b", 497.0, 500.0).map(|to| to.0), Some("a".to_owned()));

        // Over itself, or on the side of its sibling it already has, it stays.
        assert_eq!(at("b", 800.0, 50.0), Some(Landing::Stay));
        assert_eq!(at("b", 750.0, 170.0), Some(Landing::Stay));
        // Outside the panes there is nowhere.
        assert_eq!(at("b", -5.0, 50.0), None);
        assert_eq!(at("b", 50.0, 700.0), None);
        // A floating pane isn't moved this way.
        assert_eq!(at("d", 10.0, 300.0), None);
    }

    #[test]
    fn a_slide_starts_where_the_panes_are_and_turns_without_a_jump() {
        let place = |x: f32| HashMap::from([("a".to_owned(), Rectangle { x, y: 0.0, width: 10.0, height: 10.0 })]);
        let start = Instant::now();
        let x = |slide: &Slide, at: Instant| slide.at("a", at).unwrap().x;
        let mut slide = Slide::resting(place(0.0), start);
        slide.aim(place(100.0), start);
        assert_eq!(x(&slide, start), 0.0);
        let half = start + SLIDE / 2;
        let midway = x(&slide, half);
        assert!(midway > 50.0 && midway < 100.0, "{midway}");
        // Aimed at where it is already going, it carries on.
        slide.aim(place(100.0), half);
        assert_eq!(x(&slide, half), midway);
        // Turned back part way, it leaves from where it is.
        slide.aim(place(0.0), half);
        assert_eq!(x(&slide, half), midway);
        assert_eq!(x(&slide, half + SLIDE), 0.0);
        assert!(slide.is_done(half + SLIDE));
    }

    #[test]
    fn the_ratio_is_the_pointer_in_the_splits_own_rectangle() {
        let window = nested();
        let (borders, _) = window.arrangement();
        // The outer split is the whole area: 1000 wide.
        let outer = &borders[0];
        assert_eq!(ratio_at(outer, AREA, Point::new(300.0, 0.0), 0.0), 0.3);
        // The inner one starts at x 500 and is 500 wide, and 600 tall.
        let inner = &borders[1];
        assert_eq!(ratio_at(inner, AREA, Point::new(0.0, 300.0), 0.0), 0.5);
        assert_eq!(ratio_at(inner, AREA, Point::new(900.0, 150.0), 0.0), 0.25);
        // Holding the gap off-centre doesn't move it until the pointer does.
        let gap = gap_rect(inner, AREA, 1.0).unwrap();
        let pointer = Point::new(700.0, gap.y + 3.0);
        let grab = grab_offset(inner, gap, pointer);
        assert_eq!(grab, -1.0);
        assert!((ratio_at(inner, AREA, pointer, grab) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_drag_never_takes_a_pane_to_nothing() {
        let window = nested();
        let (borders, _) = window.arrangement();
        let outer = &borders[0];
        let least = ratio_at(outer, AREA, Point::new(-500.0, 0.0), 0.0);
        let most = ratio_at(outer, AREA, Point::new(5000.0, 0.0), 0.0);
        assert!(least > 0.0 && most < 1.0);
        // At least a pane's worth either side, here 80px of 1000.
        assert_eq!((least, most), (0.08, 0.92));
        // A split too short to give 80px each way is held at 45%, not crossed.
        let short = session::Border { rect: session::Rect { x: 0.0, y: 0.0, w: 0.1, h: 1.0 }, ..outer.clone() };
        let (least, most) = (
            ratio_at(&short, AREA, Point::new(-10.0, 0.0), 0.0),
            ratio_at(&short, AREA, Point::new(900.0, 0.0), 0.0),
        );
        assert!(least <= most && least > 0.0 && most < 1.0, "{least} {most}");
    }

    #[test]
    fn a_block_that_cannot_be_drawn_says_why() {
        let block = |extra: serde_json::Value| {
            let mut value = serde_json::json!({
                "block_id": "b", "label": "Weather", "flavor": "com.example.weather",
                "creator_name": "com.example",
            });
            for (key, extra) in extra.as_object().expect("an object") {
                value[key] = extra.clone();
            }
            serde_json::from_value::<session::BlockInfo>(value).expect("a block")
        };
        let terminal = serde_json::json!({"ui": ["terminal"]});
        assert_eq!(instead_of(&block(terminal), true), None);

        let unknown = block(serde_json::json!({"ui": ["hologram"]}));
        let (what, why) = instead_of(&unknown, false).expect("a notice");
        assert_eq!(what, "chicxulub can't show Weather blocks yet");
        assert_eq!(why, "com.example.weather");
        // Only a newer server makes an update worth suggesting.
        let (_, why) = instead_of(&unknown, true).expect("a notice");
        assert!(why.contains("Updating chicxulub"), "{why}");

        // Being down comes first, in the server's own words.
        let down = block(serde_json::json!({
            "availability": {"state": "unavailable", "reason": "x", "message": "the plugin crashed"},
        }));
        assert_eq!(
            instead_of(&down, true),
            Some(("Weather isn't available".to_owned(), "The plugin crashed".to_owned()))
        );
        let starting = block(serde_json::json!({"availability": {"state": "starting"}}));
        assert_eq!(instead_of(&starting, true).expect("a notice").0, "Weather is starting\u{2026}");
    }

    #[test]
    fn a_dragged_layer_stays_inside_the_window_in_fractions() {
        let bounds = session::Rect { x: 0.2, y: 0.3, w: 0.4, h: 0.3 };
        // 100px right and 60px down of 1000 by 600.
        assert_eq!(moved_bounds(bounds, Vector::new(100.0, 60.0), AREA), [0.3, 0.4, 0.4, 0.3]);
        // Far off every edge: pinned against it, size unchanged.
        let far = moved_bounds(bounds, Vector::new(9999.0, 9999.0), AREA);
        assert_eq!(far, [0.6, 0.7, 0.4, 0.3]);
        let far = moved_bounds(bounds, Vector::new(-9999.0, -9999.0), AREA);
        assert_eq!(far, [0.0, 0.0, 0.4, 0.3]);
        for [x, y, w, h] in [far, moved_bounds(bounds, Vector::new(333.3, -41.7), AREA)] {
            assert!(x >= 0.0 && y >= 0.0 && x + w <= 1.0 + 1e-12 && y + h <= 1.0 + 1e-12);
        }
    }

    #[test]
    fn a_finger_takes_a_gap_from_beside_it_but_not_from_over_a_panes_controls() {
        let window = nested();
        let (borders, floats) = window.arrangement();
        let panes: Vec<Rectangle> = window.panes().iter().map(|p| pane_rect(p.rect, AREA, 1.0)).collect();
        let near = |x, y, reach| grip_at(&borders, &floats, &panes, Point::new(x, y), AREA, 1.0, false, reach);
        let border = borders.iter().find(|border| border.direction == session::Direction::Horizontal).unwrap();
        let gap = gap_rect(border, AREA, 1.0).unwrap();
        let beside = gap.x - TOUCH_REACH + 1.0;
        // Above the floating pane, which covers the gap further down.
        let clear = gap.y + 100.0;
        assert_eq!(near(beside, clear, 0.0), None, "a pointer has to be on it");
        assert_eq!(near(beside, clear, TOUCH_REACH), Some(Grip::Gap(border)));
        assert_eq!(near(gap.x - TOUCH_REACH - 1.0, clear, TOUCH_REACH), None);
        // The close button of the pane on its left ends right beside it.
        assert_eq!(near(beside, 15.0, TOUCH_REACH), None);
    }
}
