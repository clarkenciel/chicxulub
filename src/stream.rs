//! Splitting a `rex.data.terminal.v1` stream into its three parts.
//!
//! The stream is not raw VT bytes. It starts with a snapshot in Ghostty's
//! snapshot format, of which only the pictures are any use here (see
//! [`crate::ghostty`]), and carries Rex's own messages
//! as APC sequences mixed into the program's output:
//!
//! ```text
//! ESC _ rex1;<nonce>;<json> ESC \
//! ```
//!
//! `<nonce>` is the data WELCOME's channel nonce in decimal. It is what tells a
//! real message from a look-alike a program printed, so a sequence whose nonce
//! doesn't match is passed through to the emulator untouched.
//!
//! The snapshot has no announced length, but its records say how long they are
//! and one of them is the last. A snapshot whose framing this doesn't know ends
//! at the `resize` message the server sends right after it: the first
//! well-nonced `rex1` sequence. That is the poorer way to find it, since a
//! picture's raw pixels can hold the two bytes that begin a sequence and hide
//! the message behind them.

use crate::ghostty::{Reader, Saved};
use serde::Deserialize;

/// APC starts with `ESC _`.
const APC_START: [u8; 2] = [0x1b, 0x5f];
/// A string terminator, `ESC \`.
const ST: [u8; 2] = [0x1b, 0x5c];
const REX_PREFIX: &[u8] = b"rex1;";

/// Give up on an unterminated APC sequence past this, and treat it as output.
/// Rex's own messages are far smaller.
const MAX_APC_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum TerminalItem {
    /// A picture out of the leading Ghostty snapshot, or a place one is shown.
    /// The rest of the snapshot is dropped, and the grid is seeded from
    /// `com.superlogical.terminal.format` instead.
    Saved(Saved),
    /// Bytes for the emulator, including any APC sequence a program printed.
    Vt(Vec<u8>),
    /// One of Rex's own messages.
    Rex(RexMessage),
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RexMessage {
    /// The terminal's size, and the owner that set it. One comes right after
    /// the snapshot, and another each time the size changes.
    Resize(Resize),
    /// The terminal's default colours. Each `theme` replaces the one before it.
    Theme(Theme),
    /// The program exited. No more output follows, but the stream stays open.
    ChildExited(ChildExited),
    /// A type this client doesn't know, which is skipped.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Resize {
    pub cols: u16,
    pub rows: u16,
    /// A cell's size in pixels, or 0 when it isn't known.
    #[serde(default)]
    pub cell_width_px: u32,
    #[serde(default)]
    pub cell_height_px: u32,
    /// The block's owner when the size was set, if it had one.
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Theme {
    /// Written as `RRGGBB` or `#RRGGBB`. Left out means the built-in colour.
    #[serde(default)]
    pub foreground: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    /// Changes to the 256-colour palette, each written as `index=RRGGBB`.
    #[serde(default)]
    pub palette: Vec<String>,
    /// `light` or `dark`, or left out to decide from `background`.
    #[serde(default)]
    pub scheme: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ChildExited {
    pub exit_code: i32,
}

pub struct TerminalStream {
    nonce: u64,
    in_snapshot: bool,
    /// Follows the snapshot, until it ends or stops making sense.
    reader: Option<Reader>,
    /// How many bytes of snapshot there have been.
    snapshot_len: usize,
    buffer: Vec<u8>,
}

impl TerminalStream {
    /// `nonce` is the channel nonce from the data WELCOME.
    pub fn new(nonce: u64) -> Self {
        Self {
            nonce,
            in_snapshot: true,
            reader: Some(Reader::default()),
            snapshot_len: 0,
            buffer: Vec::new(),
        }
    }

    /// True until the snapshot's end.
    pub fn in_snapshot(&self) -> bool {
        self.in_snapshot
    }

    /// How many bytes the snapshot has come to so far.
    pub fn snapshot_len(&self) -> usize {
        self.snapshot_len
    }

    /// Feeds one chunk and returns what it completed. A sequence split across
    /// chunks is held until the rest arrives.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TerminalItem> {
        let mut items = Vec::new();
        let bytes = self.follow_snapshot(bytes, &mut items);
        self.buffer.extend_from_slice(bytes);
        let mut cursor = 0usize;

        loop {
            let Some(offset) = find(&self.buffer[cursor..], &APC_START) else {
                // No sequence starts in what's left. Hold a trailing ESC, which
                // may be the first byte of one.
                let end = self.buffer.len()
                    - usize::from(self.buffer.last() == Some(&APC_START[0]));
                self.push(&mut items, cursor..end);
                cursor = end;
                break;
            };

            let start = cursor + offset;
            self.push(&mut items, cursor..start);
            cursor = start;

            let body = start + APC_START.len();
            let Some(end) = find(&self.buffer[body..], &ST) else {
                // Unterminated so far. Wait for more, unless it has grown past
                // anything Rex would send, in which case it is output.
                if self.buffer.len() - start > MAX_APC_BYTES {
                    let end = self.buffer.len();
                    self.push(&mut items, start..end);
                    cursor = end;
                }
                break;
            };

            let body_end = body + end;
            let next = body_end + ST.len();
            match self.parse(&self.buffer[body..body_end]) {
                Some(message) => {
                    // The first real message ends the snapshot.
                    self.in_snapshot = false;
                    items.push(TerminalItem::Rex(message));
                }
                // A program printed it: the emulator must see it unchanged.
                None => self.push(&mut items, start..next),
            }
            cursor = next;
        }

        self.buffer.drain(..cursor);
        items
    }

    /// Reads the snapshot out of the front of a chunk and returns the rest.
    fn follow_snapshot<'a>(&mut self, bytes: &'a [u8], items: &mut Vec<TerminalItem>) -> &'a [u8] {
        let Some(reader) = self.reader.as_mut() else { return bytes };
        match reader.feed(bytes) {
            Ok(progress) => {
                items.extend(progress.saved.into_iter().map(TerminalItem::Saved));
                self.snapshot_len += progress.used;
                if progress.finished {
                    self.reader = None;
                    self.in_snapshot = false;
                }
                &bytes[progress.used..]
            }
            Err(_) => {
                self.reader = None;
                bytes
            }
        }
    }

    /// Emits a range as VT bytes, or drops it as part of the snapshot.
    fn push(&mut self, items: &mut Vec<TerminalItem>, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        if self.in_snapshot {
            self.snapshot_len += range.len();
        } else {
            items.push(TerminalItem::Vt(self.buffer[range].to_vec()));
        }
    }

    /// Parses an APC body as one of Rex's messages, or `None` if a program
    /// printed it.
    fn parse(&self, body: &[u8]) -> Option<RexMessage> {
        let rest = body.strip_prefix(REX_PREFIX)?;
        let separator = rest.iter().position(|&byte| byte == b';')?;
        let nonce: u64 = std::str::from_utf8(&rest[..separator]).ok()?.parse().ok()?;
        if nonce != self.nonce {
            return None;
        }
        // A malformed body with the right nonce came from the server, so it is
        // skipped rather than shown to the emulator.
        Some(
            serde_json::from_slice(&rest[separator + 1..])
                .unwrap_or(RexMessage::Unknown),
        )
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONCE: u64 = 12345;

    fn apc(nonce: u64, json: &str) -> Vec<u8> {
        let mut bytes = APC_START.to_vec();
        bytes.extend_from_slice(format!("rex1;{nonce};{json}").as_bytes());
        bytes.extend_from_slice(&ST);
        bytes
    }

    fn resize() -> Vec<u8> {
        apc(NONCE, r#"{"type":"resize","cols":80,"rows":24}"#)
    }

    #[test]
    fn the_first_rex_message_ends_the_snapshot() {
        let mut stream = TerminalStream::new(NONCE);
        let mut input = b"ghostty-snapshot-bytes".to_vec();
        input.extend_from_slice(&resize());
        input.extend_from_slice(b"hello");

        let items = stream.feed(&input);

        assert_eq!(
            items,
            vec![
                TerminalItem::Rex(RexMessage::Resize(Resize {
                    cols: 80,
                    rows: 24,
                    cell_width_px: 0,
                    cell_height_px: 0,
                    owner: None,
                })),
                TerminalItem::Vt(b"hello".to_vec()),
            ]
        );
        assert!(!stream.in_snapshot());
        assert_eq!(stream.snapshot_len(), b"ghostty-snapshot-bytes".len());
    }

    /// Pixels can hold the bytes that begin a message, and one with no end hides
    /// whatever comes after it.
    #[test]
    fn a_snapshots_own_framing_says_where_it_ends() {
        let mut input = crate::ghostty::build::snapshot();
        let len = input.len();
        input.extend_from_slice(&resize());
        input.extend_from_slice(b"hello");

        for chunk in [5, input.len()] {
            let mut stream = TerminalStream::new(NONCE);
            let items: Vec<_> = input.chunks(chunk).flat_map(|part| stream.feed(part)).collect();
            assert_eq!(stream.snapshot_len(), len);
            let saved = items.iter().filter(|item| matches!(item, TerminalItem::Saved(_))).count();
            assert_eq!(saved, 6);
            assert!(matches!(items[saved], TerminalItem::Rex(RexMessage::Resize(_))));
            let vt: Vec<u8> = items[saved + 1..]
                .iter()
                .flat_map(|item| match item {
                    TerminalItem::Vt(bytes) => bytes.clone(),
                    other => panic!("expected VT: {other:?}"),
                })
                .collect();
            assert_eq!(vt, b"hello");
        }
    }

    #[test]
    fn a_wrong_nonce_is_passed_through_to_the_emulator() {
        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        let printed = apc(999, r#"{"type":"child_exited","exit_code":0}"#);
        let items = stream.feed(&printed);

        // Unchanged, including its ESC _ and ESC \.
        assert_eq!(items, vec![TerminalItem::Vt(printed)]);
    }

    #[test]
    fn a_wrong_nonce_before_the_first_message_stays_in_the_snapshot() {
        let mut stream = TerminalStream::new(NONCE);
        let items = stream.feed(&apc(999, r#"{"type":"resize","cols":1,"rows":1}"#));

        assert!(stream.in_snapshot());
        assert_eq!(items, vec![]);
        assert!(stream.snapshot_len() > 0);
    }

    #[test]
    fn a_sequence_split_across_chunks_is_held() {
        let mut stream = TerminalStream::new(NONCE);
        let whole = resize();
        let (head, tail) = whole.split_at(9);

        assert_eq!(stream.feed(head), vec![]);
        assert_eq!(
            stream.feed(tail),
            vec![TerminalItem::Rex(RexMessage::Resize(Resize {
                cols: 80,
                rows: 24,
                cell_width_px: 0,
                cell_height_px: 0,
                owner: None,
            }))]
        );
    }

    #[test]
    fn a_trailing_escape_is_held_rather_than_emitted() {
        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        // The ESC could begin a sequence, so it waits for the next byte.
        assert_eq!(stream.feed(b"ab\x1b"), vec![TerminalItem::Vt(b"ab".to_vec())]);
        assert_eq!(stream.feed(b"_rex1;"), vec![]);
        assert_eq!(
            stream.feed(b"12345;{\"type\":\"child_exited\",\"exit_code\":3}\x1b\\"),
            vec![TerminalItem::Rex(RexMessage::ChildExited(ChildExited { exit_code: 3 }))]
        );
    }

    #[test]
    fn an_unknown_type_is_skipped_not_shown() {
        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        let items = stream.feed(&apc(NONCE, r#"{"type":"from_the_future","x":1}"#));
        assert_eq!(items, vec![TerminalItem::Rex(RexMessage::Unknown)]);
    }

    #[test]
    fn a_theme_carries_its_palette_changes() {
        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        let items = stream.feed(&apc(
            NONCE,
            r##"{"type":"theme","background":"#101010","palette":["1=ff0000"],"scheme":"dark"}"##,
        ));
        assert_eq!(
            items,
            vec![TerminalItem::Rex(RexMessage::Theme(Theme {
                foreground: None,
                background: Some("#101010".into()),
                cursor: None,
                palette: vec!["1=ff0000".into()],
                scheme: Some("dark".into()),
            }))]
        );
    }

    #[test]
    fn an_unterminated_sequence_eventually_goes_to_the_emulator() {
        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        let mut junk = APC_START.to_vec();
        junk.extend(std::iter::repeat_n(b'x', MAX_APC_BYTES + 1));
        let items = stream.feed(&junk);

        assert_eq!(items.len(), 1);
        assert!(matches!(&items[0], TerminalItem::Vt(bytes) if bytes.len() == junk.len()));
    }

    #[test]
    fn rex_oscs_pass_through_whole_and_leave_the_screen_alone() {
        use crate::terminal::Terminal;

        let mut stream = TerminalStream::new(NONCE);
        stream.feed(&resize());

        // Split mid-sequence, as a socket might.
        let osc = b"hi\x1b]7501;state=working:app=cargo:msg=QnVpbGRpbmc=\x1b\\there";
        let mut terminal = Terminal::new(20, 2);
        let mut seen = Vec::new();
        for part in osc.chunks(7) {
            for item in stream.feed(part) {
                let TerminalItem::Vt(bytes) = item else { panic!("expected VT: {item:?}") };
                seen.extend_from_slice(&bytes);
                terminal.feed(&bytes);
            }
        }
        assert_eq!(seen, osc);
        assert_eq!(terminal.screen().row_text(0).trim_end(), "hithere");
    }
}
