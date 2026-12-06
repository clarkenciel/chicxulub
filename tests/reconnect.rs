//! Getting the client back: a control connection that went, and a terminal
//! stream that went with it.
//!
//! ```sh
//! cargo test --test reconnect -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::backend::{self, Command, Event, Shared, Status};
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use server::TestServer;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Everything the UI would hold, folded from the events the backend sends.
struct Harness {
    events: mpsc::Receiver<Event>,
    commands: Option<tokio::sync::mpsc::UnboundedSender<Command>>,
    grids: HashMap<String, Arc<Shared>>,
    status: Option<Status>,
    /// Every status the connection has been in, in order.
    history: Vec<Status>,
}

impl Harness {
    fn start(endpoint: &str) -> Self {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = endpoint.to_owned();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        Self {
            events,
            commands: None,
            grids: HashMap::new(),
            status: None,
            history: Vec::new(),
        }
    }

    async fn step(&mut self, what: &str, remaining: Duration) {
        match tokio::time::timeout(remaining, self.events.next()).await {
            // Held for the whole run: the backend stops without it.
            Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
            Ok(Some(Event::Block { block_id, shared })) => {
                self.grids.insert(block_id, shared);
            }
            Ok(Some(Event::BlockGone { block_id })) => {
                self.grids.remove(&block_id);
            }
            Ok(Some(Event::Status(status))) => {
                self.history.push(status.clone());
                self.status = Some(status);
            }
            // A failure the backend could not recover from on its own.
            Ok(Some(Event::Failed(error))) => println!("backend: {error}"),
            Ok(Some(_)) => {}
            Ok(None) => panic!("the backend stopped while waiting for {what}"),
            // Out of time: the deadline in `wait_until` says so, with what
            // the screens held when it ran out.
            Err(_) => {}
        }
    }

    async fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&Harness) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
        while !ok(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {what}; the screens held:\n{}",
                self.dump()
            );
            self.step(what, remaining).await;
        }
    }

    /// Every drawn grid's non-blank rows, for a failure message.
    fn dump(&self) -> String {
        let mut out = String::new();
        for (block_id, shared) in &self.grids {
            let Ok(terminal) = shared.terminal.lock() else { continue };
            let screen = terminal.screen();
            out.push_str(&format!("  {block_id} {}x{}\n", screen.cols, screen.rows));
            for row in 0..screen.rows {
                let text = screen.row_text(row);
                if !text.trim().is_empty() {
                    out.push_str(&format!("    {:?}\n", text.trim_end()));
                }
            }
        }
        out
    }

    /// Whether any drawn grid holds `line` as a whole line.
    fn shows(&self, line: &str) -> bool {
        self.grids.values().any(|shared| {
            let Ok(terminal) = shared.terminal.lock() else { return false };
            let screen = terminal.screen();
            (0..screen.rows).any(|row| screen.row_text(row).trim_end() == line)
        })
    }
}

/// A server restart is the hardest reconnect there is: the client loses its
/// connection, then finds nothing listening for a while, then meets a server
/// with a new `instance_id` that doesn't know its reconnect token. It should
/// come back to the same terminal all the same.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_client_comes_back_after_the_server_restarts() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // A program rather than a login shell: no prompt, no shell startup, and
    // its output is on the screen as soon as the block starts. `sleep` keeps
    // the block alive so the session has something in it to restore.
    server.rex(&[
        "new",
        "--",
        "sh",
        "-c",
        "printf 'BEFORE-RESTART\\n'; sleep 300",
    ]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Harness::start(&server.endpoint);
        client
            .wait_until("the first screen", |client| client.shows("BEFORE-RESTART"))
            .await;
        client
            .wait_until("the connection to settle", |client| {
                client.status == Some(Status::Online)
            })
            .await;
        println!("attached, and the terminal's output is on screen");

        // Pull the server out from under it. `server.stop` closes every
        // connection, and the socket goes with the process.
        let before = server.rex(&["api", "call", "server.version"]);
        server.rex(&["api", "call", "server.stop"]);
        println!("stopped the server ({})", before.trim());

        // The client should notice, and say so rather than show a stale
        // screen as if it were live.
        client
            .wait_until("the client to notice", |client| {
                matches!(client.status, Some(Status::Reconnecting { .. }))
            })
            .await;
        let saying = client
            .status
            .as_ref()
            .and_then(Status::message)
            .unwrap_or_default();
        assert!(
            saying.contains("reconnecting"),
            "it should say it is reconnecting, not {saying:?}"
        );

        // Bring it back. `server start` returns once it is accepting
        // connections, and the session comes back with it.
        server.rex(&["server", "start"]);
        println!("started the server again");

        client
            .wait_until("the client to come back", |client| {
                client.status == Some(Status::Online)
            })
            .await;
        println!("reconnected to the restarted server");

        // It is following the new server, not holding a picture from before
        // the restart: what the terminal prints now reaches the grid.
        //
        // A restart gives the block a fresh shell, since no resume rule covers
        // what was running, so the way to make it print something is to type
        // at it. `write` types text as if a person had: the command is echoed
        // and then run, and it is its *output* that proves the stream is
        // flowing — a whole line of its own, which the echo never is.
        let listed = server.rex(&["ls", "--json"]);
        let listed: serde_json::Value = serde_json::from_str(&listed).expect("rex ls");
        let session_id = listed["sessions"][0]["session_id"]
            .as_str()
            .expect("the restored session")
            .to_owned();
        let blocks = server.rex(&[
            "api",
            "call",
            "session.list_blocks",
            &format!(r#"{{"session_id":"{session_id}"}}"#),
        ]);
        let blocks: serde_json::Value = serde_json::from_str(&blocks).expect("list_blocks");
        let block_id = blocks["blocks"][0]["block_id"]
            .as_str()
            .expect("a block to write to")
            .to_owned();
        server.rex(&[
            "api",
            "call",
            "com.superlogical.terminal.write",
            &format!(
                r#"{{"session_id":"{session_id}","block_id":"{block_id}",
                     "args":{{"data":"printf 'AFTER-RESTART\\n'\r"}}}}"#
            ),
        ]);
        client
            .wait_until("live output after the restart", |client| {
                client.shows("AFTER-RESTART")
            })
            .await;

        assert!(
            client.history.iter().any(|status| matches!(status, Status::Reconnecting { .. })),
            "the run should have gone through a reconnect: {:?}",
            client.history
        );
        println!("reconnected, resynced, and following the server again");
    });
}
