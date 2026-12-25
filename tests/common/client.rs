//! A client with no window: the real backend, and everything the UI would hold
//! folded from the events it sends.

#![allow(dead_code)]

use chicxulub::backend::{self, Command, Event, Shared};
use chicxulub::blockinfo::BlockInfo;
use chicxulub::creators::Creators;
use chicxulub::keymap::{self, KeyAction, Keymap};
use chicxulub::session::SessionView;
use iced::futures::StreamExt;
use iced::futures::channel::mpsc;
use iced::keyboard::key::{Code, Named, Physical};
use iced::keyboard::{Key, Modifiers};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

pub struct Harness {
    pub events: mpsc::Receiver<Event>,
    pub commands: Option<tokio::sync::mpsc::UnboundedSender<Command>>,
    pub keymap: Option<Arc<Keymap>>,
    pub creators: Arc<Creators>,
    /// Everything the server refused, as the person would be told it.
    pub refused: Vec<String>,
    /// The last answer to a drag.
    pub lifted: Option<Vec<chicxulub::carry::Thing>>,
    pub view: Option<Arc<SessionView>>,
    pub grids: HashMap<String, Arc<Shared>>,
    pub info: HashMap<String, Arc<BlockInfo>>,
    pub revision: u32,
}

impl Harness {
    pub fn start(endpoint: &str) -> Self {
        let (output, events) = mpsc::channel::<Event>(256);
        let endpoint = endpoint.to_owned();
        tokio::spawn(async move { backend::run(endpoint, None, output).await });
        Self {
            events,
            commands: None,
            keymap: None,
            creators: Arc::default(),
            refused: Vec::new(),
            lifted: None,
            view: None,
            grids: HashMap::new(),
            info: HashMap::new(),
            revision: 0,
        }
    }

    pub async fn wait_until(&mut self, what: &str, mut ok: impl FnMut(&Harness) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !ok(self) {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for {what}: {}", self.text());
            // Short, because a grid says it changed once until it is drawn, and
            // nothing draws these.
            let step = remaining.min(Duration::from_millis(100));
            match tokio::time::timeout(step, self.events.next()).await {
                Ok(Some(Event::Ready { commands })) => self.commands = Some(commands),
                Ok(Some(Event::Keymap(keymap))) => self.keymap = Some(keymap),
                Ok(Some(Event::Creators(creators))) => self.creators = creators,
                Ok(Some(Event::Refused { what, why })) => self.refused.push(format!("{what}: {why}")),
                Ok(Some(Event::Lifted { things, .. })) => self.lifted = Some(things),
                Ok(Some(Event::View(view))) => self.view = Some(view),
                Ok(Some(Event::Server { revision })) => self.revision = revision,
                Ok(Some(Event::Block { block_id, shared })) => {
                    self.grids.insert(block_id, shared);
                }
                Ok(Some(Event::BlockGone { block_id })) => {
                    self.grids.remove(&block_id);
                }
                Ok(Some(Event::Info { block_id, info })) => {
                    self.info.insert(block_id, info);
                }
                Ok(Some(Event::Failed(error))) => panic!("failed waiting for {what}: {error}"),
                Ok(Some(_)) | Err(_) => {}
                Ok(None) => panic!("the backend stopped while waiting for {what}"),
            }
        }
    }

    /// Every drawn grid's text.
    pub fn text(&self) -> String {
        self.grids
            .values()
            .map(|shared| {
                let screen = shared.terminal.lock().expect("the grid").screen();
                (0..screen.rows).map(|row| screen.row_text(row)).collect::<Vec<_>>().join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n--\n")
    }

    pub fn send(&self, command: Command) {
        self.commands.as_ref().expect("the command sender").send(command).expect("sending");
    }

    pub fn focused_block(&self) -> Option<&chicxulub::session::BlockInfo> {
        let window = self.view.as_ref()?.active_window()?;
        window.block(window.focused_block_id.as_deref()?)
    }

    pub fn press(&self, code: Code, key: Key, text: Option<&str>) {
        let event = keymap::key_event(
            Physical::Code(code),
            &key,
            Modifiers::empty(),
            text,
            KeyAction::Press,
        );
        self.send(Command::Key { event, prefix: Vec::new() });
    }

    pub fn answer(&self, letter: &str, code: Code) {
        self.press(code, Key::Character(letter.into()), Some(letter));
        self.press(Code::Enter, Key::Named(Named::Enter), None);
    }
}

pub fn run(test: impl Future<Output = ()>) {
    tokio::runtime::Runtime::new().expect("a tokio runtime").block_on(test);
}
