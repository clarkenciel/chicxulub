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
        tokio::spawn(async move { backend::run(endpoint, None, output).await });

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
        tokio::spawn(async move { backend::run(endpoint, None, output).await });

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

/// A session of one's own, from inside the client.
///
/// `session.new` is Rex's own name for it, so a binding written for Rex for
/// Mac means the same thing here. The client has to show the new session as
/// well as create it: one nobody can see is indistinguishable from nothing
/// having happened.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_new_session_is_created_and_shown() {
    use chicxulub::actions::Action;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "first", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });

        let mut commands: Option<tokio::sync::mpsc::UnboundedSender<BackendCommand>> = None;
        let mut showing = String::new();
        let mut sessions: Vec<String> = Vec::new();
        let mut panes = 0;
        let mut failed: Option<String> = None;

        // Everything this test waits for, in one place: the backend keeps
        // sending while it waits.
        let mut pump = async |wanted: &str,
                              commands: &mut Option<_>,
                              showing: &mut String,
                              sessions: &mut Vec<String>,
                              panes: &mut usize,
                              failed: &mut Option<String>,
                              done: &dyn Fn(&str, &[String], usize) -> bool| {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            while !done(showing, sessions, *panes) {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                assert!(!remaining.is_zero(), "timed out waiting for {wanted}");
                match tokio::time::timeout(remaining, events.next()).await {
                    Ok(Some(Event::Ready { commands: sender })) => *commands = Some(sender),
                    Ok(Some(Event::View(view))) => {
                        *panes = view.active_window().map(|w| w.panes().len()).unwrap_or(0);
                    }
                    Ok(Some(Event::Sessions { sessions: listed, current })) => {
                        *sessions = listed.into_iter().map(|one| one.session_id).collect();
                        *showing = current;
                    }
                    Ok(Some(Event::Failed(error))) => *failed = Some(error),
                    Ok(Some(_)) => {}
                    Ok(None) => panic!("the backend stopped while waiting for {wanted}"),
                    Err(_) => {}
                }
            }
        };

        pump(
            "the first session",
            &mut commands,
            &mut showing,
            &mut sessions,
            &mut panes,
            &mut failed,
            &|showing, sessions, panes| !showing.is_empty() && sessions.len() == 1 && panes > 0,
        )
        .await;
        let first = showing.clone();

        commands
            .as_ref()
            .expect("the backend's command sender")
            .send(BackendCommand::Act(Action::NewSession))
            .expect("asking for a new session");

        pump(
            "the new session",
            &mut commands,
            &mut showing,
            &mut sessions,
            &mut panes,
            &mut failed,
            &|showing, sessions, _| sessions.len() == 2 && *showing != first,
        )
        .await;

        assert_eq!(failed, None, "the client reported a failure");
        assert!(
            sessions.contains(&showing),
            "the session being shown should be one the strip lists"
        );
        assert_eq!(panes, 1, "a new session opens with one terminal");

        // And it is the server's, not just the client's idea of one.
        let listed: serde_json::Value =
            serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
        assert_eq!(listed["sessions"].as_array().map(Vec::len), Some(2));
        println!("made a session with one terminal, and showed it");
    });
}

/// Clicking a session that has no windows.
///
/// A session outlives its last window, and another client can leave one
/// behind at any time, so the strip can list a session with nothing in it.
/// Selecting it has to land on a window, quietly.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn selecting_an_empty_session_shows_a_window_and_reports_nothing() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "busy", "--", "cat"]);
    server.rex(&[
        "api", "call", "session.create",
        r#"{"initial_windows":[{"layout":{"block":{"flavor":"com.superlogical.terminal.shell"}}}]}"#,
    ]);
    let listed: serde_json::Value =
        serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
    let sessions = listed["sessions"].as_array().expect("sessions");
    assert_eq!(sessions.len(), 2);
    let busy = sessions
        .iter()
        .find(|session| session["label"] == "busy")
        .expect("the busy session")["session_id"]
        .as_str()
        .expect("an id")
        .to_owned();
    let empty = sessions
        .iter()
        .map(|session| session["session_id"].as_str().expect("an id"))
        .find(|id| *id != busy)
        .expect("the other session")
        .to_owned();

    let view: serde_json::Value =
        serde_json::from_str(&server.rex(&["api", "call", "-s", &empty, "session.view"]))
            .expect("view");
    let window = view["windows"][0]["window_id"].as_str().expect("a window").to_owned();
    server.rex(&[
        "api", "call", "-s", &empty, "session.close_window",
        &format!("{{\"window_id\":\"{window}\"}}"),
    ]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let view: serde_json::Value = serde_json::from_str(
                &server.rex(&["api", "call", "-s", &empty, "session.view"]),
            )
            .expect("view");
            if view["windows"].as_array().map_or(0, Vec::len) == 0 {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "the window never closed");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });

        let mut commands: Option<tokio::sync::mpsc::UnboundedSender<BackendCommand>> = None;
        let mut showing = String::new();
        let mut panes = 0;
        let mut asked = false;
        let mut failed: Option<String> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out; showing {showing}, {panes} panes");
            match tokio::time::timeout(remaining, events.next()).await {
                Ok(Some(Event::Ready { commands: sender })) => commands = Some(sender),
                Ok(Some(Event::View(view))) => {
                    panes = view.active_window().map(|w| w.panes().len()).unwrap_or(0);
                }
                Ok(Some(Event::Sessions { current, .. })) => showing = current,
                Ok(Some(Event::Failed(error))) => failed = Some(error),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the backend stopped"),
                Err(_) => panic!("timed out"),
            }
            if !asked && showing == busy && panes > 0 {
                asked = true;
                commands
                    .as_ref()
                    .expect("the command sender")
                    .send(BackendCommand::SelectSession(empty.clone()))
                    .expect("asking for the empty session");
            }
            if asked && showing == empty && panes > 0 {
                break;
            }
        }
        assert_eq!(failed, None, "the client reported a failure");
    });
}

/// What the UI would know after reading the backend's events: the session
/// being shown, the strip, how many panes are drawn, and anything it reported
/// as failed.
struct Watched {
    events: mpsc::Receiver<Event>,
    commands: tokio::sync::mpsc::UnboundedSender<BackendCommand>,
    showing: String,
    sessions: Vec<String>,
    panes: usize,
    failed: Vec<String>,
}

impl Watched {
    async fn start(server: &TestServer) -> Self {
        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let commands = loop {
            match tokio::time::timeout(Duration::from_secs(20), events.next()).await {
                Ok(Some(Event::Ready { commands })) => break commands,
                Ok(Some(_)) => {}
                _ => panic!("the backend never became ready"),
            }
        };
        let mut watched = Watched {
            events,
            commands,
            showing: String::new(),
            sessions: Vec::new(),
            panes: 0,
            failed: Vec::new(),
        };
        watched.until("a session with a pane", |it| !it.showing.is_empty() && it.panes > 0).await;
        watched
    }

    async fn until(&mut self, wanted: &str, done: impl Fn(&Watched) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !done(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {wanted}: showing {}, sessions {:?}, {} panes",
                self.showing,
                self.sessions,
                self.panes
            );
            match tokio::time::timeout(remaining, self.events.next()).await {
                Ok(Some(Event::View(view))) => {
                    self.panes = view.active_window().map(|w| w.panes().len()).unwrap_or(0);
                }
                Ok(Some(Event::Sessions { sessions, current })) => {
                    self.sessions = sessions.into_iter().map(|one| one.session_id).collect();
                    self.showing = current;
                }
                Ok(Some(Event::Failed(error))) => self.failed.push(error),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the backend stopped while waiting for {wanted}"),
                Err(_) => {}
            }
        }
    }

    /// Reads events for a moment, so the backend has caught up with the server.
    async fn settle(&mut self) {
        let end = tokio::time::Instant::now() + Duration::from_millis(500);
        self.until("the backend to settle", |_| tokio::time::Instant::now() >= end).await;
    }

    fn send(&self, command: BackendCommand) {
        self.commands.send(command).expect("the backend's command sender");
    }
}

fn session_ids(server: &TestServer) -> Vec<String> {
    let listed: serde_json::Value =
        serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
    listed["sessions"]
        .as_array()
        .map(|sessions| {
            sessions
                .iter()
                .filter_map(|session| session["session_id"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// The windows a session has, which is none when the key is left out.
fn window_count(server: &TestServer, session: &str) -> usize {
    let view: serde_json::Value =
        serde_json::from_str(&server.rex(&["api", "call", "-s", session, "session.view"]))
            .expect("view");
    view["windows"].as_array().map_or(0, Vec::len)
}

/// Closing the last window closes the session, and the client moves on to
/// another one rather than sit in a session with nothing in it.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn closing_the_last_tab_closes_the_session_and_moves_to_another() {
    use chicxulub::actions::Action;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "first", "--", "cat"]);
    server.rex(&["new", "second", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        client.until("both sessions", |it| it.sessions.len() == 2).await;
        let closing = client.showing.clone();

        client.send(BackendCommand::Act(Action::CloseTab));
        client
            .until("the session to go", |it| it.sessions.len() == 1 && it.showing != closing)
            .await;
        client.until("the other session drawn", |it| it.panes > 0).await;

        assert_eq!(session_ids(&server).len(), 1, "the server should have closed it");
        assert!(!session_ids(&server).contains(&closing));
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// Closing the only pane in the only window is the same close by another
/// route: the server closes the window when its last block goes.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn closing_the_last_pane_closes_the_session_and_makes_a_new_one_if_alone() {
    use chicxulub::actions::Action;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "only", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        let closing = client.showing.clone();

        client.send(BackendCommand::Act(Action::ClosePane));
        client
            .until("a new session", |it| {
                !it.showing.is_empty() && it.showing != closing && it.panes > 0
            })
            .await;

        let after = session_ids(&server);
        assert_eq!(after.len(), 1, "the old session should be gone: {after:?}");
        assert_eq!(after[0], client.showing);
        assert_eq!(window_count(&server, &client.showing), 1);
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// Closing one of several windows, or one of several panes, leaves the
/// session alone.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn closing_a_tab_that_is_not_the_last_keeps_the_session() {
    use chicxulub::actions::Action;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "kept", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        let kept = client.showing.clone();

        // Each step waits for the server and then for the backend to have heard
        // of it: a command is aimed at the view the backend holds.
        client.send(BackendCommand::Act(Action::NewTab));
        client.until("a second tab", |_| window_count(&server, &kept) == 2).await;
        client.settle().await;
        client.send(BackendCommand::Act(Action::CloseTab));
        client.until("the tab to close", |_| window_count(&server, &kept) == 1).await;
        client.settle().await;
        client.send(BackendCommand::Act(Action::Split(chicxulub::actions::Direction::Right)));
        client.until("two panes", |it| it.panes == 2).await;
        client.send(BackendCommand::Act(Action::ClosePane));
        client.until("one pane again", |it| it.panes == 1).await;

        assert_eq!(client.showing, kept);
        assert_eq!(session_ids(&server), vec![kept.clone()]);
        assert_eq!(window_count(&server, &kept), 1);
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// A close that is a person's can be taken back, and takes the session with
/// it: undoing brings the session itself back, with its window.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn undoing_the_close_of_a_last_tab_brings_the_session_back() {
    use chicxulub::actions::Action;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "first", "--", "cat"]);
    server.rex(&["new", "second", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        client.until("both sessions", |it| it.sessions.len() == 2).await;
        let closed = client.showing.clone();

        client.send(BackendCommand::Act(Action::CloseTab));
        client
            .until("the session to go", |it| it.sessions.len() == 1 && it.showing != closed)
            .await;

        client.send(BackendCommand::Act(Action::UndoClose));
        client
            .until("the session to return", |it| {
                it.sessions.len() == 2 && it.showing == closed && it.panes > 0
            })
            .await;
        assert_eq!(window_count(&server, &closed), 1);
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// The same for one pane of several, which is held on its own.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn undoing_the_close_of_a_pane_brings_it_back() {
    use chicxulub::actions::{Action, Direction};

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "panes", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        client.send(BackendCommand::Act(Action::Split(Direction::Right)));
        client.until("two panes", |it| it.panes == 2).await;
        client.send(BackendCommand::Act(Action::ClosePane));
        client.until("one pane", |it| it.panes == 1).await;
        client.send(BackendCommand::Act(Action::UndoClose));
        client.until("the pane to return", |it| it.panes == 2).await;
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// A window that goes away by itself — a shell exiting, another client — ends
/// the session the same way, but only the session being shown.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_window_closed_from_elsewhere_closes_the_shown_session_but_not_others() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "shown", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Watched::start(&server).await;
        let shown = client.showing.clone();

        // Another client makes a session and has not yet put anything in it.
        server.rex(&["api", "call", "session.create", "{}"]);
        client.until("the strip to list it", |it| it.sessions.len() == 2).await;
        let bare = session_ids(&server)
            .into_iter()
            .find(|id| *id != shown)
            .expect("the other session");

        let view: serde_json::Value = serde_json::from_str(
            &server.rex(&["api", "call", "-s", &shown, "session.view"]),
        )
        .expect("view");
        let window = view["windows"][0]["window_id"].as_str().expect("a window").to_owned();
        server.rex(&[
            "api", "call", "-s", &shown, "session.close_window",
            &format!("{{\"window_id\":\"{window}\"}}"),
        ]);

        client
            .until("the shown session to go", |it| {
                it.showing == bare || (it.showing != shown && !it.showing.is_empty())
            })
            .await;
        client.until("a pane", |it| it.panes > 0).await;

        let after = session_ids(&server);
        assert!(!after.contains(&shown), "the emptied session should be closed: {after:?}");
        assert!(after.contains(&bare), "the other client's session is not ours to close");
        assert_eq!(client.failed, Vec::<String>::new(), "nothing should have failed");
    });
}

/// Renaming the session being shown, through a real server.
///
/// `session.rename` is Rex's own name for it. The strip is never refreshed by
/// hand: it has to hear `session_label_changed` and ask again, so the test
/// waits on the strip rather than on the call. The awkward labels are the ones
/// the server refuses as written, which is the reason they are cleaned first.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_session_is_renamed_and_the_strip_follows() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "first", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, mut events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });

        let mut commands: Option<tokio::sync::mpsc::UnboundedSender<BackendCommand>> = None;
        let mut shown: Option<(String, String)> = None;
        let mut failed: Option<String> = None;

        // Waits until the strip's entry for the session being shown satisfies
        // `done`, with everything the backend sends in the meantime kept.
        let mut pump = async |wanted: &str, done: &dyn Fn(&str) -> bool| {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            while !shown.as_ref().is_some_and(|(_, label)| done(label)) || commands.is_none() {
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                assert!(!remaining.is_zero(), "timed out waiting for {wanted}");
                match tokio::time::timeout(remaining, events.next()).await {
                    Ok(Some(Event::Ready { commands: sender })) => commands = Some(sender),
                    Ok(Some(Event::Sessions { sessions, current })) => {
                        shown = sessions
                            .into_iter()
                            .find(|one| one.session_id == current)
                            .map(|one| (one.session_id, one.label));
                    }
                    Ok(Some(Event::Failed(error))) => failed = Some(error),
                    Ok(Some(_)) => {}
                    Ok(None) => panic!("the backend stopped while waiting for {wanted}"),
                    Err(_) => {}
                }
            }
            let (session_id, label) = shown.clone().expect("a session");
            (commands.clone().expect("the command sender"), session_id, label, failed.clone())
        };

        let (commands, session_id, generated, _) = pump("the first session", &|_| true).await;
        assert!(!generated.is_empty(), "the server names a session itself");

        commands
            .send(BackendCommand::RenameSession("  deploys  ".to_owned()))
            .expect("asking for a rename");
        pump("the new name", &|label| label == "deploys").await;

        // Pasted text can carry a newline and any length; neither may reach
        // the server as written.
        commands
            .send(BackendCommand::RenameSession(format!("two\nlines {}", "x".repeat(300))))
            .expect("asking for a rename");
        let (_, _, awkward, failed) =
            pump("the cleaned name", &|label| label.starts_with("two lines")).await;
        assert_eq!(awkward.chars().count(), 128, "cut to what the server takes");
        assert_eq!(failed, None, "the server refused a label it should have been given clean");

        // Clearing the field restores the name the server chose.
        commands
            .send(BackendCommand::RenameSession(String::new()))
            .expect("asking for a rename");
        let (_, _, restored, _) =
            pump("the generated name", &|label| !label.is_empty() && !label.starts_with("two lines")).await;
        assert_ne!(
            restored, generated,
            "an empty label gives the server's own name, even to a session that was created with one"
        );

        let listed: serde_json::Value =
            serde_json::from_str(&server.rex(&["api", "call", "session.list"])).expect("list");
        assert_eq!(
            listed["sessions"][0]["session_id"].as_str(),
            Some(session_id.as_str()),
            "the server agrees which session it was"
        );
        assert_eq!(listed["sessions"][0]["label"].as_str(), Some(restored.as_str()));
        println!("renamed a session three ways, and the strip followed each");
    });
}
