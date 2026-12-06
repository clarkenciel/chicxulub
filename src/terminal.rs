//! The terminal core: one rio-vt grid per block, behind this module.
//!
//! rio-vt is pre-1.0 and its API moves, so every use of it lives here. The
//! rest of the client sees only [`Terminal`] and the plain [`Screen`] it hands
//! to the renderer.
//!
//! This drives `Processor` directly rather than through `performer::Machine`:
//! there is no local PTY to wrap, and the server's terminal already answers
//! queries such as device attributes. Anything rio-vt would reply to a PTY is
//! dropped, because sending it would answer the program twice.

use rio_vt::ansi::CursorShape;
use rio_vt::config::colors::{AnsiColor, NamedColor};
use rio_vt::crosswords::grid::Scroll;
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::pos::{Column, Line};
use rio_vt::crosswords::square::Square;
use rio_vt::crosswords::style::StyleFlags;
use rio_vt::crosswords::{Crosswords, CrosswordsSize, Mode};
use rio_vt::event::{VoidListener, WindowId};
use rio_vt::performer::handler::Processor;

/// How much scrollback each block keeps locally. The server keeps the
/// authoritative history; this is only what smooth scrolling can reach without
/// asking for more.
pub const DEFAULT_SCROLLBACK: usize = 10_000;

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

impl Cell {
    /// Whether this cell would draw nothing at all.
    pub fn is_blank_on(&self, background: Rgb) -> bool {
        (self.ch == ' ' || self.ch == '\0')
            && self.bg == background
            && !self.underline
            && !self.strikeout
    }
}

/// A flattened copy of the visible grid, for the renderer to draw without
/// holding the grid's lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub cols: usize,
    pub rows: usize,
    /// `rows * cols` cells, row-major.
    pub cells: Vec<Cell>,
    /// Where the cursor sits, as `(col, row)`, when it is on screen.
    pub cursor: Option<(usize, usize)>,
    pub cursor_shape: CursorShape,
    pub foreground: Rgb,
    pub background: Rgb,
    /// How far back the view is scrolled, in lines. 0 is the live screen.
    pub display_offset: usize,
    /// How many lines of local scrollback sit above the view in all, so a
    /// scroll knows where it has to stop.
    pub history: usize,
    /// The row immediately above the view, when there is one.
    ///
    /// Smooth scrolling moves the grid by a fraction of a row, which opens a
    /// gap at the top of the pane; this is the row that fills it. Empty at the
    /// top of the scrollback, where there is nothing above the view.
    pub lead: Vec<Cell>,
    /// True while a program holds the alternate screen. There is no scrollback
    /// to show then, and the wheel belongs to the program.
    pub alt_screen: bool,
}

impl Screen {
    pub fn cell(&self, col: usize, row: usize) -> Option<&Cell> {
        if col >= self.cols || row >= self.rows {
            return None;
        }
        self.cells.get(row * self.cols + col)
    }

    /// One row as text, for tests and the grid oracle.
    pub fn row_text(&self, row: usize) -> String {
        (0..self.cols)
            .filter_map(|col| self.cell(col, row))
            .map(|cell| if cell.ch == '\0' { ' ' } else { cell.ch })
            .collect()
    }

    /// The row above the view, as text. Empty when there is none.
    pub fn lead_text(&self) -> String {
        self.lead
            .iter()
            .map(|cell| if cell.ch == '\0' { ' ' } else { cell.ch })
            .collect()
    }
}

/// The colours a terminal draws with. The server sends these on the data stream
/// as `theme` messages, so a block we don't own still follows its owner.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub ansi: [Rgb; 256],
}

impl Default for Palette {
    fn default() -> Self {
        let theme = crate::theme::Theme::dark();
        Self {
            foreground: theme.fg,
            background: theme.term_bg,
            cursor: theme.cursor,
            ansi: xterm_256(&theme),
        }
    }
}

/// The 16 ANSI colours from the theme, then the usual xterm 6×6×6 cube and 24 greys.
fn xterm_256(theme: &crate::theme::Theme) -> [Rgb; 256] {
    let mut palette = [[0u8; 3]; 256];
    palette[..16].copy_from_slice(&theme.ansi);

    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    for index in 0..216 {
        palette[16 + index] = [
            STEPS[index / 36],
            STEPS[(index / 6) % 6],
            STEPS[index % 6],
        ];
    }
    for index in 0..24 {
        let level = 8 + index as u8 * 10;
        palette[232 + index] = [level, level, level];
    }
    palette
}

impl Palette {
    fn resolve(&self, color: AnsiColor) -> Rgb {
        match color {
            AnsiColor::Spec(rgb) => [rgb.r, rgb.g, rgb.b],
            AnsiColor::Indexed(index) => self.ansi[index as usize],
            AnsiColor::Named(named) => self.named(named),
        }
    }

    fn named(&self, named: NamedColor) -> Rgb {
        match named {
            NamedColor::Foreground => self.foreground,
            NamedColor::Background => self.background,
            NamedColor::Cursor => self.cursor,
            // Dim variants sit just past Cursor; fold them onto their base
            // colour darkened, which is what most terminals do.
            other => {
                let index = other as usize;
                if index < 16 {
                    self.ansi[index]
                } else if (259..275).contains(&index) {
                    dim(self.ansi[index - 259])
                } else {
                    self.foreground
                }
            }
        }
    }
}

fn dim(rgb: Rgb) -> Rgb {
    [
        (rgb[0] as u16 * 2 / 3) as u8,
        (rgb[1] as u16 * 2 / 3) as u8,
        (rgb[2] as u16 * 2 / 3) as u8,
    ]
}

pub struct Terminal {
    term: Crosswords<VoidListener>,
    parser: Processor,
    palette: Palette,
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK)
    }

    pub fn with_scrollback(cols: usize, rows: usize, scrollback: usize) -> Self {
        let term = Crosswords::new(
            CrosswordsSize::new(cols.max(1), rows.max(1)),
            CursorShape::Block,
            VoidListener,
            WindowId::from(0),
            0,
            scrollback,
        );
        Self { term, parser: Processor::default(), palette: Palette::default() }
    }

    /// Applies VT bytes. These must already have the Ghostty snapshot and Rex's
    /// own APC messages taken out of them: see [`crate::stream`].
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        self.term.resize(CrosswordsSize::new(cols.max(1), rows.max(1)));
    }

    pub fn size(&self) -> (usize, usize) {
        (self.term.columns(), self.term.screen_lines())
    }

    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
    }

    /// How far back the view is scrolled, in whole lines.
    pub fn display_offset(&self) -> usize {
        self.term.display_offset()
    }

    /// How many lines of local scrollback there are above the view.
    ///
    /// Only what has streamed since this grid was seeded: the server keeps the
    /// authoritative history, and a resync is what reaches further back.
    pub fn history(&self) -> usize {
        self.term.history_size()
    }

    /// True while a program holds the alternate screen, where there is no
    /// scrollback and the wheel belongs to the program.
    pub fn is_alt_screen(&self) -> bool {
        self.term.mode().contains(Mode::ALT_SCREEN)
    }

    /// Scrolls the view to a whole-line offset, clamped to the scrollback.
    ///
    /// Takes an absolute offset rather than a delta because the grid itself is
    /// the one that clamps: output arriving while the view is scrolled back
    /// moves the offset to keep the same rows on screen, so a delta the caller
    /// worked out from an older offset would drift.
    pub fn scroll_to(&mut self, offset: usize) {
        let current = self.term.display_offset();
        let wanted = offset.min(self.history());
        if wanted != current {
            self.term.scroll_display(Scroll::Delta(wanted as i32 - current as i32));
        }
    }

    pub fn scroll_to_bottom(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    /// Puts the previous or next shell prompt at the top of the view, from the
    /// OSC 133 marks a shell with integration leaves behind.
    pub fn scroll_to_prompt(&mut self, forward: bool) {
        self.term.scroll_to_prompt(forward);
    }

    /// Throws away the grid and its local scrollback, for a resync.
    pub fn reset(&mut self) {
        let (cols, rows) = self.size();
        *self = Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK);
    }

    /// Copies the visible grid out for drawing.
    pub fn screen(&self) -> Screen {
        let rows = self.term.visible_rows();
        let cols = self.term.columns();
        let mut cells = Vec::with_capacity(rows.len() * cols);

        for row in &rows {
            self.push_row(row, cols, &mut cells);
        }

        let cursor = self.term.cursor();
        let display_offset = self.term.display_offset();
        let history = self.term.history_size();

        // The row above the view, for a fractional scroll to draw in the gap
        // it opens at the top. Lines count up from the top of the screen, so
        // the view starts at `-display_offset` and the row above it is one
        // line further back.
        let mut lead = Vec::new();
        if display_offset < history {
            let line = Line(-(display_offset as i32) - 1);
            self.push_row(&self.term.grid[line], cols, &mut lead);
        }
        // The cursor belongs to the live screen, so scrolling back hides it.
        let cursor_pos = if display_offset == 0 {
            let col = cursor.pos.col.0;
            let row = cursor.pos.row.0;
            if row >= 0 && (row as usize) < rows.len() && col < cols {
                Some((col, row as usize))
            } else {
                None
            }
        } else {
            None
        };

        Screen {
            cols,
            rows: rows.len(),
            cells,
            cursor: cursor_pos,
            cursor_shape: cursor.content,
            foreground: self.palette.foreground,
            background: self.palette.background,
            display_offset,
            history,
            lead,
            alt_screen: self.is_alt_screen(),
        }
    }

    /// Resolves one grid row into drawable cells.
    fn push_row(&self, row: &Row<Square>, cols: usize, out: &mut Vec<Cell>) {
        for col in 0..cols {
            let square = &row[Column(col)];
            let style = self.term.grid.style_of(square);
            let flags = style.flags;

            let mut fg = self.palette.resolve(style.fg);
            let mut bg = self.palette.resolve(style.bg);
            if flags.contains(StyleFlags::DIM) {
                fg = dim(fg);
            }
            if flags.contains(StyleFlags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if flags.contains(StyleFlags::HIDDEN) {
                fg = bg;
            }

            out.push(Cell {
                ch: square.c(),
                fg,
                bg,
                bold: flags.contains(StyleFlags::BOLD),
                italic: flags.contains(StyleFlags::ITALIC),
                underline: flags.intersects(StyleFlags::ALL_UNDERLINES),
                strikeout: flags.contains(StyleFlags::STRIKEOUT),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_lands_in_the_grid() {
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"hello world");

        let screen = terminal.screen();
        assert_eq!(screen.cols, 20);
        assert_eq!(screen.rows, 3);
        assert_eq!(screen.row_text(0).trim_end(), "hello world");
        assert_eq!(screen.cursor, Some((11, 0)));
    }

    #[test]
    fn sgr_colors_resolve_through_the_palette() {
        let mut terminal = Terminal::new(10, 1);
        terminal.feed(b"\x1b[31mr\x1b[0m");

        let screen = terminal.screen();
        let cell = screen.cell(0, 0).unwrap();
        assert_eq!(cell.ch, 'r');
        assert_eq!(cell.fg, Palette::default().ansi[1]);
    }

    #[test]
    fn inverse_swaps_foreground_and_background() {
        let mut terminal = Terminal::new(10, 1);
        terminal.feed(b"\x1b[7mx");

        let cell = *terminal.screen().cell(0, 0).unwrap();
        let palette = Palette::default();
        assert_eq!(cell.fg, palette.background);
        assert_eq!(cell.bg, palette.foreground);
    }

    #[test]
    fn bold_and_underline_survive_the_snapshot() {
        let mut terminal = Terminal::new(10, 1);
        terminal.feed(b"\x1b[1;4mx");

        let cell = *terminal.screen().cell(0, 0).unwrap();
        assert!(cell.bold);
        assert!(cell.underline);
    }

    #[test]
    fn resize_keeps_the_content() {
        let mut terminal = Terminal::new(80, 24);
        terminal.feed(b"the quick brown fox");
        terminal.resize(40, 10);

        let screen = terminal.screen();
        assert_eq!((screen.cols, screen.rows), (40, 10));
        assert_eq!(screen.row_text(0).trim_end(), "the quick brown fox");
    }

    #[test]
    fn the_cube_and_greys_are_where_xterm_puts_them() {
        let palette = Palette::default();
        assert_eq!(palette.ansi[16], [0, 0, 0]);
        assert_eq!(palette.ansi[231], [255, 255, 255]);
        assert_eq!(palette.ansi[232], [8, 8, 8]);
        assert_eq!(palette.ansi[255], [238, 238, 238]);
    }

    #[test]
    fn background_colours_reach_the_grid() {
        // What an editor's selection is made of. These travel in the cell
        // itself rather than in the style table, so read them back.
        let mut terminal = Terminal::new(20, 1);
        terminal.feed(b"\x1b[44mblue\x1b[0m \x1b[48;5;238mindexed\x1b[0m");

        let screen = terminal.screen();
        let palette = Palette::default();
        // "blue" is columns 0-3, the space is column 4, "indexed" starts at 5.
        assert_eq!(screen.cell(0, 0).unwrap().bg, palette.ansi[4], "SGR 44");
        assert_eq!(screen.cell(4, 0).unwrap().bg, palette.background, "the gap");
        assert_eq!(screen.cell(5, 0).unwrap().bg, palette.ansi[238], "SGR 48;5;238");
    }

    /// Enough output to fill the screen and push the rest into scrollback.
    fn filled(cols: usize, rows: usize, lines: usize) -> Terminal {
        let mut terminal = Terminal::with_scrollback(cols, rows, 1000);
        for line in 0..lines {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal
    }

    #[test]
    fn scrolling_back_shows_older_lines_and_hides_the_cursor() {
        let mut terminal = filled(20, 5, 20);
        let live = terminal.screen();
        assert_eq!(live.display_offset, 0);
        assert!(live.cursor.is_some(), "the live screen has the cursor");
        assert_eq!(live.history, 16, "20 lines and a prompt row in a 5-row screen");

        terminal.scroll_to(4);
        let back = terminal.screen();
        assert_eq!(back.display_offset, 4);
        assert_eq!(back.row_text(0).trim_end(), "line 12");
        assert_eq!(back.cursor, None, "the cursor belongs to the live screen");

        terminal.scroll_to_bottom();
        assert_eq!(terminal.screen().display_offset, 0);
    }

    #[test]
    fn a_scroll_stops_at_the_top_of_the_scrollback() {
        let mut terminal = filled(20, 5, 20);
        terminal.scroll_to(10_000);
        let screen = terminal.screen();
        assert_eq!(screen.display_offset, screen.history);
        assert_eq!(screen.row_text(0).trim_end(), "line 0");
        assert!(screen.lead.is_empty(), "nothing sits above the oldest line");
    }

    #[test]
    fn the_lead_row_is_the_one_just_above_the_view() {
        let mut terminal = filled(20, 5, 20);
        // At the bottom, the lead row is the line that just scrolled off.
        let screen = terminal.screen();
        assert_eq!(screen.row_text(0).trim_end(), "line 16");
        assert_eq!(screen.lead_text().trim_end(), "line 15");

        terminal.scroll_to(3);
        let screen = terminal.screen();
        assert_eq!(screen.row_text(0).trim_end(), "line 13");
        assert_eq!(screen.lead_text().trim_end(), "line 12");
        assert_eq!(screen.lead.len(), screen.cols);
    }

    #[test]
    fn output_arriving_while_scrolled_back_keeps_the_same_rows_on_screen() {
        // Without this a scrolled-back view would slide as a program printed.
        let mut terminal = filled(20, 5, 20);
        terminal.scroll_to(4);
        let before = terminal.screen().row_text(0);

        terminal.feed(b"more\r\nand more\r\n");
        let after = terminal.screen();
        assert_eq!(after.row_text(0), before);
        assert_eq!(after.display_offset, 6, "the offset grew with the history");
    }

    #[test]
    fn the_alternate_screen_is_reported() {
        let mut terminal = Terminal::new(20, 3);
        assert!(!terminal.screen().alt_screen);
        terminal.feed(b"\x1b[?1049h");
        assert!(terminal.screen().alt_screen, "an editor took the screen");
        terminal.feed(b"\x1b[?1049l");
        assert!(!terminal.screen().alt_screen);
    }

    #[test]
    fn a_truecolor_background_reaches_the_grid() {
        let mut terminal = Terminal::new(10, 1);
        terminal.feed(b"\x1b[48;2;10;20;30mx");
        assert_eq!(terminal.screen().cell(0, 0).unwrap().bg, [10, 20, 30]);
    }

    #[test]
    fn program_status_and_resume_oscs_are_consumed_not_printed() {
        // Both terminators, and both Rex OSCs, between visible text.
        let mut terminal = Terminal::new(20, 2);
        terminal.feed(b"ab\x1b]7501;state=working:app=cargo:msg=QnVpbGRpbmc=\x1b\\cd");
        terminal.feed(b"\x1b]7501;state=done:app=cargo\x07ef");
        terminal.feed(b"\x1b]7577;anything=here\x1b\\gh");
        let screen = terminal.screen();
        assert_eq!(screen.row_text(0).trim_end(), "abcdefgh");
        assert_eq!(screen.row_text(1).trim_end(), "");
        assert_eq!(screen.cursor, Some((8, 0)));
    }
}
