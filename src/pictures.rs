//! The pictures of one grid: whose pixels are held, and where they are drawn.
//!
//! Programs show pictures with the Kitty graphics protocol, which rio-vt
//! speaks: it decodes them, knows which are placed where, and moves them as
//! their lines scroll. This takes the pixels off its hands, so there is one
//! copy of each and it is the one the renderer draws from, and turns its
//! placements into rectangles. It is part of [`crate::terminal`] in all but
//! name, and the only other place that uses rio-vt.

use crate::ghostty::{Place, SavedPicture, SavedPlacement};
use iced::advanced::image::Handle;
use rio_graphics::{ColorType, GraphicData, GraphicId};
use rio_vt::ansi::graphics::{
    Graphics, KittyPlacement, kitty_display_size, resolve_source_rect,
};
use rio_vt::ansi::kitty_virtual::{IncompletePlacement, PlaceholderRun, resolve_virtual_placement};
use rio_vt::ansi::graphics::VirtualPlacement;
use rio_vt::time::Instant;
use std::collections::HashMap;
use std::sync::Arc;

/// The most pixels one grid keeps, in bytes. Past it the oldest pictures go,
/// the ones that aren't shown anywhere first.
pub const MAX_BYTES: usize = 128 * 1024 * 1024;

/// A cell's size in pixels until the server says: what this client draws.
pub const CELL: (u32, u32) = (8, 16);

/// Virtual placements sit just under the text, which is where the cells that
/// hold their place are.
const BEHIND_TEXT: i32 = -1;

/// A decoded picture, ready to be drawn. Two are equal only when they are the
/// same one, so comparing screens never compares pixels.
#[derive(Debug, Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub handle: Handle,
}

impl PartialEq for Image {
    fn eq(&self, other: &Self) -> bool {
        self.handle.id() == other.handle.id()
    }
}

/// A rectangle in cells, from the top-left cell of the view. Rows above the
/// view are negative.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl CellRect {
    fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

/// One picture on a screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub image: Arc<Image>,
    /// Where the whole picture would land.
    pub whole: CellRect,
    /// The part of that which shows.
    pub shown: CellRect,
    /// What it is drawn over: the text too when this isn't negative, only the
    /// cells' backgrounds when it is.
    pub z: i32,
}

impl Picture {
    /// The same picture `rows` further up.
    pub fn up(&self, rows: usize) -> Self {
        let moved = |rect: CellRect| CellRect { y: rect.y - rows as f32, ..rect };
        Self { whole: moved(self.whole), shown: moved(self.shown), ..self.clone() }
    }
}

/// The pictures a grid holds, by rio-vt's id for each and when it was sent,
/// which together tell a picture from its replacement.
#[derive(Default)]
pub struct Pictures {
    held: HashMap<(u32, Instant), Arc<Image>>,
    /// Places read from a snapshot whose picture hasn't come yet.
    waiting: Vec<SavedPlacement>,
}

/// A run of placeholder cells, and where it is on screen.
pub struct Run {
    run: PlaceholderRun,
    col: usize,
    row: i32,
}

impl Pictures {
    /// Takes over the pixels of pictures that have arrived, and lets go of
    /// the ones that were deleted or replaced.
    pub fn collect(&mut self, graphics: &mut Graphics, cap: usize) {
        if self.held.is_empty()
            && graphics.kitty_images.is_empty()
            && graphics.kitty_inactive_screen.kitty_images.is_empty()
        {
            return;
        }
        let mut taken = 0;
        let both = graphics
            .kitty_images
            .iter_mut()
            .chain(graphics.kitty_inactive_screen.kitty_images.iter_mut());
        for (id, stored) in both {
            let pixels = std::mem::take(&mut stored.data.pixels);
            if pixels.is_empty() {
                continue;
            }
            taken += pixels.len();
            let (width, height) = (stored.data.width as u32, stored.data.height as u32);
            let handle = Handle::from_rgba(width, height, pixels);
            self.held.insert((*id, stored.transmission_time), Arc::new(Image { width, height, handle }));
        }
        // rio-vt counts what it holds to keep under a limit of its own.
        graphics.total_bytes = graphics.total_bytes.saturating_sub(taken);

        self.held.retain(|(id, sent), _| {
            [&graphics.kitty_images, &graphics.kitty_inactive_screen.kitty_images]
                .into_iter()
                .any(|images| images.get(id).is_some_and(|stored| stored.transmission_time == *sent))
        });
        self.trim(graphics, cap);
    }

    /// How many bytes of pixels are held.
    pub fn bytes(&self) -> usize {
        self.held.values().map(|image| image.width as usize * image.height as usize * 4).sum()
    }

    /// Drops pictures until what is left fits in `cap`: ones on the screen
    /// that isn't showing, then ones that aren't placed, then the oldest.
    fn trim(&mut self, graphics: &mut Graphics, cap: usize) {
        while self.bytes() > cap {
            let shown = |id: u32| {
                graphics.kitty_placements.keys().any(|(image, _)| *image == id)
                    || graphics.kitty_virtual_placements.keys().any(|(image, _)| *image == id)
            };
            let first = self.held.keys().copied().min_by_key(|(id, sent)| {
                let active = graphics
                    .kitty_images
                    .get(id)
                    .is_some_and(|stored| stored.transmission_time == *sent);
                (active, active && shown(*id), *sent)
            });
            let Some((id, sent)) = first else { return };
            self.held.remove(&(id, sent));
            let gone = |held: &u32, stored: &rio_vt::ansi::graphics::StoredImage| {
                *held == id && stored.transmission_time == sent
            };
            graphics.delete_kitty_images(gone);
            graphics.swap_kitty_screen_state();
            graphics.delete_kitty_images(gone);
            graphics.swap_kitty_screen_state();
        }
    }

    /// Puts back a place out of a snapshot, once its picture is here too.
    pub fn restore_place(&mut self, place: SavedPlacement) {
        self.waiting.push(place);
    }

    /// Puts back a picture out of a snapshot, and shows it in its places.
    ///
    /// `alternate` is which screen is showing, `cell` a cell's size in pixels,
    /// and `live` rio-vt's number for the top row of the live screen.
    pub fn restore(
        &mut self,
        graphics: &mut Graphics,
        picture: SavedPicture,
        alternate: bool,
        cell: (u32, u32),
        live: i64,
    ) {
        let other = picture.alternate != alternate;
        if other {
            graphics.swap_kitty_screen_state();
        }
        let id = picture.id;
        graphics.store_kitty_image(
            id,
            (picture.number != 0).then_some(picture.number),
            GraphicData {
                id: GraphicId::new(u64::from(id)),
                width: picture.width as usize,
                height: picture.height as usize,
                color_type: ColorType::Rgba,
                pixels: picture.pixels,
                is_opaque: false,
                resize: None,
                display_width: None,
                display_height: None,
                transmit_time: Instant::now(),
            },
        );
        let sent = graphics.kitty_images[&id].transmission_time;
        let (mine, rest) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|place| place.image == id && place.alternate == picture.alternate);
        self.waiting = rest;
        for place in mine {
            let number = place.id.unwrap_or_else(|| graphics.allocate_internal_placement_id());
            let [x, y, width, height] = place.source;
            let (columns, rows) = place.cells;
            match place.at {
                Place::Placeholders => {
                    graphics.kitty_virtual_placements.insert(
                        (id, number),
                        VirtualPlacement {
                            image_id: id,
                            placement_id: number,
                            columns,
                            rows,
                            x,
                            y,
                            width,
                            height,
                        },
                    );
                }
                // The other screen has no rows here to put one on.
                Place::Cell { .. } if other => {}
                Place::Cell { row, col } => {
                    let mut placement = KittyPlacement {
                        image_id: id,
                        placement_id: number,
                        source_x: x,
                        source_y: y,
                        source_width: width,
                        source_height: height,
                        dest_col: col.max(0) as usize,
                        dest_row: live + row,
                        columns,
                        rows,
                        requested_columns: columns,
                        requested_rows: rows,
                        pixel_width: 0,
                        pixel_height: 0,
                        cell_x_offset: place.offset.0,
                        cell_y_offset: place.offset.1,
                        z_index: place.z,
                        transmit_time: sent,
                    };
                    placement.rescale(
                        picture.width as usize,
                        picture.height as usize,
                        cell.0 as usize,
                        cell.1 as usize,
                    );
                    graphics.kitty_placements.insert((id, number), placement);
                }
            }
        }
        if other {
            graphics.swap_kitty_screen_state();
        }
    }

    fn image(&self, graphics: &Graphics, id: u32) -> Option<&Arc<Image>> {
        self.held.get(&(id, graphics.kitty_images.get(&id)?.transmission_time))
    }

    /// The pictures placed at a cell. `top` is rio-vt's number for the first
    /// row of the view.
    pub fn placed(&self, graphics: &Graphics, cell: (u32, u32), top: i64, rows: usize) -> Vec<Picture> {
        let mut placed: Vec<_> = graphics.kitty_placements.values().collect();
        // What is under what has to be the same on every frame.
        placed.sort_by_key(|placement| (placement.z_index, placement.image_id, placement.placement_id));
        let (cell_w, cell_h) = (cell.0 as f32, cell.1 as f32);
        placed
            .into_iter()
            .filter_map(|placement| {
                let image = self.image(graphics, placement.image_id)?;
                let (x, y, width, height) = resolve_source_rect(
                    placement.source_x,
                    placement.source_y,
                    placement.source_width,
                    placement.source_height,
                    image.width as usize,
                    image.height as usize,
                )?;
                let (shown_w, shown_h) = kitty_display_size(
                    width,
                    height,
                    placement.requested_columns,
                    placement.requested_rows,
                    cell.0 as usize,
                    cell.1 as usize,
                );
                let offset_x = placement.cell_x_offset.min(cell.0 - 1) as f32 / cell_w;
                let offset_y = placement.cell_y_offset.min(cell.1 - 1) as f32 / cell_h;
                let shown = CellRect::new(
                    placement.dest_col as f32 + offset_x,
                    (placement.dest_row - top) as f32 + offset_y,
                    shown_w as f32 / cell_w,
                    shown_h as f32 / cell_h,
                );
                // The row above the view can show too, on a fractional scroll.
                if shown.bottom() <= -1.0 || shown.y >= rows as f32 {
                    return None;
                }
                let whole = around(shown, (x, y, width, height), image);
                Some(Picture { image: Arc::clone(image), whole, shown, z: placement.z_index })
            })
            .collect()
    }

    /// The picture a run of placeholder cells shows its part of, or `None`
    /// when it isn't here. `Some(None)` is a run in the margin that keeps a
    /// picture's shape.
    pub fn behind(&self, graphics: &Graphics, cell: (u32, u32), at: &Run) -> Option<Option<Picture>> {
        let run = &at.run;
        let placement =
            resolve_virtual_placement(&graphics.kitty_virtual_placements, run.image_id, run.placement_id)?;
        let image = self.image(graphics, run.image_id)?;
        let source = resolve_source_rect(
            placement.x,
            placement.y,
            placement.width,
            placement.height,
            image.width as usize,
            image.height as usize,
        )?;
        let (cell_w, cell_h) = (cell.0 as f32, cell.1 as f32);
        let (width, height) = (source.2 as f32, source.3 as f32);
        let across = |asked: u32, pixels: f32, cell: f32| {
            if asked > 0 { asked as f32 } else { (pixels / cell).ceil().max(1.0) }
        };
        let columns = across(placement.columns, width, cell_w);
        let rows = across(placement.rows, height, cell_h);
        // As large as fits with its shape kept, in the middle.
        let scale = (columns * cell_w / width).min(rows * cell_h / height);
        let (fit_w, fit_h) = (width * scale / cell_w, height * scale / cell_h);
        let left = at.col as f32 - run.col as f32;
        let top = at.row as f32 - run.row as f32;
        let fitted =
            CellRect::new(left + (columns - fit_w) / 2.0, top + (rows - fit_h) / 2.0, fit_w, fit_h);
        let cells = CellRect::new(at.col as f32, at.row as f32, run.width as f32, 1.0);
        Some(overlap(fitted, cells).map(|shown| Picture {
            image: Arc::clone(image),
            whole: around(fitted, source, image),
            shown,
            z: BEHIND_TEXT,
        }))
    }

    /// Carries the pictures of a grid over to the one that replaces it, whose
    /// text came from the server without them. `lines` are rio-vt's numbers
    /// for the top row of the live screen in each.
    pub fn carry(
        &mut self,
        old: &mut Graphics,
        new: &mut Graphics,
        same_screen: bool,
        lines: (i64, i64),
    ) {
        if !same_screen {
            old.swap_kitty_screen_state();
        }
        std::mem::swap(&mut new.kitty_images, &mut old.kitty_images);
        std::mem::swap(&mut new.kitty_image_numbers, &mut old.kitty_image_numbers);
        std::mem::swap(&mut new.kitty_virtual_placements, &mut old.kitty_virtual_placements);
        std::mem::swap(&mut new.kitty_inactive_screen, &mut old.kitty_inactive_screen);
        std::mem::swap(&mut new.kitty_placements, &mut old.kitty_placements);
        new.next_internal_placement_id = old.next_internal_placement_id;
        if same_screen {
            for placement in new.kitty_placements.values_mut() {
                placement.dest_row += lines.1 - lines.0;
            }
        } else {
            new.kitty_placements.clear();
        }
    }
}

/// Joins the runs of one picture that line up from row to row, so a picture
/// is drawn once rather than in strips.
pub fn join(pictures: &mut Vec<Picture>, next: Picture) {
    let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let above = pictures.iter_mut().rev().find(|held| {
        held.image == next.image
            && held.z == next.z
            && close(held.whole.x, next.whole.x)
            && close(held.whole.y, next.whole.y)
            && close(held.whole.width, next.whole.width)
            && close(held.whole.height, next.whole.height)
            && close(held.shown.x, next.shown.x)
            && close(held.shown.width, next.shown.width)
            && close(held.shown.bottom(), next.shown.y)
    });
    match above {
        Some(held) => held.shown.height += next.shown.height,
        None => pictures.push(next),
    }
}

/// Where the whole of a picture lands when `source`, a part of it in pixels,
/// fills `shown`.
fn around(shown: CellRect, source: (usize, usize, usize, usize), image: &Image) -> CellRect {
    let (x, y, width, height) = source;
    let (across, down) = (shown.width / width as f32, shown.height / height as f32);
    CellRect::new(
        shown.x - x as f32 * across,
        shown.y - y as f32 * down,
        image.width as f32 * across,
        image.height as f32 * down,
    )
}

fn overlap(a: CellRect, b: CellRect) -> Option<CellRect> {
    let (left, top) = (a.x.max(b.x), a.y.max(b.y));
    let (right, bottom) = ((a.x + a.width).min(b.x + b.width), a.bottom().min(b.bottom()));
    (right > left && bottom > top).then(|| CellRect::new(left, top, right - left, bottom - top))
}

/// Groups the placeholder cells of one row into runs of one picture each.
#[derive(Default)]
pub struct Runs {
    open: Option<(IncompletePlacement, usize)>,
    done: Vec<(PlaceholderRun, usize)>,
}

impl Runs {
    /// The next cell of the row: a placeholder, or `None` for anything else.
    pub fn push(&mut self, col: usize, cell: Option<IncompletePlacement>) {
        if let (Some((open, _)), Some(cell)) = (self.open.as_mut(), &cell)
            && open.can_append(cell)
        {
            open.append();
            return;
        }
        if let Some((open, from)) = self.open.take() {
            self.done.push((open.complete(), from));
        }
        self.open = cell.map(|cell| (cell, col));
    }

    /// The runs of the row, which is row `row` of the view.
    pub fn finish(mut self, row: i32) -> impl Iterator<Item = Run> {
        self.push(0, None);
        self.done.into_iter().map(move |(run, col)| Run { run, col, row })
    }
}

impl Run {
    /// The cells it covers, as `(row, first, one past the last)`.
    pub fn cells(&self) -> (i32, usize, usize) {
        (self.row, self.col, self.col + self.run.width as usize)
    }
}

/// Keeps commands that name a file from reaching rio-vt.
///
/// A program can send a picture as a path for the terminal to read, or as a
/// temporary file for it to read **and delete**. The server is the one on the
/// program's machine: it reads the file and passes the picture itself on, and
/// a command that still names one here is one the server couldn't read. rio-vt
/// would look for it on *this* machine, so such a command is dropped.
#[derive(Default)]
pub struct PathGuard {
    state: Guard,
    /// The start of a command, held until it says how the picture is sent.
    held: Vec<u8>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Guard {
    #[default]
    Text,
    /// After an ESC.
    Escape,
    /// After `ESC _`.
    Command,
    /// In a graphics command's keys, up to the `;`.
    Keys,
    /// In a command that is being dropped, up to its end.
    Drop,
}

/// No command's keys are anything like this long.
const MAX_KEYS: usize = 4096;

impl PathGuard {
    /// Returns what of `bytes`, and of anything held from before, may go on.
    pub fn pass<'a>(&mut self, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        const ESC: u8 = 0x1b;
        if self.state == Guard::Text && !bytes.contains(&ESC) {
            return bytes.into();
        }
        let mut out = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            match (self.state, byte) {
                (Guard::Text, ESC) => {
                    self.state = Guard::Escape;
                    out.push(byte);
                }
                (Guard::Text, _) => out.push(byte),
                // Control characters inside a sequence act and leave it open.
                (Guard::Escape, ESC | 0..=0x17 | 0x19 | 0x1c..=0x1f) => out.push(byte),
                (Guard::Escape, b'_') => {
                    self.state = Guard::Command;
                    self.held.push(byte);
                }
                (Guard::Escape, _) => {
                    self.state = Guard::Text;
                    out.push(byte);
                }
                (Guard::Command, b'G') => {
                    self.state = Guard::Keys;
                    self.held.push(byte);
                }
                (Guard::Command | Guard::Keys, ESC | 0x18 | 0x1a | b';') | (Guard::Command, _) => {
                    let names_file = self.state == Guard::Keys && names_file(&self.held[2..]);
                    self.state = match (byte, names_file) {
                        (ESC, _) => Guard::Escape,
                        (b';', true) => Guard::Drop,
                        _ => Guard::Text,
                    };
                    if names_file {
                        self.held.clear();
                        // Ends the sequence the ESC before it began.
                        out.push(0x18);
                    } else {
                        out.append(&mut self.held);
                    }
                    if self.state != Guard::Drop {
                        out.push(byte);
                    }
                }
                (Guard::Keys, _) if self.held.len() >= MAX_KEYS => {
                    self.held.clear();
                    out.push(0x18);
                    self.state = Guard::Drop;
                }
                (Guard::Keys, _) => self.held.push(byte),
                (Guard::Drop, ESC) => {
                    self.state = Guard::Escape;
                    out.push(byte);
                }
                (Guard::Drop, 0x18 | 0x1a) => self.state = Guard::Text,
                (Guard::Drop, _) => {}
            }
        }
        out.into()
    }
}

/// Whether a command's keys ask for anything but the pixels that follow them.
fn names_file(keys: &[u8]) -> bool {
    keys.split(|&byte| byte == b',').any(|pair| {
        let mut parts = pair.splitn(2, |&byte| byte == b'=');
        let key = parts.next().unwrap_or_default().trim_ascii();
        let value = parts.next().unwrap_or_default().trim_ascii();
        key == b"t" && value != b"d"
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ghostty::Saved;
    use crate::terminal::{Screen, Terminal};
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;

    /// A graphics command that sends a picture of one colour as raw RGBA.
    fn send(keys: &str, width: usize, height: usize) -> String {
        let pixels = STANDARD.encode([200, 100, 50, 255].repeat(width * height));
        format!("\x1b_G{keys},f=32,s={width},v={height},q=2;{pixels}\x1b\\")
    }

    /// Placeholder cells for a picture, whose id is their colour.
    fn placeholders(id: u8, cols: u32, rows: u32) -> String {
        let mark = |index| rio_vt::ansi::kitty_virtual::index_to_diacritic(index).unwrap();
        (0..rows)
            .map(|row| {
                let cells: String =
                    (0..cols).map(|col| format!("\u{10eeee}{}{}", mark(row), mark(col))).collect();
                format!("\x1b[38;5;{id}m{cells}\x1b[39m\r\n")
            })
            .collect()
    }

    fn only(screen: &Screen) -> &Picture {
        let [picture] = &screen.pictures[..] else { panic!("one picture: {:?}", screen.pictures) };
        picture
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> CellRect {
        CellRect::new(x, y, width, height)
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[7; 3].repeat((width * height) as usize)).unwrap();
        writer.finish().unwrap();
        bytes
    }

    #[test]
    fn a_png_sent_in_pieces_lands_at_the_cursor() {
        let mut terminal = Terminal::new(20, 6);
        let data = STANDARD.encode(png(16, 32));
        let (first, rest) = data.split_at(40);
        terminal.feed(b"\r\n  ");
        terminal.feed(format!("\x1b_Ga=T,i=5,f=100,m=1;{first}\x1b\\").as_bytes());
        assert_eq!(terminal.screen().pictures, []);
        terminal.feed(format!("\x1b_Gm=0;{rest}\x1b\\").as_bytes());

        let screen = terminal.screen();
        let picture = only(&screen);
        assert_eq!((picture.image.width, picture.image.height), (16, 32));
        assert_eq!(picture.shown, rect(2.0, 1.0, 2.0, 2.0), "16×32 in cells of 8×16");
        assert_eq!(picture.whole, picture.shown);
    }

    #[test]
    fn a_placed_picture_shows_the_part_and_the_size_it_was_asked_for() {
        let mut terminal = Terminal::new(20, 10);
        terminal.feed(send("a=T,i=5,x=10,y=0,w=10,h=10,c=5,r=2", 20, 40).as_bytes());
        let screen = terminal.screen();
        let picture = only(&screen);
        assert_eq!(picture.shown, rect(0.0, 0.0, 5.0, 2.0));
        // Twice as wide and four times as tall as the part, from its left.
        assert_eq!(picture.whole, rect(-5.0, 0.0, 10.0, 8.0));
    }

    #[test]
    fn a_placed_picture_scrolls_with_its_lines_and_back() {
        let mut terminal = Terminal::new(20, 4);
        terminal.feed(send("a=T,i=5,c=2,r=2", 4, 4).as_bytes());
        terminal.feed(b"\r\n\r\n\r\n");
        assert_eq!(only(&terminal.screen()).shown.y, -1.0, "its top row has gone");
        terminal.feed(b"\r\n\r\n");
        assert_eq!(terminal.screen().pictures, [], "all of it has");
        terminal.scroll_to(3);
        assert_eq!(only(&terminal.screen()).shown.y, 0.0);
    }

    #[test]
    fn placeholders_show_one_picture_in_its_own_shape() {
        let mut terminal = Terminal::new(20, 6);
        terminal.feed(send("a=T,i=9,U=1,c=4,r=4", 16, 32).as_bytes());
        terminal.feed(placeholders(9, 4, 4).as_bytes());
        let screen = terminal.screen();
        let picture = only(&screen);
        // 4×4 cells are 32×64 pixels, which is this picture's shape.
        assert_eq!((picture.whole, picture.shown), (rect(0.0, 0.0, 4.0, 4.0), rect(0.0, 0.0, 4.0, 4.0)));
        assert!(picture.z < 0, "under the text");
        assert_eq!(screen.cell(1, 1).unwrap().ch, ' ', "and its cells are blank");

        // Half as tall, so there is a margin above and below.
        terminal.feed(b"\x1b[H");
        terminal.feed(send("a=T,i=9,U=1,c=4,r=4", 32, 32).as_bytes());
        let screen = terminal.screen();
        assert_eq!(only(&screen).shown, rect(0.0, 1.0, 4.0, 2.0));
        assert_eq!(screen.cell(0, 0).unwrap().ch, ' ', "the margin is blank too");
    }

    #[test]
    fn a_picture_that_is_not_here_leaves_its_placeholders() {
        let mut terminal = Terminal::new(20, 6);
        terminal.feed(placeholders(9, 4, 2).as_bytes());
        let screen = terminal.screen();
        assert_eq!(screen.pictures, []);
        assert_eq!(screen.cell(0, 0).unwrap().ch, '\u{10eeee}');
    }

    #[test]
    fn a_deleted_picture_goes_and_its_pixels_with_it() {
        let mut terminal = Terminal::new(20, 6);
        terminal.feed(send("a=T,i=5", 8, 8).as_bytes());
        terminal.feed(send("a=t,i=6", 8, 8).as_bytes());
        assert_eq!(terminal.picture_bytes(), 2 * 8 * 8 * 4);
        terminal.feed(b"\x1b_Ga=d,d=I,i=5,q=2\x1b\\");
        assert_eq!(terminal.screen().pictures, []);
        assert_eq!(terminal.picture_bytes(), 8 * 8 * 4);
        // Sent again under the same id, it replaces the one before.
        terminal.feed(send("a=T,i=6", 4, 4).as_bytes());
        assert_eq!(terminal.picture_bytes(), 4 * 4 * 4);
    }

    #[test]
    fn past_the_cap_the_pictures_not_shown_go_first() {
        let mut terminal = Terminal::new(20, 6);
        for (keys, id) in [("a=T", 1), ("a=t", 2), ("a=T", 3)] {
            terminal.feed(send(&format!("{keys},i={id}"), 8, 8).as_bytes());
        }
        let left = |terminal: &mut Terminal, pictures: usize| {
            terminal.trim_pictures(pictures * 8 * 8 * 4);
            assert_eq!(terminal.picture_bytes(), pictures * 8 * 8 * 4);
            terminal.screen().pictures.len()
        };
        assert_eq!(left(&mut terminal, 2), 2, "2 was never placed");
        let newer = Arc::clone(&terminal.screen().pictures[1].image);
        assert_eq!(left(&mut terminal, 1), 1);
        assert_eq!(only(&terminal.screen()).image, newer, "then the oldest");
    }

    #[test]
    fn each_screen_has_its_own_pictures() {
        let mut terminal = Terminal::new(20, 6);
        terminal.feed(send("a=T,i=5", 8, 8).as_bytes());
        let main = Arc::clone(&only(&terminal.screen()).image);
        terminal.feed(b"\x1b[?1049h");
        assert_eq!(terminal.screen().pictures, []);
        terminal.feed(send("a=T,i=5", 8, 8).as_bytes());
        assert_ne!(only(&terminal.screen()).image, main);
        terminal.feed(b"\x1b[?1049l");
        assert_eq!(only(&terminal.screen()).image, main);
    }

    #[test]
    fn a_rebuilt_grid_keeps_its_pictures_where_they_were() {
        let mut terminal = Terminal::new(20, 4);
        terminal.feed(b"one\r\ntwo\r\n");
        terminal.feed(send("a=T,i=5,c=2,r=1,C=1", 8, 8).as_bytes());
        terminal.feed(send("a=T,i=9,U=1,c=2,r=1", 16, 16).as_bytes());
        terminal.feed(format!("\r\n{}", placeholders(9, 2, 1)).as_bytes());
        terminal.feed(b"end");
        let before = terminal.screen();
        assert_eq!(before.pictures.len(), 2);

        // The same screen as the server would write it, with more above it.
        let text = format!("older\r\none\r\ntwo\r\n\r\n{}end", placeholders(9, 2, 1));
        terminal.rebuild(text.as_bytes());
        let after = terminal.screen();
        assert_eq!(after.row_text(0), before.row_text(0));
        assert_eq!(after.pictures, before.pictures);
        // And they are still the program's to delete.
        terminal.feed(b"\x1b_Ga=d,d=I,i=5,q=2\x1b\\\x1b_Ga=d,d=I,i=9,q=2\x1b\\");
        assert_eq!(terminal.screen().pictures, []);
    }

    #[test]
    fn a_picture_from_a_snapshot_goes_back_where_it_was() {
        let bytes = crate::ghostty::build::snapshot();
        let saved = crate::ghostty::Reader::default().feed(&bytes).unwrap().saved;
        let mut terminal = Terminal::new(20, 4);
        for line in 0..10 {
            terminal.feed(format!("line {line}\r\n").as_bytes());
        }
        terminal.feed(placeholders(8, 2, 1).trim_end().as_bytes());
        saved.into_iter().for_each(|item: Saved| terminal.restore(item));

        let screen = terminal.screen();
        let mut places: Vec<_> = screen.pictures.iter().map(|picture| picture.shown).collect();
        places.sort_by(|a, b| a.y.total_cmp(&b.y));
        // The second is 2×1 pixels in cells that are square together, so it
        // is a strip across the middle of them.
        assert_eq!(places, [rect(3.0, 2.0, 2.0, 1.0), rect(0.0, 3.25, 2.0, 0.5)]);
        terminal.scroll_to(5);
        assert_eq!(terminal.screen().pictures.iter().filter(|p| p.shown.y == 0.0).count(), 1);
    }

    #[test]
    fn cells_of_another_size_change_what_a_picture_needs() {
        let mut terminal = Terminal::new(20, 6);
        terminal.set_cell_size(16, 32);
        terminal.feed(send("a=T,i=5", 32, 32).as_bytes());
        assert_eq!(only(&terminal.screen()).shown, rect(0.0, 0.0, 2.0, 1.0));
        terminal.set_cell_size(8, 16);
        assert_eq!(only(&terminal.screen()).shown, rect(0.0, 0.0, 4.0, 2.0));
    }

    #[test]
    fn a_command_that_names_a_file_never_gets_through() {
        let file = std::env::temp_dir().join(format!("tty-graphics-protocol-{}.png", std::process::id()));
        std::fs::write(&file, png(8, 8)).unwrap();
        let path = STANDARD.encode(file.to_str().unwrap());
        let mut terminal = Terminal::new(40, 6);
        for keys in ["a=T,t=t,f=100", "t=f,a=T,f=100", "a=T,f=100,t=d,t=t", "a=T,f=100, t = t"] {
            let command = format!("a\x1b_G{keys};{path}\x1b\\b");
            terminal.feed(command.as_bytes());
            for byte in command.as_bytes() {
                terminal.feed(&[*byte]);
            }
            // A control character inside the sequence doesn't end it.
            terminal.feed(command.replace("\x1b_", "\x1b\n_").as_bytes());
        }
        let screen = terminal.screen();
        assert!(file.exists(), "a temporary file is deleted once it is read");
        std::fs::remove_file(&file).unwrap();
        assert_eq!(screen.pictures, []);
        let text: String = (0..screen.rows).map(|row| screen.row_text(row)).collect();
        assert_eq!(text.replace(' ', ""), "ab".repeat(12), "and what is around it is untouched");
    }

    /// Output arrives cut wherever the network cut it.
    #[test]
    fn a_picture_can_be_cut_anywhere_on_its_way() {
        let data = STANDARD.encode(png(16, 32));
        let (first, rest) = data.split_at(40);
        let whole = format!(
            "a\r\n\x1b_Ga=T,i=5,f=100,X=3,m=1;{first}\x1b\\\x1b_Gm=0;{rest}\x1b\\\r\nb",
        );
        for cut in 0..whole.len() {
            let mut terminal = Terminal::new(20, 6);
            let (before, after) = whole.as_bytes().split_at(cut);
            terminal.feed(before);
            terminal.feed(after);
            assert_eq!(terminal.screen().pictures.len(), 1, "cut at {cut}: {:?}", &whole[..cut]);
        }
    }

    #[test]
    fn the_guard_changes_nothing_else() {
        let text = format!(
            "plain\x1b[31mred\x1b]0;title\x07\x1b_Xother\x1b\\{}\x1b_G\x1b\\\x1b_Ga=d\x1b\\\x1b\x1b[0m",
            send("a=T,t=d,i=5", 8, 8),
        );
        for chunk in [1, 3, text.len()] {
            let mut guard = PathGuard::default();
            let passed: Vec<u8> =
                text.as_bytes().chunks(chunk).flat_map(|part| guard.pass(part).into_owned()).collect();
            assert_eq!(String::from_utf8(passed).unwrap(), text);
        }
    }
}
