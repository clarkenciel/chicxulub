//! What the server can make blocks of, from `block_creator.list`.
//!
//! The list changes while the server runs: a plugin is added to the
//! configuration file, crashes, or comes back. `block_creators_changed`
//! carries a `generation` that says whether the copy held is still the latest.

use crate::session::{Availability, null_as_empty, renderer_of};
use serde::Deserialize;
use serde_json::{Value, json};

/// The flavor of an ordinary shell, which is what a split or a new tab makes.
pub const SHELL_FLAVOR: &str = "com.superlogical.terminal.shell";

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Creators {
    /// Left out when it is zero.
    #[serde(default)]
    pub generation: u64,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub creators: Vec<Creator>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Creator {
    pub name: String,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub flavors: Vec<Flavor>,
    /// The block plugin that offers it. `None` for one built into Rex.
    #[serde(default)]
    pub plugin: Option<String>,
    /// Why it can't make blocks right now. `None` while it can.
    #[serde(default)]
    pub availability: Option<Availability>,
}

/// A kind of block.
#[derive(Debug, Clone, Deserialize)]
pub struct Flavor {
    /// The full name, such as `com.superlogical.fs.browser`.
    pub flavor: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    /// A JSON Schema, which can be plain `true` for a plugin's.
    #[serde(default)]
    pub options_schema: Option<Value>,
    #[serde(default, deserialize_with = "null_as_empty")]
    pub ui: Vec<String>,
}

impl Flavor {
    /// What to call it: its title, or the last part of its name.
    pub fn title(&self) -> &str {
        if self.title.is_empty() {
            self.flavor.rsplit('.').next().unwrap_or_default()
        } else {
            &self.title
        }
    }

    /// Whether it can be made without asking the person for anything.
    fn needs_nothing(&self) -> bool {
        self.options_schema
            .as_ref()
            .and_then(|schema| schema.get("required"))
            .and_then(Value::as_array)
            .is_none_or(Vec::is_empty)
    }

    /// The options for one opened beside a pane that is in `directory`: the
    /// flavor's own option for where to start, when it has one.
    pub fn options_in(&self, directory: &str) -> Option<Value> {
        let options = self.options_schema.as_ref()?.get("properties")?;
        let name = ["cwd", "working_dir"].into_iter().find(|name| options.get(name).is_some())?;
        Some(json!({ name: directory }))
    }
}

impl Creators {
    pub fn flavor(&self, name: &str) -> Option<&Flavor> {
        self.creators.iter().flat_map(|creator| &creator.flavors).find(|flavor| flavor.flavor == name)
    }

    /// The flavors to offer in a list of blocks to make: those this client can
    /// draw, that need no options, from creators that are up. The shell is
    /// left out, since every split and new tab already makes one.
    pub fn offered(&self) -> impl Iterator<Item = (&Creator, &Flavor)> {
        self.creators
            .iter()
            .filter(|creator| creator.availability.is_none())
            .flat_map(|creator| creator.flavors.iter().map(move |flavor| (creator, flavor)))
            .filter(|(_, flavor)| {
                renderer_of(&flavor.ui).is_some()
                    && flavor.needs_nothing()
                    && flavor.flavor != SHELL_FLAVOR
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn creators(value: Value) -> Creators {
        serde_json::from_value(value).expect("a list of creators")
    }

    fn offered(creators: &Creators) -> Vec<&str> {
        creators.offered().map(|(_, flavor)| flavor.flavor.as_str()).collect()
    }

    #[test]
    fn only_what_can_be_made_and_drawn_now_is_offered() {
        let list = creators(json!({
            "generation": 3,
            "creators": [
                { "name": "com.superlogical.terminal", "flavors": [
                    { "flavor": SHELL_FLAVOR, "ui": ["terminal"] },
                ] },
                { "name": "com.superlogical.fs", "flavors": [
                    { "flavor": "com.superlogical.fs.browser", "ui": ["terminal"], "options_schema": {
                        "type": "object", "properties": { "working_dir": {} },
                    } },
                    { "flavor": "com.superlogical.fs.fs" },
                ] },
                { "name": "com.example", "plugin": "demo", "flavors": [
                    { "flavor": "com.example.note", "ui": ["hologram", "terminal"], "options_schema": true },
                    { "flavor": "com.example.map", "ui": ["hologram"], "options_schema": true },
                    { "flavor": "com.example.query", "ui": ["terminal"], "options_schema": {
                        "required": ["url"],
                    } },
                ] },
                { "name": "com.crashed", "availability": { "state": "unavailable", "reason": "plugin_crashed" },
                  "flavors": [{ "flavor": "com.crashed.note", "ui": ["terminal"] }] },
                { "name": "com.empty", "flavors": null },
            ],
        }));
        assert_eq!(list.generation, 3);
        assert_eq!(offered(&list), ["com.superlogical.fs.browser", "com.example.note"]);
    }

    #[test]
    fn a_flavor_starts_where_the_pane_beside_it_is_if_it_has_an_option_for_it() {
        let flavor = |schema: Value| Flavor {
            flavor: "com.example.note".to_owned(),
            title: String::new(),
            description: String::new(),
            options_schema: Some(schema),
            ui: Vec::new(),
        };
        let browser = flavor(json!({ "properties": { "working_dir": { "type": "string" } } }));
        assert_eq!(browser.options_in("/tmp"), Some(json!({ "working_dir": "/tmp" })));
        assert_eq!(flavor(json!(true)).options_in("/tmp"), None);
        assert_eq!(flavor(json!({ "properties": { "path": {} } })).options_in("/tmp"), None);
        assert_eq!(browser.title(), "note", "with no title of its own");
    }

    #[test]
    fn a_server_that_sends_little_is_read() {
        assert_eq!(creators(json!({ "creators": null })).generation, 0);
    }
}
