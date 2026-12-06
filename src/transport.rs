//! How the client reaches a server.
//!
//! Nothing above this trait knows which kind of endpoint it is talking to.
//! Endpoints use the strings `hosts.list` and the `rex` CLI's `-S` option
//! already use, such as `unix:///tmp/rex.sock`.

use crate::proto;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use std::path::PathBuf;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;

// `Sync` as well as `Send`: a stream task holds its `DataConnection` across
// awaits, so `&DataConnection` has to be `Send`, which needs the stream inside
// it to be `Sync`.
pub trait IoStream: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> IoStream for T {}

pub type BoxedStream = Box<dyn IoStream>;
pub type Socket = WebSocketStream<BoxedStream>;

#[async_trait]
pub trait Transport: Send + Sync {
    /// The endpoint string this transport was built from.
    fn endpoint(&self) -> &str;

    /// A fresh connection to the server, before any WebSocket handshake.
    async fn connect(&self) -> Result<BoxedStream>;

    /// A WebSocket at `path`, having agreed on `subprotocol`.
    async fn open(&self, path: &str, subprotocol: &str) -> Result<Socket> {
        let stream = self.connect().await?;

        // Over a Unix socket or a named pipe, any host name works in the URL.
        let mut request = format!("ws://localhost{path}")
            .into_client_request()
            .context("building the WebSocket request")?;
        request.headers_mut().insert(
            "sec-websocket-protocol",
            HeaderValue::from_str(subprotocol)?,
        );

        let (socket, response) = tokio_tungstenite::client_async(request, stream)
            .await
            .with_context(|| format!("opening a WebSocket at {path}"))?;

        // The server must agree to the subprotocol. Without it the control
        // connection is closed with 1002 as soon as anything is sent.
        let agreed = response
            .headers()
            .get("sec-websocket-protocol")
            .and_then(|value| value.to_str().ok());
        if agreed != Some(subprotocol) {
            bail!("server did not agree to the subprotocol {subprotocol}: got {agreed:?}");
        }

        Ok(socket)
    }

    async fn open_control(&self) -> Result<Socket> {
        self.open(proto::CONTROL_PATH, proto::CONTROL_PROTOCOL).await
    }

    async fn open_data(&self, subprotocol: &str) -> Result<Socket> {
        self.open(proto::DATA_PATH, subprotocol).await
    }
}

/// The local server's Unix socket. The server identifies the client by the
/// socket's peer credentials, so there is nothing to authenticate here.
pub struct UnixTransport {
    endpoint: String,
    path: PathBuf,
}

impl UnixTransport {
    /// Accepts `unix:///path/to/rex.sock` or a bare path.
    pub fn new(endpoint: impl Into<String>) -> Result<Self> {
        let endpoint = endpoint.into();
        let path = endpoint
            .strip_prefix("unix://")
            .unwrap_or(&endpoint)
            .to_owned();
        if path.is_empty() {
            bail!("endpoint {endpoint:?} names no socket path");
        }
        Ok(Self { endpoint, path: PathBuf::from(path) })
    }
}

#[async_trait]
impl Transport for UnixTransport {
    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    async fn connect(&self) -> Result<BoxedStream> {
        let stream = UnixStream::connect(&self.path)
            .await
            .with_context(|| format!("connecting to {}", self.path.display()))?;
        Ok(Box::new(stream))
    }
}
