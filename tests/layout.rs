//! New panes and tabs, and floating and docking panes, end to end against a
//! real server.
//!
//! Each step is a `Command` sent exactly as the UI sends it, and each outcome
//! is read back from the session view the backend hands the UI, or from the
//! server's own look at the new pane's process.
//!
//! ```sh
//! cargo test --test layout -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::actions::{Action, Direction};
use chicxulub::backend::{self, Command, Event};
use chicxulub::control::{ControlClient, ControlConnection};
use chicxulub::proto::ClientInfo;
use chicxulub::session::{self, LayerKind, SessionView, Side, Window};
use chicxulub::transport::UnixTransport;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use serde_json::{Value, json};
use server::TestServer;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;

struct Harness {
    events: mpsc::Receiver<Event>,
    commands: Option<tokio_mpsc::UnboundedSender<Command>>,
    view: Option<Arc<SessionView>>,
}

impl Harness {
    fn window(&self) -> Option<&Window> {
        self.view.as_deref()?.active_window()
    }

    async fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&Harness) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !ok(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(remaining, self.events.next()).await {
                Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
                Ok(Some(Event::View(view))) => self.view = Some(view),
                Ok(Some(Event::Failed(error))) => panic!("backend failed waiting for {what}: {error}"),
                Ok(Some(_)) => {}
                Ok(None) => panic!("the backend stopped waiting for {what}"),
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }

    fn act(&self, action: Action) {
        self.commands.as_ref().expect("ready").send(Command::Act(action)).expect("backend alive");
    }
}

fn tiled(window: &Window) -> Vec<String> {
    window
        .layers
        .iter()
        .filter(|layer| layer.kind == LayerKind::Tiled)
        .flat_map(|layer| layer.blocks.iter().map(|block| block.block_id.clone()))
        .collect()
}

/// The directory the server sees a block's own program in, once it has
/// started.
async fn cwd_of(probe: &ControlClient, session_id: &str, block_id: &str) -> Option<String> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let reply: Value = probe
            .call_block("com.superlogical.terminal.process", session_id, block_id, json!({}))
            .await
            .expect("terminal.process")
            .payload;
        let cwd = reply["child"]["cwd"].as_str().map(str::to_owned);
        if cwd.is_some() || tokio::time::Instant::now() > deadline {
            return cwd;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A directory to work in, with a space in it, since it goes through a shell
/// and a JSON option on its way to a new pane.
fn work_dir() -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("chicxulub-layout-{}", std::process::id()))
        .join("work dir");
    std::fs::create_dir_all(&dir).expect("a directory to work in");
    dir.canonicalize().expect("its real path")
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_split_and_a_new_tab_open_where_the_focused_pane_is() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    let dir = work_dir();
    // No OSC 7 at all: the directory has to come from the process itself.
    let program = format!("cd '{}' && exec sleep 900", dir.display());
    server.rex(&["new", "layout", "--json", "--", "sh", "-c", &program]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness { events, commands: None, view: None };
        app.wait_until("the session", |app| {
            app.commands.is_some() && app.window().is_some_and(|window| tiled(window).len() == 1)
        })
        .await;
        let first = tiled(app.window().unwrap())[0].clone();
        let session_id = app.view.as_ref().unwrap().session_id.clone();

        let transport = UnixTransport::new(&server.endpoint).expect("the endpoint");
        let probe = ControlConnection::open(&transport, ClientInfo::app("layout-probe", "0"), None)
            .await
            .expect("a probe connection");
        let (probe, _events) = probe.spawn();
        probe
            .call("session.attach", json!({ "session_id": session_id }))
            .await
            .expect("session.attach");

        app.act(Action::Split(Direction::Right));
        app.wait_until("the split", |app| app.window().is_some_and(|window| tiled(window).len() == 2))
            .await;
        let second = tiled(app.window().unwrap())
            .into_iter()
            .find(|block| *block != first)
            .expect("the new pane");
        assert_eq!(
            cwd_of(&probe, &session_id, &second).await.as_deref(),
            Some(dir.to_str().unwrap()),
            "the split's directory"
        );

        // The split took focus; a new tab from it starts there too.
        app.wait_until("focus on the new pane", |app| {
            app.window().and_then(|window| window.focused_block_id.as_deref()) == Some(second.as_str())
        })
        .await;
        app.act(Action::NewTab);
        app.wait_until("the new tab", |app| app.view.as_ref().is_some_and(|view| view.windows.len() == 2))
            .await;
        let view = app.view.clone().unwrap();
        let tab = view
            .windows
            .iter()
            .find(|window| window.layer_of(&first).is_none())
            .and_then(|window| tiled(window).first().cloned())
            .expect("the new tab's pane");
        assert_eq!(
            cwd_of(&probe, &session_id, &tab).await.as_deref(),
            Some(dir.to_str().unwrap()),
            "the new tab's directory"
        );
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_move_puts_every_pane_where_the_preview_did() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "move", "--json", "--", "sleep", "900"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness { events, commands: None, view: None };
        app.wait_until("the session", |app| {
            app.commands.is_some() && app.window().is_some_and(|window| tiled(window).len() == 1)
        })
        .await;
        for (count, direction) in [(2, Direction::Right), (3, Direction::Down)] {
            app.act(Action::Split(direction));
            app.wait_until("the split", |app| app.window().is_some_and(|window| tiled(window).len() == count))
                .await;
        }

        // The first pane onto each side of the last, whatever the moves
        // before it have made of the layout.
        let blocks = tiled(app.window().unwrap());
        let (moved, anchor) = (blocks[0].clone(), blocks[2].clone());
        for (direction, side) in [
            (session::Direction::Vertical, Side::After),
            (session::Direction::Horizontal, Side::Before),
            (session::Direction::Vertical, Side::Before),
            (session::Direction::Horizontal, Side::After),
        ] {
            let expected = app
                .window()
                .unwrap()
                .rects_after_move(&moved, &anchor, direction, side)
                .expect("somewhere to land");
            app.commands
                .as_ref()
                .unwrap()
                .send(Command::MovePane { block_id: moved.clone(), anchor: anchor.clone(), direction, side })
                .expect("backend alive");
            app.wait_until("the panes to be where they were shown", |app| {
                app.window().is_some_and(|window| {
                    window.sits_beside(&moved, &anchor, direction, side)
                        && window.panes().iter().all(|pane| {
                            let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
                            expected.iter().any(|(block_id, rect)| {
                                *block_id == pane.block_id
                                    && near(pane.rect.x, rect.x)
                                    && near(pane.rect.y, rect.y)
                                    && near(pane.rect.w, rect.w)
                                    && near(pane.rect.h, rect.h)
                            })
                        })
                })
            })
            .await;
        }
    });
}

fn floating(window: &Window) -> Vec<String> {
    window
        .layers
        .iter()
        .filter(|layer| layer.kind == LayerKind::Floating)
        .flat_map(|layer| layer.blocks.iter().map(|block| block.block_id.clone()))
        .collect()
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_pane_floats_and_docks_and_a_new_one_floats_where_the_focused_pane_is() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    let dir = work_dir();
    let program = format!("cd '{}' && exec sleep 900", dir.display());
    server.rex(&["new", "float", "--json", "--", "sh", "-c", &program]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = server.endpoint.clone();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        let mut app = Harness { events, commands: None, view: None };
        app.wait_until("the session", |app| {
            app.commands.is_some() && app.window().is_some_and(|window| tiled(window).len() == 1)
        })
        .await;
        let first = tiled(app.window().unwrap())[0].clone();
        let session_id = app.view.as_ref().unwrap().session_id.clone();

        let transport = UnixTransport::new(&server.endpoint).expect("the endpoint");
        let probe = ControlConnection::open(&transport, ClientInfo::app("float-probe", "0"), None)
            .await
            .expect("a probe connection");
        let (probe, _events) = probe.spawn();
        probe
            .call("session.attach", json!({ "session_id": session_id }))
            .await
            .expect("session.attach");
        let focus = |block_id: String| {
            let probe = probe.clone();
            let session_id = session_id.clone();
            async move {
                probe
                    .call("session.focus_block", json!({ "session_id": session_id, "block_id": block_id }))
                    .await
                    .expect("session.focus_block");
            }
        };

        // The only pane of the layout stays where it is.
        app.act(Action::FloatPane);
        app.act(Action::Split(Direction::Right));
        app.wait_until("the split", |app| app.window().is_some_and(|window| tiled(window).len() == 2))
            .await;
        assert!(floating(app.window().unwrap()).is_empty(), "the last tiled pane didn't float");
        let second = tiled(app.window().unwrap())
            .into_iter()
            .find(|block| *block != first)
            .expect("the new pane");

        // The split took focus; Float Pane lifts it out of the layout.
        app.wait_until("focus on the new pane", |app| {
            app.window().and_then(|window| window.focused_block_id.as_deref()) == Some(second.as_str())
        })
        .await;
        app.act(Action::FloatPane);
        app.wait_until("the pane to float", |app| {
            app.window().is_some_and(|window| floating(window) == vec![second.clone()])
        })
        .await;
        assert_eq!(tiled(app.window().unwrap()), vec![first.clone()]);

        // Float Pane on a floating pane docks it.
        focus(second.clone()).await;
        app.wait_until("focus on the floating pane", |app| {
            app.window().and_then(|window| window.focused_block_id.as_deref()) == Some(second.as_str())
        })
        .await;
        app.act(Action::FloatPane);
        app.wait_until("the pane to dock", |app| {
            app.window().is_some_and(|window| floating(window).is_empty() && tiled(window).len() == 2)
        })
        .await;

        // A new floating pane, centred, in the focused pane's directory.
        app.act(Action::NewFloatingPane);
        app.wait_until("a new floating pane", |app| {
            app.window().is_some_and(|window| floating(window).len() == 1)
        })
        .await;
        let window = app.window().unwrap();
        let layer = window
            .layers
            .iter()
            .find(|layer| layer.kind == LayerKind::Floating)
            .expect("the floating layer");
        let (x, y, w, h) = (layer.bounds.x, layer.bounds.y, layer.bounds.w, layer.bounds.h);
        assert!((w - 0.7).abs() < 1e-3 && (h - 0.7).abs() < 1e-3, "{:?}", (x, y, w, h));
        assert!((x - 0.15).abs() < 1e-3 && (y - 0.15).abs() < 1e-3, "centred: {:?}", (x, y));
        let floated = floating(window)[0].clone();
        assert_eq!(
            cwd_of(&probe, &session_id, &floated).await.as_deref(),
            Some(dir.to_str().unwrap()),
            "the floating shell's directory"
        );

        // Dock Pane says the same thing, by name.
        app.wait_until("focus on the floating pane", |app| {
            app.window().and_then(|window| window.focused_block_id.as_deref()) == Some(floated.as_str())
        })
        .await;
        app.act(Action::DockPane);
        app.wait_until("the new pane to dock", |app| {
            app.window().is_some_and(|window| floating(window).is_empty() && tiled(window).len() == 3)
        })
        .await;
    });
}
