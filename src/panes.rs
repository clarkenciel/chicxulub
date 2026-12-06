//! The pane area: where each pane goes, and what a pane is made of.
//!
//! [`SplitLayout`] is a widget that only *positions* children, one per pane,
//! each at its pixel rectangle. A pane itself is an ordinary widget subtree —
//! a framed container holding a header row and a [`GridBody`] — so hover,
//! buttons and tooltips are iced's own. The one thing that has to be a custom
//! widget is the grid, which clips; see `src/grid.rs`.
//!
//! The gap between panes is the window ground showing through, and nothing is
//! ever drawn in it.

use crate::actions::{Action, Direction};
use crate::blockinfo::{BlockInfo, State, StatusRecord};
use crate::grid::GridBody;
use crate::icons::{self, Glyph};
use crate::session::{self, LayerKind, Pane, SessionView};
use crate::theme::{self, BODY, PANE_TITLE, SMALL, Theme as Tokens, metrics, space};
use crate::ui::{BlockView, Message};
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::advanced::renderer::Renderer as _;
use iced::mouse::{self, Cursor};
use iced::widget::{
    Space, button, column, container, mouse_area, rich_text, row, span, text, tooltip,
};
use iced::{
    Background, Border, Color, Element, Event, Length, Padding, Pixels, Point, Rectangle,
    Renderer, Size, Theme, Vector, border,
};
use std::collections::HashMap;
use std::sync::Arc;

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

/// The area a pane's grid gets: its rectangle less the frame, the header and
/// the inset on every side. What the server has to be told the size is.
pub fn grid_area(rect: Rectangle, zoomed: bool) -> Size {
    let frame = if zoomed { FRAME_ZOOMED } else { FRAME };
    Size::new(
        (rect.width - 2.0 * frame - 2.0 * metrics::PANE_INSET).max(0.0),
        (rect.height - 2.0 * frame - metrics::PANE_HEADER_HEIGHT - 2.0 * metrics::PANE_INSET)
            .max(0.0),
    )
}

// ---------------------------------------------------------------------------
// The layout widget
// ---------------------------------------------------------------------------

/// Puts each child at its pane's rectangle and does nothing else.
struct SplitLayout<'a> {
    rects: Vec<session::Rect>,
    children: Vec<Element<'a, Message>>,
    scale: f32,
}

impl<'a> Widget<Message, Theme, Renderer> for SplitLayout<'a> {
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
        let nodes = self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(&self.rects)
            .map(|((child, tree), rect)| {
                let at = pane_rect(*rect, area, self.scale);
                let limits = layout::Limits::new(at.size(), at.size());
                child.as_widget_mut().layout(tree, renderer, &limits).move_to(at.position())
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
        mouse::Interaction::None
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

        for (index, ((child, tree), layout)) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .enumerate()
        {
            let cursor = if hit.is_some_and(|hit| index < hit) { Cursor::Unavailable } else { cursor };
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
struct Swap<'a> {
    side: f32,
    rest: Element<'a, Message>,
    hover: Element<'a, Message>,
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
    /// This client's own ID, and what each client calls itself.
    pub client: Option<&'a str>,
    pub labels: &'a HashMap<String, String>,
    pub status: &'a str,
    pub scale: f32,
    pub cell: (f32, f32),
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

        let rects = panes.iter().map(|pane| pane.rect).collect();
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
        SplitLayout { rects, children, scale: self.scale }.into()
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
        let controls = pane.focused || self.hover == Some(pane.block_id.as_str());
        let head = header(
            pane,
            info,
            owner,
            block.map_or(0, |block| block.screen.display_offset),
            controls,
        );
        // A click on the header focuses the pane; one on the grid does the
        // same from the grid's own widget.
        let head: Element<_> = if pane.focused {
            head
        } else {
            mouse_area(head).on_press(Message::FocusBlock(id.clone())).into()
        };

        let body = container(
            GridBody {
                block_id: pane.block_id.clone(),
                screen: block.map(|block| &block.screen),
                offset: self.scroll.get(&pane.block_id).copied().unwrap_or(0.0),
                cell: self.cell,
                focused: pane.focused,
            },
        )
        .padding(metrics::PANE_INSET)
        .width(Length::Fill)
        .height(Length::Fill);

        let content = column![head, body].width(Length::Fill).height(Length::Fill);
        let framed: Element<_> = if pane.zoomed {
            // `border-style: double`, which iced has no such thing as: two
            // 1px `fg` lines with a 1px gap between, as two nested borders.
            let inner = container(content)
                .padding(1.0)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    border: Border { color: rgb(tokens.fg), width: 1.0, radius: 7.0.into() },
                    ..container::Style::default()
                });
            container(inner)
                .padding(2.0)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(Background::Color(rgb(tokens.term_bg))),
                    border: Border {
                        color: rgb(tokens.fg),
                        width: 1.0,
                        radius: metrics::RADIUS_PANE.into(),
                    },
                    ..container::Style::default()
                })
                .into()
        } else {
            let (color, width) = if pane.focused || floating {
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

        mouse_area(framed)
            .on_enter(Message::HoverPane(id.clone()))
            .on_exit(Message::UnhoverPane(id))
            .into()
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
    let rank = |state: State| match state {
        State::Blocked => 4,
        State::Error => 3,
        State::Working => 2,
        State::Done => 1,
        State::Idle => 0,
    };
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
    controls: bool,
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
    // A scrolled-back pane isn't showing what the program is printing, and
    // nothing else on screen says so.
    if scrolled > 0 {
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

/// Split right, split down, zoom, close. When they are not to show they are
/// spaces of the same size, so the row never changes width.
fn controls_row<'a>(block_id: &str, visible: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let (muted, fg) = (rgb(tokens.muted), rgb(tokens.fg));
    let mut controls = row![].spacing(CONTROL_GAP);

    if !visible {
        for _ in 0..4 {
            controls = controls.push(Space::new().width(CONTROL).height(CONTROL));
        }
        return controls.into();
    }

    let glyph = |kind: Glyph, color: Color| icons::glyph::<Message>(kind, CONTROL_GLYPH, color);
    let on = |action: Action| Message::PaneAction { block_id: block_id.to_owned(), action };
    let item = |rest: Element<'a, Message>, hover: Element<'a, Message>, press: Message| {
        button(Swap { side: CONTROL, rest, hover })
            .padding(0.0)
            .width(CONTROL)
            .height(CONTROL)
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
        .push(item(glyph(Glyph::Zoom, muted), glyph(Glyph::Zoom, fg), on(Action::ZoomPane)))
        .push(item(cross(muted), cross(fg), on(Action::ClosePane)));
    controls.into()
}

/// The width the four controls take, hidden or not.
pub const CONTROLS_WIDTH: f32 = 4.0 * CONTROL + 3.0 * CONTROL_GAP;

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
    fn the_grid_loses_the_frame_header_and_inset() {
        let size = grid_area(Rectangle::new(Point::ORIGIN, Size::new(500.0, 400.0)), false);
        assert_eq!(size, Size::new(500.0 - 4.0 - 16.0, 400.0 - 4.0 - 32.0 - 16.0));
        let zoomed = grid_area(Rectangle::new(Point::ORIGIN, Size::new(500.0, 400.0)), true);
        assert_eq!(zoomed, Size::new(500.0 - 6.0 - 16.0, 400.0 - 6.0 - 32.0 - 16.0));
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
}
