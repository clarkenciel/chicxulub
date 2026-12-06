//! Data connections: one WebSocket per block stream, all binary messages.
//!
//! Bytes flow only from the server to the client. Input goes over the control
//! connection.

use crate::transport::{Socket, Transport};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::Message;

pub const HELLO_TAG: u8 = 0x01;
pub const RESUME_TAG: u8 = 0x02;
pub const WELCOME_TAG: u8 = 0x81;
pub const REJECT_TAG: u8 = 0x82;

pub const HELLO_LEN: usize = 17;
pub const RESUME_LEN: usize = 25;
pub const WELCOME_LEN: usize = 32;
pub const REJECT_LEN: usize = 2;

pub const TOKEN_LEN: usize = 16;
/// A ticket is 16 bytes written as 22 base64url characters without padding.
pub const TICKET_CHARS: usize = 22;

/// Why the server refused a handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RejectReason(pub u8);

impl RejectReason {
    pub const UNKNOWN_TICKET: Self = Self(0x01);
    pub const ALREADY_CONNECTED: Self = Self(0x02);
    pub const UNAVAILABLE: Self = Self(0x03);
    pub const AT_LIMIT: Self = Self(0x04);
    pub const MALFORMED: Self = Self(0x05);
    pub const SERVER_FAILED: Self = Self(0x06);
    pub const WRONG_SUBPROTOCOL: Self = Self(0x07);

    /// Whether a RESUME would fix it. Reason 0x02 means this client already has
    /// a connection to the block's data source, which a RESUME replaces.
    pub fn resume_instead(self) -> bool {
        self == Self::ALREADY_CONNECTED
    }

    pub fn describe(self) -> &'static str {
        match self {
            Self::UNKNOWN_TICKET => {
                "the ticket or token is unknown, expired, already used, issued to someone \
                 else, or its session is gone"
            }
            Self::ALREADY_CONNECTED => {
                "this client already has a connection to that data source; send a RESUME"
            }
            Self::UNAVAILABLE => {
                "the stream isn't available: its block closed, or a RESUME counted too few bytes"
            }
            Self::AT_LIMIT => "opening the connection would pass a limit; try again later",
            Self::MALFORMED => {
                "the handshake was malformed, too late, or a RESUME counted too many bytes"
            }
            Self::SERVER_FAILED => "the server failed",
            Self::WRONG_SUBPROTOCOL => "the ticket or token was issued for another subprotocol",
            // Treat a reason we don't know as a failure.
            _ => "unknown reason",
        }
    }
}

impl std::fmt::Display for RejectReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "REJECT 0x{:02x}: {}", self.0, self.describe())
    }
}

// So a caller can branch on the reason with `downcast_ref`, rather than on the
// text of a message.
impl std::error::Error for RejectReason {}

/// Why a data connection stopped, and what to do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEnd {
    /// The stream is over: status 1000, or a clean end of connection.
    Finished,
    /// Status 4000. The block closed; don't reconnect.
    BlockClosed,
    /// Status 1013, or a refused resume. A resume won't do: get a new ticket
    /// and read the screen again, because output may have been lost.
    StartOver(String),
    /// Anything else, a dropped connection included. The server keeps the
    /// stream for its resume grace, so continue it with a RESUME.
    Interrupted(String),
}

impl StreamEnd {
    /// Whether this is the stream ending for good.
    pub fn is_final(&self) -> bool {
        matches!(self, Self::Finished | Self::BlockClosed)
    }
}

impl std::fmt::Display for StreamEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Finished => write!(f, "the stream ended"),
            Self::BlockClosed => write!(f, "the block closed"),
            Self::StartOver(why) | Self::Interrupted(why) => write!(f, "{why}"),
        }
    }
}

/// A piece of a stream, or the end of it.
#[derive(Debug)]
pub enum StreamItem {
    Bytes(Vec<u8>),
    End(StreamEnd),
}

/// The server's answer to a HELLO or a RESUME.
#[derive(Debug, Clone, Copy)]
pub struct DataWelcome {
    /// Send this in a RESUME to continue the stream. Each welcome mints a new one.
    pub reconnect_token: [u8; TOKEN_LEN],
    /// How long the server keeps the stream waiting for a resume.
    pub resume_grace_ms: u32,
    /// Marks Rex's own control sequences in the stream. Never zero.
    pub channel_nonce: u64,
}

/// Decodes a `data.connect` ticket into the 16 bytes a HELLO carries.
pub fn decode_ticket(ticket: &str) -> Result<[u8; TOKEN_LEN]> {
    if ticket.len() != TICKET_CHARS {
        bail!("ticket is {} characters, expected {TICKET_CHARS}", ticket.len());
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(ticket)
        .context("decoding the ticket as base64url without padding")?;
    bytes
        .try_into()
        .map_err(|_| anyhow!("ticket did not decode to {TOKEN_LEN} bytes"))
}

pub fn encode_hello(ticket: [u8; TOKEN_LEN]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(HELLO_LEN);
    frame.push(HELLO_TAG);
    frame.extend_from_slice(&ticket);
    frame
}

pub fn encode_resume(token: [u8; TOKEN_LEN], received: u64) -> Vec<u8> {
    let mut frame = Vec::with_capacity(RESUME_LEN);
    frame.push(RESUME_TAG);
    frame.extend_from_slice(&token);
    frame.extend_from_slice(&received.to_le_bytes());
    frame
}

/// Parses a WELCOME or a REJECT. Integers are unsigned and little-endian.
pub fn parse_handshake(frame: &[u8]) -> Result<DataWelcome> {
    match frame.first() {
        Some(&WELCOME_TAG) => {
            // A WELCOME is always exactly 32 bytes.
            if frame.len() != WELCOME_LEN {
                bail!("WELCOME is {} bytes, expected {WELCOME_LEN}", frame.len());
            }
            let reconnect_token: [u8; TOKEN_LEN] = frame[1..17].try_into().unwrap();
            let resume_grace_ms = u32::from_le_bytes(frame[20..24].try_into().unwrap());
            let channel_nonce = u64::from_le_bytes(frame[24..32].try_into().unwrap());
            if channel_nonce == 0 {
                bail!("WELCOME carried a zero channel nonce");
            }
            Ok(DataWelcome { reconnect_token, resume_grace_ms, channel_nonce })
        }
        Some(&REJECT_TAG) => {
            if frame.len() < REJECT_LEN {
                bail!("REJECT is {} bytes, expected {REJECT_LEN}", frame.len());
            }
            Err(anyhow::Error::new(RejectReason(frame[1])))
        }
        Some(tag) => bail!("unknown handshake tag 0x{tag:02x}"),
        None => bail!("empty handshake message"),
    }
}

pub struct DataConnection {
    socket: Socket,
    welcome: DataWelcome,
    received: u64,
}

impl DataConnection {
    /// Opens a stream with a ticket from `data.connect`. A HELLO uses up its
    /// ticket even when refused, so never retry one.
    pub async fn open(
        transport: &dyn Transport,
        subprotocol: &str,
        ticket: &str,
    ) -> Result<Self> {
        let ticket = decode_ticket(ticket)?;
        Self::handshake(transport, subprotocol, encode_hello(ticket)).await
    }

    /// Continues a dropped stream. Needs no ticket and no control connection,
    /// but `received` must be exact or the server ends the stream.
    pub async fn resume(
        transport: &dyn Transport,
        subprotocol: &str,
        token: [u8; TOKEN_LEN],
        received: u64,
    ) -> Result<Self> {
        let mut connection =
            Self::handshake(transport, subprotocol, encode_resume(token, received)).await?;
        connection.received = received;
        Ok(connection)
    }

    async fn handshake(
        transport: &dyn Transport,
        subprotocol: &str,
        frame: Vec<u8>,
    ) -> Result<Self> {
        let mut socket = transport.open_data(subprotocol).await?;
        socket.send(Message::Binary(frame.into())).await?;

        let answer = loop {
            let message = socket
                .next()
                .await
                .ok_or_else(|| anyhow!("connection closed before the data welcome arrived"))?
                .context("reading the data handshake")?;
            match message {
                Message::Binary(bytes) => break bytes,
                Message::Ping(_) => socket.flush().await?,
                Message::Close(frame) => {
                    return Err(match frame {
                        Some(frame) => {
                            anyhow!("server closed the data connection: {} ({})", frame.reason, frame.code)
                        }
                        None => anyhow!("server closed the data connection"),
                    });
                }
                _ => continue,
            }
        };

        let welcome = parse_handshake(&answer)?;
        Ok(Self { socket, welcome, received: 0 })
    }

    pub fn welcome(&self) -> DataWelcome {
        self.welcome
    }

    pub fn channel_nonce(&self) -> u64 {
        self.welcome.channel_nonce
    }

    /// Stream bytes used so far, which a RESUME must report exactly.
    pub fn received(&self) -> u64 {
        self.received
    }

    /// The next piece of the stream, or why it stopped.
    ///
    /// Where one message ends and the next begins has no meaning, so join the
    /// pieces in order. The close status says whether the stream can be
    /// continued: see [`StreamEnd`].
    pub async fn next_item(&mut self) -> StreamItem {
        loop {
            let Some(message) = self.socket.next().await else {
                // No close frame: the connection dropped, and the server
                // keeps the stream waiting for a resume.
                return StreamItem::End(StreamEnd::Interrupted(
                    "the data connection dropped".to_owned(),
                ));
            };
            let message = match message {
                Ok(message) => message,
                Err(error) => {
                    return StreamItem::End(StreamEnd::Interrupted(format!(
                        "reading the data stream: {error}"
                    )));
                }
            };
            match message {
                Message::Binary(bytes) => {
                    self.received += bytes.len() as u64;
                    return StreamItem::Bytes(bytes.to_vec());
                }
                Message::Ping(_) => {
                    if let Err(error) = self.socket.flush().await {
                        return StreamItem::End(StreamEnd::Interrupted(format!(
                            "answering a ping: {error}"
                        )));
                    }
                }
                Message::Close(frame) => {
                    let Some(frame) = frame else {
                        return StreamItem::End(StreamEnd::Finished);
                    };
                    let code = u16::from(frame.code);
                    let why = format!("data connection closed: {} ({code})", frame.reason);
                    return StreamItem::End(match code {
                        1000 => StreamEnd::Finished,
                        // The block closed. Nothing to come back to.
                        4000 => StreamEnd::BlockClosed,
                        // More output piled up than the server could keep, so
                        // a resume would leave a hole in the screen.
                        1013 => StreamEnd::StartOver(why),
                        _ => StreamEnd::Interrupted(why),
                    });
                }
                // The server ignores anything we send after the WELCOME, and
                // sends only binary messages itself.
                _ => continue,
            }
        }
    }

    /// The next piece of the stream, with every end treated alike. For the
    /// spike, which only dumps bytes.
    pub async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>> {
        match self.next_item().await {
            StreamItem::Bytes(bytes) => Ok(Some(bytes)),
            StreamItem::End(end) if end.is_final() => Ok(None),
            StreamItem::End(end) => Err(anyhow!("{end}")),
        }
    }
}
