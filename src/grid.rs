//! One block's terminal grid: the widget that draws it, and what a cell is.
//!
//! This is a `Widget` rather than a `Canvas` because a grid has to **clip**.
//! Smooth scrolling moves a grid by a fraction of a row, so the row above the
//! view and the row at the bottom are each cut by the pane's edge, and in iced
//! 0.14 `canvas::Frame::with_clip` clips nothing: tiny-skia throws the drafted
//! frame's clip bounds away when it pastes, and wgpu keeps them only for
//! meshes, in untranslated coordinates. The renderer's own
//! `with_layer` does clip, text included, and only a widget can reach it.

use crate::terminal::{Cell, Rgb, Screen};
use crate::theme::{self, TERMINAL};
use crate::ui::Message;
use iced::advanced::graphics::geometry::Renderer as _;
use iced::advanced::renderer::Renderer as _;
use iced::advanced::widget::{Tree, Widget};
use iced::advanced::{Clipboard, Layout, Shell, layout, renderer};
use iced::mouse::{self, Cursor};
use iced::widget::canvas::{Frame, Text};
use iced::{Color, Element, Event, Length, Pixels, Point, Rectangle, Renderer, Size, Theme, Vector};
use rio_vt::ansi::CursorShape;
use std::sync::OnceLock;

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

/// Draws one block's grid, and turns a click or the wheel over it into
/// messages for its block.
pub(crate) struct GridBody<'a> {
    pub block_id: String,
    pub screen: Option<&'a Screen>,
    /// The sub-row part of the block's scroll, in pixels.
    pub offset: f32,
    pub cell: (f32, f32),
    /// Whether the block already has focus, so a click need not say so again.
    pub focused: bool,
}

impl<'a> From<GridBody<'a>> for Element<'a, Message> {
    fn from(grid: GridBody<'a>) -> Self {
        Element::new(grid)
    }
}

impl Widget<Message, Theme, Renderer> for GridBody<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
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
        let Some(screen) = self.screen else { return };
        if bounds.width < 1.0 || bounds.height < 1.0 {
            return;
        }
        let offset = self.offset.clamp(0.0, self.cell.1);
        draw_in(renderer, bounds, |frame| {
            draw_screen(frame, screen, self.cell, bounds.width, bounds.height, offset);
        });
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
        if !cursor.is_over(layout.bounds()) {
            return;
        }
        match event {
            // Clicking a pane focuses it, which the server then tells every
            // client.
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if !self.focused => {
                shell.publish(Message::FocusBlock(self.block_id.clone()));
                shell.capture_event();
            }
            // The wheel goes to the pane under the pointer, focused or not,
            // the way every other terminal does it.
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                shell.publish(Message::Wheel {
                    block_id: self.block_id.clone(),
                    delta: *delta,
                });
                shell.capture_event();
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
) {
    frame.fill_rectangle(Point::ORIGIN, Size::new(width, height), color(screen.background));
    if screen.cols == 0 || screen.rows == 0 {
        return;
    }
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
            draw_glyph(frame, cell.ch, x, y, cell_h, color(cell.fg));
        }
    }

    draw_cursor(frame, screen, (cell_w, cell_h), cols, height, offset);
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
