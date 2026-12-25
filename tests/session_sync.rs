//! The session model, kept in sync with another client.
//!
//! Drives the real backend against a real server, then changes the session
//! from the `rex` CLI — a second client — and checks the backend follows:
//! splits, new windows, focus and zoom.
//!
//! ```sh
//! cargo test --test session_sync -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::backend::{self, Command, Event};
use chicxulub::session::SessionView;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use serde_json::Value;
use server::TestServer;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;

/// Everything the UI would hold, so events are never dropped on the floor.
struct Harness {
    events: mpsc::Receiver<Event>,
    /// Kept alive: the backend stops once the UI can no longer send commands.
    commands: Option<tokio_mpsc::UnboundedSender<Command>>,
    view: Option<Arc<SessionView>>,
    blocks: HashSet<String>,
    sessions: Vec<chicxulub::session::SessionSummary>,
    current: String,
    grids: Vec<(String, Arc<chicxulub::backend::Shared>)>,
    /// Sessions that are not shown, and what is known of their blocks.
    outlines: std::collections::HashMap<String, Arc<SessionView>>,
    info: std::collections::HashMap<String, Arc<chicxulub::blockinfo::BlockInfo>>,
}

impl Harness {
    fn new(events: mpsc::Receiver<Event>) -> Self {
        Self {
            events,
            commands: None,
            view: None,
            blocks: HashSet::new(),
            sessions: Vec::new(),
            current: String::new(),
            grids: Vec::new(),
            outlines: Default::default(),
            info: Default::default(),
        }
    }

    /// The text of every live grid.
    fn grids(&self) -> Vec<String> {
        self.grids
            .iter()
            .map(|(_, shared)| {
                let terminal = shared.terminal.lock().expect("the grid");
                let screen = terminal.screen();
                (0..screen.rows)
                    .map(|row| screen.row_text(row))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    }

    /// Reads one event and folds it into the state, as the UI would.
    async fn step(&mut self, what: &str, remaining: Duration) {
        match tokio::time::timeout(remaining, self.events.next()).await {
            Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
            Ok(Some(Event::View(view))) => self.view = Some(view),
            Ok(Some(Event::Block { block_id, shared })) => {
                self.blocks.insert(block_id.clone());
                self.grids.push((block_id, shared));
            }
            Ok(Some(Event::BlockGone { block_id })) => {
                self.blocks.remove(&block_id);
                self.grids.retain(|(id, _)| *id != block_id);
            }
            Ok(Some(Event::Sessions { sessions, current })) => {
                self.sessions = sessions;
                self.current = current;
            }
            // Milestone 4's events, and the connection's own; this test is
            // about the session model.
            Ok(Some(Event::Outline(view))) => {
                self.outlines.insert(view.session_id.clone(), view);
            }
            Ok(Some(Event::Info { block_id, info })) => {
                self.info.insert(block_id, info);
            }
            Ok(Some(Event::Redraw { .. }))
            | Ok(Some(Event::Status(_)))
            | Ok(Some(Event::Keymap(_)))
            | Ok(Some(Event::Client { .. }))
            | Ok(Some(Event::Server { .. }))
            | Ok(Some(Event::Prompt(_)))
            | Ok(Some(Event::Creators(_)))
            | Ok(Some(Event::Refused { .. }))
            | Ok(Some(Event::Lifted { .. }))
            | Ok(Some(Event::Preview { .. }))
            | Ok(Some(Event::PromptEnded { .. }))
            | Ok(Some(Event::Clipboard(_))) => {}
            Ok(Some(Event::Failed(error))) => {
                panic!("the backend failed while waiting for {what}: {error}")
            }
            Ok(None) => panic!("the backend stopped while waiting for {what}"),
            Err(_) => panic!("timed out waiting for {what}"),
        }
    }

    /// Reads events until the state satisfies `ok`.
    async fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&Harness) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while !ok(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for {what}");
            self.step(what, remaining).await;
        }
    }

    fn view(&self) -> &SessionView {
        self.view.as_deref().expect("a view")
    }

    /// Empty until the first view arrives.
    fn panes(&self) -> Vec<chicxulub::session::Pane> {
        self.view
            .as_deref()
            .and_then(|view| view.active_window())
            .map(|window| window.panes())
            .unwrap_or_default()
    }
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_view_follows_another_clients_changes() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    let hold = "sleep 900";
    let created = server.rex(&[
        "new", "sync", "--json", "--", "sh", "-c", &format!("echo pane-A; {hold}"),
    ]);
    let created: Value = serde_json::from_str(&created).expect("session.create");
    let session_id = created["session_id"].as_str().expect("session_id").to_owned();
    let first = created["initial_windows"][0]["block_ids"][0]
        .as_str()
        .expect("the first block")
        .to_owned();

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        // One pane to start with, and a grid for it.
        app.wait_until("the first view and its grid", |app| {
            app.view.is_some() && app.blocks.len() == 1
        })
        .await;
        assert_eq!(app.view().session_id, session_id);
        assert!(app.blocks.contains(&first));
        assert_eq!(app.panes().len(), 1);

        // Another client splits the pane.
        server.rex(&[
            "split", "-s", &session_id, "-b", &first, "--split=right", "--",
            "sh", "-c", &format!("echo pane-B; {hold}"),
        ]);
        app.wait_until("the split", |app| app.panes().len() == 2 && app.blocks.len() == 2)
            .await;

        // The rects come from the server: two panes covering the window.
        let panes = app.panes();
        let total: f32 = panes.iter().map(|pane| pane.rect.w * pane.rect.h).sum();
        assert!(
            (total - 1.0).abs() < 0.01,
            "the two panes should fill the window, got {total}"
        );
        let second = panes
            .iter()
            .map(|pane| pane.block_id.clone())
            .find(|block_id| *block_id != first)
            .expect("the new block");

        // Another client opens a window; it shows up as a second tab.
        server.rex(&[
            "window", "new", "Logs", "-s", &session_id, "--",
            "sh", "-c", &format!("echo logs; {hold}"),
        ]);
        app.wait_until("the new window", |app| app.view().windows.len() == 2).await;
        assert!(app.view().windows.iter().any(|window| window.label == "Logs"));

        // Go back to the first window, so the panes are in view again.
        let first_window = app.view().windows[0].window_id.clone();
        server.rex(&[
            "api", "call", "-s", &session_id, "session.focus_window",
            &format!("{{\"window_id\":\"{first_window}\"}}"),
        ]);
        app.wait_until("the first window again", |app| {
            app.view().active_window_id.as_deref() == Some(first_window.as_str())
        })
        .await;

        // Another client moves the focus.
        server.rex(&["focus", "-s", &session_id, &second]);
        app.wait_until("the focus to move", |app| {
            app.view().active_window().and_then(|w| w.focused_block_id.as_deref())
                == Some(second.as_str())
        })
        .await;
        assert_eq!(app.panes().iter().filter(|pane| pane.focused).count(), 1);

        // Another client zooms it: one pane fills the window, and the block it
        // hides loses its stream.
        server.rex(&["zoom", "-s", &session_id, &second, "--on"]);
        app.wait_until("the zoom", |app| {
            app.view()
                .active_window()
                .is_some_and(|w| w.tiled_zoomed_block_id.is_some())
                && app.panes().len() == 1
        })
        .await;
        let panes = app.panes();
        assert_eq!(panes[0].block_id, second);
        assert_eq!(panes[0].rect, chicxulub::session::Rect::FULL);
        assert!(panes[0].zoomed);

        app.wait_until("the hidden block's stream to stop", |app| {
            !app.blocks.contains(&first)
        })
        .await;

        // And unzooming brings it back.
        server.rex(&["zoom", "-s", &session_id, &second, "--off"]);
        app.wait_until("the unzoom", |app| {
            app.panes().len() == 2 && app.blocks.contains(&first)
        })
        .await;
        assert!(app.panes().iter().all(|pane| !pane.zoomed));

        println!(
            "view revision {} after following six changes from another client",
            app.view().revision
        );
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn every_pane_that_is_already_there_gets_its_content() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // Three panes exist *before* the client connects, so they all arrive in
    // the first view and are seeded and streamed together.
    let hold = "sleep 900";
    let created = server.rex(&[
        "new", "pre", "--json", "--", "sh", "-c", &format!("echo PANE-A; {hold}"),
    ]);
    let created: Value = serde_json::from_str(&created).expect("session.create");
    let session_id = created["session_id"].as_str().expect("session_id").to_owned();
    let first = created["initial_windows"][0]["block_ids"][0]
        .as_str()
        .expect("the first block")
        .to_owned();

    server.rex(&[
        "split", "-s", &session_id, "-b", &first, "--split=right", "--",
        "sh", "-c", &format!("echo PANE-B; {hold}"),
    ]);
    let blocks: Value =
        serde_json::from_str(&server.rex(&["block", "ls", "-s", &session_id, "--json"]))
            .expect("block ls");
    let second = blocks["blocks"][1]["block_id"].as_str().expect("second").to_owned();
    server.rex(&[
        "split", "-s", &session_id, "-b", &second, "--split=below", "--",
        "sh", "-c", &format!("echo PANE-C; {hold}"),
    ]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        app.wait_until("all three panes and their grids", |app| {
            app.panes().len() == 3 && app.blocks.len() == 3
        })
        .await;

        // Every pane's grid should hold the text its program printed.
        for wanted in ["PANE-A", "PANE-B", "PANE-C"] {
            app.wait_until(&format!("{wanted} on screen"), |app| {
                app.grids().iter().any(|text| text.contains(wanted))
            })
            .await;
        }

        let grids = app.grids();
        assert_eq!(grids.len(), 3);
        println!("three grids, each with its own content");
    });
}

/// The client can be told to show a different session, and follows it fully:
/// new view, new streams, and the old session's streams stopped.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_client_can_switch_between_sessions() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    let hold = "sleep 900";
    let mut ids = Vec::new();
    for name in ["alpha", "beta"] {
        let created = server.rex(&[
            "new", name, "--json", "--", "sh", "-c", &format!("echo in-{name}; {hold}"),
        ]);
        let created: Value = serde_json::from_str(&created).expect("session.create");
        ids.push(created["session_id"].as_str().expect("session_id").to_owned());
    }

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        // Both sessions are offered, and one of them is being shown.
        app.wait_until("the session list", |app| {
            app.sessions.len() == 2 && !app.current.is_empty() && app.blocks.len() == 1
        })
        .await;
        assert!(app.sessions.iter().any(|s| s.label == "alpha"));
        assert!(app.sessions.iter().any(|s| s.label == "beta"));

        let showing = app.current.clone();
        let other = ids
            .iter()
            .find(|id| **id != showing)
            .expect("the other session")
            .clone();
        let before = app.blocks.iter().next().cloned().expect("a block");

        // Switch, the way clicking the session strip does.
        app.commands
            .as_ref()
            .expect("the command sender")
            .send(Command::SelectSession(other.clone()))
            .expect("send");

        app.wait_until("the other session", |app| {
            app.current == other
                && app.view().session_id == other
                && app.panes().len() == 1
                && !app.blocks.contains(&before)
                && app.blocks.len() == 1
        })
        .await;

        // The pane we switched to is a different terminal, with its own grid.
        let now = app.blocks.iter().next().cloned().expect("a block");
        assert_ne!(now, before, "a different block is shown");
        println!("switched sessions, and the old session's stream stopped");
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn other_sessions_are_followed_without_streams_and_new_tabs_open_in_place() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    let hold = "sleep 900";
    // A terminal that reports itself blocked, as Program Status does.
    let blocked = format!(
        "printf '\\033]7501;state=blocked:kind=question\\033\\\\'; {hold}"
    );
    let ids: Vec<String> = [("one", hold.to_owned()), ("two", blocked)]
        .iter()
        .map(|(name, script)| {
            let made = server.rex(&["new", name, "--json", "--", "sh", "-c", script]);
            let made: Value = serde_json::from_str(&made).expect("session.create");
            made["session_id"].as_str().expect("session_id").to_owned()
        })
        .collect();

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);

        app.wait_until("the shown session and the other's outline", |app| {
            app.view.is_some() && !app.outlines.is_empty()
        })
        .await;
        let shown = app.view().session_id.clone();
        let other = ids.iter().find(|id| **id != shown).expect("another session").clone();
        assert!(app.outlines.contains_key(&other), "the other session is outlined");
        assert!(!app.outlines.contains_key(&shown), "the shown one is not an outline");
        let block = app.outlines[&other].terminals()[0].to_owned();

        // What its terminal reports is read, though no stream is open for it.
        app.wait_until("the other session's block info", |app| app.info.contains_key(&block))
            .await;
        assert!(!app.blocks.contains(&block), "no grid for a session that is not shown");

        // A new tab there is made there, and nothing is switched.
        let windows = app.outlines[&other].windows.len();
        app.commands
            .as_ref()
            .expect("commands")
            .send(Command::NewTabIn(other.clone()))
            .expect("sent");
        app.wait_until("the new tab to show in the outline", |app| {
            app.outlines[&other].windows.len() == windows + 1
        })
        .await;
        assert_eq!(app.view().session_id, shown, "still showing the same session");
        assert!(app.blocks.iter().all(|b| !app.outlines[&other].terminals().contains(&b.as_str())));
        assert!(!app.blocks.is_empty());

        // And another client's change to it is followed too.
        server.rex(&[
            "window", "new", "Extra", "-s", &other, "--", "sh", "-c", hold,
        ]);
        app.wait_until("another client's window in the outline", |app| {
            app.outlines[&other].windows.iter().any(|w| w.label == "Extra")
        })
        .await;
    });
}

/// A floating pane minimizes and comes back, by its key and by going to it,
/// and the shelf's model follows: `pane.minimize_floating`,
/// `pane.restore_floating`, and a focus on a minimized block restoring it, as
/// the palette and a notice do.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_floating_pane_minimizes_and_is_restored_by_key_and_by_focus() {
    use chicxulub::actions::Action;
    use chicxulub::session::LayerKind;

    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "shelf", "--json", "--", "sh", "-c", "sleep 900"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness::new(events);
        app.wait_until("the one pane", |app| app.panes().len() == 1 && app.commands.is_some()).await;
        let send = |app: &Harness, command: Command| {
            app.commands.as_ref().expect("commands").send(command).expect("the backend is running");
        };
        let floating = |app: &Harness| {
            app.view
                .as_deref()
                .and_then(|view| view.active_window())
                .and_then(|window| window.layers.iter().find(|layer| layer.kind == LayerKind::Floating))
                .map(|layer| (layer.layer_id.clone(), layer.is_minimized(), layer.blocks[0].block_id.clone()))
        };
        let focused = |app: &Harness| {
            app.view.as_deref().and_then(|view| view.active_window()).and_then(|w| w.focused_block_id.clone())
        };

        send(&app, Command::Act(Action::NewFloatingPane));
        app.wait_until("a floating pane", |app| floating(app).is_some_and(|(_, min, _)| !min)).await;
        let (_, _, block) = floating(&app).expect("the floating layer");

        send(&app, Command::Act(Action::MinimizeFloating));
        app.wait_until("the layer minimized and not drawn", |app| {
            floating(app).is_some_and(|(_, min, _)| min) && app.panes().len() == 1
        })
        .await;
        assert_ne!(focused(&app).as_deref(), Some(block.as_str()), "focus left the hidden pane");
        // The layout's one pane is the last visible: minimizing it is not a
        // thing a floating action does, and nothing breaks.
        send(&app, Command::Act(Action::MinimizeFloating));

        send(&app, Command::Act(Action::RestoreFloating));
        app.wait_until("the layer back, in front and focused", |app| {
            floating(app).is_some_and(|(_, min, _)| !min) && focused(app).as_deref() == Some(block.as_str())
        })
        .await;
        assert_eq!(app.panes().len(), 2);

        send(&app, Command::Act(Action::MinimizeAllFloating));
        app.wait_until("minimized again", |app| floating(app).is_some_and(|(_, min, _)| min)).await;
        send(&app, Command::FocusBlock(block.clone()));
        app.wait_until("going to the pane restores it", |app| {
            floating(app).is_some_and(|(_, min, _)| !min) && focused(app).as_deref() == Some(block.as_str())
        })
        .await;
        println!("minimized, restored by key, minimized, restored by focus");
    });
}
