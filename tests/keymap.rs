//! What each key does, against a real server's keymap, and the questions a
//! Lua action can ask through it.
//!
//! ```sh
//! cargo test --test keymap -- --ignored --nocapture
//! ```

#[path = "common/mod.rs"]
mod server;

use chicxulub::actions::{Action, Direction};
use chicxulub::backend::{self, Command, Event};
use chicxulub::keymap::{Dispatch, Dispatcher, Keymap, Pressed};
use chicxulub::prompt::{Answer, Kind, Prompt};
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use iced::keyboard::key::{Code, Physical};
use iced::keyboard::{Key, Modifiers};
use server::TestServer;
use std::sync::Arc;
use std::time::Duration;

/// A configuration file that binds a key to an action, a key to a Lua
/// function, and a key sequence; the action asks a question and answers with
/// what it was told.
const INIT_LUA: &str = r#"
rex.action{
  name  = "ask_name",
  title = "Ask a Name",
  run   = function(ctx, args)
    local name = rex.ui.input{ title = "Your name", confirm = "Greet" }
    if name == nil then return "cancelled" end
    return "hello " .. name
  end,
}
rex.action{
  name  = "pick_one",
  title = "Pick One",
  run   = function(ctx, args)
    local which = rex.ui.pick{
      title = "Which one",
      items = { { id = "first", title = "The first" }, "second" },
    }
    if which == nil then return "cancelled" end
    return "picked " .. which
  end,
}
rex.bind("ctrl+shift+g", "ask_name")
rex.bind("ctrl+shift+n", function(ctx, ev) return true end)
rex.bind("ctrl+b>s", "ask_name")
"#;

struct Harness {
    events: mpsc::Receiver<Event>,
    commands: Option<tokio::sync::mpsc::UnboundedSender<Command>>,
    keymap: Option<Arc<Keymap>>,
    prompts: Vec<Arc<Prompt>>,
    ended: Vec<String>,
    /// How many panes the active window has, from the last view.
    panes: usize,
    failed: Option<String>,
}

impl Harness {
    fn start(endpoint: &str) -> Self {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = endpoint.to_owned();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        Self {
            events,
            commands: None,
            keymap: None,
            prompts: Vec::new(),
            ended: Vec::new(),
            panes: 0,
            failed: None,
        }
    }

    async fn step(&mut self, what: &str, remaining: Duration) {
        match tokio::time::timeout(remaining, self.events.next()).await {
            Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
            Ok(Some(Event::Keymap(keymap))) => self.keymap = Some(keymap),
            Ok(Some(Event::Prompt(prompt))) => self.prompts.push(prompt),
            Ok(Some(Event::PromptEnded { call_id })) => self.ended.push(call_id),
            Ok(Some(Event::View(view))) => {
                self.panes = view.active_window().map(|window| window.panes().len()).unwrap_or(0);
            }
            Ok(Some(Event::Failed(error))) => self.failed = Some(error),
            Ok(Some(_)) => {}
            Ok(None) => panic!("the backend stopped while waiting for {what}"),
            Err(_) => {}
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

    fn send(&self, command: Command) {
        self.commands
            .as_ref()
            .expect("the backend's command sender")
            .send(command)
            .expect("sending a command");
    }
}

fn letter(ch: char, mods: Modifiers) -> Pressed {
    let code = match ch {
        'b' => Code::KeyB,
        'd' => Code::KeyD,
        'g' => Code::KeyG,
        'n' => Code::KeyN,
        'p' => Code::KeyP,
        's' => Code::KeyS,
        'w' => Code::KeyW,
        other => panic!("no code for {other}"),
    };
    Pressed::new(
        Physical::Code(code),
        &Key::Character(ch.to_string().into()),
        mods,
    )
}

/// The resolved keymap is the server's, built from what this client declares,
/// the configuration file, and nothing else here. Every layer has to survive
/// the round trip, and this client's own matcher has to recognise what comes
/// back.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_keymap_comes_back_resolved_and_this_client_can_match_it() {
    let Some(server) = TestServer::with_config(INIT_LUA) else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "keys", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the keymap", |client| client.keymap.is_some()).await;
        let keymap = client.keymap.clone().expect("a keymap");

        // The server reads the configuration file from XDG_CONFIG_HOME, which
        // the harness points at a directory of its own.
        assert!(keymap.config.exists, "the server should have read init.lua");
        assert!(
            keymap.config.path.contains("init.lua"),
            "it should say where: {}",
            keymap.config.path
        );
        let errors: Vec<&str> = keymap
            .diagnostics
            .iter()
            .filter(|problem| problem.severity == "error")
            .map(|problem| problem.message.as_str())
            .collect();
        assert!(errors.is_empty(), "the keymap has errors: {errors:?}");

        // Nothing in the keymap should be a binding to an action no client
        // has: every key this client ships with names one it performs.
        let unknown: Vec<&str> = keymap
            .diagnostics
            .iter()
            .filter(|problem| problem.message.contains("unknown"))
            .map(|problem| problem.message.as_str())
            .collect();
        assert!(unknown.is_empty(), "the server didn't recognise: {unknown:?}");

        let mut keys = Dispatcher::default();
        keys.set_keymap(Arc::clone(&keymap));

        // One of this client's own defaults, resolved by the server and
        // matched back by the client's own matcher. The primary layer is on
        // Super, which the server spells `cmd`, so this is also the proof
        // that the spelling round-trips: a key the server couldn't read comes
        // back as written and would match nothing.
        assert_eq!(
            keys.dispatch(&letter('d', Modifiers::LOGO)),
            Dispatch::Perform(Action::Split(Direction::Right)),
            "super+d should split, through the server's own keymap"
        );
        assert_eq!(
            keys.dispatch(&letter('w', Modifiers::SHIFT | Modifiers::LOGO)),
            Dispatch::Perform(Action::ClosePane)
        );
        // And the fallback layer underneath it, for the actions whose Super
        // key a desktop takes.
        assert_eq!(
            keys.dispatch(&letter('p', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Perform(Action::TogglePalette),
            "the palette must be reachable without the Super key"
        );
        assert_eq!(
            keys.dispatch(&letter('p', Modifiers::SHIFT | Modifiers::LOGO)),
            Dispatch::Perform(Action::TogglePalette)
        );

        // Every key the server resolved is one this client can read: a
        // spelling it kept as written is a key that would silently never
        // fire. Only this client's own layers are checked — the
        // configuration file's keys are the file's business.
        for binding in &keymap.bindings {
            let ours = binding.source.as_deref().is_some_and(|source| {
                source == "super" || source == "fallback"
            });
            if !ours {
                continue;
            }
            for key in &binding.keys {
                assert_ne!(
                    chicxulub::keymap::KeySpec::parse(key).key,
                    chicxulub::keymap::KeyRef::Unreadable,
                    "the server kept {key} as written, so it never fires"
                );
            }
        }

        // The server's own actions come back with the reply, which is what
        // the command palette lists beside this client's.
        let palette = chicxulub::palette::entries(&keymap, None);
        assert!(
            palette.iter().any(|entry| entry.name == "ask_name"),
            "a configuration file action belongs in the palette"
        );
        let split = palette
            .iter()
            .find(|entry| entry.name == "pane.split.right")
            .expect("our own action");
        assert!(
            split.keys.iter().any(|keys| keys == "Super+D"),
            "the palette should show the key that runs it: {:?}",
            split.keys
        );

        // The configuration file's own binding, which is the server's to run.
        assert_eq!(
            keys.dispatch(&letter('g', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Server { action: "ask_name".into(), args: None },
            "a key bound in init.lua should go back to the server by name"
        );

        // A key bound to a Lua *function* has no name, and the server reports
        // it as `client.key.forward`: the way to perform it is to send the key.
        assert_eq!(
            keys.dispatch(&letter('n', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Send { prefix: Vec::new() }
        );

        // And a sequence: `ctrl+b>s` in the file comes back as two keys, and
        // nothing happens until the second one.
        assert_eq!(keys.dispatch(&letter('b', Modifiers::CTRL)), Dispatch::Pending);
        assert_eq!(
            keys.dispatch(&letter('s', Modifiers::empty())),
            Dispatch::Server { action: "ask_name".into(), args: None }
        );
        println!("the keymap round-trips, and every layer of it matched");
    });
}

/// A Lua action can stop partway and ask the person a question. The server
/// sends it to every app that can show one, and the first answer wins.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_lua_action_can_ask_a_question_and_hear_the_answer() {
    let Some(server) = TestServer::with_config(INIT_LUA) else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "prompts", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the keymap", |client| client.keymap.is_some()).await;

        for (action, answer, expected) in [
            ("ask_name", Answer::Text("world".into()), "hello world"),
            ("pick_one", Answer::Ids(vec!["second".into()]), "picked second"),
            ("ask_name", Answer::Cancelled, "cancelled"),
        ] {
            // Running the action waits for the answer, so it goes on another
            // thread while this one shows the question.
            let running = {
                let mut command = server.command();
                command.args([
                    "api",
                    "call",
                    "client.action",
                    &format!(r#"{{"action":"{action}"}}"#),
                ]);
                tokio::task::spawn_blocking(move || command.output().expect("rex"))
            };

            let before = client.prompts.len();
            client
                .wait_until("the question", |client| client.prompts.len() > before)
                .await;
            let prompt = client.prompts.last().expect("a prompt").clone();
            assert_eq!(prompt.action, action, "the prompt should name its action");
            assert!(prompt.timeout_ms > 0, "it should carry a timeout");
            match action {
                "ask_name" => {
                    assert_eq!(prompt.kind, Kind::Input);
                    assert_eq!(prompt.title, "Your name");
                    assert_eq!(prompt.confirm_label(), "Greet");
                }
                _ => {
                    assert_eq!(prompt.kind, Kind::Pick);
                    // A plain string item is one whose id and title are both
                    // that string.
                    assert_eq!(prompt.items.len(), 2);
                    assert_eq!(prompt.items[0].label(), "The first");
                    assert_eq!(prompt.items[1].label(), "second");
                }
            }

            client.send(Command::Reply {
                call_id: prompt.call_id.clone(),
                result: answer.result(),
            });

            let output = running.await.expect("the action");
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "the action failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                stdout.contains(expected),
                "the action should have carried on with the answer: wanted \
                 {expected:?} in {stdout:?}"
            );
            println!("{action}: answered, and the action went on with it");
        }
    });
}

/// The actions this client declares can be run from outside it.
///
/// `client.keymap` tells the server what this client performs, and
/// `client.perform` asks it to — which is what `rex -C <client> do <action>`
/// is. The design doc's "live client" test layer rests on this: an action the
/// client declares is how a test drives the real app.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn another_client_can_ask_this_one_to_perform_an_action() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.rex(&["new", "perform", "--", "cat"]);

    let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
    runtime.block_on(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the keymap", |client| client.keymap.is_some()).await;

        // The server knows what this client can do, because the keymap
        // request said so.
        let listed = server.rex(&["client", "ls", "--json"]);
        let listed: serde_json::Value = serde_json::from_str(&listed).expect("client ls");
        let client_id = listed["clients"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|one| one["info"]["name"] == serde_json::json!("chicxulub"))
            .and_then(|one| one["client_id"].as_str())
            .expect("this client, as the server sees it")
            .to_owned();

        let inspected = server.rex(&[
            "api",
            "call",
            "client.inspect",
            &format!(r#"{{"client_id":"{client_id}"}}"#),
        ]);
        assert!(
            inspected.contains("pane.split.right"),
            "the server should know this client's actions: {inspected}"
        );

        // Splitting the pane from outside: the window should end up with two.
        let perform = {
            let mut command = server.command();
            command.args([
                "api",
                "call",
                "client.perform",
                &format!(
                    r#"{{"client_id":"{client_id}","action":"pane.split.right",
                         "origin":"cli"}}"#
                ),
            ]);
            tokio::task::spawn_blocking(move || command.output().expect("rex"))
        };
        // The client has to be running to answer, so keep reading its events
        // while the call waits.
        client
            .wait_until("the split", |client| {
                client.panes >= 2 || client.failed.is_some()
            })
            .await;
        let output = perform.await.expect("client.perform");
        assert!(
            output.status.success(),
            "the client should have performed it: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(client.failed, None, "the client reported a failure");
        println!("the pane split, asked for from the command line");

        // And an action it declared but can only run from the keyboard is
        // refused, rather than left to time out.
        let mut command = server.command();
        let refused = command
            .args([
                "api",
                "call",
                "client.perform",
                &format!(
                    r#"{{"client_id":"{client_id}","action":"client.scroll.top"}}"#
                ),
            ])
            .output()
            .expect("rex");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success(), "it should have been refused");
        assert!(
            stderr.contains("keyboard"),
            "and say why, rather than time out: {stderr}"
        );
        println!("and one that only the keyboard can run was refused, with a reason");
    });
}
