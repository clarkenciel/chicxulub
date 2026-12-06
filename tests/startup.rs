//! Starting from nothing: no server, or a server with no sessions.
//!
//! ```sh
//! cargo test --test startup -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::backend::{self, Command as BackendCommand, Event};
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use server::TestServer;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

fn rex_binary() -> Option<PathBuf> {
    std::env::var_os("REX_BIN")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .or_else(|| {
            std::env::split_paths(&std::env::var_os("PATH")?)
                .map(|dir| dir.join("rex"))
                .find(|candidate| candidate.is_file())
        })
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_missing_server_is_started() {
    let Some(rex) = rex_binary() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // An isolated runtime directory, so this never starts the real personal
    // server or touches a developer's sessions.
    let dir = std::env::temp_dir().join(format!("chicxulub-startup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for part in ["run", "state", "config"] {
        std::fs::create_dir_all(dir.join(part)).expect("the test directories");
    }
    let socket = dir.join("rex.sock");
    let endpoint = format!("unix://{}", socket.display());

    assert!(!socket.exists(), "nothing should be listening yet");

    // `spec` only fetches a document, so it succeeds exactly when a server was
    // started and is reachable.
    let output = Command::new(env!("CARGO_BIN_EXE_chicxulub"))
        .args(["-S", &endpoint, "spec"])
        .env("REX_BIN", &rex)
        .env("REX_RUNTIME_DIR", dir.join("run"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env_remove("REX_AUTOSTART")
        .env_remove("REX_SERVER")
        .output()
        .expect("running chicxulub");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "chicxulub should have started a server: {stderr}"
    );
    assert!(
        stderr.contains("started a rex server"),
        "it should say it started one: {stderr}"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("# Rex API"),
        "it should have fetched the reference from the server it started"
    );
    assert!(socket.exists(), "the socket should exist now");

    // Tidy up: this server is ours.
    let _ = Command::new(&rex)
        .args(["-S", &endpoint, "api", "call", "server.stop"])
        .env("REX_RUNTIME_DIR", dir.join("run"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("REX_AUTOSTART", "0")
        .output();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn autostart_can_be_refused() {
    if rex_binary().is_none() {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_chicxulub"))
        .args(["-S", "unix:///definitely/not/a/socket.sock", "--no-autostart", "spec"])
        .env_remove("REX_SERVER")
        .output()
        .expect("running chicxulub");

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("server start"),
        "it should say how to start one: {stderr}"
    );
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_server_with_no_sessions_gets_one() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // A fresh server has no sessions at all.
    let listed = server.rex(&["ls", "--json"]);
    let listed: serde_json::Value = serde_json::from_str(&listed).expect("rex ls");
    assert_eq!(
        listed["sessions"].as_array().map(Vec::len),
        Some(0),
        "the test server should start empty"
    );

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, output).await });

        // Hold the command sender: the backend stops without it.
        let mut commands: Option<tokio::sync::mpsc::UnboundedSender<BackendCommand>> = None;
        let mut panes = 0;
        let mut blocks = 0;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while panes == 0 || blocks == 0 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "the client never opened a session");

            match tokio::time::timeout(remaining, events.next()).await {
                Ok(Some(Event::Ready { commands: sender })) => commands = Some(sender),
                Ok(Some(Event::View(view))) => {
                    panes = view.active_window().map(|w| w.panes().len()).unwrap_or(0);
                }
                Ok(Some(Event::Block { .. })) => blocks += 1,
                Ok(Some(Event::Failed(error))) => panic!("the backend failed: {error}"),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the backend stopped"),
                Err(_) => panic!("timed out"),
            }
        }
        assert!(commands.is_some(), "the backend should have sent its sender");
        assert_eq!(panes, 1, "one terminal to start with");
        assert_eq!(blocks, 1);

        // The session is real: the server now reports it.
        let listed = server.rex(&["ls", "--json"]);
        let listed: serde_json::Value = serde_json::from_str(&listed).expect("rex ls");
        assert_eq!(listed["sessions"].as_array().map(Vec::len), Some(1));
        println!("created a session with one terminal on an empty server");
    });
}

/// A session outlives its last window, so a session whose shell exited stays
/// on the server with nothing in it. `session.bootstrap` can hand the client
/// exactly that one, which used to leave an empty window on screen while
/// another session held the real terminal.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn an_empty_session_does_not_leave_an_empty_window() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // Two sessions, shaped the way the client makes them.
    for _ in 0..2 {
        server.rex(&[
            "api", "call", "session.create",
            r#"{"initial_windows":[{"layout":{"block":{"flavor":"com.superlogical.terminal.shell"}}}]}"#,
        ]);
    }
    let listed: serde_json::Value =
        serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
    let first = listed["sessions"][0]["session_id"].as_str().expect("a session").to_owned();

    // Close the first one's only window, leaving the session behind with
    // none — the state a session reaches on its own when its shell exits.
    // Closing it through the API rather than by typing `exit` keeps the setup
    // deterministic; a login shell may not read what it is sent.
    let view: serde_json::Value = serde_json::from_str(
        &server.rex(&["api", "call", "-s", &first, "session.view"]),
    )
    .expect("view");
    let window = view["windows"][0]["window_id"].as_str().expect("a window").to_owned();
    server.rex(&[
        "api", "call", "-s", &first, "session.close_window",
        &format!("{{\"window_id\":\"{window}\"}}"),
    ]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        // Wait for the window to go away, so bootstrap really sees an empty one.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let view: serde_json::Value = serde_json::from_str(
                &server.rex(&["api", "call", "-s", &first, "session.view"]),
            )
            .expect("view");
            // An empty session leaves `windows` out altogether, so a missing
            // key counts as none.
            if view["windows"].as_array().map_or(0, Vec::len) == 0 {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "the window never closed");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, output).await });

        let mut commands: Option<tokio::sync::mpsc::UnboundedSender<BackendCommand>> = None;
        let mut panes = 0;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while panes == 0 {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "the client never showed a pane");
            match tokio::time::timeout(remaining, events.next()).await {
                Ok(Some(Event::Ready { commands: sender })) => commands = Some(sender),
                Ok(Some(Event::View(view))) => {
                    panes = view.active_window().map(|w| w.panes().len()).unwrap_or(0);
                }
                Ok(Some(Event::Failed(error))) => panic!("the backend failed: {error}"),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the backend stopped"),
                Err(_) => panic!("timed out"),
            }
        }
        assert!(commands.is_some());
        assert_eq!(panes, 1, "it should show the session that has a window");

        // And it should not have piled up a third session to get there.
        let listed: serde_json::Value =
            serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
        assert_eq!(
            listed["sessions"].as_array().map(Vec::len),
            Some(2),
            "no new session should have been created"
        );
        println!("landed on the session with a window, and made no new one");
    });
}
