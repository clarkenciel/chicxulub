//! What the server knows about a terminal besides its screen, against a real
//! server and a real program.
//!
//! The client never parses OSC 7501 or OSC 7: the server does, and the client
//! reads the result with block methods and follows it with block events. These
//! tests drive a program that emits those sequences and check both halves —
//! the read that happens when a block becomes visible, and the events that
//! keep it current afterwards.
//!
//! ```sh
//! cargo test --test rex_features -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::backend::{self, Command, Event};
use chicxulub::blockinfo::{Blocked, BlockInfo, State};
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use serde_json::Value;
use server::TestServer;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;

/// base64 of "hello clipboard", as OSC 52 carries it.
const COPIED: &str = "hello clipboard";
const COPIED_BASE64: &str = "aGVsbG8gY2xpcGJvYXJk";
/// base64 of "building the world", for a status message.
const MESSAGE: &str = "building the world";
const MESSAGE_BASE64: &str = "YnVpbGRpbmcgdGhlIHdvcmxk";

/// Everything the UI would hold, so no event is dropped on the floor.
struct Harness {
    events: mpsc::Receiver<Event>,
    /// Kept alive: the backend stops once the UI can no longer send commands.
    commands: Option<tokio_mpsc::UnboundedSender<Command>>,
    blocks: Vec<String>,
    info: HashMap<String, Arc<BlockInfo>>,
    clipboard: Vec<String>,
}

impl Harness {
    fn new(events: mpsc::Receiver<Event>) -> Self {
        Self {
            events,
            commands: None,
            blocks: Vec::new(),
            info: HashMap::new(),
            clipboard: Vec::new(),
        }
    }

    /// What the client knows about the one block in these tests.
    fn only(&self) -> Option<&BlockInfo> {
        let block_id = self.blocks.first()?;
        self.info.get(block_id).map(Arc::as_ref)
    }

    async fn step(&mut self, what: &str, remaining: Duration) {
        match tokio::time::timeout(remaining, self.events.next()).await {
            Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
            Ok(Some(Event::Block { block_id, .. })) => self.blocks.push(block_id),
            Ok(Some(Event::BlockGone { block_id })) => {
                self.blocks.retain(|held| *held != block_id);
                self.info.remove(&block_id);
            }
            Ok(Some(Event::Info { block_id, info })) => {
                self.info.insert(block_id, info);
            }
            Ok(Some(Event::Clipboard(text))) => self.clipboard.push(text),
            Ok(Some(Event::Failed(error))) => {
                panic!("the backend failed while waiting for {what}: {error}")
            }
            Ok(Some(_)) => {}
            Ok(None) => panic!("the backend stopped while waiting for {what}"),
            Err(_) => panic!("timed out waiting for {what}"),
        }
    }

    async fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&Harness) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !ok(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for {what}");
            self.step(what, remaining).await;
        }
    }
}

/// Starts a session whose one block runs `program`, and returns its ID.
fn start(server: &TestServer, label: &str, program: &str) -> String {
    start_argv(server, label, &["sh", "-c", program])
}

/// The same, for a block that needs its program started differently.
fn start_argv(server: &TestServer, label: &str, argv: &[&str]) -> String {
    let mut command = vec!["new", label, "--json", "--"];
    command.extend_from_slice(argv);
    let created = server.rex(&command);
    let created: Value = serde_json::from_str(&created).expect("session.create");
    created["session_id"]
        .as_str()
        .expect("session_id")
        .to_owned()
}

/// A terminal that has already said everything it is going to say.
///
/// The client attaches afterwards, so nothing it learns can have come from an
/// event: this is the "call it once" half of every one of these methods.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_block_is_read_when_it_becomes_visible() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // No login shell: a shell would echo what we print and start its own
    // prompt. OSC 0 sets the title, OSC 7 the directory, OSC 7501 a status.
    let program = format!(
        "printf '\\033]0;mise en place\\007'; \
         printf '\\033]7;file:///tmp/alpha\\033\\\\'; \
         printf '\\033]7501;state=working:app=cargo:progress=40:msg={MESSAGE_BASE64}\\033\\\\'; \
         sleep 900"
    );
    start(&server, "read", &program);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        // Let the program finish printing before the client exists at all.
        tokio::time::sleep(Duration::from_secs(1)).await;

        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        app.wait_until("the block's title", |app| {
            app.only().is_some_and(|info| !info.title.is_empty())
        })
        .await;

        let info = app.only().expect("the block's info");
        assert_eq!(info.title, "mise en place");
        assert_eq!(info.pwd, "file:///tmp/alpha");
        assert_eq!(info.label(), "mise en place", "the title wins over the path");

        let record = info.headline().expect("a status record");
        assert_eq!(record.state, State::Working);
        assert_eq!(record.app, "cargo");
        assert_eq!(record.progress, Some(40));
        assert_eq!(record.msg, MESSAGE);
        assert_eq!(record.summary(), format!("cargo: {MESSAGE} 40%"));
    });
}

/// A terminal that keeps talking. Everything here arrives as a block event on
/// the control connection, which only works because the bootstrap attaches to
/// the session it shows — `event_scope: "session"` alone would not carry
/// `block_event`.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn block_events_keep_the_picture_current() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // It repeats, so the client sees a change whenever it manages to attach.
    let program = format!(
        "while :; do \
           printf '\\033]0;second thoughts\\007'; \
           printf '\\033]7;file:///tmp/beta\\033\\\\'; \
           printf '\\033]7501;state=blocked:kind=auth:app=terraform\\033\\\\'; \
           printf '\\033]52;c;{COPIED_BASE64}\\007'; \
           sleep 1; \
         done"
    );
    start(&server, "follow", &program);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        // The server skips title and directory changes that come in quick
        // succession, so they arrive on their own schedule rather than in the
        // order the program printed them. Wait for the whole picture.
        app.wait_until("the title, the directory and a blocked status", |app| {
            app.only().is_some_and(|info| {
                !info.title.is_empty()
                    && !info.pwd.is_empty()
                    && info
                        .headline()
                        .is_some_and(|record| record.state == State::Blocked)
            })
        })
        .await;

        let info = app.only().expect("the block's info");
        assert_eq!(info.title, "second thoughts");
        assert_eq!(info.pwd, "file:///tmp/beta");

        let record = info.headline().expect("a status record");
        assert_eq!(record.kind, Some(Blocked::Auth));
        assert_eq!(record.app, "terraform");
        assert_eq!(record.summary(), "terraform: blocked (auth)");

        // OSC 52: the server can be on another machine, so only the client
        // can reach the user's clipboard. The text rides in the event itself
        // while it is small.
        app.wait_until("a clipboard write", |app| !app.clipboard.is_empty()).await;
        assert_eq!(app.clipboard[0], COPIED);
    });
}

/// A status the program clears goes away, so a badge doesn't outlive what it
/// was reporting.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_cleared_status_is_removed() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // Working for a moment, then cleared. `state=clear` removes the record.
    let program = "printf '\\033]7501;state=working:app=cargo\\033\\\\'; \
                   sleep 3; \
                   printf '\\033]7501;state=clear\\033\\\\'; \
                   sleep 900";
    start(&server, "clear", program);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        app.wait_until("a working status", |app| {
            app.only()
                .and_then(BlockInfo::headline)
                .is_some_and(|record| record.state == State::Working)
        })
        .await;

        app.wait_until("the status to be cleared", |app| {
            app.only().is_some_and(|info| info.headline().is_none())
        })
        .await;
    });
}

/// The ordinary case the first two tests skip past: a terminal whose program
/// reports nothing at all.
///
/// `title` and `pwd` hold only what a program chose to report, and a shell
/// without shell integration reports neither — so naming a pane has to fall
/// back to what the server knows regardless, which is the process running in
/// it.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_silent_terminal_is_named_after_its_foreground_program() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // Two details make this a command *in* a terminal rather than the
    // terminal's own program. `-m` turns on job control, without which the
    // shell never puts the command in its own foreground process group and
    // the server rightly reports the shell itself. The trailing `true` stops
    // the shell execing a lone final command into itself.
    start_argv(&server, "silent", &["sh", "-mc", "sleep 900; true"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        // The foreground is the shell at first, and for a moment a copy of the
        // shell that is about to become the command.
        app.wait_until("the foreground process", |app| {
            let info = app.only();
            info.and_then(|info| info.running()).is_some_and(|running| running.label() == "sleep")
                && info.and_then(|info| info.child.as_ref()).is_some_and(|child| child.label() == "sh")
        })
        .await;

        let info = app.only().expect("the block's info");
        assert_eq!(info.title, "", "this shell reports no title");
        assert_eq!(info.pwd, "", "and no directory");

        let child = info.child.as_ref().expect("the terminal's own process");
        assert_eq!(child.label(), "sh");

        let running = info.running().expect("a command running in it");
        // Not `name`: on a system that builds its coreutils as one multi-call
        // binary, `name` is "coreutils" and only `argv0` says "sleep". Hence
        // the reference's rule — script, then argv0, then name.
        assert_eq!(running.label(), "sleep");
        // The generated name is the program and its directory, as Rex's own
        // clients put it.
        let directory = running.cwd.rsplit('/').next().expect("a directory");
        assert_eq!(
            info.label(),
            format!("sleep — {directory}"),
            "which is what the tab should say"
        );
    });
}

/// A tab for a window you can't see is exactly the one that has to say what
/// is happening behind it, so every window's terminals are read, not only the
/// ones on screen.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn terminals_in_other_windows_are_read_too() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    let session = start_argv(&server, "windows", &["sh", "-mc", "sleep 900; true"]);
    // A second window, which the client will not be showing.
    server.rex(&[
        "window", "new", "Other", "-s", &session, "--",
        "sh", "-mc", "cat /dev/null; sleep 900; true",
    ]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        // Both must have reached their `sleep`: the program is read once, when
        // the client first sees the terminal.
        tokio::time::sleep(Duration::from_secs(1)).await;
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        // Two terminals known, though only one of them is drawn.
        app.wait_until("both windows' terminals", |app| {
            app.info.len() == 2 && app.info.values().all(|info| info.foreground.is_some())
        })
        .await;
        assert_eq!(app.blocks.len(), 1, "only the shown window has a grid");
        assert!(
            app.info.values().all(|info| info.label().starts_with("sleep —")),
            "every tab should be able to name its terminal: {:?}",
            app.info.values().map(|info| info.label()).collect::<Vec<_>>()
        );
    });
}
