//! The design system's drawn icons, as canvas widgets.
//!
//! Each icon is a few filled or stroked [`Path`]s in the design system's own
//! viewBox units, scaled to pixels when the icon is built. Stroke widths and
//! radii scale with it (a 1.75 stroke in a 16 viewBox is 1.75px at 16px and
//! about 1.53px at 14px). Rotations are applied to the points themselves, about
//! the pivot the SVG names, so nothing depends on the frame's transform stack.
//!
//! Dark theme only: a pop shape's outline is the same colour as its fill, so it
//! only fattens the shape. The one exception is the blocked bubble's dots, which
//! are `pop_ink` in both themes. Colours always come from [`Theme`].

use crate::blockinfo::State;
use crate::theme::{self, Theme};
use iced::mouse;
use iced::widget::canvas::{self, Canvas, Frame, Geometry, LineCap, LineJoin, Path, Stroke};
use iced::{Color, Element, Length, Point, Rectangle, Renderer};
use std::f32::consts::{FRAC_PI_2, TAU};

/// The chrome family's viewBox edge. Every chrome glyph and the bell are drawn
/// on this grid and scaled by `size / GRID`, so changing the grid here moves
/// the whole family together instead of leaving a stray literal behind.
pub const GRID: f32 = 16.0;

/// The family's stroke, in grid units so it scales with the geometry.
pub const STROKE: f32 = 1.75;

/// The status icons' own viewBox edge. They are a separate coloured set that
/// the design system draws on a 16 grid regardless of what the chrome uses, so
/// they keep a constant of their own rather than following `GRID`.
const STATUS_GRID: f32 = 16.0;

/// Which stroked chrome glyph, on the `GRID` square, to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    ChevronDown,
    /// `ChevronDown` turned 180 degrees about the middle of its box: what a
    /// disclosure shows while it is open.
    ChevronUp,
    ChevronRight,
    Minimize,
    Maximize,
    Close,
    SidebarPanel,
    Plus,
    Palette,
    SplitRight,
    SplitDown,
    Zoom,
    /// A floating pane's own minimize: one bar along the bottom. Not the
    /// window control, which is [`Glyph::Minimize`].
    MinimizePane,
    /// A small window over a line: a minimized floating pane, on the shelf.
    Floating,
    /// Three dots, one above another: a pane's menu.
    Kebab,
}

// ---------------------------------------------------------------------------
// Drawing model
// ---------------------------------------------------------------------------

/// One filled and/or stroked path, already in pixels.
struct Layer {
    path: Path,
    fill: Option<Color>,
    /// Colour and width in pixels, with round caps and joins.
    stroke: Option<(Color, f32)>,
}

/// A fixed-size icon: layers drawn in order.
struct Icon {
    layers: Vec<Layer>,
}

impl<M> canvas::Program<M> for Icon {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &Renderer,
        _theme: &iced::Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        for layer in &self.layers {
            if let Some(color) = layer.fill {
                frame.fill(&layer.path, color);
            }
            if let Some((color, width)) = layer.stroke {
                frame.stroke(
                    &layer.path,
                    Stroke::default()
                        .with_color(color)
                        .with_width(width)
                        .with_line_cap(LineCap::Round)
                        .with_line_join(LineJoin::Round),
                );
            }
        }
        vec![frame.into_geometry()]
    }
}

fn element<'a, M: 'a>(width: f32, height: f32, layers: Vec<Layer>) -> Element<'a, M> {
    Canvas::new(Icon { layers })
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .into()
}

/// Viewbox units to pixels, with an optional rotation about a pivot and an
/// offset applied after it (the error cross is `translate(8,8) rotate(45)`).
#[derive(Clone, Copy)]
struct Tx {
    scale: f32,
    pivot: (f32, f32),
    angle: f32,
    offset: (f32, f32),
}

impl Tx {
    fn new(scale: f32) -> Self {
        Self { scale, pivot: (0.0, 0.0), angle: 0.0, offset: (0.0, 0.0) }
    }

    /// `rotate(degrees cx cy)` in SVG: y runs down, so positive is clockwise.
    fn rotated(self, degrees: f32, cx: f32, cy: f32) -> Self {
        Self { pivot: (cx, cy), angle: degrees.to_radians(), ..self }
    }

    fn offset(self, x: f32, y: f32) -> Self {
        Self { offset: (x, y), ..self }
    }

    fn point(&self, x: f32, y: f32) -> Point {
        let (dx, dy) = (x - self.pivot.0, y - self.pivot.1);
        let (sin, cos) = self.angle.sin_cos();
        let rx = self.pivot.0 + dx * cos - dy * sin + self.offset.0;
        let ry = self.pivot.1 + dx * sin + dy * cos + self.offset.1;
        Point::new(rx * self.scale, ry * self.scale)
    }

    fn px(&self, units: f32) -> f32 {
        units * self.scale
    }
}

/// A path builder that takes viewBox coordinates and tracks the current point,
/// which SVG's endpoint arcs need.
struct Pen<'b> {
    b: &'b mut canvas::path::Builder,
    tx: Tx,
    cur: (f32, f32),
}

impl Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.b.move_to(self.tx.point(x, y));
        self.cur = (x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.b.line_to(self.tx.point(x, y));
        self.cur = (x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.b.quadratic_curve_to(self.tx.point(cx, cy), self.tx.point(x, y));
        self.cur = (x, y);
    }

    fn cubic_to(&mut self, c1: (f32, f32), c2: (f32, f32), to: (f32, f32)) {
        self.b.bezier_curve_to(
            self.tx.point(c1.0, c1.1),
            self.tx.point(c2.0, c2.1),
            self.tx.point(to.0, to.1),
        );
        self.cur = to;
    }

    fn close(&mut self) {
        self.b.close();
    }

    /// A circular arc about a centre, from angle `a0` to `a1` (radians, y down),
    /// starting at the current point. Cut into quarter turns of cubic Beziers.
    fn arc(&mut self, center: (f32, f32), r: f32, a0: f32, a1: f32) {
        let parts = ((a1 - a0).abs() / FRAC_PI_2).ceil().max(1.0);
        let step = (a1 - a0) / parts;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let at = |t: f32| (center.0 + r * t.cos(), center.1 + r * t.sin());
        let tangent = |t: f32| (-t.sin(), t.cos());
        for i in 0..parts as usize {
            let t0 = a0 + step * i as f32;
            let t1 = t0 + step;
            let (p0, p1) = (at(t0), at(t1));
            let (d0, d1) = (tangent(t0), tangent(t1));
            self.cubic_to(
                (p0.0 + k * r * d0.0, p0.1 + k * r * d0.1),
                (p1.0 - k * r * d1.0, p1.1 - k * r * d1.1),
                p1,
            );
        }
    }

    /// SVG's `a r r 0 large sweep x y`, with an absolute endpoint.
    fn arc_to(&mut self, to: (f32, f32), r: f32, large: bool, sweep: bool) {
        let from = self.cur;
        let mid = ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0);
        let half = ((to.0 - from.0) / 2.0, (to.1 - from.1) / 2.0);
        let dist = half.0.hypot(half.1);
        if dist < 1e-6 {
            return;
        }
        let height = (r * r - dist * dist).max(0.0).sqrt();
        let side = if large != sweep { 1.0 } else { -1.0 };
        let center = (
            mid.0 + side * height * (-half.1) / dist,
            mid.1 + side * height * half.0 / dist,
        );
        let a0 = (from.1 - center.1).atan2(from.0 - center.0);
        let mut a1 = (to.1 - center.1).atan2(to.0 - center.0);
        if sweep && a1 < a0 {
            a1 += TAU;
        } else if !sweep && a1 > a0 {
            a1 -= TAU;
        }
        self.arc(center, r, a0, a1);
        self.cur = to;
    }

    /// A rounded rectangle, clockwise from the top edge. Closed.
    fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        self.move_to(x + r, y);
        self.line_to(x + w - r, y);
        self.arc_to((x + w, y + r), r, false, true);
        self.line_to(x + w, y + h - r);
        self.arc_to((x + w - r, y + h), r, false, true);
        self.line_to(x + r, y + h);
        self.arc_to((x, y + h - r), r, false, true);
        self.line_to(x, y + r);
        self.arc_to((x + r, y), r, false, true);
        self.close();
    }

    fn circle(&mut self, cx: f32, cy: f32, r: f32) {
        self.move_to(cx + r, cy);
        self.arc((cx, cy), r, 0.0, TAU);
        self.close();
    }

    /// Lines through `points`, open or closed.
    fn polyline(&mut self, points: &[(f32, f32)], closed: bool) {
        let (first, rest) = points.split_first().expect("a polyline has points");
        self.move_to(first.0, first.1);
        for p in rest {
            self.line_to(p.0, p.1);
        }
        if closed {
            self.close();
        }
    }
}

fn path(tx: Tx, draw: impl FnOnce(&mut Pen)) -> Path {
    Path::new(|b| {
        let mut pen = Pen { b, tx, cur: (0.0, 0.0) };
        draw(&mut pen);
    })
}

fn filled(path: Path, color: Color) -> Layer {
    Layer { path, fill: Some(color), stroke: None }
}

fn stroked(path: Path, color: Color, width: f32) -> Layer {
    Layer { path, fill: None, stroke: Some((color, width)) }
}

fn both(path: Path, color: Color, width: f32) -> Layer {
    Layer { path, fill: Some(color), stroke: Some((color, width)) }
}

// ---------------------------------------------------------------------------
// Program Status
// ---------------------------------------------------------------------------

const STATUS_PX: f32 = 16.0;

/// A 16px Program Status icon. `None` for `State::Idle`, which shows nothing.
pub fn status_badge<'a, M: 'a>(state: State, theme: &Theme) -> Option<Element<'a, M>> {
    let layers = match state {
        State::Idle => return None,
        State::Working => hammer(theme),
        State::Blocked => blocked(theme),
        State::Done => done(theme),
        State::Error => error(theme),
    };
    Some(element(STATUS_PX, STATUS_PX, layers))
}

/// `rotate(-35 7.5 8)`; each shape is drawn as an outline (stroke 3) and then
/// as a fill on top. On dark both are `status_working`, so it only fattens.
fn hammer(theme: &Theme) -> Vec<Layer> {
    let tx = Tx::new(STATUS_PX / STATUS_GRID).rotated(-35.0, 7.5, 8.0);
    let color = theme::color(theme.status_working);
    let outline = theme::color(theme.status_working);
    let handle = || path(tx, |p| p.rounded_rect(6.6, 5.2, 1.8, 9.3, 0.9));
    let head = || {
        path(tx, |p| {
            p.move_to(3.0, 2.0);
            p.line_to(9.6, 2.0);
            p.line_to(12.0, 3.6);
            p.line_to(9.6, 5.2);
            p.line_to(3.0, 5.2);
            p.arc_to((2.1, 4.3), 0.9, false, true);
            p.line_to(2.1, 2.9);
            p.arc_to((3.0, 2.0), 0.9, false, true);
            p.close();
        })
    };
    let width = tx.px(3.0);
    vec![
        both(handle(), outline, width),
        both(head(), outline, width),
        filled(handle(), color),
        filled(head(), color),
    ]
}

/// `rotate(-10 8 8)`: a speech block with a tail and three `pop_ink` dots.
fn blocked(theme: &Theme) -> Vec<Layer> {
    let tx = Tx::new(STATUS_PX / STATUS_GRID).rotated(-10.0, 8.0, 8.0);
    let color = theme::color(theme.status_blocked);
    let ink = theme::color(theme.pop_ink);
    let r = 1.25;
    let bubble = path(tx, |p| {
        p.move_to(1.5 + r, 2.0);
        p.line_to(14.5 - r, 2.0);
        p.arc_to((14.5, 2.0 + r), r, false, true);
        p.line_to(14.5, 12.0 - r);
        p.arc_to((14.5 - r, 12.0), r, false, true);
        p.line_to(7.5, 12.0);
        p.line_to(3.5, 15.0);
        p.line_to(3.5, 12.0);
        p.line_to(1.5 + r, 12.0);
        p.arc_to((1.5, 12.0 - r), r, false, true);
        p.line_to(1.5, 2.0 + r);
        p.arc_to((1.5 + r, 2.0), r, false, true);
        p.close();
    });
    let mut layers = vec![both(bubble, color, tx.px(1.5))];
    for x in [5.25, 8.0, 10.75] {
        layers.push(filled(path(tx, |p| p.circle(x, 7.0, 1.1)), ink));
    }
    layers
}

/// A bare check: stroke only, no fill and no outline pass.
fn done(theme: &Theme) -> Vec<Layer> {
    let tx = Tx::new(STATUS_PX / STATUS_GRID);
    let check = path(tx, |p| p.polyline(&[(3.0, 8.5), (6.5, 12.0), (13.0, 4.5)], false));
    vec![stroked(check, theme::color(theme.status_done), tx.px(3.25))]
}

/// `translate(8 8) rotate(45)`: a 12-vertex plus, turned into an x.
fn error(theme: &Theme) -> Vec<Layer> {
    let tx = Tx::new(STATUS_PX / STATUS_GRID).rotated(45.0, 0.0, 0.0).offset(8.0, 8.0);
    let color = theme::color(theme.status_error);
    let cross = path(tx, |p| {
        p.polyline(
            &[
                (-2.5, -5.9), (2.5, -5.9), (2.5, -2.5), (5.9, -2.5), (5.9, 2.5), (2.5, 2.5),
                (2.5, 5.9), (-2.5, 5.9), (-2.5, 2.5), (-5.9, 2.5), (-5.9, -2.5), (-2.5, -2.5),
            ],
            true,
        );
    });
    vec![both(cross, color, tx.px(1.5))]
}

// ---------------------------------------------------------------------------
// Chrome glyphs
// ---------------------------------------------------------------------------

/// A stroked chrome glyph, drawn at `size` px in `color`.
///
/// Every glyph is stroked at `STROKE` grid units with round caps and joins and
/// no fill, so it is drawn for `GRID` and scales from there. Minimize and
/// Maximize are not in the design system's family (window buttons follow the
/// system decoration, and the integrated ones keep their own shapes); they are
/// the old 14-grid shapes moved by one unit to sit centred on the new grid.
pub fn glyph<'a, M: 'a>(kind: Glyph, size: f32, color: Color) -> Element<'a, M> {
    let tx = Tx::new(size / GRID);
    let width = tx.px(STROKE);
    let line = |points: &[(f32, f32)], closed: bool| {
        stroked(path(tx, |p| p.polyline(points, closed)), color, width)
    };
    // The pane outline of the sidebar and split glyphs: 12x10 at (2, 3).
    let frame = || stroked(path(tx, |p| p.rounded_rect(2.0, 3.0, 12.0, 10.0, 2.0)), color, width);

    let layers = match kind {
        Glyph::ChevronDown => vec![line(&[(4.0, 6.0), (8.0, 10.0), (12.0, 6.0)], false)],
        // The design system draws no up chevron, so this is the down chevron
        // turned half a turn about the middle of the box, as the doc says.
        Glyph::ChevronUp => vec![line(&[(4.0, 10.0), (8.0, 6.0), (12.0, 10.0)], false)],
        Glyph::ChevronRight => vec![line(&[(6.0, 4.0), (10.0, 8.0), (6.0, 12.0)], false)],
        Glyph::Minimize => vec![line(&[(5.0, 6.75), (8.0, 9.75), (11.0, 6.75)], false)],
        Glyph::Maximize => {
            vec![line(&[(8.0, 4.5), (11.5, 8.0), (8.0, 11.5), (4.5, 8.0)], true)]
        }
        Glyph::Close => vec![
            line(&[(4.0, 4.0), (12.0, 12.0)], false),
            line(&[(12.0, 4.0), (4.0, 12.0)], false),
        ],
        Glyph::SidebarPanel => vec![frame(), line(&[(6.5, 3.0), (6.5, 13.0)], false)],
        Glyph::SplitRight => vec![frame(), line(&[(8.0, 3.0), (8.0, 13.0)], false)],
        Glyph::SplitDown => vec![frame(), line(&[(2.0, 8.0), (14.0, 8.0)], false)],
        // Four corner arrows: two elbows and two diagonals.
        Glyph::Zoom => vec![
            line(&[(9.5, 3.0), (13.0, 3.0), (13.0, 6.5)], false),
            line(&[(13.0, 3.0), (9.0, 7.0)], false),
            line(&[(6.5, 13.0), (3.0, 13.0), (3.0, 9.5)], false),
            line(&[(3.0, 13.0), (7.0, 9.0)], false),
        ],
        Glyph::MinimizePane => vec![line(&[(3.5, 12.0), (12.5, 12.0)], false)],
        Glyph::Floating => vec![
            stroked(path(tx, |p| p.rounded_rect(4.0, 2.5, 8.0, 6.5, 1.5)), color, width),
            line(&[(3.0, 13.0), (13.0, 13.0)], false),
        ],
        Glyph::Kebab => [3.0, 8.0, 13.0]
            .map(|y| filled(path(tx, |p| p.circle(8.0, y, 1.5)), color))
            .into(),
        Glyph::Plus => vec![
            line(&[(8.0, 3.0), (8.0, 13.0)], false),
            line(&[(3.0, 8.0), (13.0, 8.0)], false),
        ],
        // A prompt: the `>` and the cursor's underscore.
        Glyph::Palette => vec![
            line(&[(3.0, 4.0), (7.0, 8.0), (3.0, 12.0)], false),
            line(&[(9.0, 12.0), (13.0, 12.0)], false),
        ],
    };
    element(size, size, layers)
}

// ---------------------------------------------------------------------------
// Bell and pointer
// ---------------------------------------------------------------------------

/// The bell's rendered size, which is also the palette button's.
pub const BELL_PX: f32 = 16.0;

/// The notification bell, 16px, in `color`: an outline when idle and filled
/// *and* stroked in the same colour when `lit`.
///
/// The caller picks the colour because the bell is always on screen: yellow
/// says the tray holds a notice, and a quiet control colour says it is empty.
/// The design system gives the lit bell a `pop_ink` edge on light grounds; we
/// ship dark only, where an edge of the fill's own colour is what it asks for.
pub fn bell<'a, M: 'a>(color: Color, lit: bool) -> Element<'a, M> {
    let tx = Tx::new(BELL_PX / GRID).rotated(-14.0, 8.0, 8.0);
    let width = tx.px(STROKE);
    let dome = path(tx, |p| {
        p.move_to(8.0, 2.6);
        p.cubic_to((10.4, 2.6), (11.7, 4.4), (11.7, 6.8));
        p.line_to(11.7, 8.9);
        p.line_to(13.2, 11.0);
        p.line_to(2.8, 11.0);
        p.line_to(4.3, 8.9);
        p.line_to(4.3, 6.8);
        p.cubic_to((4.3, 4.4), (5.6, 2.6), (8.0, 2.6));
        p.close();
    });
    // A half disc hanging below the lip, flat side up.
    let clapper = path(tx, |p| {
        p.move_to(6.6, 13.2);
        p.arc_to((9.4, 13.2), 1.4, false, false);
        p.close();
    });
    let layer = |path| if lit { both(path, color, width) } else { stroked(path, color, width) };
    element(BELL_PX, BELL_PX, vec![layer(dome), layer(clapper)])
}

/// The prompt's pointer arrow, 15x13px, `accent`.
pub fn pointer<'a, M: 'a>(theme: &Theme) -> Element<'a, M> {
    // The 30x26 viewBox at half size.
    let tx = Tx::new(0.5);
    let color = theme::color(theme.accent);
    // `matrix(-1 0 0 1 29 0)`: the design's left-pointing path, flipped to
    // point right.
    let f = |x: f32| 29.0 - x;
    let arrow = path(tx, |p| {
        p.move_to(f(3.0), 13.0);
        p.line_to(f(13.0), 3.0);
        p.quad_to(f(15.0), 2.0, f(15.0), 4.0);
        p.line_to(f(15.0), 7.5);
        p.line_to(f(23.0), 7.5);
        p.quad_to(f(26.0), 7.5, f(26.0), 10.5);
        p.line_to(f(26.0), 15.5);
        p.quad_to(f(26.0), 18.5, f(23.0), 18.5);
        p.line_to(f(15.0), 18.5);
        p.line_to(f(15.0), 22.0);
        p.quad_to(f(15.0), 24.0, f(13.0), 23.0);
        p.close();
    });
    element(15.0, 13.0, vec![both(arrow, color, tx.px(2.0))])
}

