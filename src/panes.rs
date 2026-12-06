//! The pane area: one widget that draws every terminal of the active window.
//!
//! This is a `Widget` rather than a `Canvas` because a pane has to **clip**.
//! Smooth scrolling moves a grid by a fraction of a row, so the row above the
//! view and the row at the bottom are each cut by the pane's edge, and in iced
//! 0.14 `canvas::Frame::with_clip` clips nothing: tiny-skia throws the drafted
//! frame's clip bounds away when it pastes, and wgpu keeps them only for
//! meshes, in untranslated coordinates. The renderer's own
//! `with_layer` does clip, text included, and only a widget can reach it.

use crate::blockinfo::{BlockInfo, State};
use crate::session::{Pane, SessionView};
use crate::terminal::{Cell, Rgb, Screen};
use crate::ui::{BlockView, Message, cell_size};
use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::renderer::Renderer as _;
use iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{Frame, Text};
use iced::{
    Color, Element, Event, Font, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector,
};
use rio_vt::ansi::CursorShape;
use std::collections::HashMap;
use std::sync::Arc;

const FONT_SIZE: f32 = 14.0;
/// The badges drawn over the top-right of a pane.
const BADGE_FONT_SIZE: f32 = 11.0;
/// A monospace glyph at [`BADGE_FONT_SIZE`] is about this wide.
const BADGE_CHAR_WIDTH: f32 = BADGE_FONT_SIZE * 0.6;
const BADGE_PAD: f32 = 4.0;
const BADGE_MARGIN: f32 = 4.0;

const FOCUSED_BORDER: Color = Color::from_rgb(0x5b as f32 / 255.0, 0x90 as f32 / 255.0, 0xd0 as f32 / 255.0);
const PLAIN_BORDER: Color = Color::from_rgb(0x30 as f32 / 255.0, 0x30 as f32 / 255.0, 0x38 as f32 / 255.0);

/// Draws the active window's panes, and turns clicks and the wheel into
/// messages.
pub(crate) struct Panes<'a> {
    pub view: Option<&'a SessionView>,
    pub blocks: &'a HashMap<String, BlockView>,
    pub info: &'a HashMap<String, Arc<BlockInfo>>,
    /// The sub-row part of each block's scroll, in pixels.
    pub scroll: &'a HashMap<String, f32>,
    pub status: &'a str,
}

impl<'a> Panes<'a> {
    fn panes(&self) -> Vec<Pane> {
        self.view
            .and_then(|view| view.active_window())
            .map(|window| window.panes())
            .unwrap_or_default()
    }

    /// Where a pane is drawn, in the window's own coordinates.
    fn region(&self, pane: &Pane, bounds: Rectangle) -> Rectangle {
        let (x, y, width, height) = pane.rect.scale(bounds.width, bounds.height);
        Rectangle { x: bounds.x + x, y: bounds.y + y, width, height }
    }

    /// The pane under a point, searching front to back.
    fn pane_at(&self, bounds: Rectangle, point: Point) -> Option<Pane> {
        self.panes()
            .into_iter()
            .rev()
            .find(|pane| self.region(pane, bounds).contains(point))
    }

    /// How far a fractional scroll has pushed a block's grid down.
    fn offset(&self, block_id: &str) -> f32 {
        self.scroll
            .get(block_id)
            .copied()
            .unwrap_or(0.0)
            .clamp(0.0, cell_size().1)
    }
}

impl Widget<Message, Theme, Renderer> for Panes<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::Node::new(limits.max())
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: Cursor,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let fallback = crate::terminal::Palette::default();
        let quiet = BlockInfo::default();
        let panes = self.panes();

        // Behind everything, so a gap in the layout is never the window's
        // own background.
        renderer.fill_quad(
            renderer::Quad { bounds, ..Default::default() },
            color(fallback.background),
        );

        if panes.is_empty() {
            if !self.status.is_empty() {
                draw_in(renderer, bounds, |frame| {
                    frame.fill_text(Text {
                        content: self.status.to_owned(),
                        position: Point::new(8.0, 8.0),
                        color: color(fallback.foreground),
                        size: FONT_SIZE.into(),
                        font: Font::MONOSPACE,
                        ..Text::default()
                    });
                });
            }
            return;
        }

        // With one pane on screen the tab already names it, so its own label
        // would only cover output. With several, nothing else says which is
        // which.
        let named = panes.len() > 1;

        for pane in &panes {
            let region = self.region(pane, bounds);
            let Some(block) = self.blocks.get(&pane.block_id) else {
                // The view knows about it before its stream has opened.
                renderer.fill_quad(
                    renderer::Quad { bounds: region, ..Default::default() },
                    color(fallback.background),
                );
                continue;
            };
            let offset = self.offset(&pane.block_id);
            let info = self.info.get(&pane.block_id).map(Arc::as_ref);

            draw_in(renderer, region, |frame| {
                draw_screen(frame, &block.screen, region.width, region.height, offset);
                draw_badges(
                    frame,
                    info.unwrap_or(&quiet),
                    region.width,
                    named,
                    block.screen.display_offset,
                );
                // A border, brighter on the focused pane, so splits read as
                // panes. Drawn in the frame rather than as a quad: a
                // renderer paints a layer's quads before its geometry, so a
                // quad here would end up under the pane's own background.
                draw_border(
                    frame,
                    region.size(),
                    if pane.focused { FOCUSED_BORDER } else { PLAIN_BORDER },
                );
            });
        }
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        _renderer: &Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(position) = cursor.position_in(bounds) else { return };
        let point = Point::new(bounds.x + position.x, bounds.y + position.y);

        match event {
            // Clicking a pane focuses it, which the server then tells every
            // client.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if let Some(pane) = self.pane_at(bounds, point)
                    && !pane.focused
                {
                    shell.publish(Message::FocusBlock(pane.block_id));
                }
            }
            // The wheel goes to the pane under the pointer, focused or not,
            // the way every other terminal does it.
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if let Some(pane) = self.pane_at(bounds, point) {
                    shell.publish(Message::Wheel {
                        block_id: pane.block_id,
                        delta: *delta,
                    });
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }
}

impl<'a> From<Panes<'a>> for Element<'a, Message> {
    fn from(panes: Panes<'a>) -> Self {
        Element::new(panes)
    }
}

/// Draws into `region`, clipped to it, with the origin at its top-left.
///
/// `with_layer` is what makes the clip real: a glyph a fractional scroll cuts
/// in half is drawn past the pane's edge and the layer is what stops it there.
fn draw_in(renderer: &mut Renderer, region: Rectangle, draw: impl FnOnce(&mut Frame)) {
    renderer.with_layer(region, |renderer| {
        renderer.with_translation(Vector::new(region.x, region.y), |renderer| {
            let mut frame = Frame::new(renderer, region.size());
            draw(&mut frame);
            renderer.draw_geometry(frame.into_geometry());
        });
    });
}

pub(crate) fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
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
fn draw_screen(frame: &mut Frame, screen: &Screen, width: f32, height: f32, offset: f32) {
    frame.fill_rectangle(
        Point::ORIGIN,
        Size::new(width, height),
        color(screen.background),
    );
    if screen.cols == 0 || screen.rows == 0 {
        return;
    }
    let (cell_w, cell_h) = cell_size();
    let cols = screen.cols.min((width / cell_w).ceil().max(0.0) as usize);

    // Backgrounds first, as runs of equal colour, so a filled line is one
    // rectangle instead of eighty.
    for (row, y) in drawn_rows(screen, height, cell_h, offset) {
        let cells = row_cells(screen, row);
        let mut col = 0;
        while col < cols {
            let Some(cell) = cells.get(col) else { break };
            if cell.bg == screen.background {
                col += 1;
                continue;
            }
            let start = col;
            let bg = cell.bg;
            while col < cols && cells.get(col).map(|cell| cell.bg) == Some(bg) {
                col += 1;
            }
            frame.fill_rectangle(
                Point::new(start as f32 * cell_w, y),
                Size::new((col - start) as f32 * cell_w, cell_h),
                color(bg),
            );
        }
    }

    // Then one glyph per cell, each at its own cell origin.
    for (row, y) in drawn_rows(screen, height, cell_h, offset) {
        let cells = row_cells(screen, row);
        for col in 0..cols {
            let Some(cell) = cells.get(col) else { continue };
            let x = col as f32 * cell_w;
            if cell.underline {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h - 1.5),
                    Size::new(cell_w, 1.0),
                    color(cell.fg),
                );
            }
            if cell.strikeout {
                frame.fill_rectangle(
                    Point::new(x, y + cell_h / 2.0),
                    Size::new(cell_w, 1.0),
                    color(cell.fg),
                );
            }
            draw_glyph(frame, cell.ch, x, y, color(cell.fg));
        }
    }

    draw_cursor(frame, screen, cols, height, offset);
}

/// The cursor: its rectangle, and the glyph a block cursor draws over.
fn draw_cursor(frame: &mut Frame, screen: &Screen, cols: usize, height: f32, offset: f32) {
    let Some((col, row)) = screen.cursor else { return };
    if col >= cols || row >= screen.rows {
        return;
    }
    let (cell_w, cell_h) = cell_size();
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
            draw_glyph(frame, ch, x, y, color(screen.background));
        }
    }
}

/// A one-pixel border just inside a pane, as four rectangles.
///
/// Not a stroked path: a stroke is centred on its path, so half of it would
/// fall outside the pane and the clip would eat that half.
fn draw_border(frame: &mut Frame, size: Size, color: Color) {
    let edges = [
        (Point::ORIGIN, Size::new(size.width, 1.0)),
        (Point::new(0.0, size.height - 1.0), Size::new(size.width, 1.0)),
        (Point::ORIGIN, Size::new(1.0, size.height)),
        (Point::new(size.width - 1.0, 0.0), Size::new(1.0, size.height)),
    ];
    for (at, edge) in edges {
        frame.fill_rectangle(at, edge, color);
    }
}

fn draw_glyph(frame: &mut Frame, ch: char, x: f32, y: f32, color: Color) {
    if ch == ' ' || ch == '\0' {
        return;
    }
    frame.fill_text(Text {
        content: ch.to_string(),
        position: Point::new(x, y),
        color,
        size: FONT_SIZE.into(),
        font: Font::MONOSPACE,
        ..Text::default()
    });
}

/// What a Program Status state looks like. Ordered the way a person reads
/// them: red stops you, amber asks you something, blue is working, green is
/// finished.
pub(crate) fn state_color(state: State) -> Rgb {
    match state {
        State::Error => [0xc8, 0x4c, 0x4c],
        State::Blocked => [0xd4, 0xa0, 0x4f],
        State::Working => [0x5b, 0x90, 0xd0],
        State::Done => [0x7f, 0xb3, 0x5e],
        State::Idle => [0x5a, 0x5a, 0x62],
    }
}

/// Draws what the server knows about a terminal over the top-right of its
/// pane: how far back it is scrolled, what a program says it is doing, what it
/// is listening on, and — when panes are split — what to call this one.
///
/// Nothing is drawn for a quiet terminal on its live screen, so an idle pane
/// is all output.
fn draw_badges(
    frame: &mut Frame,
    info: &BlockInfo,
    width: f32,
    named: bool,
    display_offset: usize,
) {
    let mut chips: Vec<(String, Rgb, Rgb)> = Vec::new();

    // A scrolled-back pane isn't showing what the program is printing, and
    // nothing else on screen says so.
    if display_offset > 0 {
        chips.push((
            format!("\u{2191}{display_offset}"),
            [0x3a, 0x3a, 0x48],
            [0xe0, 0xe0, 0xe8],
        ));
    }
    if let Some(record) = info.headline() {
        let background = state_color(record.state);
        chips.push((record.summary(), background, [0x14, 0x14, 0x18]));
    }
    if !info.ports.is_empty() {
        chips.push((ports_label(info), [0x2a, 0x2a, 0x34], [0xa8, 0xb4, 0xc8]));
    }
    if named {
        let label = info.label();
        if !label.is_empty() {
            chips.push((label, [0x22, 0x22, 0x2a], [0x8a, 0x8a, 0x96]));
        }
    }
    if chips.is_empty() {
        return;
    }

    let line = BADGE_FONT_SIZE + 2.0 * BADGE_PAD;
    // Every chip has to fit the pane with a margin on both sides.
    let room = width - 2.0 * BADGE_MARGIN - 2.0 * BADGE_PAD;
    if room < BADGE_CHAR_WIDTH * 3.0 {
        return;
    }
    let most = (room / BADGE_CHAR_WIDTH).floor() as usize;

    let mut y = BADGE_MARGIN;
    for (label, background, foreground) in chips {
        let label = shorten(&label, most);
        let chip = label.chars().count() as f32 * BADGE_CHAR_WIDTH + 2.0 * BADGE_PAD;
        let x = width - BADGE_MARGIN - chip;

        frame.fill_rectangle(Point::new(x, y), Size::new(chip, line), color(background));
        frame.fill_text(Text {
            content: label,
            position: Point::new(x + BADGE_PAD, y + BADGE_PAD),
            color: color(foreground),
            size: BADGE_FONT_SIZE.into(),
            font: Font::MONOSPACE,
            ..Text::default()
        });
        y += line + 3.0;
        if y + line > frame.height() {
            return;
        }
    }
}

/// The ports a terminal is listening on, shortest useful form first.
fn ports_label(info: &BlockInfo) -> String {
    let mut ports: Vec<u16> = info.ports.iter().map(|port| port.port).collect();
    ports.sort_unstable();
    ports.dedup();
    match ports.as_slice() {
        [] => String::new(),
        [one] => format!(":{one}"),
        [first, rest @ ..] => format!(":{first} +{}", rest.len()),
    }
}

/// Cuts a label to `most` characters, marking that it was cut.
fn shorten(label: &str, most: usize) -> String {
    if label.chars().count() <= most {
        return label.to_owned();
    }
    let kept: String = label.chars().take(most.saturating_sub(1)).collect();
    format!("{kept}…")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_cut_with_an_ellipsis() {
        assert_eq!(shorten("short", 10), "short");
        assert_eq!(shorten("0123456789", 5), "0123…");
    }
}
