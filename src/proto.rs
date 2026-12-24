//! The `rex.control.v1` wire format.
//!
//! Shapes come from the server's own API reference, kept at
//! `docs/rex-api-protocol.md`. Two details are easy to get wrong: a request's
//! arguments go in `payload` (not `args`), and its `id` is a non-empty string
//! (a number closes the connection with 1002).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

pub const CONTROL_PATH: &str = "/api/control";
pub const DATA_PATH: &str = "/api/data";
pub const HELP_PATH: &str = "/api/help";
/// The server's own API reference, as Markdown. Served at the root, not under
/// `/api`, unlike the endpoints the reference itself lists.
pub const LLMS_TXT_PATH: &str = "/llms.txt";
pub const LLMS_HTML_PATH: &str = "/llms.html";

pub const CONTROL_PROTOCOL: &str = "rex.control.v1";
pub const TERMINAL_SUBPROTOCOL: &str = "rex.data.terminal.v1";
pub const BYTES_SUBPROTOCOL: &str = "rex.data.bytes.v1";

/// The revision this client is written against. The server picks the newest
/// revision both sides speak and translates its messages to it, so claiming a
/// revision the server doesn't have is safe.
pub const API_REVISION: u32 = 69;

/// Every server allows at least this much, whatever its welcome says.
pub const MIN_MESSAGE_BYTES: u64 = 65536;

/// A hello must stay under this and must not be compressed: it can carry a
/// reconnect token, and compressing a secret leaks it.
pub const COMPRESSION_THRESHOLD: usize = 512;

/// The server drops a connection that hasn't said hello within this long.
pub const HELLO_DEADLINE_SECS: u64 = 5;

#[derive(Debug, Clone, Serialize)]
pub struct ClientInfo {
    /// `app`, `cli`, `agent`, or `other`.
    pub kind: &'static str,
    pub name: String,
    pub version: String,
}

impl ClientInfo {
    pub fn app(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self { kind: "app", name: name.into(), version: version.into() }
    }

    pub fn cli(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self { kind: "cli", name: name.into(), version: version.into() }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename = "hello")]
pub struct Hello {
    pub api_revision: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_min_revision: Option<u32>,
    pub client: ClientInfo,
    /// The token from the last welcome, to continue that client. Never log it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reconnect_token: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename = "request")]
pub struct Request {
    pub id: String,
    pub method: String,
    pub payload: Value,
}

/// The `event` of a `block.event` call.
///
/// A client may send only `key`, `paste`, `mouse`, `wheel` and `focus`; every
/// other type is the server's own and is refused. These are types rather than
/// hand-written JSON on purpose: `block.event` ignores a field it doesn't
/// know, so a misspelled field name is a silent no-op, while a bad *value*
/// fails loudly. Writing each name once, in a struct, is what rules the first
/// kind of mistake out.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ClientBlockEvent {
    Paste { text: String },
    Wheel(Wheel),
    Mouse(Mouse),
}

/// A wheel turn. `delta_y` positive scrolls down and `delta_x` positive
/// scrolls right.
///
/// The server sends the program **one** report per event, however large the
/// delta, so a client that wants a turn of three notches sends three.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Wheel {
    pub delta_x: f32,
    pub delta_y: f32,
    /// The unit the deltas are in.
    pub delta_mode: DeltaMode,
    /// The cell under the pointer, from 0 at the block's top-left. Not in the
    /// server's published schema, but read: without it every report says the
    /// pointer was at the first cell, and a program with several scrollable
    /// parts scrolls the wrong one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<u32>,
}

/// A press, a release, or a move of the pointer, for a program that asked
/// for mouse reports. The server encodes it the way the program asked for,
/// and drops what the program's mode doesn't want.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Mouse {
    pub action: MouseAction,
    /// The button that went down or came up. Left out for a move.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub button: Option<MouseButton>,
    /// The buttons held *after* this event. A move with one held is a drag.
    pub buttons: Buttons,
    /// The cell, from 0 at the block's top-left.
    pub x: u32,
    pub y: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

/// Which buttons are down, as the server wants it: a map holding `true` for
/// each one, and nothing for the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Buttons {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub left: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub middle: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub right: bool,
}

impl Buttons {
    pub fn any(&self) -> bool {
        self.left || self.middle || self.right
    }

    pub fn held(&self, button: MouseButton) -> bool {
        match button {
            MouseButton::Left => self.left,
            MouseButton::Middle => self.middle,
            MouseButton::Right => self.right,
        }
    }

    pub fn set(&mut self, button: MouseButton, down: bool) {
        match button {
            MouseButton::Left => self.left = down,
            MouseButton::Middle => self.middle = down,
            MouseButton::Right => self.right = down,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeltaMode {
    Pixel,
    Line,
    Page,
}

/// A message from the server. An unrecognised `type` is skipped rather than
/// treated as an error, because a newer server may add one.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome(Welcome),
    Response(Response),
    Event(EventMessage),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Welcome {
    pub protocol: String,
    #[serde(default)]
    pub api_revision: u32,
    /// True when this connection continued an existing client.
    #[serde(default)]
    pub resumed: bool,
    #[serde(default)]
    pub limits: Limits,
    #[serde(default)]
    pub client: WelcomeClient,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Limits {
    pub max_message_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_message_bytes: MIN_MESSAGE_BYTES }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct WelcomeClient {
    #[serde(default)]
    pub id: String,
    /// Send this in a later hello to continue this client. Never log it.
    #[serde(default)]
    pub reconnect_token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Response {
    pub id: String,
    /// The `seq` of the last event queued when the request started, or 0.
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub payload: Option<Value>,
    #[serde(default)]
    pub error: Option<ApiError>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ApiError {
    /// Branch on this, and fall back to `status` for a code you don't know.
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub status: u16,
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (code={} status={})", self.message, self.code, self.status)
    }
}

impl std::error::Error for ApiError {}

#[derive(Debug, Clone, Deserialize)]
pub struct EventMessage {
    /// Counts events on this connection from 1, with no gaps.
    #[serde(default)]
    pub seq: u64,
    pub payload: Event,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Event {
    #[serde(rename = "type")]
    pub name: String,
    #[serde(default)]
    pub payload: Option<Value>,
}

/// A session event, unwrapped from the `session_event` it arrives in.
#[derive(Debug, Clone, Deserialize)]
pub struct SessionEvent {
    pub session_id: String,
    pub event: Event,
}

/// A block event, unwrapped from the `block_event` inside a `session_event`.
#[derive(Debug, Clone, Deserialize)]
pub struct BlockEvent {
    pub block_id: String,
    #[serde(default)]
    pub creator_name: Option<String>,
    pub name: String,
    #[serde(default)]
    pub payload: Option<Value>,
}

impl Event {
    /// Unwraps a `session_event`. Returns `None` for any other event.
    pub fn as_session_event(&self) -> Option<SessionEvent> {
        if self.name != "session_event" {
            return None;
        }
        serde_json::from_value(self.payload.clone()?).ok()
    }

    /// Unwraps a `block_event`. Returns `None` for any other event.
    pub fn as_block_event(&self) -> Option<BlockEvent> {
        if self.name != "block_event" {
            return None;
        }
        serde_json::from_value(self.payload.clone()?).ok()
    }
}
