//! Milestone 1, the protocol spike: bootstrap a connection, list the server's
//! sessions, open one terminal's data stream, and dump what comes out of it.

use anyhow::{Context, Result};
use chicxulub::control::ControlConnection;
use chicxulub::data::DataConnection;
use chicxulub::proto::{self, ClientInfo};
use chicxulub::stream::{TerminalItem, TerminalStream};
use chicxulub::transport::{Transport, UnixTransport};
use chicxulub::http;
use chicxulub::launch;
use clap::{Parser, Subcommand};
use serde_json::{Value, json};
use std::time::Duration;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(name = "chicxulub", about = "A desktop Rex client, and its protocol spike")]
struct Cli {
    /// The server to connect to, such as unix:///run/user/1000/rex/server.sock.
    /// Defaults to $REX_SERVER, or the local server.
    #[arg(short = 'S', long, global = true)]
    server: Option<String>,

    /// Don't start a local server if none is running. Equivalent to
    /// REX_AUTOSTART=0, which the rex CLI uses for the same thing.
    #[arg(long, global = true)]
    no_autostart: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Bootstrap, list sessions, then stream one terminal and dump its bytes.
    Spike {
        /// The session to attach to. Defaults to whichever the server picks.
        #[arg(long)]
        session: Option<String>,
        /// How long to read the stream for.
        #[arg(long, default_value = "3")]
        seconds: u64,
        /// How many bytes of VT output to hex dump.
        #[arg(long, default_value = "512")]
        dump: usize,
    },
    /// Show a terminal in a window.
    Run {
        /// Write a PNG of the window to this path, then exit with status 0.
        #[arg(long, value_name = "PATH")]
        screenshot: Option<std::path::PathBuf>,
        /// Milliseconds to wait after start before the screenshot, so the
        /// attach, first view and first output land.
        #[arg(long, value_name = "MS", default_value = "2500")]
        screenshot_after: u64,
    },
    /// Fetch the server's own API reference, with its real limits and its full
    /// method and event reference.
    Spec {
        /// `/llms.txt` for Markdown, `/api/help` for JSON.
        #[arg(long, default_value = proto::LLMS_TXT_PATH)]
        path: String,
    },
}

/// `main` is not `#[tokio::main]`: iced owns the main thread and starts its own
/// runtime, which would panic inside one that is already running. The
/// command-line subcommands get a runtime of their own instead.
fn main() -> Result<()> {
    let cli = Cli::parse();

    // Starting with nothing running at all should work: find the local server
    // and start it if it isn't listening.
    let launch = launch::ensure_server(cli.server, !cli.no_autostart)?;
    if launch.started {
        eprintln!("chicxulub: started a rex server at {}", launch.endpoint);
    }
    let endpoint = launch.endpoint;

    if let Command::Run { screenshot, screenshot_after } = cli.command {
        let capture = screenshot.map(|path| chicxulub::capture::Capture {
            path,
            after: std::time::Duration::from_millis(screenshot_after),
        });
        return chicxulub::ui::run_with(endpoint, capture).map_err(Into::into);
    }

    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let transport = UnixTransport::new(&endpoint)?;
        match cli.command {
            Command::Run { .. } => unreachable!("handled above"),
            Command::Spec { path } => {
                let body = http::get(&transport, &path).await?;
                print!("{}", String::from_utf8_lossy(&body));
                Ok(())
            }
            Command::Spike { session, seconds, dump } => {
                spike(&transport, session, seconds, dump).await
            }
        }
    })
}

async fn spike(
    transport: &dyn Transport,
    preferred: Option<String>,
    seconds: u64,
    dump: usize,
) -> Result<()> {
    println!("== control connection ==");
    println!("endpoint: {}", transport.endpoint());

    let client = ClientInfo::cli("chicxulub-spike", VERSION);
    let mut control = ControlConnection::open(transport, client, None).await?;
    let welcome = control.welcome().clone();
    println!("protocol: {}", welcome.protocol);
    println!("api_revision: {} (client sent {})", welcome.api_revision, proto::API_REVISION);
    println!("max_message_bytes: {}", welcome.limits.max_message_bytes);
    println!("client_id: {}", welcome.client.id);
    println!("resumed: {}", welcome.resumed);
    // The reconnect token is a secret, so only say whether there is one.
    println!("reconnect_token: {}", if welcome.client.reconnect_token.is_some() { "issued" } else { "none" });

    let version = control.call("server.version", json!({})).await?;
    println!("\n== server.version ==\n{}", pretty(&version.payload));

    println!("\n== session.bootstrap ==");
    let mut payload = json!({
        "event_scope": "session",
        "data_tickets": [{
            "creator_name": "com.superlogical.terminal",
            "data_ref_id": "terminal",
            "subprotocol": proto::TERMINAL_SUBPROTOCOL,
        }],
    });
    if let Some(session) = &preferred {
        payload["preferred_session_id"] = json!(session);
    }
    let bootstrap = control.call("session.bootstrap", payload).await?;
    println!("response seq: {}", bootstrap.seq);
    println!("{}", pretty(&bootstrap.payload));

    for event in control.take_events() {
        // Only events past the response's seq are new to us.
        let state = if event.seq > bootstrap.seq { "new" } else { "already in the result" };
        println!("event seq={} {} ({state})", event.seq, event.payload.name);
    }

    // The bootstrap result's shape isn't documented beyond its fields, so find
    // the ticket by looking for it rather than by a fixed path.
    let Some(found) = find_ticket(&bootstrap.payload) else {
        println!(
            "\nNo data ticket came back, so no session has a visible terminal.\n\
             Create one with `rex new`, then run the spike again."
        );
        return Ok(());
    };
    println!(
        "\n== data ticket ==\nsession: {}\nblock:   {}\nfound at: {}",
        found.session_id.as_deref().unwrap_or("?"),
        found.block_id.as_deref().unwrap_or("?"),
        found.path
    );

    println!("\n== data connection ==");
    let mut data =
        DataConnection::open(transport, proto::TERMINAL_SUBPROTOCOL, &found.ticket).await?;
    let data_welcome = data.welcome();
    println!("resume_grace_ms: {}", data_welcome.resume_grace_ms);
    println!("channel_nonce: {}", data_welcome.channel_nonce);

    println!("\n== stream ==");
    let mut terminal = TerminalStream::new(data.channel_nonce());
    let mut snapshot = 0usize;
    let mut vt = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(seconds);

    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let chunk = match tokio::time::timeout(remaining, data.next_chunk()).await {
            Err(_) => break,
            Ok(chunk) => chunk?,
        };
        let Some(chunk) = chunk else {
            println!("(stream ended)");
            break;
        };

        for item in terminal.feed(&chunk) {
            match item {
                TerminalItem::SnapshotChunk(bytes) => snapshot += bytes.len(),
                TerminalItem::Vt(bytes) => vt.extend_from_slice(&bytes),
                TerminalItem::Rex(message) => println!("rex message: {message:?}"),
            }
        }
    }

    println!("\nstream bytes received: {}", data.received());
    println!("ghostty snapshot bytes: {snapshot}");
    println!("still inside the snapshot: {}", terminal.in_snapshot());
    println!("vt bytes for the emulator: {}", vt.len());
    if !vt.is_empty() {
        println!("\n== first {} vt bytes ==", dump.min(vt.len()));
        println!("{}", hexdump(&vt[..dump.min(vt.len())]));
    }

    // Read the same screen as text, to compare against the grid later.
    if let (Some(session_id), Some(block_id)) = (&found.session_id, &found.block_id) {
        let formatted = control
            .call_block(
                "com.superlogical.terminal.format",
                session_id,
                block_id,
                json!({ "trim": true }),
            )
            .await
            .context("reading the screen as text")?;
        println!("\n== com.superlogical.terminal.format ==");
        if let Some(content) = formatted.payload.get("content").and_then(Value::as_str) {
            println!("{content}");
        } else {
            println!("{}", pretty(&formatted.payload));
        }
    }

    Ok(())
}

struct FoundTicket {
    ticket: String,
    session_id: Option<String>,
    block_id: Option<String>,
    /// Where in the result it was found, so the shape can be written down.
    path: String,
}

/// Walks a result looking for the first object that carries a ticket.
fn find_ticket(value: &Value) -> Option<FoundTicket> {
    fn walk(value: &Value, path: &str) -> Option<FoundTicket> {
        match value {
            Value::Object(map) => {
                if let Some(ticket) = map.get("ticket").and_then(Value::as_str) {
                    return Some(FoundTicket {
                        ticket: ticket.to_owned(),
                        session_id: map
                            .get("session_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        block_id: map
                            .get("block_id")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        path: path.to_owned(),
                    });
                }
                map.iter()
                    .find_map(|(key, child)| walk(child, &format!("{path}.{key}")))
            }
            Value::Array(items) => items
                .iter()
                .enumerate()
                .find_map(|(index, child)| walk(child, &format!("{path}[{index}]"))),
            _ => None,
        }
    }
    walk(value, "$")
}

fn pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| value.to_string())
}

fn hexdump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (index, line) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = line.iter().map(|byte| format!("{byte:02x}")).collect();
        let text: String = line
            .iter()
            .map(|&byte| if (0x20..0x7f).contains(&byte) { byte as char } else { '.' })
            .collect();
        out.push_str(&format!("{:08x}  {:<47}  {text}\n", index * 16, hex.join(" ")));
    }
    out
}
