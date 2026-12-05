//! Plain HTTP over a transport, for the endpoints that aren't WebSockets.
//!
//! `GET /api/help` is every method as JSON with its JSON Schema, and
//! `GET /api/llms.txt` is the server's own API reference as Markdown, with this
//! server's real limits and its full method and event reference filled in.

use crate::transport::Transport;
use anyhow::{Context, Result, bail};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Fetches `path` and returns the response body.
///
/// Sends `Connection: close` and reads to the end, so there is no need to
/// handle chunked bodies or keep-alive.
pub async fn get(transport: &dyn Transport, path: &str) -> Result<Vec<u8>> {
    let mut stream = transport.connect().await?;

    // Over a Unix socket or a named pipe, any host name works.
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;

    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .with_context(|| format!("reading the response to GET {path}"))?;

    let separator = b"\r\n\r\n";
    let Some(offset) = response
        .windows(separator.len())
        .position(|window| window == separator)
    else {
        bail!("GET {path} returned no complete headers");
    };

    let head = String::from_utf8_lossy(&response[..offset]).to_string();
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let body = response[offset + separator.len()..].to_vec();

    // A caller the server doesn't let in gets 403 with a JSON body.
    if status != "200" {
        bail!(
            "GET {path} returned {status}: {}",
            String::from_utf8_lossy(&body).trim()
        );
    }

    Ok(body)
}
