//! The snapshot a terminal's stream opens with, read for its pictures.
//!
//! A `rex.data.terminal.v1` stream starts with the terminal as Ghostty writes
//! it out. rio-vt cannot be loaded from one, so the text of a grid comes from
//! `com.superlogical.terminal.format` instead (see `backend::attach_stream`).
//! That method leaves pictures out, and the snapshot is the only place the
//! ones already on screen are ever sent. So this reads the framing, takes the
//! pictures and where they sit, and skips everything else.
//!
//! The format is Ghostty's `src/terminal/snapshot`: ten bytes of envelope,
//! then records of a `u16` tag, a `u32` length, a `u32` CRC32C and a payload,
//! all little-endian. Ghostty calls version 1 unfinished and free to change,
//! so nothing here is trusted: a version, length or checksum that is not what
//! this knows gives the pictures up, and only them.

use std::collections::HashMap;

const MAGIC: &[u8; 8] = b"GHOSTSNP";
const VERSION: u16 = 1;
const ENVELOPE: usize = 10;
const HEADER: usize = 10;

const TERMINAL: u16 = 1;
const SCREEN: u16 = 2;
const PAGE: u16 = 3;
const HISTORY: u16 = 4;
const FINISH: u16 = 6;
const PICTURES: u16 = 8;
const PIXELS: u16 = 9;
const PAGE_PLACEMENTS: u16 = 10;

/// A picture larger than this is skipped rather than held.
pub const MAX_PICTURE_BYTES: usize = 128 * 1024 * 1024;
/// More than any table of pictures needs, though one can hold a transmission
/// that was cut off half way, bytes and all.
const MAX_TABLE_BYTES: usize = 32 * 1024 * 1024;

/// One picture out of a snapshot, with every place it is shown.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedPicture {
    /// Which of the terminal's two screens it belongs to.
    pub alternate: bool,
    pub id: u32,
    /// The number a program can call it by instead, or 0.
    pub number: u32,
    pub width: u32,
    pub height: u32,
    /// RGBA, `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

/// A place a picture is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedPlacement {
    pub alternate: bool,
    pub image: u32,
    /// The program's own number for it, or `None` for one the terminal made up.
    pub id: Option<u32>,
    pub at: Place,
    /// Pixels into the first cell.
    pub offset: (u32, u32),
    /// The part of the picture shown: `x, y, width, height`, 0 for the rest.
    pub source: [u32; 4],
    /// The cells it was asked to fill, 0 for whatever its size needs.
    pub cells: (u32, u32),
    pub z: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    /// Wherever the program printed placeholder characters for it.
    Placeholders,
    /// At a cell. `row` counts from the top of the live screen, so one in the
    /// scrollback is negative.
    Cell { row: i64, col: i64 },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Saved {
    /// Comes before the pixels of any picture it names, except for pictures
    /// in the scrollback, whose places come with their page of history.
    Placement(SavedPlacement),
    Picture(SavedPicture),
}

impl Saved {
    /// One line about it, for the probe.
    pub fn summary(&self) -> String {
        match self {
            Self::Placement(placement) => format!("picture {} at {:?}", placement.image, placement.at),
            Self::Picture(picture) => {
                format!("picture {}, {}\u{d7}{}", picture.id, picture.width, picture.height)
            }
        }
    }
}

/// Why a snapshot could not be followed to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// What one chunk came to.
#[derive(Debug, Default, PartialEq)]
pub struct Progress {
    pub saved: Vec<Saved>,
    /// How much of the chunk belonged to the snapshot.
    pub used: usize,
    /// The snapshot ended, `used` bytes into the chunk.
    pub finished: bool,
}

#[derive(Debug, Clone, Copy)]
struct Info {
    number: u32,
    width: u32,
    height: u32,
    /// Bytes for each pixel.
    depth: usize,
}

/// The record being read.
#[derive(Debug)]
struct Record {
    tag: u16,
    /// How much of its payload has still to come.
    left: usize,
    /// What is kept of the payload, up to `keep` bytes of it.
    payload: Vec<u8>,
    keep: usize,
    /// The checksum so far and the one the record claims, for a record that
    /// is kept whole. One that is only skimmed is not checked.
    check: Option<(u32, u32)>,
}

/// Follows a snapshot as it arrives, in chunks of any size.
#[derive(Debug, Default)]
pub struct Reader {
    started: bool,
    /// An envelope or a record's header, until all of it is here.
    head: Vec<u8>,
    record: Option<Record>,
    /// How many rows the live screen has.
    rows: i64,
    /// The screen the records now belong to, and the first row of each of its
    /// pages, counted from its first page.
    alternate: bool,
    pages: Vec<i64>,
    height: i64,
    /// Reading history, whose pages come newest first: the row the page
    /// before this one started on, counted from the top of the live screen.
    history: Option<i64>,
    /// How far above the live screen each screen's own pages start.
    overlap: [i64; 2],
    pictures: HashMap<(bool, u32), Info>,
}

impl Reader {
    /// Whether these are the first bytes of a snapshot this can read, or
    /// `None` when there are too few of them to tell.
    fn recognises(bytes: &[u8]) -> Option<bool> {
        let known = bytes.len().min(MAGIC.len());
        if bytes[..known] != MAGIC[..known] {
            return Some(false);
        }
        let version = bytes.get(MAGIC.len()..ENVELOPE)?;
        Some(u16::from_le_bytes([version[0], version[1]]) == VERSION)
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<Progress, Unreadable> {
        let mut progress = Progress::default();
        while progress.used < bytes.len() && !progress.finished {
            let rest = &bytes[progress.used..];
            let Some(record) = self.record.as_mut() else {
                let wanted = if self.started { HEADER } else { ENVELOPE };
                let take = rest.len().min(wanted - self.head.len());
                self.head.extend_from_slice(&rest[..take]);
                progress.used += take;
                if !self.started && Self::recognises(&self.head) == Some(false) {
                    return Err(Unreadable);
                }
                if self.head.len() < wanted {
                    continue;
                }
                let head = std::mem::take(&mut self.head);
                if self.started {
                    self.record = Some(self.begin(&head)?);
                    self.finish_record(&mut progress)?;
                } else {
                    self.started = true;
                }
                continue;
            };
            let take = rest.len().min(record.left);
            let part = &rest[..take];
            if let Some((sum, _)) = record.check.as_mut() {
                *sum = crc32c(*sum, part);
            }
            let room = record.keep.saturating_sub(record.payload.len());
            record.payload.extend_from_slice(&part[..take.min(room)]);
            record.left -= take;
            progress.used += take;
            self.finish_record(&mut progress)?;
        }
        Ok(progress)
    }

    fn begin(&self, head: &[u8]) -> Result<Record, Unreadable> {
        let tag = u16::from_le_bytes([head[0], head[1]]);
        let len = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as usize;
        let sum = u32::from_le_bytes([head[6], head[7], head[8], head[9]]);
        let most = match tag {
            PIXELS => MAX_PICTURE_BYTES,
            PICTURES | PAGE_PLACEMENTS => MAX_TABLE_BYTES,
            TERMINAL | SCREEN | HISTORY => 64 * 1024,
            // Only a page's size matters here, and it is the first thing in it.
            PAGE => 4,
            // The markers are empty, and that is the whole of their check.
            FINISH if len != 0 => return Err(Unreadable),
            _ => 0,
        };
        // What is too big to hold is skimmed past, as an unknown tag is.
        let whole = len <= most;
        let keep = match (tag, whole) {
            (PAGE, _) | (_, true) => most.min(len),
            _ => 0,
        };
        Ok(Record {
            tag,
            left: len,
            payload: Vec::with_capacity(keep.min(1 << 20)),
            keep,
            check: (whole && tag != PAGE).then(|| (crc32c(!0, &head[..6]), sum)),
        })
    }

    /// Acts on the record that is being read, if all of it is here.
    fn finish_record(&mut self, progress: &mut Progress) -> Result<(), Unreadable> {
        let Some(record) = self.record.take_if(|record| record.left == 0) else { return Ok(()) };
        if record.check.is_some_and(|(sum, claimed)| !sum != claimed) {
            return Err(Unreadable);
        }
        let whole = record.check.is_some();
        let mut fields = Fields(&record.payload);
        match record.tag {
            FINISH => progress.finished = true,
            TERMINAL => {
                fields.u16()?;
                self.rows = i64::from(fields.u16()?);
            }
            SCREEN => {
                self.alternate = fields.screen()?;
                self.pages.clear();
                self.height = 0;
                self.history = None;
            }
            HISTORY => {
                self.alternate = fields.screen()?;
                self.history = Some(self.overlap[usize::from(self.alternate)]);
            }
            PAGE => {
                fields.u16()?;
                let rows = i64::from(fields.u16()?);
                match self.history.as_mut() {
                    Some(top) => *top -= rows,
                    None => {
                        self.pages.push(self.height);
                        self.height += rows;
                        self.overlap[usize::from(self.alternate)] = self.rows - self.height;
                    }
                }
            }
            PICTURES if whole => self.table(fields, progress)?,
            PAGE_PLACEMENTS if whole => {
                let alternate = fields.screen()?;
                let top = self.history.ok_or(Unreadable)?;
                let count = fields.u32()?;
                placements(&mut fields, count, alternate, progress, |fields| {
                    Ok(top + i64::from(fields.u16()?))
                })?;
            }
            PIXELS if whole => {
                let alternate = fields.screen()?;
                let id = fields.u32()?;
                let frame = fields.u32()?;
                let len = fields.u64()?;
                let pixels = fields.0;
                if usize::try_from(len) != Ok(pixels.len()) {
                    return Err(Unreadable);
                }
                // Frame 1 is the picture. The rest are an animation's, which
                // this client shows the first frame of.
                if frame == 1
                    && let Some(info) = self.pictures.get(&(alternate, id))
                    && let Some(pixels) = rgba(pixels, info)
                {
                    progress.saved.push(Saved::Picture(SavedPicture {
                        alternate,
                        id,
                        number: info.number,
                        width: info.width,
                        height: info.height,
                        pixels,
                    }));
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// One screen's pictures and where they are shown, without their pixels.
    fn table(&mut self, mut fields: Fields<'_>, progress: &mut Progress) -> Result<(), Unreadable> {
        let alternate = fields.screen()?;
        fields.skip(8)?;
        let images = fields.u32()?;
        let count = fields.u32()?;
        fields.u8()?;
        for _ in 0..images {
            let id = fields.u32()?;
            let number = fields.u32()?;
            let (width, height) = (fields.u32()?, fields.u32()?);
            let depth = match fields.u8()? {
                0 => 3,
                1 => 4,
                3 => 2,
                4 => 1,
                _ => return Err(Unreadable),
            };
            fields.skip(1 + 8)?;
            if fields.u8()? != 0 {
                fields.skip(1 + 4 * 4)?;
                let frames = fields.u32()? as usize;
                fields.skip(frames.checked_mul(12).ok_or(Unreadable)?)?;
            }
            self.pictures.insert((alternate, id), Info { number, width, height, depth });
        }
        let (pages, overlap) = (&self.pages, self.overlap[usize::from(alternate)]);
        placements(&mut fields, count, alternate, progress, |fields| {
            let page = usize::from(fields.u16()?);
            let first = pages.get(page).ok_or(Unreadable)?;
            Ok(overlap + first + i64::from(fields.u16()?))
        })
        // What follows is a transmission that was cut off half way, which is
        // left to fail: its remaining pieces mean nothing without this one.
    }
}

/// Reads a list of placements. `row` reads the part of a location that says
/// which row it is on, which differs between the two records that hold them.
fn placements(
    fields: &mut Fields<'_>,
    count: u32,
    alternate: bool,
    progress: &mut Progress,
    row: impl Fn(&mut Fields<'_>) -> Result<i64, Unreadable>,
) -> Result<(), Unreadable> {
    let mut placed: HashMap<(u32, (bool, u32)), Place> = HashMap::new();
    for _ in 0..count {
        let (image, id) = (fields.u32()?, fields.placement()?);
        let at = match fields.u8()? {
            0 => {
                let row = row(fields)?;
                Some(Place::Cell { row, col: i64::from(fields.u16()?) })
            }
            1 => Some(Place::Placeholders),
            // Beside another placement, which always comes first.
            2 => {
                let parent = (fields.u32()?, fields.placement()?);
                let (across, down) = (i64::from(fields.i32()?), i64::from(fields.i32()?));
                match placed.get(&parent) {
                    Some(Place::Cell { row, col }) => {
                        Some(Place::Cell { row: row + down, col: col + across })
                    }
                    _ => None,
                }
            }
            _ => return Err(Unreadable),
        };
        let offset = (fields.u32()?, fields.u32()?);
        let source = [fields.u32()?, fields.u32()?, fields.u32()?, fields.u32()?];
        let cells = (fields.u32()?, fields.u32()?);
        let z = fields.i32()?;
        let Some(at) = at else { continue };
        placed.insert((image, id), at);
        progress.saved.push(Saved::Placement(SavedPlacement {
            alternate,
            image,
            id: id.0.then_some(id.1),
            at,
            offset,
            source,
            cells,
            z,
        }));
    }
    Ok(())
}

/// A picture's pixels as RGBA, or `None` if there aren't as many as it has.
fn rgba(pixels: &[u8], info: &Info) -> Option<Vec<u8>> {
    let area = (info.width as usize).checked_mul(info.height as usize)?;
    if area == 0
        || area.checked_mul(info.depth)? != pixels.len()
        || area.checked_mul(4)? > MAX_PICTURE_BYTES
    {
        return None;
    }
    Some(match info.depth {
        4 => pixels.to_vec(),
        3 => pixels.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        2 => pixels.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        _ => pixels.iter().flat_map(|&p| [p, p, p, 255]).collect(),
    })
}

/// A record's payload, read from the front.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N], Unreadable> {
        let (head, rest) = self.0.split_first_chunk::<N>().ok_or(Unreadable)?;
        self.0 = rest;
        Ok(*head)
    }

    fn skip(&mut self, count: usize) -> Result<(), Unreadable> {
        self.0 = self.0.get(count..).ok_or(Unreadable)?;
        Ok(())
    }

    fn u8(&mut self) -> Result<u8, Unreadable> {
        self.take::<1>().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Result<u16, Unreadable> {
        self.take().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Result<u32, Unreadable> {
        self.take().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Result<i32, Unreadable> {
        self.take().map(i32::from_le_bytes)
    }

    fn u64(&mut self) -> Result<u64, Unreadable> {
        self.take().map(u64::from_le_bytes)
    }

    /// Which screen: `false` for the main one and `true` for the alternate.
    fn screen(&mut self) -> Result<bool, Unreadable> {
        match self.u16()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Unreadable),
        }
    }

    /// A placement's id, and whether the program chose it. Ones the terminal
    /// made up are numbered apart, so the two can share a number.
    fn placement(&mut self) -> Result<(bool, u32), Unreadable> {
        Ok((self.u8()? != 0, self.u32()?))
    }
}

/// CRC32C, a byte at a time. Start from `!0` and invert the result.
fn crc32c(mut sum: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut index = 0;
        while index < 256 {
            let mut value = index as u32;
            let mut bit = 0;
            while bit < 8 {
                value = if value & 1 == 1 { (value >> 1) ^ 0x82f6_3b78 } else { value >> 1 };
                bit += 1;
            }
            table[index] = value;
            index += 1;
        }
        table
    };
    for &byte in bytes {
        sum = TABLE[((sum ^ u32::from(byte)) & 0xff) as usize] ^ (sum >> 8);
    }
    sum
}

/// Builds snapshots, for the tests here and in the modules that use one.
#[cfg(test)]
pub(crate) mod build {
    use super::*;

    pub fn envelope() -> Vec<u8> {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(VERSION.to_le_bytes());
        bytes
    }

    pub fn record(tag: u16, payload: &[u8]) -> Vec<u8> {
        let mut bytes = tag.to_le_bytes().to_vec();
        bytes.extend((payload.len() as u32).to_le_bytes());
        let sum = !crc32c(crc32c(!0, &bytes), payload);
        bytes.extend(sum.to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    fn numbers(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|value| value.to_le_bytes()).collect()
    }

    fn page(rows: u16) -> Vec<u8> {
        let mut payload = 20u16.to_le_bytes().to_vec();
        payload.extend(rows.to_le_bytes());
        payload.extend([0; 40]);
        record(PAGE, &payload)
    }

    /// A placement of picture `image` on row `row` of a page (`page` names it
    /// when the record it goes in doesn't), or a virtual one.
    fn placement(image: u32, id: u32, page: Option<u16>, at: Option<(u16, u16)>) -> Vec<u8> {
        let mut bytes = numbers(&[image]);
        bytes.push(1);
        bytes.extend(numbers(&[id]));
        match at {
            Some((row, col)) => {
                bytes.push(0);
                bytes.extend(page.into_iter().flat_map(u16::to_le_bytes));
                bytes.extend(row.to_le_bytes());
                bytes.extend(col.to_le_bytes());
            }
            None => bytes.push(1),
        }
        bytes.extend(numbers(&[0, 0, 0, 0, 0, 0, 2, 1, 0]));
        bytes
    }

    /// A terminal of 20 by 4 with 2×1 pictures: 7 on the last row but one of
    /// the screen, 8 shown through placeholders, and 9 in the scrollback, on
    /// the fifth row above the screen.
    pub fn snapshot() -> Vec<u8> {
        let mut bytes = envelope();
        let mut terminal = 20u16.to_le_bytes().to_vec();
        terminal.extend(4u16.to_le_bytes());
        terminal.extend([0; 99]);
        bytes.extend(record(TERMINAL, &terminal));

        // Two pages of its own, whose first row is one above the screen.
        bytes.extend(record(SCREEN, &[0; 53]));
        bytes.extend(page(2));
        bytes.extend(page(3));
        let mut table = 0u16.to_le_bytes().to_vec();
        table.extend(numbers(&[10, 1, 3, 2]));
        table.push(0);
        for (id, format, len) in [(9, 1, 8u64), (7, 0, 6), (8, 4, 2)] {
            table.extend(numbers(&[id, 0, 2, 1]));
            table.extend([format, 0]);
            table.extend(len.to_le_bytes());
            table.push(0);
        }
        table.extend(placement(7, 1, Some(1), Some((1, 3))));
        table.extend(placement(8, 2, None, None));
        bytes.extend(record(PICTURES, &table));
        bytes.extend(record(7, &[]));
        bytes.extend(record(5, &[]));

        let pixels = |id: u32, pixels: &[u8]| {
            let mut payload = 0u16.to_le_bytes().to_vec();
            payload.extend(numbers(&[id, 1]));
            payload.extend((pixels.len() as u64).to_le_bytes());
            payload.extend(pixels);
            record(PIXELS, &payload)
        };
        bytes.extend(pixels(7, &[255, 0, 0, 0, 0, 255]));
        bytes.extend(pixels(8, &[10, 20]));
        // A kind of record from the future, which is stepped over.
        bytes.extend(record(0x4000, b"\x1b_something"));

        let mut history = 0u16.to_le_bytes().to_vec();
        history.extend(numbers(&[2]));
        bytes.extend(record(HISTORY, &history));
        bytes.extend(page(3));
        bytes.extend(page(6));
        // The older page's rows are 10 to 5 above the screen.
        let mut table = 0u16.to_le_bytes().to_vec();
        table.extend(numbers(&[1]));
        table.extend(placement(9, 1, None, Some((5, 0))));
        bytes.extend(record(PAGE_PLACEMENTS, &table));
        bytes.extend(pixels(9, &[1, 2, 3, 4, 5, 6, 7, 8]));
        bytes.extend(record(FINISH, &[]));
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(bytes: &[u8], chunk: usize) -> (Vec<Saved>, usize, bool) {
        let mut reader = Reader::default();
        let (mut saved, mut used, mut finished) = (Vec::new(), 0, false);
        for part in bytes.chunks(chunk) {
            if finished {
                break;
            }
            let progress = reader.feed(part).expect("readable");
            saved.extend(progress.saved);
            used += progress.used;
            finished = progress.finished;
        }
        (saved, used, finished)
    }

    #[test]
    fn the_checksum_is_crc32c() {
        assert_eq!(!crc32c(!0, b"123456789"), 0xe306_9283);
    }

    #[test]
    fn a_snapshots_pictures_and_their_places_are_read_in_chunks_of_any_size() {
        let mut bytes = build::snapshot();
        let len = bytes.len();
        bytes.extend(b"\x1b_rex1;what follows it");

        for chunk in [1, 7, 64, bytes.len()] {
            let (saved, used, finished) = read(&bytes, chunk);
            assert!(finished);
            assert_eq!(used, len, "and not a byte of what follows");
            let places: Vec<_> = saved
                .iter()
                .filter_map(|saved| match saved {
                    Saved::Placement(place) => Some((place.image, place.id, place.at, place.cells)),
                    Saved::Picture(_) => None,
                })
                .collect();
            assert_eq!(
                places,
                [
                    (7, Some(1), Place::Cell { row: 2, col: 3 }, (2, 1)),
                    (8, Some(2), Place::Placeholders, (2, 1)),
                    (9, Some(1), Place::Cell { row: -5, col: 0 }, (2, 1)),
                ],
            );
            let pictures: Vec<_> = saved
                .into_iter()
                .filter_map(|saved| match saved {
                    Saved::Picture(picture) => Some((picture.id, picture.pixels)),
                    Saved::Placement(_) => None,
                })
                .collect();
            assert_eq!(
                pictures,
                [
                    (7, vec![255, 0, 0, 255, 0, 0, 255, 255]),
                    (8, vec![10, 10, 10, 255, 20, 20, 20, 255]),
                    (9, vec![1, 2, 3, 4, 5, 6, 7, 8]),
                ],
                "all of them as RGBA",
            );
        }
    }

    #[test]
    fn anything_unexpected_gives_the_snapshot_up() {
        let good = build::snapshot();

        let mut version = good.clone();
        version[8] = 2;
        assert_eq!(Reader::default().feed(&version), Err(Unreadable));

        // One bit of the first record after the envelope.
        let mut damaged = good.clone();
        damaged[ENVELOPE + HEADER + 50] ^= 1;
        assert_eq!(Reader::default().feed(&damaged), Err(Unreadable));

        // A table that claims more pictures than it has.
        let mut table = build::envelope();
        let mut payload = vec![0; 10];
        payload.extend(u32::MAX.to_le_bytes());
        payload.extend([0; 5]);
        table.extend(build::record(PICTURES, &payload));
        assert_eq!(Reader::default().feed(&table), Err(Unreadable));

        assert_eq!(Reader::default().feed(b"\x1b_rex1;"), Err(Unreadable));
    }

    #[test]
    fn a_picture_too_big_to_hold_is_skimmed_past() {
        let mut bytes = build::envelope();
        bytes.extend(PIXELS.to_le_bytes());
        bytes.extend((MAX_PICTURE_BYTES as u32 + 1).to_le_bytes());
        bytes.extend([0; 4]);
        let mut reader = Reader::default();
        reader.feed(&bytes).expect("its size is no reason to stop");
        let part = vec![0; 1 << 20];
        for _ in 0..128 {
            assert_eq!(reader.feed(&part).expect("readable").saved, []);
        }
        let held = reader.record.as_ref().expect("one byte to go");
        assert_eq!((held.left, held.payload.len()), (1, 0));
    }
}
