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

/// Ctrl combinations must reach the program as their control byte.
///
/// iced takes its `text` from winit's `text_with_all_modifiers()`, so Ctrl+F
/// arrives carrying `U+0006`. Passing that on as typed text made the server
/// encode "ctrl + U+0006" as `CSI 6;5u`, which a shell ignores — so Ctrl+F,
/// Ctrl+B and Ctrl+P appeared to do nothing.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn ctrl_keys_arrive_as_control_bytes() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // `cat -v` prints control characters as ^X, so what the program received
    // is visible on screen.
    let created = server.rex(&["new", "ctrl", "--json", "--", "cat", "-v"]);
    let created: Value = serde_json::from_str(&created).expect("session.create");
    let session_id = created["session_id"].as_str().expect("session_id").to_owned();
    let block_id = created["initial_windows"][0]["block_ids"][0]
        .as_str()
        .expect("the block")
        .to_owned();

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let transport = UnixTransport::new(&server.endpoint).expect("the endpoint");
        let connection = ControlConnection::open(
            &transport,
            ClientInfo::app("chicxulub-ctrl", env!("CARGO_PKG_VERSION")),
            None,
        )
        .await
        .expect("control connection");
        let (control, _events) = connection.spawn();
        control
            .call("session.attach", json!({ "session_id": session_id }))
            .await
            .expect("session.attach");

        // Exactly what iced reports for each combination.
        for (code, letter, raw) in [
            (Code::KeyF, "f", "\u{6}"),
            (Code::KeyB, "b", "\u{2}"),
            (Code::KeyP, "p", "\u{10}"),
        ] {
            let event = key_event(
                Physical::Code(code),
                &Key::Character(letter.into()),
                Modifiers::CTRL,
                Some(raw),
                KeyAction::Press,
            );
            assert_eq!(event.text, "", "a ctrl combination types no text");
            control
                .call(
                    "client.key",
                    json!({
                        "session_id": session_id,
                        "block_id": block_id,
                        "key": event,
                    }),
                )
                .await
                .expect("client.key");
        }

        // Enter, so `cat` flushes the line it has read.
        type_key(
            &control,
            &session_id,
            &block_id,
            Code::Enter,
            Key::Named(Named::Enter),
            Some("\r"),
        )
        .await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let text = screen_text(&control, &session_id, &block_id).await;
            if text.contains("^F^B^P") {
                assert!(
                    !text.contains("[6;5u"),
                    "the keys should not arrive as CSI u sequences:\n{text}"
                );
                println!("ctrl+f, ctrl+b and ctrl+p arrived as 0x06, 0x02 and 0x10");
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the control bytes never reached the program:\n{text}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

/// The wheel over a program that asked for mouse reporting.
///
/// Scrollback is the client's own business, but a program holding the
/// alternate screen has none to show, so the wheel goes to it instead — as a
/// `wheel` block event, which the server turns into whatever the program
/// asked for. `block.event` ignores a field it doesn't know, so a payload
/// written by hand fails silently; this is what says the one we send is read.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_wheel_reaches_a_program_that_asked_for_the_mouse() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };

    // `cat -v` shows what arrives as printable text. The program turns on the
    // alternate screen, SGR mouse reporting, and wheel events, the way an
    // editor or a pager would.
    let created = server.rex(&[
        "new",
        "wheel",
        "--json",
        "--",
        "sh",
        "-c",
        "printf '\\033[?1049h\\033[?1000h\\033[?1006h'; exec cat -v",
    ]);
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
            ClientInfo::app("chicxulub-wheel", env!("CARGO_PKG_VERSION")),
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

        // Wait for the program to turn mouse reporting on, or the wheel has
        // nowhere to go.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let modes = control
                .call_block(
                    "com.superlogical.terminal.modes",
                    &session_id,
                    &block_id,
                    json!({}),
                )
                .await
                .expect("terminal.modes")
                .payload;
            let on = modes["modes"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|mode| mode["number"] == json!(1000) && mode["set"] == json!(true));
            if on {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the program never turned mouse reporting on: {modes}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // One notch back, in lines, exactly as the UI sends it.
        let wheel = chicxulub::proto::ClientBlockEvent::Wheel(chicxulub::proto::Wheel {
            delta_x: 0.0,
            delta_y: -1.0,
            delta_mode: chicxulub::proto::DeltaMode::Line,
            x: Some(4),
            y: Some(2),
        });
        control
            .call(
                "block.event",
                json!({
                    "session_id": session_id,
                    "block_id": block_id,
                    "event": wheel,
                }),
            )
            .await
            .expect("block.event wheel");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let text = screen_text(&control, &session_id, &block_id).await;
            // SGR mouse: ESC [ < 64 ; col ; row M for a wheel turn up, at the
            // cell it was sent with, counted from 1. `cat
            // -v` prints the escape as `^[`.
            if text.contains("^[[<64;5;3M") {
                println!("the wheel arrived as an SGR mouse report: {}", text.trim());
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the wheel never reached the program:\n{text}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // A press and its release, as the grid sends them for an editor that
        // asked for the mouse. A typo in a field would be ignored, not
        // refused, so only the program's screen can say these are read.
        use chicxulub::proto::{Buttons, Mouse, MouseAction, MouseButton};
        let left = Buttons { left: true, ..Buttons::default() };
        for mouse in [
            Mouse { action: MouseAction::Press, button: Some(MouseButton::Left), buttons: left, x: 6, y: 3 },
            Mouse {
                action: MouseAction::Release,
                button: Some(MouseButton::Left),
                buttons: Buttons::default(),
                x: 6,
                y: 3,
            },
        ] {
            control
                .call(
                    "block.event",
                    json!({
                        "session_id": session_id,
                        "block_id": block_id,
                        "event": chicxulub::proto::ClientBlockEvent::Mouse(mouse),
                    }),
                )
                .await
                .expect("block.event mouse");
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let text = screen_text(&control, &session_id, &block_id).await;
            // SGR: button 0 at column 7, row 4; `M` for the press and `m` for
            // the release.
            if text.contains("^[[<0;7;4M^[[<0;7;4m") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the press and release never reached the program:\n{text}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}
