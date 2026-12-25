//! Things dragged onto a pane: from the desktop, or out of another pane.
//!
//! The server has no part in a drag until it ends. A block says in the view
//! what can be dropped on it, its `drag` method says what is under a cell, and
//! its `drop` method takes what lands. Moving things about in between is this
//! client's.

use crate::paths::Item;
use iced::Point;
use serde::Deserialize;
use serde_json::{Value, json};

/// One dragged thing, as `drag` gives it and `drop` takes it.
///
/// `drag` may also give a `ref` to read the thing's content from. It is never
/// passed on to the block that is dropped on, so it isn't read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Thing {
    /// `file`, `directory` or `data`. Anything else counts as `data`.
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    /// Where it is, on the machine that holds it.
    #[serde(default)]
    pub path: Option<String>,
    /// Small content, in base64.
    #[serde(default)]
    pub data: Option<String>,
}

impl From<Item> for Thing {
    fn from(item: Item) -> Self {
        let size = std::fs::metadata(&item.path).ok().filter(|_| !item.directory).map(|file| file.len());
        Self {
            kind: if item.directory { "directory" } else { "file" }.to_owned(),
            name: item.name(),
            mime: None,
            size,
            path: Some(item.path.to_string_lossy().into_owned()),
            data: None,
        }
    }
}

impl Thing {
    /// The thing for `drop`. The path goes along only to a block on the
    /// machine that holds the thing: on another it names something else.
    pub fn to_drop(&self, same_machine: bool) -> Value {
        let mut value = json!({ "kind": self.kind, "name": self.name });
        let path = self.path.as_ref().filter(|_| same_machine);
        for (key, field) in [("mime", &self.mime), ("data", &self.data)] {
            if let Some(field) = field {
                value[key] = json!(field);
            }
        }
        if let Some(path) = path {
            value["path"] = json!(path);
        }
        if let Some(size) = self.size {
            value["size"] = json!(size);
        }
        value
    }
}

/// Whether a block whose `drop` field is `takes` takes any of the things. An
/// entry with a slash is a media type, and one without is a kind of thing.
pub fn accepts(takes: &[String], things: &[Thing]) -> bool {
    things.iter().any(|thing| {
        let kind = match thing.kind.as_str() {
            kind @ ("file" | "directory") => kind,
            _ => "data",
        };
        takes.iter().any(|entry| entry == kind || (entry.contains('/') && thing.mime.as_ref() == Some(entry)))
    })
}

/// A drag that is under way.
#[derive(Debug, Clone, PartialEq)]
pub struct Carry {
    /// The pane it started in. `None` for one from the desktop.
    pub from: Option<String>,
    /// What is being dragged. Empty while the pane it started in hasn't said,
    /// and for a drag from the desktop, which only says once it is dropped.
    pub things: Vec<Thing>,
    /// Where the pointer is, in the window.
    pub at: Point,
    /// The button came up before the pane had said what is being dragged.
    pub released: bool,
}

impl Carry {
    /// Whether a block with this `drop` field would take what is dragged. From
    /// the desktop, only files and folders are listened for.
    pub fn suits(&self, takes: &[String]) -> bool {
        match self.from {
            None => takes.iter().any(|entry| entry == "file" || entry == "directory"),
            Some(_) => accepts(takes, &self.things),
        }
    }

    /// What to call it, beside the pointer. `None` until that is known.
    pub fn label(&self) -> Option<String> {
        match self.things.as_slice() {
            [] => None,
            [only] if only.name.is_empty() => Some(only.kind.clone()),
            [only] => Some(only.name.clone()),
            more => Some(format!("{} items", more.len())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thing(value: Value) -> Thing {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_block_takes_the_kinds_and_media_types_it_lists() {
        let takes = |list: &[&str], value| {
            let list: Vec<String> = list.iter().map(|entry| entry.to_string()).collect();
            accepts(&list, &[thing(value)])
        };
        let file = json!({"kind": "file", "name": "a.txt"});
        let text = json!({"kind": "data", "mime": "text/plain"});
        assert!(takes(&["file"], file.clone()));
        assert!(!takes(&["directory", "text/plain", "new"], file.clone()));
        assert!(!takes(&[], file));
        assert!(takes(&["file", "text/plain"], text.clone()));
        assert!(!takes(&["file", "image/png"], text));
        assert!(takes(&["data"], json!({"kind": "something new"})));
    }

    #[test]
    fn a_path_goes_only_to_the_machine_it_is_on_and_a_ref_never_goes_along() {
        let given = json!({"kind": "file", "name": "a", "size": 3, "path": "/a", "ref": "drag:1"});
        let thing = thing(given);
        assert_eq!(thing.to_drop(true), json!({"kind": "file", "name": "a", "size": 3, "path": "/a"}));
        assert_eq!(thing.to_drop(false), json!({"kind": "file", "name": "a", "size": 3}));
    }
}
