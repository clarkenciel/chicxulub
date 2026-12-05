//! The grid oracle: rio-vt against the server's Ghostty terminal.
//!
//! Drives the whole pipeline against a real server — control connection, data
//! stream, snapshot splitting, rio-vt — then compares our grid's text with what
//! `com.superlogical.terminal.format` says the screen holds.
//!
//! Needs a `rex` binary, from `$REX_BIN` or `PATH`, and starts its own isolated
//! server so it never touches a developer's real sessions. Ignored by default
//! so `cargo test` stays hermetic:
//!
//! ```sh
//! cargo test --test grid_oracle -- --ignored --nocapture
//! ```

use chicxulub::control::ControlConnection;
use chicxulub::data::DataConnection;
use chicxulub::proto::{self, ClientInfo};
use chicxulub::stream::{RexMessage, TerminalItem, TerminalStream};
use chicxulub::terminal::Terminal;
use chicxulub::transport::UnixTransport;
use serde_json::{Value, json};
use std::time::Duration;

#[path = "common/mod.rs"]
mod server;

use server::TestServer;

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn our_grid_matches_the_servers_screen() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // Run a program rather than a login shell: no prompt to vary, no shell
    // startup (zsh-newuser-install will happily eat typed keys), and the output
    // is on screen as soon as the block starts.
    let created = server.rex(&[
        "new",
        "oracle",
        "--json",
        "--",
        "sh",
        "-c",
        "printf 'ORACLE-ONE\\n\\033[1;31mORACLE-TWO\\033[0m\\n'; sleep 60",
    ]);
    let created: Value = serde_json::from_str(&created).expect("parsing session.create");
    let block_id = created["initial_windows"][0]["block_ids"][0]
        .as_str()
        .expect("the new session's block")
        .to_owned();

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let transport = UnixTransport::new(&server.endpoint).expect("the endpoint");
        let connection = ControlConnection::open(
            &transport,
            ClientInfo::cli("chicxulub-oracle", env!("CARGO_PKG_VERSION")),
            None,
        )
        .await
        .expect("opening the control connection");
        let (control, _events) = connection.spawn();

        let bootstrap = control
            .call(
                "session.bootstrap",
                json!({
                    "event_scope": "session",
                    "data_tickets": [{
                        "creator_name": "com.superlogical.terminal",
                        "data_ref_id": "terminal",
                        "subprotocol": proto::TERMINAL_SUBPROTOCOL,
                    }],
                }),
            )
            .await
            .expect("session.bootstrap")
            .payload;

        let ticket = &bootstrap["data_tickets"][0];
        let session_id = ticket["session_id"].as_str().expect("session_id").to_owned();
        let ticket_value = ticket["ticket"].as_str().expect("ticket").to_owned();

        // The program's output can take a moment to reach the screen, so wait
        // for it before comparing anything.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let text = screen_text(&control, &session_id, &block_id).await;
            if text.lines().any(|line| line.trim_end() == "ORACLE-TWO") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the program's output never reached the screen:\n{text}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Seed the grid the way the app does, then apply the live stream.
        let seed = control
            .call_block(
                "com.superlogical.terminal.format",
                &session_id,
                &block_id,
                json!({ "format": "vt", "extra_cursor": true, "extra_modes": true }),
            )
            .await
            .expect("format vt")
            .payload;

        let mut terminal = Terminal::new(80, 24);
        terminal.feed(seed["content"].as_str().expect("vt content").as_bytes());

        let mut data =
            DataConnection::open(&transport, proto::TERMINAL_SUBPROTOCOL, &ticket_value)
                .await
                .expect("opening the data stream");
        let mut splitter = TerminalStream::new(data.channel_nonce());

        let mut snapshot_bytes = 0usize;
        let mut saw_resize = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            let remaining = deadline - tokio::time::Instant::now();
            let Ok(chunk) = tokio::time::timeout(remaining, data.next_chunk()).await else {
                break;
            };
            let Some(chunk) = chunk.expect("reading the stream") else { break };

            for item in splitter.feed(&chunk) {
                match item {
                    TerminalItem::SnapshotChunk(bytes) => snapshot_bytes += bytes.len(),
                    TerminalItem::Vt(bytes) => terminal.feed(&bytes),
                    TerminalItem::Rex(RexMessage::Resize(resize)) => {
                        terminal.resize(resize.cols as usize, resize.rows as usize);
                        saw_resize = true;
                    }
                    TerminalItem::Rex(_) => {}
                }
            }
            if saw_resize && snapshot_bytes > 0 {
                break;
            }
        }

        // The stream really does open with a Ghostty snapshot, and a resize
        // really does mark where it ends.
        assert!(snapshot_bytes > 0, "the stream sent no Ghostty snapshot");
        assert!(saw_resize, "no resize message arrived to end the snapshot");
        assert!(!splitter.in_snapshot(), "still inside the snapshot");

        // The oracle: the server's own view of the same screen.
        let theirs = control
            .call_block(
                "com.superlogical.terminal.format",
                &session_id,
                &block_id,
                json!({ "format": "text", "trim": true }),
            )
            .await
            .expect("format text")
            .payload;
        let theirs = theirs["content"].as_str().expect("text content");

        let screen = terminal.screen();
        let ours: Vec<String> = (0..screen.rows)
            .map(|row| screen.row_text(row).trim_end().to_owned())
            .collect();

        // Exact lines, not substrings: a shell echoes the command it was given,
        // so a substring match can pass on the echo while the real output is
        // missing entirely.
        for needle in ["ORACLE-ONE", "ORACLE-TWO"] {
            assert!(
                theirs.lines().any(|line| line.trim_end() == needle),
                "the server's screen has no line exactly {needle}:\n{theirs}"
            );
            assert!(
                ours.iter().any(|line| line == needle),
                "our grid has no line exactly {needle}:\n{}",
                ours.join("\n")
            );
        }

        // Every non-blank line the server shows should be a line we show too.
        for line in theirs.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
            assert!(
                ours.iter().any(|ours| ours == line),
                "our grid has no line matching {line:?}\nours:\n{}",
                ours.join("\n")
            );
        }

        // The styled line kept its attributes through rio-vt. Match the row
        // exactly: the shell echoes the command, and that echo contains the
        // same text unstyled.
        let styled = (0..screen.rows)
            .find(|&row| screen.row_text(row).trim_end() == "ORACLE-TWO")
            .unwrap_or_else(|| {
                panic!("no row is exactly ORACLE-TWO:\n{}", ours.join("\n"))
            });
        let cell = screen.cell(0, styled).copied().expect("its first cell");
        assert!(cell.bold, "ORACLE-TWO lost its bold: {cell:?}");
        assert_eq!(
            cell.fg,
            chicxulub::terminal::Palette::default().ansi[1],
            "ORACLE-TWO lost its red"
        );

        println!(
            "snapshot={snapshot_bytes}B  grid={}x{}  rows_compared={}",
            screen.cols,
            screen.rows,
            theirs.lines().filter(|l| !l.trim().is_empty()).count()
        );
    });
}

/// The server's own view of the screen, as plain text.
async fn screen_text(
    control: &chicxulub::control::ControlClient,
    session_id: &str,
    block_id: &str,
) -> String {
    control
        .call_block(
            "com.superlogical.terminal.format",
            session_id,
            block_id,
            json!({ "format": "text", "trim": true }),
        )
        .await
        .expect("format text")
        .payload["content"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}
