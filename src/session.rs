//! The client's copy of one session's structure: windows, layers, splits and
//! blocks, as `session.view` reports them.
//!
//! The server does the layout arithmetic. Every node carries a `rect` of
//! `[x, y, w, h]` fractions of the **window** — not of its layer — so turning
//! the tree into pixel rectangles needs no split maths here.

use serde::Deserialize;

/// A rectangle in fractions of the window's width and height.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(from = "[f32; 4]")]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl From<[f32; 4]> for Rect {
    fn from([x, y, w, h]: [f32; 4]) -> Self {
        Self { x, y, w, h }
    }
}

impl Rect {
    pub const FULL: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    /// This rectangle in pixels, inside a pane of `width` by `height`.
    pub fn scale(&self, width: f32, height: f32) -> (f32, f32, f32, f32) {
        (self.x * width, self.y * height, self.w * width, self.h * height)
    }

    /// The two halves a split makes of this rectangle, the before one first
    /// and with `ratio` of it.
    pub fn split(&self, direction: Direction, ratio: f32) -> (Rect, Rect) {
        match direction {
            Direction::Horizontal => {
                let w = self.w * ratio;
                (Rect { w, ..*self }, Rect { x: self.x + w, w: self.w - w, ..*self })
            }
            Direction::Vertical => {
                let h = self.h * ratio;
                (Rect { h, ..*self }, Rect { y: self.y + h, h: self.h - h, ..*self })
            }
        }
    }
}

/// `null` where the reference says "array of objects or null".
///
/// `#[serde(default)]` covers a missing field but not an explicit `null`, and
/// several of these fields are documented as either.
pub(crate) fn null_as_empty<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Debug, Clone, Deserialize)]
pub struct SessionView {
    pub session_id: String,
    #[serde(default)]
    pub label: String,
    /// Goes up by one with every change, and jumps ahead after a server
    /// restart. Only ever compare revisions within one session.
    pub revision: u64,
    #[serde(default)]
    pub active_window_id: Option<String>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub windows: Vec<Window>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Window {
    pub window_id: String,
    #[serde(default)]
    pub label: String,
    /// Receives typing while the window is active.
    #[serde(default)]
    pub focused_block_id: Option<String>,
    #[serde(default)]
    pub zoomed_block_id: Option<String>,
    #[serde(default)]
    pub tiled_zoomed_block_id: Option<String>,
    /// Back to front. The first is the tiled layer, which fills the window.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Layer {
    pub layer_id: String,
    #[serde(default)]
    pub kind: LayerKind,
    pub bounds: Rect,
    #[serde(default)]
    pub state: Option<LayerState>,
    /// Null when the layer is empty.
    #[serde(default)]
    pub layout: Option<Node>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub blocks: Vec<BlockInfo>,
}

impl Layer {
    /// A minimized layer keeps its blocks running but isn't drawn.
    pub fn is_minimized(&self) -> bool {
        self.state == Some(LayerState::Minimized)
    }

    /// Drawn, and with a pane in it to draw.
    fn shows_a_pane(&self) -> bool {
        !self.is_minimized() && !self.blocks.is_empty()
    }
}

/// `tiled` fills the window; anything else is drawn as floating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    Tiled,
    #[default]
    #[serde(other)]
    Floating,
}

/// A state we don't know is drawn as normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerState {
    Minimized,
    #[default]
    #[serde(other)]
    Normal,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BlockInfo {
    pub block_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub creator_name: Option<String>,
    #[serde(default)]
    pub flavor: Option<String>,
    #[serde(default)]
    pub host_id: Option<String>,
    /// The client that owns the block, if any.
    #[serde(default)]
    pub owner: Option<String>,
    /// The kinds of user interface the block presents, in the order it prefers
    /// them. Empty when it presents none, and from a server older than
    /// revision 47, which never sends it.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub ui: Vec<String>,
    /// Why the block can't be used right now. `None` while it can.
    #[serde(default)]
    pub availability: Option<Availability>,
    /// Whether things can be dragged out of it.
    #[serde(default)]
    pub drag: bool,
    /// What can be dropped on it: kinds of thing, such as `file`, and media
    /// types.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub drop: Vec<String>,
}

/// Why a block can't be used, as the server says it: its plugin crashed, or
/// nothing offers its flavor any more.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Availability {
    /// `starting` or `unavailable`. Anything else counts as `unavailable`.
    pub state: String,
    #[serde(default)]
    pub reason: String,
    /// The reason as a sentence for a person.
    #[serde(default)]
    pub message: String,
}

impl Availability {
    pub fn is_starting(&self) -> bool {
        self.state == "starting"
    }
}

/// A way this client knows of drawing a block. A new kind of `ui` that is
/// worth supporting becomes a new variant here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renderer {
    /// A rio-vt grid, fed by the block's terminal data stream.
    Terminal,
}

/// The first kind of user interface in a block's or a flavor's `ui` that this
/// client knows how to draw.
pub fn renderer_of(ui: &[String]) -> Option<Renderer> {
    ui.iter().find_map(|kind| match kind.as_str() {
        "terminal" => Some(Renderer::Terminal),
        _ => None,
    })
}

/// The creator of every ordinary shell.
pub const TERMINAL_CREATOR: &str = "com.superlogical.terminal";

impl BlockInfo {
    /// How to draw the block: the first kind in its `ui` that this client
    /// knows, or `None` when it knows none of them.
    pub fn renderer(&self) -> Option<Renderer> {
        if self.ui.is_empty() {
            // A server that predates `ui` leaves it out of every block, and
            // the reference says to go by the creator then.
            return self.is_shell().then_some(Renderer::Terminal);
        }
        renderer_of(&self.ui)
    }

    /// Whether the block is drawn as a terminal, whoever makes it: a shell, a
    /// file browser, a plugin's block.
    pub fn is_terminal(&self) -> bool {
        self.renderer() == Some(Renderer::Terminal)
    }

    /// Whether this is an ordinary shell rather than another creator's block.
    pub fn is_shell(&self) -> bool {
        self.creator_name.as_deref() == Some(TERMINAL_CREATOR)
    }

    /// Whether the block can be drawn and called now.
    pub fn is_ready(&self) -> bool {
        self.availability.is_none()
    }

    /// What to call the block when it says nothing of itself. Its label is the
    /// short name of its flavor unless somebody chose another.
    pub fn name(&self) -> &str {
        if !self.label.is_empty() {
            return &self.label;
        }
        let flavor = self.flavor.as_deref().unwrap_or_default();
        flavor.rsplit('.').next().unwrap_or_default()
    }
}

/// A node of a layer's layout tree: either a block or a split.
#[derive(Debug, Clone)]
pub struct Node {
    pub rect: Rect,
    pub kind: NodeKind,
}

#[derive(Debug, Clone)]
pub enum NodeKind {
    Block(String),
    Split(Box<Split>),
    /// A node that is neither, which a newer server might send.
    Empty,
}

#[derive(Debug, Clone)]
pub struct Split {
    pub split_id: String,
    pub direction: Direction,
    pub ratio: f32,
    pub before: Node,
    pub after: Node,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Side by side.
    #[default]
    Horizontal,
    /// One above the other.
    Vertical,
}

/// Which half of a split a block takes, as `session.move_block` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The left or top half.
    Before,
    /// The right or bottom half.
    After,
}

// `layout` is `{rect, block_id}` or `{rect, split}`, so it is read through a
// shape that allows both and then narrowed.
#[derive(Deserialize)]
struct RawNode {
    rect: Rect,
    #[serde(default)]
    block_id: Option<String>,
    #[serde(default)]
    split: Option<RawSplit>,
}

#[derive(Deserialize)]
struct RawSplit {
    #[serde(default)]
    split_id: String,
    #[serde(default)]
    direction: Direction,
    #[serde(default)]
    ratio: f32,
    before: Box<RawNode>,
    after: Box<RawNode>,
}

impl From<RawNode> for Node {
    fn from(raw: RawNode) -> Self {
        let kind = match (raw.block_id, raw.split) {
            (Some(block_id), _) => NodeKind::Block(block_id),
            (None, Some(split)) => NodeKind::Split(Box::new(Split {
                split_id: split.split_id,
                direction: split.direction,
                ratio: split.ratio,
                before: Node::from(*split.before),
                after: Node::from(*split.after),
            })),
            (None, None) => NodeKind::Empty,
        };
        Node { rect: raw.rect, kind }
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        RawNode::deserialize(deserializer).map(Node::from)
    }
}

impl Node {
    /// The block at each leaf, with the rectangle it sits in.
    pub fn leaves(&self) -> Vec<(&str, Rect)> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect<'a>(&'a self, out: &mut Vec<(&'a str, Rect)>) {
        match &self.kind {
            NodeKind::Block(block_id) => out.push((block_id.as_str(), self.rect)),
            NodeKind::Split(split) => {
                split.before.collect(out);
                split.after.collect(out);
            }
            NodeKind::Empty => {}
        }
    }
}

/// One pane to draw, in window fractions.
#[derive(Debug, Clone, PartialEq)]
pub struct Pane {
    pub block_id: String,
    pub rect: Rect,
    pub layer_id: String,
    pub focused: bool,
    /// True for the pane a zoom draws over the whole window.
    pub zoomed: bool,
}

/// The border between the two halves of one split: what a drag on the gap
/// there needs to know.
#[derive(Debug, Clone, PartialEq)]
pub struct Border {
    pub direction: Direction,
    /// The split's own rectangle, which the ratio is a fraction of.
    pub rect: Rect,
    /// The two halves' rectangles. The gap lies between them.
    pub before: Rect,
    pub after: Rect,
    /// A block on each side. Any leaf will do: the server takes the innermost
    /// split in `direction` with the first on its before side and the second
    /// on its after side, and that is this one whichever leaves are named.
    pub before_block: String,
    pub after_block: String,
    /// Where the split is now.
    pub ratio: f32,
    /// The index of the first pane drawn over this border, so that a layer
    /// above it hides it.
    pub front: usize,
}

impl Border {
    fn of(node: &Node, split: &Split, front: usize) -> Option<Self> {
        Some(Border {
            direction: split.direction,
            rect: node.rect,
            before: split.before.rect,
            after: split.after.rect,
            before_block: split.before.first_block()?.to_owned(),
            after_block: split.after.first_block()?.to_owned(),
            ratio: split.ratio,
            front,
        })
    }
}

/// A floating layer as drawn: whose panes are which, and where it sits.
#[derive(Debug, Clone, PartialEq)]
pub struct Float {
    pub layer_id: String,
    pub bounds: Rect,
    /// Which of [`Window::panes`] belong to it.
    pub panes: std::ops::Range<usize>,
}

/// The least of a split either half may be given, as a fraction. The server
/// refuses 0 and 1, and a pane that thin is no use to anyone.
pub const MIN_RATIO: f32 = 0.05;

impl Node {
    /// The first block under this node, in reading order.
    pub fn first_block(&self) -> Option<&str> {
        match &self.kind {
            NodeKind::Block(block_id) => Some(block_id),
            NodeKind::Split(split) => {
                split.before.first_block().or_else(|| split.after.first_block())
            }
            NodeKind::Empty => None,
        }
    }

    /// Every split above a block, outermost first, each with its node.
    fn splits_above<'a>(&'a self, block_id: &str, out: &mut Vec<(&'a Node, &'a Split)>) -> bool {
        match &self.kind {
            NodeKind::Block(id) => id == block_id,
            NodeKind::Split(split) => {
                out.push((self, split));
                if split.before.splits_above(block_id, out)
                    || split.after.splits_above(block_id, out)
                {
                    return true;
                }
                out.pop();
                false
            }
            NodeKind::Empty => false,
        }
    }

    fn is_block(&self, block_id: &str) -> bool {
        matches!(&self.kind, NodeKind::Block(id) if id == block_id)
    }

    /// Every block under this node and where it would sit if the node filled
    /// `rect` and `moved` had gone to its half of `anchor`. The half beside
    /// `moved`'s old place takes the whole of their split, and every other
    /// split keeps its ratio.
    fn rects_after_move(
        &self,
        moved: &str,
        (anchor, direction, side): (&str, Direction, Side),
        rect: Rect,
        out: &mut Vec<(String, Rect)>,
    ) {
        let to = (anchor, direction, side);
        match &self.kind {
            NodeKind::Block(id) if id == anchor => {
                let (before, after) = rect.split(direction, 0.5);
                let (theirs, ours) = match side {
                    Side::Before => (after, before),
                    Side::After => (before, after),
                };
                out.push((id.clone(), theirs));
                out.push((moved.to_owned(), ours));
            }
            NodeKind::Block(id) => out.push((id.clone(), rect)),
            NodeKind::Split(split) if split.before.is_block(moved) => {
                split.after.rects_after_move(moved, to, rect, out);
            }
            NodeKind::Split(split) if split.after.is_block(moved) => {
                split.before.rects_after_move(moved, to, rect, out);
            }
            NodeKind::Split(split) => {
                let (before, after) = rect.split(split.direction, split.ratio);
                split.before.rects_after_move(moved, to, before, out);
                split.after.rects_after_move(moved, to, after, out);
            }
            NodeKind::Empty => {}
        }
    }

    fn borders(&self, front: usize, out: &mut Vec<Border>) {
        if let NodeKind::Split(split) = &self.kind {
            out.extend(Border::of(self, split, front));
            split.before.borders(front, out);
            split.after.borders(front, out);
        }
    }
}

impl Window {
    /// The borders between panes and the floating layers, in the order
    /// [`Window::panes`] draws them. The same layers are skipped, so an index
    /// into one is an index into the other.
    ///
    /// A zoomed tiled layer is one pane and has no borders.
    pub fn arrangement(&self) -> (Vec<Border>, Vec<Float>) {
        let (mut borders, mut floats) = (Vec::new(), Vec::new());
        let mut count = 0;
        for layer in &self.layers {
            if layer.is_minimized() {
                continue;
            }
            let tiled = layer.kind == LayerKind::Tiled;
            if tiled && self.tiled_zoomed_block_id.is_some() {
                count += 1;
                continue;
            }
            let Some(layout) = &layer.layout else { continue };
            let first = count;
            count += layout.leaves().len();
            // Whatever is drawn after this layer's panes is in front of it.
            layout.borders(count, &mut borders);
            if !tiled {
                floats.push(Float {
                    layer_id: layer.layer_id.clone(),
                    bounds: layer.bounds,
                    panes: first..count,
                });
            }
        }
        (borders, floats)
    }

    /// The border next to a block moved one `step` of its split to `sign`
    /// (-1 for left or up, 1 for right or down): which split to name, and its
    /// new ratio. The innermost split along that axis above the block,
    /// whichever side the block is on, since it is the border that moves and
    /// not the pane.
    pub fn nudge(&self, block_id: &str, axis: Direction, sign: f32, step: f32) -> Option<(Border, f32)> {
        for layer in &self.layers {
            if layer.is_minimized() {
                continue;
            }
            let Some(layout) = &layer.layout else { continue };
            let mut above = Vec::new();
            if !layout.splits_above(block_id, &mut above) {
                continue;
            }
            let (node, split) = above.into_iter().rev().find(|(_, split)| split.direction == axis)?;
            let border = Border::of(node, split, 0)?;
            let ratio = (split.ratio + sign * step).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
            return Some((border, ratio));
        }
        None
    }

    /// Whether a tiled pane can be moved by dragging it: it is in the layout,
    /// not zoomed, and not the last one there. The last one stays for the
    /// reason Float Pane leaves it: a layout with nothing in it has nothing a
    /// pane could be put back beside.
    pub fn can_drag(&self, block_id: &str) -> bool {
        self.tiled_zoomed_block_id.is_none()
            && self.layers.iter().any(|layer| {
                layer.kind == LayerKind::Tiled
                    && layer
                        .layout
                        .as_ref()
                        .map(Node::leaves)
                        .is_some_and(|leaves| leaves.len() > 1 && leaves.iter().any(|(id, _)| *id == block_id))
            })
    }

    /// Whether `block_id` already has that half of a split with `anchor`, so
    /// that moving it there would only reset the split's ratio.
    pub fn sits_beside(&self, block_id: &str, anchor: &str, direction: Direction, side: Side) -> bool {
        self.layers.iter().filter_map(|layer| layer.layout.as_ref()).any(|layout| {
            let mut above = Vec::new();
            layout.splits_above(block_id, &mut above)
                && above.last().is_some_and(|(_, split)| {
                    let (own, other) = match side {
                        Side::Before => (&split.before, &split.after),
                        Side::After => (&split.after, &split.before),
                    };
                    split.direction == direction && own.is_block(block_id) && other.is_block(anchor)
                })
        })
    }

    /// Where every drawn block would be after `session.move_block` put
    /// `block_id` in its half of `anchor`. The server does the real
    /// arithmetic; this is only for showing the result beforehand.
    pub fn rects_after_move(
        &self,
        block_id: &str,
        anchor: &str,
        direction: Direction,
        side: Side,
    ) -> Option<Vec<(String, Rect)>> {
        if block_id == anchor {
            return None;
        }
        let mut out = Vec::new();
        for layout in self
            .layers
            .iter()
            .filter(|layer| !layer.is_minimized())
            .filter_map(|layer| layer.layout.as_ref())
        {
            layout.rects_after_move(block_id, (anchor, direction, side), layout.rect, &mut out);
        }
        out.iter().any(|(id, _)| id == block_id).then_some(out)
    }

    /// The panes to draw, back to front.
    ///
    /// Zoom follows the two fields the server sends. `tiled_zoomed_block_id`
    /// fills the window behind the floating layers. `zoomed_block_id` is the
    /// focused block when it is zoomed: when it differs, it sits in a floating
    /// layer and is drawn over everything. Other layouts keep their normal
    /// sizes either way.
    pub fn panes(&self) -> Vec<Pane> {
        let mut panes = Vec::new();

        for layer in &self.layers {
            if layer.is_minimized() {
                continue;
            }

            let tiled = layer.kind == LayerKind::Tiled;
            if tiled && let Some(zoomed) = &self.tiled_zoomed_block_id {
                panes.push(self.pane(zoomed, Rect::FULL, &layer.layer_id, true));
                continue;
            }

            if let Some(layout) = &layer.layout {
                for (block_id, rect) in layout.leaves() {
                    panes.push(self.pane(block_id, rect, &layer.layer_id, false));
                }
            }
        }

        // A zoomed floating block goes over every layer. When it is the same
        // block the tiled layer already zoomed, that drawing already covers
        // the window and there is nothing to add.
        if let Some(zoomed) = &self.zoomed_block_id
            && self.tiled_zoomed_block_id.as_deref() != Some(zoomed.as_str())
        {
            let layer_id = self
                .layer_of(zoomed)
                .map(|layer| layer.layer_id.clone())
                .unwrap_or_default();
            panes.push(self.pane(zoomed, Rect::FULL, &layer_id, true));
        }

        panes
    }

    fn pane(&self, block_id: &str, rect: Rect, layer_id: &str, zoomed: bool) -> Pane {
        Pane {
            block_id: block_id.to_owned(),
            rect,
            layer_id: layer_id.to_owned(),
            focused: self.focused_block_id.as_deref() == Some(block_id),
            zoomed,
        }
    }

    /// Whether this window's label is one the server generated rather than
    /// one a person chose.
    ///
    /// A label is "a name a person chooses", as the reference puts it, and a
    /// client must not talk over one. But a new window starts with a label
    /// the *server* made — "Window " and the last eight characters of its ID
    /// — which names nothing a person would recognise, so a client is free to
    /// put something better in its place. If the server ever changes that
    /// form this returns false and the client shows the server's label, which
    /// is the safe way to be wrong.
    pub fn has_generated_label(&self) -> bool {
        let id = &self.window_id;
        let tail = &id[id.len().saturating_sub(8)..];
        self.label == format!("Window {tail}")
    }

    /// The layer holding a block, whether or not it is drawn.
    pub fn layer_of(&self, block_id: &str) -> Option<&Layer> {
        self.layers
            .iter()
            .find(|layer| layer.blocks.iter().any(|block| block.block_id == block_id))
    }

    /// The minimized layers, in the server's order (back to front): what the
    /// shelf under the panes holds.
    pub fn minimized(&self) -> impl Iterator<Item = &Layer> {
        self.layers.iter().filter(|layer| layer.is_minimized())
    }

    pub fn has_minimized(&self) -> bool {
        self.minimized().next().is_some()
    }

    /// Whether this layer could be minimized now: it floats, it is drawn, and
    /// some other layer would still show a pane, since the server keeps every
    /// window with a visible pane and refuses to hide the last of them.
    pub fn can_minimize(&self, layer_id: &str) -> bool {
        let Some(layer) = self.layers.iter().find(|layer| layer.layer_id == layer_id) else {
            return false;
        };
        layer.kind == LayerKind::Floating
            && !layer.is_minimized()
            && self.layers.iter().any(|other| other.layer_id != layer_id && other.shows_a_pane())
    }

    /// The floating layers to minimize so that every one goes that can, front
    /// to back, stopping before the last visible pane would go.
    pub fn minimizable(&self) -> Vec<&Layer> {
        let mut showing = self.layers.iter().filter(|layer| layer.shows_a_pane()).count();
        let mut out = Vec::new();
        for layer in self.layers.iter().rev() {
            if layer.kind == LayerKind::Floating && layer.shows_a_pane() && showing > 1 {
                out.push(layer);
                showing -= 1;
            }
        }
        out
    }

    pub fn block(&self, block_id: &str) -> Option<&BlockInfo> {
        self.layers
            .iter()
            .flat_map(|layer| &layer.blocks)
            .find(|block| block.block_id == block_id)
    }
}

impl SessionView {
    /// Whether closing the focused block would leave the session without a
    /// window: it has one window, holding one block.
    pub fn has_one_block(&self) -> bool {
        let [window] = self.windows.as_slice() else { return false };
        window.layers.iter().map(|layer| layer.blocks.len()).sum::<usize>() == 1
    }

    pub fn window(&self, window_id: &str) -> Option<&Window> {
        self.windows.iter().find(|window| window.window_id == window_id)
    }

    /// The window the session shows, or the first one.
    pub fn active_window(&self) -> Option<&Window> {
        self.active_window_id
            .as_deref()
            .and_then(|id| self.window(id))
            .or_else(|| self.windows.first())
    }

    /// Every terminal block in the session, in every window, drawn or not.
    ///
    /// Wider than [`SessionView::visible_blocks`]: a window that isn't on
    /// screen still has a tab, and the tab names what is running behind it.
    pub fn terminals(&self) -> Vec<&str> {
        self.windows
            .iter()
            .flat_map(|window| window.layers.iter())
            .flat_map(|layer| layer.blocks.iter())
            .filter(|block| block.is_terminal())
            .map(|block| block.block_id.as_str())
            .collect()
    }

    /// Every block that is drawn right now, without repeats. These are the
    /// blocks that need a data stream.
    pub fn visible_blocks(&self) -> Vec<String> {
        let mut seen = Vec::new();
        if let Some(window) = self.active_window() {
            for pane in window.panes() {
                if !seen.contains(&pane.block_id) {
                    seen.push(pane.block_id);
                }
            }
        }
        seen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real `session.view`: two windows, a tiled layer split three ways, a
    /// floating layer, and a zoomed block.
    fn fixture() -> SessionView {
        serde_json::from_str(include_str!("../tests/fixtures/view.json"))
            .expect("the captured session.view")
    }


    fn nested() -> Window {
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

    #[test]
    fn every_split_has_a_border_naming_a_block_each_side() {
        let (borders, floats) = nested().arrangement();
        let named: Vec<_> = borders
            .iter()
            .map(|b| (b.direction, b.before_block.as_str(), b.after_block.as_str(), b.ratio))
            .collect();
        assert_eq!(
            named,
            vec![
                (Direction::Horizontal, "a", "b", 0.5),
                (Direction::Vertical, "b", "c", 0.25),
            ]
        );
        // The split's own rectangle, not its halves'.
        assert_eq!(borders[1].rect, Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 });
        // Three tiled panes are drawn before anything in front of them.
        assert!(borders.iter().all(|border| border.front == 3));
        assert_eq!(floats.len(), 1);
        assert_eq!(floats[0].layer_id, "layer:float");
        assert_eq!(floats[0].panes, 3..4);
    }

    #[test]
    fn a_moved_pane_halves_its_anchor_and_its_old_neighbours_take_its_room() {
        let window = nested();
        let after = |moved, anchor, direction, side| {
            let mut rects = window.rects_after_move(moved, anchor, direction, side).expect("a move");
            rects.sort_by(|a, b| a.0.cmp(&b.0));
            rects.into_iter().map(|(id, r)| (id, [r.x, r.y, r.w, r.h])).collect::<Vec<_>>()
        };
        let float = ("d".to_owned(), [0.2, 0.3, 0.4, 0.3]);
        // `c` leaves, so `b` has the whole right half to share with it.
        assert_eq!(
            after("c", "b", Direction::Horizontal, Side::Before),
            [
                ("a".to_owned(), [0.0, 0.0, 0.5, 1.0]),
                ("b".to_owned(), [0.75, 0.0, 0.25, 1.0]),
                ("c".to_owned(), [0.5, 0.0, 0.25, 1.0]),
                float.clone(),
            ]
        );
        // `a` leaves, so the right half fills the window, `b` its top quarter.
        assert_eq!(
            after("a", "b", Direction::Vertical, Side::After),
            [
                ("a".to_owned(), [0.0, 0.125, 1.0, 0.125]),
                ("b".to_owned(), [0.0, 0.0, 1.0, 0.125]),
                ("c".to_owned(), [0.0, 0.25, 1.0, 0.75]),
                float,
            ]
        );
        // Into a floating layer, whose rectangle is its own.
        let into = after("a", "d", Direction::Horizontal, Side::After);
        let [x, _, w, _] = into[0].1;
        assert!((x - 0.4).abs() < 1e-6 && (w - 0.2).abs() < 1e-6, "{into:?}");
        assert_eq!(into[1].1, [0.0, 0.0, 1.0, 0.25], "and `b` takes the room it left");
        assert_eq!(window.rects_after_move("a", "a", Direction::Horizontal, Side::After), None);
    }

    #[test]
    fn a_pane_is_beside_only_its_own_sibling_on_its_own_side() {
        let window = nested();
        assert!(window.sits_beside("b", "c", Direction::Vertical, Side::Before));
        assert!(window.sits_beside("c", "b", Direction::Vertical, Side::After));
        assert!(!window.sits_beside("b", "c", Direction::Vertical, Side::After));
        assert!(!window.sits_beside("b", "c", Direction::Horizontal, Side::Before));
        // `a` is beside the split of `b` and `c`, and not beside `b` itself.
        assert!(!window.sits_beside("a", "b", Direction::Horizontal, Side::Before));
    }

    #[test]
    fn only_a_tiled_pane_with_company_can_be_dragged() {
        let mut window = nested();
        assert!(window.can_drag("a") && window.can_drag("c"));
        assert!(!window.can_drag("d"), "a floating pane's header moves its layer");
        window.tiled_zoomed_block_id = Some("a".to_owned());
        assert!(!window.can_drag("a"));
        window.tiled_zoomed_block_id = None;
        let layout = window.layers[0].layout.as_mut().unwrap();
        let NodeKind::Split(split) = &layout.kind else { panic!() };
        *layout = split.before.clone();
        assert!(!window.can_drag("a"), "the last pane of the layout stays");
    }

    #[test]
    fn the_indices_agree_with_the_panes_drawn() {
        let window = nested();
        let (_, floats) = window.arrangement();
        let panes = window.panes();
        for index in floats[0].panes.clone() {
            assert_eq!(panes[index].layer_id, "layer:float");
        }
        assert_eq!(panes[2].layer_id, "layer:tiled");
    }

    #[test]
    fn a_zoomed_tiled_layer_has_no_borders() {
        let mut window = nested();
        window.tiled_zoomed_block_id = Some("a".into());
        let (borders, floats) = window.arrangement();
        assert!(borders.is_empty());
        assert_eq!(floats[0].panes, 1..2);
        assert_eq!(window.panes()[1].layer_id, "layer:float");
    }

    #[test]
    fn a_step_moves_the_innermost_border_that_way() {
        let window = nested();
        // `c` is under the vertical split, so up and down move that one,
        // whichever side `c` is on; left and right go outwards to the other.
        let (border, ratio) = window.nudge("c", Direction::Vertical, 1.0, 0.05).unwrap();
        assert_eq!((border.before_block.as_str(), border.after_block.as_str()), ("b", "c"));
        assert!((ratio - 0.30).abs() < 1e-6);
        let (border, ratio) = window.nudge("c", Direction::Horizontal, -1.0, 0.05).unwrap();
        assert_eq!((border.before_block.as_str(), border.after_block.as_str()), ("a", "b"));
        assert!((ratio - 0.45).abs() < 1e-6);
        // `a` has no vertical split above it, and an unknown block none at all.
        assert!(window.nudge("a", Direction::Vertical, 1.0, 0.05).is_none());
        assert!(window.nudge("zzz", Direction::Vertical, 1.0, 0.05).is_none());
        // Never to 0 or 1.
        let (_, ratio) = window.nudge("b", Direction::Vertical, -1.0, 0.5).unwrap();
        assert_eq!(ratio, MIN_RATIO);
        let (_, ratio) = window.nudge("b", Direction::Vertical, 1.0, 5.0).unwrap();
        assert_eq!(ratio, 1.0 - MIN_RATIO);
    }
    #[test]
    fn the_captured_view_parses() {
        let view = fixture();
        assert_eq!(view.revision, 11);
        assert_eq!(view.windows.len(), 2);
        assert_eq!(view.windows[1].label, "Second");
        assert!(view.active_window().is_some());
    }

    #[test]
    fn the_layout_tree_flattens_to_its_leaves() {
        let view = fixture();
        let tiled = &view.windows[0].layers[0];
        assert_eq!(tiled.kind, LayerKind::Tiled);

        let leaves = tiled.layout.as_ref().unwrap().leaves();
        // Rects come straight from the server: no split arithmetic here.
        let rects: Vec<Rect> = leaves.iter().map(|(_, rect)| *rect).collect();
        assert_eq!(
            rects,
            vec![
                Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 },
                Rect { x: 0.5, y: 0.0, w: 0.5, h: 0.5 },
                Rect { x: 0.5, y: 0.5, w: 0.5, h: 0.5 },
            ]
        );
    }

    #[test]
    fn a_floating_layers_rects_are_window_fractions_too() {
        let view = fixture();
        let floating = &view.windows[0].layers[1];
        assert_eq!(floating.kind, LayerKind::Floating);
        assert_eq!(floating.bounds, Rect { x: 0.2, y: 0.2, w: 0.5, h: 0.4 });

        // The layout rect equals the layer's bounds, so it is relative to the
        // window and not to the layer.
        let leaves = floating.layout.as_ref().unwrap().leaves();
        assert_eq!(leaves.len(), 1);
        assert_eq!(leaves[0].1, floating.bounds);
    }

    #[test]
    fn a_tiled_zoom_fills_the_window_behind_the_floating_layers() {
        let view = fixture();
        let window = &view.windows[0];
        let zoomed = window.tiled_zoomed_block_id.clone().expect("a tiled zoom");

        let panes = window.panes();
        // The three tiled panes collapse to one, and the floating layer stays.
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].block_id, zoomed);
        assert_eq!(panes[0].rect, Rect::FULL);
        assert!(panes[0].zoomed);
        // The floating layer is drawn in front, at its own place.
        assert!(!panes[1].zoomed);
        assert_eq!(panes[1].rect, Rect { x: 0.2, y: 0.2, w: 0.5, h: 0.4 });
    }

    #[test]
    fn without_a_zoom_every_tiled_pane_is_drawn() {
        let mut view = fixture();
        view.windows[0].tiled_zoomed_block_id = None;
        view.windows[0].zoomed_block_id = None;

        let panes = view.windows[0].panes();
        assert_eq!(panes.len(), 4, "three tiled panes and one floating");
        assert!(panes.iter().all(|pane| !pane.zoomed));
    }

    #[test]
    fn a_minimized_layer_is_not_drawn() {
        let mut view = fixture();
        view.windows[0].tiled_zoomed_block_id = None;
        view.windows[0].zoomed_block_id = None;
        view.windows[0].layers[1].state = Some(LayerState::Minimized);

        let panes = view.windows[0].panes();
        assert_eq!(panes.len(), 3, "the floating layer is hidden");
    }

    #[test]
    fn a_floating_layer_can_be_minimized_while_another_pane_shows() {
        let mut view = fixture();
        let window = &mut view.windows[0];
        let (tiled, floating) = (window.layers[0].layer_id.clone(), window.layers[1].layer_id.clone());
        assert!(window.can_minimize(&floating));
        assert!(!window.can_minimize(&tiled), "the layout never minimizes");
        assert_eq!(window.minimizable().len(), 1);

        window.layers[1].state = Some(LayerState::Minimized);
        assert!(!window.can_minimize(&floating), "already minimized");
        assert!(window.has_minimized());
        assert_eq!(window.minimized().map(|layer| layer.layer_id.clone()).collect::<Vec<_>>(), [floating]);
    }

    #[test]
    fn the_last_visible_pane_is_never_minimized() {
        let mut view = fixture();
        let window = &mut view.windows[0];
        // An empty layout: the floating layer holds the only pane on screen.
        window.layers[0].blocks.clear();
        window.layers[0].layout = None;
        let floating = window.layers[1].layer_id.clone();
        assert!(!window.can_minimize(&floating));
        assert!(window.minimizable().is_empty());
    }

    #[test]
    fn a_zoomed_floating_block_is_drawn_over_everything() {
        let mut view = fixture();
        let window = &mut view.windows[0];
        window.tiled_zoomed_block_id = None;
        let floating_block = window.layers[1].blocks[0].block_id.clone();
        window.zoomed_block_id = Some(floating_block.clone());

        let panes = window.panes();
        let last = panes.last().expect("a pane");
        assert_eq!(last.block_id, floating_block);
        assert_eq!(last.rect, Rect::FULL);
        assert!(last.zoomed);
    }

    #[test]
    fn a_zoom_that_matches_the_tiled_zoom_is_drawn_once() {
        let view = fixture();
        let window = &view.windows[0];
        // The fixture has both fields set to the same block.
        assert_eq!(window.zoomed_block_id, window.tiled_zoomed_block_id);

        let zoomed = window.zoomed_block_id.clone().unwrap();
        let drawn = window.panes().iter().filter(|p| p.block_id == zoomed).count();
        assert_eq!(drawn, 1);
    }

    #[test]
    fn a_block_is_drawn_by_the_first_ui_this_client_knows() {
        let block = |value: serde_json::Value| -> BlockInfo {
            serde_json::from_value(value).expect("a block")
        };
        // Whoever makes it.
        let browser = block(serde_json::json!({
            "block_id": "b", "creator_name": "com.superlogical.fs", "ui": ["hologram", "terminal"],
        }));
        assert_eq!(browser.renderer(), Some(Renderer::Terminal));
        assert!(!browser.is_shell());
        let unknown = block(serde_json::json!({
            "block_id": "b", "creator_name": "com.example", "ui": ["hologram"],
        }));
        assert_eq!(unknown.renderer(), None);
        // A server too old to say leaves the creator to go by.
        let old = |creator: &str| block(serde_json::json!({"block_id": "b", "creator_name": creator}));
        assert_eq!(old(TERMINAL_CREATOR).renderer(), Some(Renderer::Terminal));
        assert_eq!(old("com.example").renderer(), None);
    }

    #[test]
    fn a_block_that_is_down_says_so_and_has_a_name() {
        let block: BlockInfo = serde_json::from_value(serde_json::json!({
            "block_id": "b", "flavor": "com.example.weather", "ui": null,
            "availability": {"state": "unavailable", "reason": "creator_missing", "message": "gone"},
        }))
        .expect("a block");
        assert!(!block.is_ready());
        assert_eq!(block.name(), "weather");
        assert_eq!(block.availability.expect("a reason").message, "gone");
    }

    #[test]
    fn focus_is_marked_on_the_pane_that_has_it() {
        let mut view = fixture();
        view.windows[0].tiled_zoomed_block_id = None;
        view.windows[0].zoomed_block_id = None;
        let focused = view.windows[0].focused_block_id.clone().expect("a focus");

        let panes = view.windows[0].panes();
        assert_eq!(panes.iter().filter(|pane| pane.focused).count(), 1);
        assert!(panes.iter().any(|pane| pane.focused && pane.block_id == focused));
    }

    #[test]
    fn visible_blocks_are_unique_and_only_the_active_window() {
        let view = fixture();
        let blocks = view.visible_blocks();
        let mut sorted = blocks.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(blocks.len(), sorted.len(), "no repeats");
        // The zoom hides the other two tiled blocks of the active window.
        assert_eq!(blocks.len(), 2);
    }

    #[test]
    fn every_block_in_the_fixture_is_a_terminal() {
        let view = fixture();
        let blocks: Vec<&BlockInfo> =
            view.windows.iter().flat_map(|w| w.layers.iter()).flat_map(|l| &l.blocks).collect();
        assert!(!blocks.is_empty());
        assert!(blocks.iter().all(|block| block.is_terminal()));
    }

    #[test]
    fn unknown_kinds_and_states_fall_back_to_the_safe_choice() {
        let layer: Layer = serde_json::from_str(
            r#"{"layer_id":"layer:x","kind":"from_the_future","bounds":[0,0,1,1],
                "state":"also_new","layout":null,"blocks":[]}"#,
        )
        .expect("a layer with unknown values");
        // Draw an unknown kind as floating, and an unknown state as normal.
        assert_eq!(layer.kind, LayerKind::Floating);
        assert!(!layer.is_minimized());
    }

    #[test]
    fn a_window_label_the_server_made_is_told_from_one_a_person_chose() {
        let view = fixture();
        // Both windows of the capture: one still has the label the server
        // gave it, the other was renamed.
        let generated = &view.windows[0];
        assert_eq!(generated.label, "Window b80f9ead");
        assert!(generated.window_id.ends_with("b80f9ead"));
        assert!(generated.has_generated_label());

        let chosen = &view.windows[1];
        assert_eq!(chosen.label, "Second");
        assert!(!chosen.has_generated_label(), "a name a person gave it");
    }

    #[test]
    fn a_window_with_no_label_counts_as_unnamed_rather_than_generated() {
        let mut view = fixture();
        view.windows[0].label = String::new();
        assert!(!view.windows[0].has_generated_label());
    }

    #[test]
    fn every_terminal_is_listed_whether_or_not_it_is_drawn() {
        let view = fixture();
        // The capture zooms one block, so only two of the five are visible.
        assert_eq!(view.visible_blocks().len(), 2);
        assert_eq!(
            view.terminals().len(),
            5,
            "both windows' blocks, drawn or not"
        );
    }

    #[test]
    fn rects_scale_into_pixels() {
        let rect = Rect { x: 0.5, y: 0.0, w: 0.5, h: 0.5 };
        assert_eq!(rect.scale(800.0, 600.0), (400.0, 0.0, 400.0, 300.0));
    }

    #[test]
    fn an_empty_session_parses_whether_windows_is_missing_or_null() {
        // A session that has lost its last window leaves `windows` out; the
        // reference also allows an explicit null for these arrays.
        for json in [
            r#"{"revision":2,"session_id":"session:x","label":"empty"}"#,
            r#"{"revision":2,"session_id":"session:x","label":"empty","windows":null,
                "active_window_id":null}"#,
        ] {
            let view: SessionView = serde_json::from_str(json).expect("an empty session's view");
            assert!(view.windows.is_empty());
            assert!(view.active_window().is_none());
            assert!(view.visible_blocks().is_empty());
        }
    }

    #[test]
    fn a_layer_with_null_blocks_parses() {
        let layer: Layer = serde_json::from_str(
            r#"{"layer_id":"layer:x","kind":"tiled","bounds":[0,0,1,1],
                "layout":null,"blocks":null}"#,
        )
        .expect("a layer with nulls");
        assert!(layer.blocks.is_empty());
        assert!(layer.layout.is_none());
    }

    #[test]
    fn a_session_shows_its_label_or_a_short_id() {
        let labelled =
            SessionSummary { session_id: "session:01a2-xyz".into(), label: "work".into() };
        assert_eq!(labelled.name(), "work");

        // A session need not have a label.
        let bare = SessionSummary {
            session_id: "session:01a24969-8edf-772a".into(),
            label: String::new(),
        };
        assert_eq!(bare.name(), "session 01a24969");
    }
}

/// The longest label `session.set_label` accepts, in characters.
pub const MAX_LABEL: usize = 128;

/// What to send for a session name a person typed.
///
/// The server refuses a label over 128 characters or with a control character
/// in it, and a refusal only reaches the person as a line in the status bar,
/// after they have already closed the field. So the label is made acceptable
/// instead: a control character (a tab or newline in pasted text) becomes a
/// space, which keeps two pasted words apart, and the result is trimmed, as the
/// server would, and cut to length. Cutting is quiet because nobody types 128
/// characters on purpose; the case that matters is a paste, and the front of it
/// is the part worth keeping. An empty result is meaningful: the server puts
/// back the name it generated.
pub fn clean_label(typed: &str) -> String {
    let spaced: String =
        typed.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let cut: String = spaced.trim().chars().take(MAX_LABEL).collect();
    cut.trim_end().to_owned()
}

/// One of the server's sessions, as `session.list` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    #[serde(default)]
    pub label: String,
}

impl SessionSummary {
    /// What to show for this session. Falls back to a short form of its ID,
    /// since a session need not have a label.
    pub fn name(&self) -> String {
        if !self.label.is_empty() {
            return self.label.clone();
        }
        let id = self.session_id.strip_prefix("session:").unwrap_or(&self.session_id);
        format!("session {}", &id[..id.len().min(8)])
    }
}

#[cfg(test)]
mod label_tests {
    use super::*;

    #[test]
    fn a_label_is_trimmed_and_an_empty_one_stays_empty() {
        assert_eq!(clean_label("  work  "), "work");
        assert_eq!(clean_label("   "), "");
    }

    #[test]
    fn a_control_character_becomes_a_space_rather_than_a_refusal() {
        assert_eq!(clean_label("two\nwords"), "two words");
        assert_eq!(clean_label("tab\tbed\u{7}"), "tab bed");
    }

    #[test]
    fn a_long_label_is_cut_to_what_the_server_takes_by_characters() {
        let long = "é".repeat(300);
        assert_eq!(clean_label(&long).chars().count(), MAX_LABEL);
        let spaced = format!("{} tail", "a".repeat(127));
        assert_eq!(clean_label(&spaced), "a".repeat(127));
    }
}
