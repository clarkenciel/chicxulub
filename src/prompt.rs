//! Questions the server asks this client to put to the person using it.
//!
//! An action in the configuration file can stop partway, ask something with
//! `rex.ui.input` or `rex.ui.pick`, and carry on with the answer. The server
//! sends the question to every connected app that can show it, as a
//! `client_prompt_requested` event, and the first answer wins; the others get
//! `client_prompt_ended` and close theirs without answering.

use crate::proto::Event;
use serde::Deserialize;
use serde_json::{Value, json};

/// What a prompt asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A line of text.
    Input,
    /// A choice from a list.
    Pick,
    /// A kind this client has never heard of. The answer is `not_supported`,
    /// so the action hears why rather than waiting for its timeout.
    #[default]
    #[serde(other)]
    Unknown,
}

/// One choice of a `pick` prompt.
#[derive(Debug, Clone, Deserialize)]
pub struct Item {
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// A picture for the item, by name. A name this client doesn't draw is
    /// simply left out, as the reference says to.
    #[serde(default)]
    pub icon: String,
    #[serde(default)]
    pub detail: String,
    /// True when the item starts out chosen. Only with `multiple`.
    #[serde(default)]
    pub selected: bool,
}

impl Item {
    /// What to show for the item: its own title, or its id when it has none.
    pub fn label(&self) -> &str {
        if self.title.is_empty() { &self.id } else { &self.title }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Question {
    kind: Kind,
    #[serde(default)]
    title: String,
    #[serde(default)]
    placeholder: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    confirm: String,
    #[serde(default)]
    multiple: bool,
    #[serde(default)]
    allow_other: bool,
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    items: Vec<Item>,
}

#[derive(Debug, Clone, Deserialize)]
struct Requested {
    call_id: String,
    #[serde(default)]
    action: String,
    prompt: Question,
    #[serde(default)]
    timeout_ms: u64,
}

/// A question to put to the person using this client.
#[derive(Debug, Clone)]
pub struct Prompt {
    /// Send this back with the answer. A connection never reuses one.
    pub call_id: String,
    /// The action that asked, so the person can see what it is for.
    pub action: String,
    pub kind: Kind,
    pub title: String,
    pub placeholder: String,
    /// The text the field starts with, for the person to edit.
    pub value: String,
    /// The label of the control that submits, when the server chose one.
    pub confirm: String,
    pub multiple: bool,
    /// Whether typed text is an answer in its own right, beside the items.
    pub allow_other: bool,
    pub items: Vec<Item>,
    /// How long the server waits, in milliseconds from when it asked.
    pub timeout_ms: u64,
}

impl Prompt {
    /// Reads a `client_prompt_requested` event. `None` for any other event.
    pub fn from_event(event: &Event) -> Option<Self> {
        if event.name != "client_prompt_requested" {
            return None;
        }
        let requested: Requested =
            serde_json::from_value(event.payload.clone()?).ok()?;
        Some(Self {
            call_id: requested.call_id,
            action: requested.action,
            kind: requested.prompt.kind,
            title: requested.prompt.title,
            placeholder: requested.prompt.placeholder,
            value: requested.prompt.value,
            confirm: requested.prompt.confirm,
            multiple: requested.prompt.multiple,
            allow_other: requested.prompt.allow_other,
            items: requested.prompt.items,
            timeout_ms: requested.timeout_ms,
        })
    }

    /// The items of a `pick` that what has been typed leaves in the list:
    /// every word of it must appear somewhere in the item, as in the palette.
    pub fn visible(&self, typed: &str) -> Vec<&Item> {
        let typed = typed.to_lowercase();
        let words: Vec<&str> = typed.split_whitespace().collect();
        self.items
            .iter()
            .filter(|item| {
                let haystack = format!(
                    "{} {} {} {}",
                    item.label(),
                    item.subtitle,
                    item.id,
                    item.detail
                )
                .to_lowercase();
                words.iter().all(|word| haystack.contains(word))
            })
            .collect()
    }

    /// The label for the control that submits.
    pub fn confirm_label(&self) -> String {
        if !self.confirm.is_empty() {
            return self.confirm.clone();
        }
        match (self.kind, self.multiple) {
            (Kind::Pick, true) => "Choose".to_owned(),
            (Kind::Pick, false) => "Pick".to_owned(),
            _ => "Use".to_owned(),
        }
    }
}

/// What the person answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Typed text, from an `input` prompt or a `pick` that allows it.
    Text(String),
    /// The items chosen, in the order the prompt listed them.
    Ids(Vec<String>),
    /// They closed it without answering.
    Cancelled,
}

impl Answer {
    /// The `result` of the `client.reply` that ends the prompt.
    pub fn result(&self) -> Value {
        match self {
            Self::Text(text) => json!({ "text": text }),
            Self::Ids(ids) => json!({ "ids": ids }),
            Self::Cancelled => json!({ "cancelled": true }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(name: &str, payload: Value) -> Event {
        Event { name: name.to_owned(), payload: Some(payload) }
    }

    #[test]
    fn an_input_prompt_is_read() {
        let prompt = Prompt::from_event(&event(
            "client_prompt_requested",
            json!({
                "call_id": "7",
                "action": "new_branch",
                "prompt": {
                    "kind": "input",
                    "title": "New branch",
                    "placeholder": "feature/…",
                    "value": "feature/",
                    "confirm": "Create branch",
                },
                "timeout_ms": 300000,
            }),
        ))
        .expect("an input prompt");

        assert_eq!(prompt.call_id, "7");
        assert_eq!(prompt.kind, Kind::Input);
        assert_eq!(prompt.title, "New branch");
        assert_eq!(prompt.value, "feature/");
        assert_eq!(prompt.confirm_label(), "Create branch");
        assert_eq!(prompt.timeout_ms, 300000);
    }

    #[test]
    fn a_pick_prompt_keeps_its_items_in_order() {
        let prompt = Prompt::from_event(&event(
            "client_prompt_requested",
            json!({
                "call_id": "8",
                "prompt": {
                    "kind": "pick",
                    "title": "Stage files",
                    "multiple": true,
                    "items": [
                        {"id": "README.md", "detail": "??", "selected": true},
                        {"id": "docs/notes.md", "title": "notes.md", "subtitle": "docs"},
                    ],
                },
                "timeout_ms": 1000,
            }),
        ))
        .expect("a pick prompt");

        assert!(prompt.multiple);
        assert_eq!(prompt.items.len(), 2);
        // An item with no title shows its id, as `rex.ui.pick` documents.
        assert_eq!(prompt.items[0].label(), "README.md");
        assert!(prompt.items[0].selected);
        assert_eq!(prompt.items[1].label(), "notes.md");
        assert_eq!(prompt.confirm_label(), "Choose");
    }

    #[test]
    fn typing_narrows_a_pick_by_word() {
        let prompt = Prompt::from_event(&event(
            "client_prompt_requested",
            json!({"call_id": "1", "prompt": {"kind": "pick", "title": "Open", "items": [
                {"id": "/src/rex", "title": "rex-term", "subtitle": "~/src"},
                {"id": "/src/rex-server", "title": "rex-server", "subtitle": "~/src"},
                {"id": "/etc", "title": "etc"},
            ]}, "timeout_ms": 1}),
        ))
        .unwrap();
        assert_eq!(prompt.visible("").len(), 3);
        assert_eq!(prompt.visible("REX").len(), 2);
        assert_eq!(prompt.visible("rex serv").len(), 1);
        assert!(prompt.visible("nothing").is_empty());
    }

    #[test]
    fn a_kind_we_do_not_know_is_recognised_as_such() {
        let prompt = Prompt::from_event(&event(
            "client_prompt_requested",
            json!({"call_id": "9", "prompt": {"kind": "hologram", "title": "?"},
                   "timeout_ms": 1}),
        ))
        .expect("a prompt of an unknown kind");
        assert_eq!(prompt.kind, Kind::Unknown);
    }

    #[test]
    fn another_event_is_not_a_prompt() {
        assert!(Prompt::from_event(&event("client_prompt_ended", json!({}))).is_none());
        assert!(Prompt::from_event(&event("keymap_changed", json!({}))).is_none());
    }

    #[test]
    fn an_answer_is_written_the_way_client_reply_wants_it() {
        assert_eq!(Answer::Text("x".into()).result(), json!({"text": "x"}));
        assert_eq!(
            Answer::Ids(vec!["a".into(), "b".into()]).result(),
            json!({"ids": ["a", "b"]})
        );
        assert_eq!(Answer::Cancelled.result(), json!({"cancelled": true}));
    }
}
