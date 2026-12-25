//! The terminal core: one rio-vt grid per block, behind this module.
//!
//! rio-vt is pre-1.0 and its API moves, so every use of it lives here and in
//! [`crate::pictures`], which is this module's too. The
//! rest of the client sees only [`Terminal`] and the plain [`Screen`] it hands
//! to the renderer.
//!
//! This drives `Processor` directly rather than through `performer::Machine`:
//! there is no local PTY to wrap, and the server's terminal already answers
//! queries such as device attributes. Anything rio-vt would reply to a PTY is
//! dropped, because sending it would answer the program twice.

use crate::ghostty::Saved;
use crate::pictures::{self, PathGuard, Picture, Pictures, Runs};
use rio_vt::ansi::CursorShape;
use rio_vt::ansi::graphics::KITTY_PLACEHOLDER;
use rio_vt::ansi::kitty_virtual::IncompletePlacement;
use rio_vt::config::colors::{AnsiColor, NamedColor};
use rio_vt::crosswords::grid::row::Row;
use rio_vt::crosswords::grid::{Dimensions, Scroll};
use rio_vt::crosswords::pos::{Boundary, Column, Direction, Line, Pos, Side};
use rio_vt::crosswords::search::{RegexIter, RegexSearch};
use rio_vt::crosswords::square::Square;
use rio_vt::crosswords::style::StyleFlags;
use rio_vt::crosswords::{Crosswords, CrosswordsSize, Mode};
use rio_vt::event::{VoidListener, WindowId};
use rio_vt::performer::handler::Processor;
use rio_vt::selection::{Selection, SelectionType};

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
    /// The OSC 8 hyperlink this cell is part of, as one more than its index
    /// in [`Screen::links`]; 0 is none. Cells of one link share the number.
    pub link: u16,
}

/// An OSC 8 hyperlink: what a program asked to be linked, and so untrusted.
/// The text over it may say anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The `id=` the program gave, or one rio-vt made up. Cells with the same
    /// id and target are one link.
    pub id: String,
    pub uri: String,
}

impl Cell {
    /// Whether this cell would draw nothing at all.
    pub fn is_blank_on(&self, background: Rgb) -> bool {
        (self.ch == ' ' || self.ch == '\0')
            && self.bg == background
            && !self.underline
            && !self.strikeout
            && self.link == 0
    }
}

/// A flattened copy of the visible grid, for the renderer to draw without
/// holding the grid's lock.
#[derive(Debug, Clone, PartialEq)]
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
    /// The distinct hyperlinks of the visible rows and the row above them,
    /// which [`Cell::link`] indexes (from 1).
    pub links: Vec<Link>,
    /// True while a program holds the alternate screen. There is no scrollback
    /// to show then, and the wheel belongs to the program.
    pub alt_screen: bool,
    /// True while the program has asked for mouse reports, in which case the
    /// mouse is the program's and a local selection takes Shift.
    pub mouse_reporting: bool,
    /// True while the program wants the pointer's every move, not only
    /// presses and drags (mode 1003).
    pub mouse_motion: bool,
    /// The selected cells that show, in view coordinates.
    pub selection: Option<Span>,
    /// Which visible cells a search matched, when one is open.
    pub search: Option<SearchMarks>,
    /// The pictures on the visible rows and the row above them, the furthest
    /// back first.
    ///
    /// A cell that holds a picture's place is blank when the picture is one of
    /// these, and still [`KITTY_PLACEHOLDER`] when it isn't here to be drawn.
    pub pictures: Vec<Picture>,
}

/// What a search looks like on the visible rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchMarks {
    /// One byte per cell of the rows from the one above the view to the last:
    /// `(row + 1) * cols + col`. [`MARK_NONE`], [`MARK_MATCH`] or
    /// [`MARK_CURRENT`].
    pub cells: Vec<u8>,
    pub cols: usize,
    /// Which match is the current one, counting from 1, and how many there are
    /// in the whole grid, scrollback included. 0 for none.
    pub current: usize,
    pub total: usize,
}

pub const MARK_NONE: u8 = 0;
pub const MARK_MATCH: u8 = 1;
pub const MARK_CURRENT: u8 = 2;

/// One match, as `(line, col)` of its first and last cell. Lines are the
/// grid's own: 0 is the top of the live screen and scrollback is negative.
type Found = ((i32, usize), (i32, usize));

/// The most matches one search keeps, so a one-letter query over a full
/// scrollback stays a count rather than a stall.
const MAX_MATCHES: usize = 20_000;

/// A search of one grid: what is looked for, and where it was found.
#[derive(Debug, Clone, Default)]
struct Search {
    query: String,
    case_sensitive: bool,
    /// In reading order.
    matches: Vec<Found>,
    current: Option<usize>,
}

/// A query as a pattern for rio-vt's regex search, which is what it has: every
/// character is taken literally, and the case is said outright because rio-vt
/// otherwise decides it by whether the query has a capital.
fn literal_pattern(query: &str, case_sensitive: bool) -> String {
    let mut pattern = String::from(if case_sensitive { "(?-i)" } else { "(?i)" });
    for ch in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern
}

/// Which cells a selection covers, as the view sees it.
///
/// Rows are relative to the top of the view, so row `-1` is the one above it
/// and a selection that began in scrollback has a negative start. Reading
/// order, first cell to last, both included: a linear selection, which is all
/// the three modes make (a line or a word is just a wider span).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: (i32, usize),
    pub end: (i32, usize),
}

impl Span {
    pub fn contains(&self, col: usize, row: i32) -> bool {
        (row, col) >= self.start && (row, col) <= self.end
    }
}

/// How a press starts a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKind {
    /// A drag: exactly the cells between the press and the pointer.
    Simple,
    /// A double click: the word under it, and words as it drags.
    Word,
    /// A triple click: the whole line, wrapped rows and all.
    Line,
}

/// A selection that spans more lines than this is not compared against the
/// output on every write, which would be a megabyte of text per chunk of a
/// busy program's output with everything selected.
const WATCHED_LINES: i32 = 2000;

impl Screen {
    /// Whether this cell is selected. Row `-1` is the row above the view.
    pub fn is_selected(&self, col: usize, row: i32) -> bool {
        self.selection.is_some_and(|span| span.contains(col, row))
    }

    /// What a search made of this cell: [`MARK_NONE`], [`MARK_MATCH`] or
    /// [`MARK_CURRENT`]. Row `-1` is the row above the view.
    pub fn search_mark(&self, col: usize, row: i32) -> u8 {
        let Some(search) = &self.search else { return MARK_NONE };
        if col >= search.cols || row < -1 {
            return MARK_NONE;
        }
        search.cells.get((row + 1) as usize * search.cols + col).copied().unwrap_or(MARK_NONE)
    }

    /// The link a cell is part of, as its number in [`Cell::link`] and the
    /// link. Row `-1` is the row above the view.
    pub fn link_at(&self, col: usize, row: i32) -> Option<(u16, &Link)> {
        let cell = if row < 0 { self.lead.get(col)? } else { self.cell(col, row as usize)? };
        let at = (cell.link as usize).checked_sub(1)?;
        self.links.get(at).map(|link| (cell.link, link))
    }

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
    /// The selected text as of the last write, to tell whether a program
    /// wrote over it. `None` until there is something to compare.
    seen: Option<String>,
    /// The search open on this grid, if one is.
    search: Option<Search>,
    pictures: Pictures,
    guard: PathGuard,
    /// A cell's size in pixels, as the terminal's owner gave it: what a
    /// program worked out how many cells a picture needs from.
    cell: (u32, u32),
}

impl Terminal {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK)
    }

    pub fn with_scrollback(cols: usize, rows: usize, scrollback: usize) -> Self {
        let term = Crosswords::new(
            grid_size(cols, rows, pictures::CELL),
            CursorShape::Block,
            VoidListener,
            WindowId::from(0),
            0,
            scrollback,
        );
        Self {
            term,
            parser: Processor::default(),
            palette: Palette::default(),
            seen: None,
            search: None,
            pictures: Pictures::default(),
            guard: PathGuard::default(),
            cell: pictures::CELL,
        }
    }

    /// Applies VT bytes. These must already have the Ghostty snapshot and Rex's
    /// own APC messages taken out of them: see [`crate::stream`].
    ///
    /// A selection survives output that only moves it: rio-vt carries it up
    /// with its lines as they scroll. One whose text a write changed is
    /// cleared, since it now selects something the user never chose.
    pub fn feed(&mut self, bytes: &[u8]) {
        let watching = self.watching_selection();
        if watching && self.seen.is_none() {
            self.seen = self.selection_text();
        }
        let history = self.term.history_size();
        self.parser.advance(&mut self.term, &self.guard.pass(bytes));
        self.pictures.collect(&mut self.term.graphics, pictures::MAX_BYTES);
        if self.search.is_some() {
            self.refresh_search(history);
        }
        if watching {
            let now = self.selection_text();
            if now != self.seen {
                self.term.selection = None;
                self.seen = None;
            }
        }
    }

    fn watching_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .filter(|selection| !selection.is_empty())
            .and_then(|selection| selection.to_range(&self.term))
            .is_some_and(|range| range.end.row.0 - range.start.row.0 <= WATCHED_LINES)
    }

    /// The cell at this view position, as a grid position. Row `-1` is the row
    /// above the view; anything outside the grid lands on its nearest cell.
    fn point(&self, col: usize, row: i32) -> Pos {
        let line = Line(row - self.term.display_offset() as i32);
        Pos::new(line, Column(col)).grid_clamp(&self.term.grid, Boundary::Grid)
    }

    /// Starts a selection at a cell of the view, replacing any. `right` says
    /// which half of the cell the pointer was in, which is what decides
    /// whether a drag includes the cell it began on.
    pub fn select_start(&mut self, kind: SelectKind, col: usize, row: i32, right: bool) {
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        let point = self.point(col, row);
        // rio-vt's word search, started on a blank, reaches out to the words on
        // either side and takes both. A blank is not a word: it is the one cell.
        if kind == SelectKind::Word && matches!(self.term.grid[point].c(), ' ' | '\0' | '\t') {
            let mut selection = Selection::new(SelectionType::Simple, point, Side::Left);
            selection.update(point, Side::Right);
            self.term.selection = Some(selection);
            self.seen = None;
            return;
        }
        let side = if right { Side::Right } else { Side::Left };
        self.term.selection = Some(Selection::new(ty, point, side));
        self.seen = None;
    }

    /// Moves the moving end of the selection to a cell of the view. With no
    /// selection yet this begins one there, so an extend with nothing to
    /// extend is an ordinary press.
    pub fn select_to(&mut self, col: usize, row: i32, right: bool) {
        let point = self.point(col, row);
        let side = if right { Side::Right } else { Side::Left };
        match self.term.selection.as_mut() {
            Some(selection) => selection.update(point, side),
            None => self.term.selection = Some(Selection::new(SelectionType::Simple, point, side)),
        }
        self.seen = None;
    }

    /// Selects everything: the scrollback and the screen.
    pub fn select_all(&mut self) {
        let grid = &self.term.grid;
        let first = Pos::new(grid.topmost_line(), Column(0));
        let last = Pos::new(grid.bottommost_line(), grid.last_column());
        let mut selection = Selection::new(SelectionType::Simple, first, Side::Left);
        selection.update(last, Side::Right);
        self.term.selection = Some(selection);
        self.seen = None;
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
        self.seen = None;
    }

    /// Whether anything is selected. A press with no drag leaves a selection
    /// of no cells, which is not one.
    pub fn has_selection(&self) -> bool {
        self.term
            .selection
            .as_ref()
            .is_some_and(|selection| !selection.is_empty() && selection.to_range(&self.term).is_some())
    }

    /// The selected text, as it should land on the clipboard.
    ///
    /// rio-vt reads it out of the grid itself: a row that wrapped is joined to
    /// the next without a newline, so a soft-wrapped line comes back as the one
    /// line it was, and rows end where their content does. Trailing spaces
    /// are trimmed on top of that, and the newline a line selection ends with
    /// is dropped, so pasting it runs nothing.
    pub fn selection_text(&self) -> Option<String> {
        if !self.has_selection() {
            return None;
        }
        let text = self.term.selection_to_string()?;
        let text = text.lines().map(str::trim_end).collect::<Vec<_>>().join("\n");
        (!text.is_empty()).then_some(text)
    }

    pub fn resize(&mut self, cols: usize, rows: usize) {
        let history = self.term.history_size();
        self.term.resize(grid_size(cols, rows, self.cell));
        if self.search.is_some() {
            self.refresh_search(history);
        }
    }

    /// Says how many pixels a cell is. 0 is not known, and changes nothing.
    pub fn set_cell_size(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || (width, height) == self.cell {
            return;
        }
        self.cell = (width, height);
        let (cols, rows) = self.size();
        self.resize(cols, rows);
    }

    /// Puts back something out of the snapshot the stream opened with. The
    /// grid must have its text by now, since a picture is placed by its row.
    pub fn restore(&mut self, saved: Saved) {
        match saved {
            Saved::Placement(place) => self.pictures.restore_place(place),
            Saved::Picture(picture) => {
                let (alternate, live) = (self.is_alt_screen(), self.live_row());
                self.pictures.restore(&mut self.term.graphics, picture, alternate, self.cell, live);
                self.pictures.collect(&mut self.term.graphics, pictures::MAX_BYTES);
            }
        }
    }

    /// How many bytes of pictures the grid holds.
    pub fn picture_bytes(&self) -> usize {
        self.pictures.bytes()
    }

    #[cfg(test)]
    pub(crate) fn trim_pictures(&mut self, cap: usize) {
        self.pictures.collect(&mut self.term.graphics, cap);
    }

    /// rio-vt's number for the top row of the live screen, which goes on
    /// counting the lines the scrollback has let go of.
    fn live_row(&self) -> i64 {
        self.term.lines_evicted() as i64 + self.term.history_size() as i64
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

    /// Throws away the grid and its local scrollback, for a stream that
    /// starts over. The colours and the pictures come again with the stream.
    pub fn reset(&mut self) {
        let (cols, rows) = self.size();
        let search = self.search.take();
        let cell = self.cell;
        *self = Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK);
        self.set_cell_size(cell.0, cell.1);
        // A search is the person's, not the grid's: it goes on looking.
        if let Some(search) = search {
            self.search_set(&search.query, search.case_sensitive);
        }
    }

    /// Replaces the grid with the server's own screen, for a resync. The
    /// stream carries on, so what only it says is kept: the pictures, which
    /// `screen` leaves out, and the colours.
    pub fn rebuild(&mut self, screen: &[u8]) {
        let (cols, rows) = self.size();
        let mut fresh = Self::with_scrollback(cols, rows, DEFAULT_SCROLLBACK);
        fresh.palette = self.palette;
        fresh.set_cell_size(self.cell.0, self.cell.1);
        fresh.feed(screen);

        fresh.pictures = std::mem::take(&mut self.pictures);
        let same_screen = fresh.is_alt_screen() == self.is_alt_screen();
        let lines = (self.live_row(), fresh.live_row());
        fresh.pictures.carry(&mut self.term.graphics, &mut fresh.term.graphics, same_screen, lines);

        let search = self.search.take();
        *self = fresh;
        if let Some(search) = search {
            self.search_set(&search.query, search.case_sensitive);
        }
    }

    // --- search --------------------------------------------------------------

    /// Starts looking for `query`, replacing any search, and makes a match
    /// current. A search that was already running keeps its place; a new one
    /// starts at the match nearest the bottom of what is on screen, which is
    /// where a terminal's news is. Nothing found leaves no current match.
    pub fn search_set(&mut self, query: &str, case_sensitive: bool) {
        let anchor = self
            .search
            .as_ref()
            .and_then(|search| search.current.and_then(|at| search.matches.get(at)))
            .map(|found| found.0);
        let matches = self.find_all(query, case_sensitive);
        let current = match anchor {
            // Typing on: the first match from where the last one was.
            Some(anchor) => matches.iter().position(|found| found.0 >= anchor).or(Some(0)),
            None => {
                let bottom = self.term.screen_lines() as i32 - 1 - self.term.display_offset() as i32;
                matches.iter().rposition(|found| found.0.0 <= bottom).or(Some(0))
            }
        }
        .filter(|_| !matches.is_empty());
        self.search = Some(Search { query: query.to_owned(), case_sensitive, matches, current });
        self.reveal_search();
    }

    /// Makes the next match (or the previous) current and brings it into view,
    /// wrapping round the ends of the scrollback.
    pub fn search_step(&mut self, forward: bool) {
        let Some(search) = self.search.as_mut() else { return };
        let total = search.matches.len();
        if total == 0 {
            return;
        }
        search.current = Some(match (search.current, forward) {
            (None, true) => 0,
            (None, false) => total - 1,
            (Some(at), true) => (at + 1) % total,
            (Some(at), false) => (at + total - 1) % total,
        });
        self.reveal_search();
    }

    /// Ends the search. What it found stops being drawn.
    pub fn search_clear(&mut self) {
        self.search = None;
    }

    pub fn is_searching(&self) -> bool {
        self.search.is_some()
    }

    /// The current match, counting from 1 (0 for none), and how many there are.
    pub fn search_count(&self) -> (usize, usize) {
        self.search.as_ref().map_or((0, 0), |search| (search.current.map_or(0, |at| at + 1), search.matches.len()))
    }

    /// The first row of the current match as a row of the view, whether or not
    /// it is on screen.
    pub fn search_current_row(&self) -> Option<i32> {
        let search = self.search.as_ref()?;
        Some(search.matches.get(search.current?)?.0.0 + self.term.display_offset() as i32)
    }

    /// Every match of `query` in the grid and its scrollback.
    fn find_all(&self, query: &str, case_sensitive: bool) -> Vec<Found> {
        if query.is_empty() {
            return Vec::new();
        }
        let Ok(mut regex) = RegexSearch::new(&literal_pattern(query, case_sensitive)) else {
            return Vec::new();
        };
        let grid = &self.term.grid;
        let first = Pos::new(grid.topmost_line(), Column(0));
        let last = Pos::new(grid.bottommost_line(), grid.last_column());
        RegexIter::new(first, last, Direction::Right, &self.term, &mut regex)
            .take(MAX_MATCHES)
            .map(|found| {
                let (start, end) = (found.start(), found.end());
                ((start.row.0, start.col.0), (end.row.0, end.col.0))
            })
            .collect()
    }

    /// Looks again after the grid changed under a search. `history` is how long
    /// the scrollback was before: every line that scrolled off has moved up
    /// that much, and the match that was current is looked for where it went.
    fn refresh_search(&mut self, history: usize) {
        let Some(old) = self.search.take() else { return };
        let moved = self.term.history_size() as i32 - history as i32;
        let matches = self.find_all(&old.query, old.case_sensitive);
        let current = old.current.and_then(|at| {
            let (line, col) = old.matches.get(at)?.0;
            matches
                .iter()
                .position(|found| found.0 == (line - moved, col))
                .or_else(|| (!matches.is_empty()).then(|| at.min(matches.len() - 1)))
        });
        self.search = Some(Search { matches, current, ..old });
    }

    /// Scrolls so the current match is on screen, near the middle when it had
    /// to move: a match at the very edge is one the eye has to hunt for.
    fn reveal_search(&mut self) {
        let Some(row) = self.search_current_row() else { return };
        let rows = self.term.screen_lines() as i32;
        if (0..rows).contains(&row) {
            return;
        }
        let line = row - self.term.display_offset() as i32;
        self.scroll_to((rows / 2 - line).max(0) as usize);
    }

    /// The marks for the rows on screen, with the row above them.
    fn search_marks(&self, rows: usize, cols: usize, offset: usize) -> Option<SearchMarks> {
        let search = self.search.as_ref()?;
        let mut cells = vec![MARK_NONE; (rows + 1) * cols];
        // The lines the cells stand for, as grid lines.
        let (top, bottom) = (-(offset as i32) - 1, rows as i32 - 1 - offset as i32);
        let first = search.matches.partition_point(|found| found.1.0 < top);
        let last_col = cols.saturating_sub(1);
        for (at, found) in search.matches.iter().enumerate().skip(first) {
            if found.0.0 > bottom {
                break;
            }
            let mark = if search.current == Some(at) { MARK_CURRENT } else { MARK_MATCH };
            for line in found.0.0.max(top)..=found.1.0.min(bottom) {
                let from = if line == found.0.0 { found.0.1 } else { 0 };
                let to = if line == found.1.0 { found.1.1 } else { last_col };
                let row = (line + offset as i32 + 1) as usize;
                for col in from..=to.min(last_col) {
                    let cell = &mut cells[row * cols + col];
                    *cell = (*cell).max(mark);
                }
            }
        }
        Some(SearchMarks {
            cells,
            cols,
            current: search.current.map_or(0, |at| at + 1),
            total: search.matches.len(),
        })
    }

    /// Copies the visible grid out for drawing.
    pub fn screen(&self) -> Screen {
        let rows = self.term.visible_rows();
        let cols = self.term.columns();
        let mut cells = Vec::with_capacity(rows.len() * cols);

        let mut links = Vec::new();
        let mut shown = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            self.push_row(row, cols, &mut cells, &mut links);
            self.push_pictures(row, index as i32, &mut cells[index * cols..], &mut shown);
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
            self.push_row(&self.term.grid[line], cols, &mut lead, &mut links);
            self.push_pictures(&self.term.grid[line], -1, &mut lead, &mut shown);
        }
        let top = self.live_row() - display_offset as i64;
        shown.extend(self.pictures.placed(&self.term.graphics, self.cell, top, rows.len()));
        shown.sort_by_key(|picture| picture.z);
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

        let selection = self
            .term
            .selection
            .as_ref()
            .filter(|selection| !selection.is_empty())
            .and_then(|selection| selection.to_range(&self.term))
            .map(|range| Span {
                start: (range.start.row.0 + display_offset as i32, range.start.col.0),
                end: (range.end.row.0 + display_offset as i32, range.end.col.0),
            });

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
            links,
            alt_screen: self.is_alt_screen(),
            mouse_reporting: self.term.mode().intersects(Mode::MOUSE_MODE),
            mouse_motion: self.term.mode().contains(Mode::MOUSE_MOTION),
            selection,
            search: self.search_marks(rows.len(), cols, display_offset),
            pictures: shown,
        }
    }

    /// Finds the pictures a row's placeholder characters stand for, and
    /// blanks the cells of the ones that are here.
    fn push_pictures(&self, row: &Row<Square>, at: i32, cells: &mut [Cell], shown: &mut Vec<Picture>) {
        if cells.iter().all(|cell| cell.ch != KITTY_PLACEHOLDER) {
            return;
        }
        let mut runs = Runs::default();
        for col in 0..cells.len() {
            let square = &row[Column(col)];
            // Which picture it is, and which part of it, is said by the
            // cell's colours and the marks combined with its character.
            let cell = (square.c() == KITTY_PLACEHOLDER).then(|| {
                let style = self.term.grid.style_of(square);
                let extras = square.extras_id_checked().and_then(|id| self.term.grid.extras_table.get(id));
                let marks = extras.map_or(&[][..], |extras| &extras.zerowidth);
                IncompletePlacement::from_cell(style.fg, style.underline_color, marks)
            });
            runs.push(col, cell);
        }
        for run in runs.finish(at) {
            let Some(found) = self.pictures.behind(&self.term.graphics, self.cell, &run) else { continue };
            let (_, from, to) = run.cells();
            for cell in &mut cells[from..to] {
                cell.ch = ' ';
            }
            if let Some(picture) = found {
                pictures::join(shown, picture);
            }
        }
    }

    /// Resolves one grid row into drawable cells.
    fn push_row(&self, row: &Row<Square>, cols: usize, out: &mut Vec<Cell>, links: &mut Vec<Link>) {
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

            // rio-vt keeps a hyperlink in the cell's extras, shared by every
            // cell of equal content, so equal links come out as one entry.
            let link = square
                .has_hyperlink()
                .then(|| square.extras_id_checked())
                .flatten()
                .and_then(|id| self.term.grid.extras_table.get(id))
                .and_then(|extras| extras.hyperlink.as_ref())
                .map_or(0, |link| {
                    let found = links.iter().position(|held| held.id == link.id() && held.uri == link.uri());
                    let at = found.unwrap_or_else(|| {
                        links.push(Link { id: link.id().to_owned(), uri: link.uri().to_owned() });
                        links.len() - 1
                    });
                    at as u16 + 1
                });

            out.push(Cell {
                link,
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

/// A grid's size, as rio-vt takes it.
fn grid_size(cols: usize, rows: usize, (width, height): (u32, u32)) -> CrosswordsSize {
    let (cols, rows) = (cols.max(1), rows.max(1));
    let pixels = (cols as u32 * width, rows as u32 * height);
    CrosswordsSize::new_with_dimensions(cols, rows, pixels.0, pixels.1, width, height)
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

#[cfg(test)]
mod selection_tests {
    use super::*;

    fn dragged(terminal: &mut Terminal, from: (usize, i32), to: (usize, i32)) {
        terminal.select_start(SelectKind::Simple, from.0, from.1, false);
        terminal.select_to(to.0, to.1, true);
    }

    #[test]
    fn a_drag_selects_the_cells_between_its_ends_whichever_way_it_went() {
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"hello world\r\nsecond line");

        dragged(&mut terminal, (6, 0), (4, 1));
        let forward = terminal.selection_text();
        assert_eq!(forward.as_deref(), Some("world\nsecon"));
        let span = terminal.screen().selection.unwrap();
        assert_eq!((span.start, span.end), ((0, 6), (1, 4)));

        // The same drag the other way round: anchor and head swap, nothing else.
        terminal.select_start(SelectKind::Simple, 4, 1, true);
        terminal.select_to(6, 0, false);
        assert_eq!(terminal.selection_text(), forward);
        assert_eq!(terminal.screen().selection.unwrap(), span);
    }

    #[test]
    fn a_press_with_no_drag_selects_nothing() {
        let mut terminal = Terminal::new(20, 2);
        terminal.feed(b"hello");
        terminal.select_start(SelectKind::Simple, 2, 0, false);
        assert!(!terminal.has_selection());
        assert_eq!(terminal.selection_text(), None);
        assert_eq!(terminal.screen().selection, None);
    }

    #[test]
    fn a_double_click_takes_the_word_and_stops_at_its_edges() {
        let mut terminal = Terminal::new(30, 2);
        terminal.feed(b"cargo build --release (now)");
        terminal.select_start(SelectKind::Word, 7, 0, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("build"));

        // On a space the word is the space, which is nothing to copy.
        terminal.select_start(SelectKind::Word, 5, 0, false);
        assert_eq!(terminal.selection_text(), None);

        terminal.select_start(SelectKind::Word, 14, 0, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("--release"));
    }

    #[test]
    fn a_triple_click_takes_the_line_without_its_trailing_space_or_newline() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(b"first   \r\nsecond one\r\nthird");
        terminal.select_start(SelectKind::Line, 3, 1, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("second one"));
        let span = terminal.screen().selection.unwrap();
        assert_eq!((span.start, span.end), ((1, 0), (1, 29)), "the whole row is drawn");

        // Dragging on from a line press takes whole lines.
        terminal.select_to(0, 2, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("second one\nthird"));
    }

    #[test]
    fn a_wrapped_line_comes_back_as_one_line() {
        let mut terminal = Terminal::new(10, 4);
        terminal.feed(b"abcdefghijklmnopqrstuvwxy\r\nnext");
        // Triple click on the middle row of the three the first line wrapped over.
        terminal.select_start(SelectKind::Line, 2, 1, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("abcdefghijklmnopqrstuvwxy"));

        // A drag across the wrap joins it too, and still breaks at the real newline.
        dragged(&mut terminal, (5, 0), (2, 3));
        assert_eq!(terminal.selection_text().as_deref(), Some("fghijklmnopqrstuvwxy\nnex"));
    }

    #[test]
    fn trailing_whitespace_is_trimmed_on_every_line() {
        let mut terminal = Terminal::new(12, 3);
        terminal.feed(b"ab   \r\n  cd  \r\n\r\nef");
        terminal.select_all();
        assert_eq!(terminal.selection_text().as_deref(), Some("ab\n  cd\n\nef"));
    }

    #[test]
    fn select_all_covers_scrollback_and_screen() {
        let mut terminal = Terminal::with_scrollback(20, 3, 100);
        for line in 0..10 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal.select_all();
        let text = terminal.selection_text().unwrap();
        assert!(text.starts_with("line 0\nline 1\n"), "{text:?}");
        assert!(text.ends_with("line 9"), "{text:?}");
        let span = terminal.screen().selection.unwrap();
        assert_eq!(span.end, (2, 19), "through the last cell of the view");
        assert!(span.start.0 < 0, "and back into the scrollback");
    }

    #[test]
    fn a_selection_follows_its_text_through_a_scroll() {
        let mut terminal = Terminal::with_scrollback(20, 5, 100);
        for line in 0..10 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        // The bottom row is the empty one under the last newline.
        assert_eq!(terminal.screen().row_text(2).trim_end(), "line 8");
        terminal.select_start(SelectKind::Line, 0, 2, false);
        let before = terminal.screen().selection.unwrap();
        assert_eq!(before.start.0, 2);

        terminal.scroll_to(3);
        let screen = terminal.screen();
        assert_eq!(screen.selection.unwrap().start.0, 5, "three rows further down the view");
        assert!(screen.is_selected(0, 5) && !screen.is_selected(0, 2));
        assert_eq!(terminal.selection_text().as_deref(), Some("line 8"));

        // Scrolled far enough that it is off the view: still selected, not shown.
        terminal.scroll_to(0);
        assert_eq!(terminal.selection_text().as_deref(), Some("line 8"));
    }

    #[test]
    fn a_selection_can_start_in_scrollback_and_end_on_the_screen() {
        let mut terminal = Terminal::with_scrollback(20, 5, 100);
        for line in 0..10 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal.scroll_to(4);
        terminal.select_start(SelectKind::Simple, 0, 0, false);
        terminal.scroll_to(0);
        terminal.select_to(5, 1, true);
        assert_eq!(
            terminal.selection_text().as_deref(),
            Some("line 2\nline 3\nline 4\nline 5\nline 6\nline 7"),
        );
    }

    #[test]
    fn new_output_that_scrolls_the_selection_leaves_it_selected() {
        let mut terminal = Terminal::with_scrollback(20, 5, 100);
        for line in 0..6 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal.select_start(SelectKind::Line, 0, 1, false);
        let text = terminal.selection_text();
        assert_eq!(text.as_deref(), Some("line 3"));

        terminal.feed(b"more\r\nand more\r\n");
        assert!(terminal.has_selection());
        assert_eq!(terminal.selection_text(), text);
        // It moved up with the text rather than staying on its row, and out of the view.
        assert_eq!(terminal.screen().selection.unwrap().start.0, -1, "above the view now");
    }

    #[test]
    fn a_write_over_the_selected_cells_clears_it() {
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"hello\r\nworld");
        terminal.select_start(SelectKind::Line, 0, 0, false);
        // Output elsewhere leaves it be.
        terminal.feed(b"!");
        assert!(terminal.has_selection());
        // A program redrawing the line does not.
        terminal.feed(b"\x1b[1;1Hjello");
        assert!(!terminal.has_selection());
        assert_eq!(terminal.screen().selection, None);
    }

    #[test]
    fn writing_the_same_text_back_does_not_clear_it() {
        // A prompt that redraws itself identically is not a change.
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"hello");
        terminal.select_start(SelectKind::Line, 0, 0, false);
        terminal.feed(b"\x1b[1;1Hhello");
        assert!(terminal.has_selection());
    }

    #[test]
    fn clearing_the_screen_or_leaving_for_the_alternate_screen_clears_it() {
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"hello");
        terminal.select_start(SelectKind::Line, 0, 0, false);
        terminal.feed(b"\x1b[?1049h");
        assert!(!terminal.has_selection());
    }

    #[test]
    fn extending_moves_only_the_head() {
        let mut terminal = Terminal::new(20, 2);
        terminal.feed(b"one two three");
        terminal.select_start(SelectKind::Word, 5, 0, false);
        assert_eq!(terminal.selection_text().as_deref(), Some("two"));
        terminal.select_to(10, 0, true);
        assert_eq!(terminal.selection_text().as_deref(), Some("two three"));
    }

    #[test]
    fn mouse_reporting_is_reported() {
        let mut terminal = Terminal::new(20, 2);
        assert!(!terminal.screen().mouse_reporting);
        terminal.feed(b"\x1b[?1000h");
        assert!(terminal.screen().mouse_reporting);
        terminal.feed(b"\x1b[?1000l");
        assert!(!terminal.screen().mouse_reporting);
    }

    // --- search ------------------------------------------------------------

    /// Ten numbered lines in a three-row view, so most are scrollback.
    fn numbered() -> Terminal {
        let mut terminal = Terminal::with_scrollback(20, 3, 100);
        for line in 0..10 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal
    }

    #[test]
    fn a_search_finds_matches_in_scrollback_as_well_as_on_screen() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        assert_eq!(terminal.search_count().1, 10, "every line, not just the three in view");
        terminal.search_set("line 1", false);
        assert_eq!(terminal.search_count().1, 1);
        // It was far above the view, and the view went to it.
        assert!(terminal.display_offset() > 0);
        let marks = terminal.screen().search.unwrap();
        assert_eq!((marks.current, marks.total), (1, 1));
        assert!(terminal.screen().cells.iter().zip(&marks.cells[terminal.screen().cols..]).any(|(_, mark)| *mark == MARK_CURRENT));
    }

    #[test]
    fn a_new_search_starts_at_the_match_nearest_the_bottom_of_the_view() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        let (at, total) = terminal.search_count();
        assert_eq!((at, total), (10, 10), "line 9 is the last line, and on screen");
        assert_eq!(terminal.display_offset(), 0, "nothing had to scroll");
    }

    #[test]
    fn next_and_previous_wrap_at_both_ends() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        assert_eq!(terminal.search_count(), (10, 10));
        terminal.search_step(true);
        assert_eq!(terminal.search_count(), (1, 10), "past the last is the first");
        terminal.search_step(false);
        assert_eq!(terminal.search_count(), (10, 10), "before the first is the last");
        terminal.search_step(false);
        assert_eq!(terminal.search_count(), (9, 10));
    }

    #[test]
    fn stepping_scrolls_the_current_match_into_view() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        terminal.search_step(true);
        let row = terminal.search_current_row().expect("a current match");
        assert!((0..3).contains(&row), "line 0 is on screen at row {row}");
        assert!(terminal.display_offset() > 0, "which meant scrolling back");
        terminal.search_step(false);
        assert_eq!(terminal.display_offset(), 0, "and forward again");
    }

    #[test]
    fn a_query_that_matches_nothing_has_no_current_match() {
        let mut terminal = numbered();
        terminal.search_set("absent", false);
        assert_eq!(terminal.search_count(), (0, 0));
        terminal.search_step(true);
        assert_eq!(terminal.search_count(), (0, 0));
        let marks = terminal.screen().search.expect("the search is still open");
        assert!(marks.cells.iter().all(|mark| *mark == MARK_NONE));
        // An empty query is nothing to look for, not everything.
        terminal.search_set("", false);
        assert_eq!(terminal.search_count(), (0, 0));
    }

    #[test]
    fn a_search_ignores_case_unless_asked() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(b"Error error ERROR");
        terminal.search_set("error", false);
        assert_eq!(terminal.search_count().1, 3);
        // A capital in the query does not make it case-sensitive on its own.
        terminal.search_set("Error", false);
        assert_eq!(terminal.search_count().1, 3);
        terminal.search_set("Error", true);
        assert_eq!(terminal.search_count().1, 1);
        terminal.search_set("error", true);
        assert_eq!(terminal.search_count().1, 1);
    }

    #[test]
    fn a_query_is_text_not_a_pattern() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(b"a.b a+b axb (x) [y]");
        terminal.search_set("a.b", false);
        assert_eq!(terminal.search_count().1, 1, "the dot is a dot");
        terminal.search_set("(x)", false);
        assert_eq!(terminal.search_count().1, 1);
        terminal.search_set("[y]", false);
        assert_eq!(terminal.search_count().1, 1);
        terminal.search_set("a+b", false);
        assert_eq!(terminal.search_count().1, 1);
    }

    #[test]
    fn matches_are_marked_on_the_cells_they_cover() {
        let mut terminal = Terminal::new(20, 3);
        terminal.feed(b"ab ab\r\nxab");
        terminal.search_set("ab", false);
        let screen = terminal.screen();
        let marks: Vec<(usize, i32, u8)> = (0..3)
            .flat_map(|row| (0..20).map(move |col| (col, row)))
            .map(|(col, row)| (col, row, screen.search_mark(col, row)))
            .filter(|(_, _, mark)| *mark != MARK_NONE)
            .collect();
        // The last is current: "ab" after the x.
        assert_eq!(
            marks,
            [(0, 0, 1), (1, 0, 1), (3, 0, 1), (4, 0, 1), (1, 1, 2), (2, 1, 2)]
        );
    }

    #[test]
    fn a_match_that_wraps_is_marked_on_both_rows() {
        let mut terminal = Terminal::new(10, 3);
        terminal.feed(b"aaaaaaaaxyz");
        terminal.search_set("xyz", false);
        let screen = terminal.screen();
        assert_eq!(screen.search_mark(8, 0), MARK_CURRENT);
        assert_eq!(screen.search_mark(9, 0), MARK_CURRENT);
        assert_eq!(screen.search_mark(0, 1), MARK_CURRENT);
        assert_eq!(screen.search_mark(1, 1), MARK_NONE);
    }

    #[test]
    fn matches_follow_what_the_program_writes() {
        let mut terminal = Terminal::with_scrollback(20, 3, 100);
        terminal.feed(b"ok\r\nerror one\r\n");
        terminal.search_set("error", false);
        assert_eq!(terminal.search_count(), (1, 1));

        // More output with a match in it: counted without asking again.
        terminal.feed(b"error two\r\n");
        assert_eq!(terminal.search_count().1, 2);
        // The current match is still the one it was, though it scrolled.
        assert_eq!(terminal.search_count().0, 1);

        // Output that moves the lines up does not lose it, and a match that
        // scrolls into the scrollback is still counted.
        terminal.feed(b"a\r\nb\r\nc\r\nd\r\n");
        assert_eq!(terminal.search_count(), (1, 2));

        // Overwriting the text removes the match.
        terminal.feed(b"\x1b[2J\x1b[Hnothing");
        assert_eq!(terminal.search_count().1, 2, "the scrollback still has both");
        terminal.feed(b"\x1b[3J");
        assert_eq!(terminal.search_count().1, 0);
    }

    #[test]
    fn clearing_ends_the_search() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        assert!(terminal.is_searching() && terminal.screen().search.is_some());
        terminal.search_clear();
        assert!(!terminal.is_searching());
        assert!(terminal.screen().search.is_none());
        assert_eq!(terminal.search_count(), (0, 0));
    }

    const OPEN: &str = "\x1b]8;;https://example.com/a\x1b\\";
    const CLOSE: &str = "\x1b]8;;\x1b\\";

    #[test]
    fn a_cell_carries_its_link_through_the_parser() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(format!("see {OPEN}here{CLOSE} now").as_bytes());
        let screen = terminal.screen();
        assert_eq!(screen.row_text(0).trim_end(), "see here now");
        assert!(screen.link_at(3, 0).is_none(), "the space before");
        let (_, link) = screen.link_at(4, 0).expect("the first cell of the link");
        assert_eq!(link.uri, "https://example.com/a");
        assert!(screen.link_at(8, 0).is_none(), "the space after");
        assert!(screen.link_at(9, 0).is_none(), "text after the close");
    }

    #[test]
    fn a_link_across_several_cells_is_one_link() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(format!("{OPEN}abcdef{CLOSE}").as_bytes());
        let screen = terminal.screen();
        let numbers: Vec<u16> = (0..6).map(|col| screen.link_at(col, 0).unwrap().0).collect();
        assert!(numbers.iter().all(|&number| number == numbers[0]), "{numbers:?}");
        assert_eq!(screen.links.len(), 1);
    }

    #[test]
    fn two_adjacent_links_are_not_merged() {
        let mut terminal = Terminal::new(30, 3);
        // Same target, no ids: still two links, as the program opened two.
        terminal.feed(format!("{OPEN}ab{OPEN}cd{CLOSE}").as_bytes());
        terminal.feed(b"\x1b]8;;https://example.com/b\x1b\\ef\x1b]8;;\x1b\\");
        let screen = terminal.screen();
        let at = |col| screen.link_at(col, 0).unwrap().0;
        assert_ne!(at(1), at(2), "ab and cd");
        assert_ne!(at(3), at(4), "cd and ef");
        assert_eq!(at(0), at(1));
        assert_eq!(screen.link_at(4, 0).unwrap().1.uri, "https://example.com/b");
    }

    #[test]
    fn an_explicit_id_joins_links_that_are_not_adjacent() {
        let mut terminal = Terminal::new(30, 3);
        terminal.feed(b"\x1b]8;id=k;https://example.com/a\x1b\\a\x1b]8;;\x1b\\ - ");
        terminal.feed(b"\x1b]8;id=k;https://example.com/a\x1b\\b\x1b]8;;\x1b\\");
        let screen = terminal.screen();
        assert_eq!(screen.link_at(0, 0).unwrap().0, screen.link_at(4, 0).unwrap().0);
    }

    #[test]
    fn a_link_survives_a_scroll() {
        let mut terminal = Terminal::new(30, 4);
        terminal.feed(format!("{OPEN}top{CLOSE}\r\n").as_bytes());
        for line in 0..6 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        assert!(terminal.screen().link_at(0, 0).is_none(), "scrolled off");
        let top = terminal.screen().history;
        terminal.scroll_to(top);
        let screen = terminal.screen();
        assert_eq!(screen.row_text(0).trim_end(), "top");
        assert_eq!(screen.link_at(1, 0).unwrap().1.uri, "https://example.com/a");

        // And in the row above the view, which a fractional scroll shows.
        terminal.scroll_to(top - 1);
        let screen = terminal.screen();
        assert_eq!(screen.link_at(1, -1).unwrap().1.uri, "https://example.com/a");
    }

    #[test]
    fn refining_the_query_keeps_the_place() {
        let mut terminal = numbered();
        terminal.search_set("line", false);
        terminal.search_step(false);
        terminal.search_step(false);
        assert_eq!(terminal.search_count(), (8, 10), "line 7");
        terminal.search_set("line ", false);
        assert_eq!(terminal.search_count(), (8, 10), "typing on stays at line 7");
    }
}
