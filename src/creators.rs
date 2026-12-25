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
    /// The types of item its blocks can open.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub open: Vec<Claim>,
}

/// Types of item that a flavor's blocks open.
#[derive(Debug, Clone, Deserialize)]
pub struct Claim {
    /// `text/csv`, `image/*` or `*/*`.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub types: Vec<String>,
}

impl Flavor {
    /// How closely the flavor claims a media type: 2 for the very type, 1 for
    /// all of its kind, 0 for everything, and `None` for not at all. An
    /// unknown type may be any, so every claim could cover it.
    fn claims(&self, mime: Option<&str>) -> Option<u8> {
        let types = self.open.iter().flat_map(|claim| &claim.types);
        let Some(mime) = mime else { return types.map(|_| 0).max() };
        let kind = mime.split('/').next().unwrap_or_default();
        types
            .filter_map(|claimed| match claimed.split_once('/')? {
                ("*", "*") => Some(0),
                (of, "*") => (of == kind).then_some(1),
                _ => (claimed == mime).then_some(2),
            })
            .max()
    }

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

    /// The flavors that say they can open an item of this type, the closest
    /// claim first. `None` is a type nobody knows yet.
    pub fn openers(&self, mime: Option<&str>) -> Vec<&Flavor> {
        let mut found: Vec<(u8, &Flavor)> = self
            .creators
            .iter()
            .filter(|creator| creator.availability.is_none())
            .flat_map(|creator| &creator.flavors)
            .filter(|flavor| renderer_of(&flavor.ui).is_some())
            .filter_map(|flavor| Some((flavor.claims(mime)?, flavor)))
            .collect();
        found.sort_by_key(|(closeness, _)| std::cmp::Reverse(*closeness));
        found.into_iter().map(|(_, flavor)| flavor).collect()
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
            open: Vec::new(),
        };
        let browser = flavor(json!({ "properties": { "working_dir": { "type": "string" } } }));
        assert_eq!(browser.options_in("/tmp"), Some(json!({ "working_dir": "/tmp" })));
        assert_eq!(flavor(json!(true)).options_in("/tmp"), None);
        assert_eq!(flavor(json!({ "properties": { "path": {} } })).options_in("/tmp"), None);
        assert_eq!(browser.title(), "note", "with no title of its own");
    }

    #[test]
    fn a_file_can_be_opened_with_whatever_claims_its_type() {
        let list = creators(json!({ "creators": [{ "name": "com.example", "flavors": [
            { "flavor": "any", "ui": ["terminal"], "open": [{ "types": ["*/*"], "rank": "fallback" }] },
            { "flavor": "csv", "ui": ["terminal"], "open": [{ "types": ["odd", "text/csv"] }] },
            { "flavor": "text", "ui": ["terminal"], "open": [{ "types": null }, { "types": ["text/*"] }] },
            { "flavor": "hidden", "open": [{ "types": ["*/*"] }] },
            { "flavor": "none", "ui": ["terminal"] },
        ] }] }));
        let openers = |mime| -> Vec<&str> {
            list.openers(mime).into_iter().map(|flavor| flavor.flavor.as_str()).collect()
        };
        assert_eq!(openers(Some("text/csv")), ["csv", "text", "any"]);
        assert_eq!(openers(Some("text/plain")), ["text", "any"]);
        assert_eq!(openers(Some("inode/directory")), ["any"]);
        assert_eq!(openers(None), ["any", "csv", "text"]);
    }

    #[test]
    fn a_server_that_sends_little_is_read() {
        assert_eq!(creators(json!({ "creators": null })).generation, 0);
    }
}
