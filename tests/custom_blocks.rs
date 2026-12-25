//! Blocks that aren't shells, against a real server and a Lua plugin.
//!
//! A plugin's block is drawn as a terminal, but it is not one of the shell's:
//! its methods have other full names, it can stop to ask for a value in its
//! own pane, and it goes away with its plugin and comes back with it.
//!
//! ```sh
//! cargo test --test custom_blocks -- --ignored --nocapture
//! ```

#[path = "common/client.rs"]
mod client;
#[path = "common/mod.rs"]
mod server;

use chicxulub::backend::{Command, Origin};
use chicxulub::keymap::{Dispatch, Dispatcher, Pressed};
use chicxulub::paths::Item;
use client::{Harness, run};
use iced::keyboard::key::{Code, Physical};
use iced::keyboard::{Key, Modifiers};
use server::TestServer;
use std::sync::Arc;
use std::time::Duration;

/// The plugin's module: a note with a name, and one action that asks for it.
const NOTE_LUA: &str = r#"
rex.block_type{
  name = "com.example.note",
  title = "Note",
  create = function(self)
    self.state.name = self.state.name or "untitled"
  end,
  methods = {
    rename = {
      title = "Rename Note",
      keys = "s",
      args = { name = "string?" },
      run = function(self, args)
        local name = (args or {}).name or self:input{ title = "New name" }
        if name then self.state.name = name end
        return { name = self.state.name }
      end,
    },
  },
  draw = function(self, frame)
    frame:print(1, 1, "Name: " .. self.state.name)
  end,
}
"#;

const WITH_PLUGIN: &str = r#"
rex.plugin{ name = "demo", module = "demo" }
rex.bind("ctrl+g", "com.example.rename")
"#;

fn plugin_server() -> TestServer {
    let Some(server) = TestServer::with_config("") else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    server.write_config("demo.lua", NOTE_LUA);
    server.write_config("init.lua", WITH_PLUGIN);
    server.reload();
    server.rex(&["new", "blocks", "--", "cat"]);
    server
}

fn open_note(server: &TestServer) -> String {
    // The plugin registers its block a moment after the reload returns.
    for _ in 0..50 {
        let made = server.command().args(["block", "new", "com.example.note"]).output().expect("rex");
        if made.status.success() {
            return String::from_utf8_lossy(&made.stdout).trim().to_owned();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the plugin's block never became available");
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_plugins_block_is_drawn_sized_and_named() {
    let server = plugin_server();
    let note = open_note(&server);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the note", |client| client.text().contains("Name: untitled")).await;
        assert!(client.revision >= chicxulub::proto::API_REVISION, "revision {}", client.revision);

        client.wait_until("its name", |client| client.info.contains_key(&note)).await;
        assert_eq!(client.info[&note].label(), "note");

        // `com.superlogical.terminal.resize` is refused by a block like this.
        client.send(Command::Resize {
            block_id: note.clone(),
            cols: 47,
            rows: 11,
            cell_width_px: 10,
            cell_height_px: 20,
        });
        let size = |server: &TestServer| server.rex(&["block", "call", "-b", &note, "size"]);
        for _ in 0..50 {
            if size(&server).contains("47") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let size = size(&server);
        assert!(size.contains("47") && size.contains("11"), "the note is {size}");
    });
}

/// The answer to the question comes through the same client that asked for the
/// action, so waiting for the action must hold nothing up.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn an_action_that_asks_for_a_value_can_be_answered() {
    let server = plugin_server();
    let note = open_note(&server);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the note", |client| client.text().contains("Name: untitled")).await;
        client.send(Command::FocusBlock(note.clone()));
        client
            .wait_until("focus", |client| {
                client.focused_block().is_some_and(|block| block.block_id == note)
            })
            .await;

        client.send(Command::ServerAction {
            action: "com.example.rename".into(),
            args: None,
            origin: Origin::Palette,
        });
        client.wait_until("the question", |client| client.text().contains("New name")).await;
        // The window can be resized while the question is up.
        client.send(Command::Resize {
            block_id: note.clone(),
            cols: 50,
            rows: 12,
            cell_width_px: 10,
            cell_height_px: 20,
        });
        client.answer("z", Code::KeyZ);
        client.wait_until("the answer", |client| client.text().contains("Name: z")).await;

        // And from the block's own key, which the server matches.
        client.press(Code::KeyS, Key::Character("s".into()), Some("s"));
        client.wait_until("the question again", |client| client.text().contains("New name")).await;
        client.answer("y", Code::KeyY);
        client.wait_until("the second answer", |client| client.text().contains("Name: y")).await;
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_blocks_binding_and_action_stay_with_its_kind_of_block() {
    let server = plugin_server();
    open_note(&server);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the keymap", |client| client.keymap.is_some()).await;
        let keymap = client.keymap.clone().expect("a keymap");
        let mut keys = Dispatcher::default();
        keys.set_keymap(Arc::clone(&keymap));
        let ctrl_g = Pressed::new(
            Physical::Code(Code::KeyG),
            &Key::Character("g".into()),
            Modifiers::CTRL,
        );
        // Sent either way, but as the program's key in one and the block's in
        // the other: never performed from here.
        for block_type in [None, Some("com.superlogical.terminal"), Some("com.example")] {
            keys.set_block_type(block_type);
            assert_eq!(keys.dispatch(&ctrl_g), Dispatch::Send { prefix: Vec::new() });
        }

        let listed = |focused| {
            chicxulub::palette::entries(&keymap, focused)
                .into_iter()
                .find(|entry| entry.name == "com.example.rename")
        };
        assert!(listed(Some("com.superlogical.terminal")).is_none());
        let rename = listed(Some("com.example")).expect("the note's action");
        assert!(rename.keys.iter().any(|key| key == "S"), "{:?}", rename.keys);
        assert!(rename.keys.iter().any(|key| key == "Ctrl+G"), "{:?}", rename.keys);
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_block_goes_with_its_plugin_and_comes_back() {
    let server = plugin_server();
    let note = open_note(&server);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the note", |client| client.text().contains("Name: untitled")).await;
        let down = |client: &Harness| {
            client.view.as_ref().is_some_and(|view| {
                view.windows
                    .iter()
                    .filter_map(|window| window.block(&note))
                    .any(|block| !block.is_ready())
            })
        };

        server.write_config("init.lua", "");
        server.reload();
        client.wait_until("the note to go", |client| down(client)).await;
        client.wait_until("its grid to go", |client| !client.grids.contains_key(&note)).await;

        server.write_config("init.lua", WITH_PLUGIN);
        server.reload();
        client.wait_until("the note to be back", |client| !down(client)).await;
        client.wait_until("its screen", |client| client.text().contains("Name: untitled")).await;
    });
}

/// A block paints its own background with the colours the client chose, and a
/// program can ask for them.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_block_hears_this_clients_colours() {
    let Some(server) = TestServer::start() else {
        panic!("no rex binary: set $REX_BIN or put rex on PATH");
    };
    let ask = "stty raw -echo; while :; do printf '\\033]11;?\\007'; \
               dd bs=1 count=23 2>/dev/null | tr -dc 'a-z0-9:/' ; sleep 0.3; printf '\\r\\n'; done";
    server.rex(&["new", "colours", "--", "sh", "-c", ask]);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        let [red, green, blue] = chicxulub::terminal::Palette::default().background;
        let wanted = format!("rgb:{red:02x}{red:02x}/{green:02x}{green:02x}/{blue:02x}{blue:02x}");
        client.wait_until("the background", |client| client.text().contains(&wanted)).await;
    });
}

/// The palette's list of blocks to make follows the plugins, and makes them
/// beside the focused pane.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn any_block_the_server_offers_can_be_made() {
    let server = plugin_server();
    run(async {
        let mut client = Harness::start(&server.endpoint);
        let offers = |client: &Harness, name: &str| {
            client.creators.offered().any(|(_, flavor)| flavor.flavor == name)
        };
        client.wait_until("the plugin's block", |client| offers(client, "com.example.note")).await;
        client.wait_until("a pane", |client| client.grids.len() == 1).await;
        client.send(Command::NewBlock("com.example.note".to_owned()));
        client.wait_until("the note", |client| client.text().contains("Name: untitled")).await;
        client
            .wait_until("its focus", |client| {
                client.focused_block().is_some_and(|block| !block.is_shell())
            })
            .await;

        // A file browser made beside a shell starts in the shell's directory.
        let folder = std::env::temp_dir().join(format!("chicxulub-browse-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("found it")).expect("a folder");
        let shell = client.view.as_ref().expect("a view").windows[0].layers[0].blocks.iter();
        let shell = shell.clone().find(|block| block.is_shell()).expect("the shell").block_id.clone();
        let cd = format!("cd '{}' && exec cat", folder.display());
        server.rex(&["window", "new", "--", "sh", "-c", &cd]);
        client
            .wait_until("the new tab", |client| {
                client.focused_block().is_some_and(|block| block.block_id != shell && block.is_shell())
            })
            .await;
        client.send(Command::NewBlock("com.superlogical.fs.browser".to_owned()));
        client.wait_until("the folder", |client| client.text().contains("found it")).await;
        let _ = std::fs::remove_dir_all(&folder);

        // The list follows the plugins, and one that has gone is refused.
        server.write_config("init.lua", "");
        server.reload();
        client.wait_until("the plugin to go", |client| !offers(client, "com.example.note")).await;
        assert!(client.refused.is_empty(), "{:?}", client.refused);
        client.send(Command::NewBlock("com.example.note".to_owned()));
        client.wait_until("the refusal", |client| !client.refused.is_empty()).await;
        assert!(client.refused[0].contains("wasn't opened: Block flavor not found"), "{:?}", client.refused);
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_file_opens_beside_a_pane_in_the_servers_choice_of_block_or_ones_own() {
    let server = plugin_server();
    let folder = std::env::temp_dir().join(format!("chicxulub-open-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let file = folder.join("notes.txt");
    std::fs::write(&file, "what the notes say\n").expect("a file");
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("a pane", |client| client.grids.len() == 1).await;
        let shell = client.grids.keys().next().expect("a pane").clone();
        let open = |path: std::path::PathBuf, with: Option<&str>| Command::OpenItem {
            item: Item { directory: path.is_dir(), path },
            beside: Some(shell.clone()),
            with: with.map(str::to_owned),
        };
        client.send(open(file.clone(), None));
        client.wait_until("the file", |client| client.text().contains("what the notes say")).await;
        client.send(open(folder.clone(), Some("com.superlogical.viewer.file")));
        client.wait_until("the folder", |client| client.grids.len() == 3).await;
        assert_eq!(client.refused, [] as [String; 0]);

        client.send(open(folder.join("gone.txt"), None));
        client.wait_until("the refusal", |client| client.refused.len() == 1).await;
        // One that opens nothing at all.
        client.send(open(file.clone(), Some("com.example.note")));
        client.wait_until("the refusal", |client| client.refused.len() == 2).await;
        assert!(client.refused[0].starts_with("gone.txt wasn't opened: "), "{:?}", client.refused);
        assert!(client.refused[1].contains("do not open items"), "{:?}", client.refused);
    });
    let _ = std::fs::remove_dir_all(&folder);
}

/// The file browser says what is on a row, and what it says can be dropped on
/// a terminal, which pastes its path, and on the viewer, which shows it.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_file_goes_from_the_browser_to_other_blocks() {
    let server = plugin_server();
    let folder = std::env::temp_dir().join(format!("chicxulub-carry-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("my notes.txt"), "what the notes say\n").expect("a file");
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("a pane", |client| client.grids.len() == 1).await;
        let options = format!(r#"{{"working_dir":"{}"}}"#, folder.display());
        server.rex(&["block", "new", "com.superlogical.fs.browser", &options]);
        client.wait_until("the browser", |client| client.text().contains("my notes.txt")).await;
        let block = |client: &Harness, flavor: &str| {
            let window = client.view.as_ref()?.active_window()?;
            let panes = window.panes();
            let mut blocks = panes.iter().filter_map(|pane| window.block(&pane.block_id));
            blocks.find(|block| block.flavor.as_deref() == Some(flavor)).cloned()
        };
        let browser = block(&client, "com.superlogical.fs.browser").expect("the browser");
        assert!(browser.drag, "{browser:?}");

        // The heading has nothing to drag, and the row under it has the file.
        client.send(Command::Lift { block_id: browser.block_id.clone(), at: (4, 0) });
        client.wait_until("an answer", |client| client.lifted.is_some()).await;
        assert_eq!(client.lifted.take().expect("an answer"), []);
        client.send(Command::Lift { block_id: browser.block_id.clone(), at: (4, 1) });
        client.wait_until("the file", |client| client.lifted.is_some()).await;
        let things = client.lifted.take().expect("the file");
        assert_eq!((things.len(), things[0].name.as_str()), (1, "my notes.txt"));

        let onto = |block: &chicxulub::session::BlockInfo, things: Vec<_>, from: Option<String>| Command::Drop {
            block_id: block.block_id.clone(),
            host: block.host_id.clone(),
            at: (0, 0),
            things,
            from,
        };
        let terminal = block(&client, "com.superlogical.terminal.shell").expect("the terminal");
        assert!(terminal.drop.iter().any(|kind| kind == "file"), "{terminal:?}");
        client.send(onto(&terminal, things.clone(), browser.host_id.clone()));
        client.wait_until("the path", |client| client.text().contains("notes.txt'") || client.text().contains("my\\ notes")).await;

        // From the desktop, the machine is the server's own.
        client.send(Command::NewBlock("com.superlogical.viewer.file".to_owned()));
        client.wait_until("the viewer", |client| block(client, "com.superlogical.viewer.file").is_some()).await;
        let viewer = block(&client, "com.superlogical.viewer.file").expect("the viewer");
        client.send(onto(&viewer, things.clone(), None));
        client.wait_until("the file", |client| client.text().contains("what the notes say")).await;
        assert_eq!(client.refused, [] as [String; 0]);

        // One whose content would have to be sent says so.
        client.send(onto(&viewer, things, Some("another machine".to_owned())));
        client.wait_until("the refusal", |client| client.refused.len() == 1).await;
        assert!(client.refused[0].starts_with("my notes.txt wasn't dropped: "), "{:?}", client.refused);
    });
    let _ = std::fs::remove_dir_all(&folder);
}
