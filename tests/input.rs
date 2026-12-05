//! Keys and resize, end to end against a real server.
//!
//! Covers everything the UI does except winit's event delivery: a key is built
//! exactly as `ui` builds it, sent with `client.key`, and then looked for on
//! the server's own screen.
//!
//! ```sh
//! cargo test --test input -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::control::{ControlClient, ControlConnection};
use chicxulub::keymap::{KeyAction, key_event};
use chicxulub::proto::ClientInfo;
use chicxulub::transport::UnixTransport;
use iced::keyboard::key::{Code, Named, Physical};
use iced::keyboard::{Key, Modifiers};
use serde_json::{Value, json};
use server::TestServer;
use std::time::Duration;

/// Sends one key the way the UI would, press then release.
async fn type_key(
    control: &ControlClient,
    session_id: &str,
    block_id: &str,
    code: Code,
    key: Key,
    text: Option<&str>,
) {
    for action in [KeyAction::Press, KeyAction::Release] {
        let text = if action == KeyAction::Press { text } else { None };
        let event = key_event(Physical::Code(code), &key, Modifiers::empty(), text, action);
        control
            .call(
                "client.key",
                json!({ "session_id": session_id, "block_id": block_id, "key": event }),
            )
            .await
            .expect("client.key");
    }
}

async fn screen_text(control: &ControlClient, session_id: &str, block_id: &str) -> String {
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

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn keys_reach_the_program_and_resize_follows_the_owner() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // `cat` echoes what it is given, with no prompt and no shell startup.
    let created = server.rex(&["new", "input", "--json", "--", "cat"]);
    let created: Value = serde_json::from_str(&created).expect("parsing session.create");
    let block_id = created["initial_windows"][0]["block_ids"][0]
        .as_str()
        .expect("the new block")
        .to_owned();

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let transport = UnixTransport::new(&server.endpoint).expect("the endpoint");
        let connection = ControlConnection::open(
            &transport,
            ClientInfo::app("chicxulub-input", env!("CARGO_PKG_VERSION")),
            None,
        )
        .await
        .expect("control connection");
        let (control, _events) = connection.spawn();

        let bootstrap = control
            .call("session.bootstrap", json!({ "event_scope": "session" }))
            .await
            .expect("session.bootstrap")
            .payload;
        let session_id = bootstrap["selected_session"]["session"]["session_id"]
            .as_str()
            .expect("the selected session")
            .to_owned();

        // Size and colours follow the block's owner, so take it first.
        control
            .call(
                "session.own_block",
                json!({
                    "session_id": session_id,
                    "block_ids": [block_id],
                    "mode": "take",
                }),
            )
            .await
            .expect("session.own_block");

        // Type "hi" and press Enter, exactly as the UI would.
        type_key(&control, &session_id, &block_id, Code::KeyH, Key::Character("h".into()), Some("h")).await;
        type_key(&control, &session_id, &block_id, Code::KeyI, Key::Character("i".into()), Some("i")).await;
        type_key(&control, &session_id, &block_id, Code::Enter, Key::Named(Named::Enter), None).await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let text = screen_text(&control, &session_id, &block_id).await;
            // The tty echoes the typed line and `cat` prints it back, so "hi"
            // should appear on a line of its own at least once.
            if text.lines().filter(|line| line.trim_end() == "hi").count() >= 1 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the typed keys never reached the program:\n{text}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Resize as the owner, and check the server agrees.
        control
            .call_block(
                "com.superlogical.terminal.resize",
                &session_id,
                &block_id,
                json!({
                    "columns": 100,
                    "rows": 30,
                    "cell_width_px": 8,
                    "cell_height_px": 18,
                }),
            )
            .await
            .expect("terminal.resize");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let size = control
                .call_block(
                    "com.superlogical.terminal.size",
                    &session_id,
                    &block_id,
                    json!({}),
                )
                .await
                .expect("terminal.size")
                .payload;
            if size["columns"] == json!(100) && size["rows"] == json!(30) {
                println!("resized to {}x{}", size["columns"], size["rows"]);
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the server never took the new size: {size}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}
