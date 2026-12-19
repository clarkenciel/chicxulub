//! New panes and tabs, end to end against a real server.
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
use chicxulub::session::{LayerKind, SessionView, Window};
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
