//! The command palette: every action this client and this server have, in one
//! searchable list.
//!
//! The list has two halves, because `client.keymap` gives them separately.
//! This client declares its own actions in the request and the server "doesn't
//! repeat the actions you sent", so the reply's `actions` are the server's
//! alone: the configuration file's, and each block creator's. Both halves are
//! wanted here, so both are merged.
//!
//! Two rules from the reference decide what is left out. A block *method* has
//! no title, and the reference says to bind it but not to show it in a menu.
//! An action whose schema has required arguments can't be run from a list
//! either — the palette has nothing to put in them — which is why Rex ships a
//! separate action per direction, such as `pane.split.left`, and those are
//! what appear here.

use crate::actions::{self, Action};
use crate::keymap::Keymap;
use serde_json::Value;

/// What running an entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    /// One of this client's own actions, performed here.
    Here(Action),
    /// An action of the server's, performed with `client.action`.
    There(String),
}

/// One line of the palette.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The action's full name, such as `pane.split.right`.
    pub name: String,
    pub title: String,
    pub description: String,
    pub category: String,
    /// Every key bound to it, ready to show.
    pub keys: Vec<String>,
    /// The same keys as chips: one list per binding, one label per key.
    pub chips: Vec<Vec<String>>,
    /// Where a configuration file declared the action (`init.lua:12`). Empty
    /// for every other.
    pub source: String,
    pub run: Run,
    /// Everything the search matches against, already lowercased.
    haystack: String,
}

impl Entry {
    fn new(
        name: String,
        title: String,
        description: String,
        category: String,
        keywords: &str,
        keys: Vec<String>,
        run: Run,
    ) -> Self {
        let haystack =
            format!("{title} {name} {category} {keywords} {description}").to_lowercase();
        Self {
            name,
            title,
            description,
            category,
            keys,
            chips: Vec::new(),
            source: String::new(),
            run,
            haystack,
        }
    }

    /// What the row says after the title: the group, and for a configuration
    /// action where it came from, as `Actions · init.lua:12`.
    pub fn label(&self) -> String {
        if self.source.is_empty() {
            self.category.clone()
        } else {
            format!("{} \u{b7} {}", self.category, self.source)
        }
    }

    /// The second line: what the action does, or the group it belongs to.
    pub fn subtitle(&self) -> &str {
        if self.description.is_empty() { &self.category } else { &self.description }
    }
}

/// Whether an action's argument schema has nothing it insists on.
fn takes_no_arguments(args: Option<&Value>) -> bool {
    let Some(schema) = args else { return true };
    match schema.get("required").and_then(Value::as_array) {
        Some(required) => required.is_empty(),
        None => true,
    }
}

/// Every action worth showing, this client's own first, then the server's.
pub fn entries(keymap: &Keymap) -> Vec<Entry> {
    let mut all: Vec<Entry> = Vec::new();

    for declared in actions::catalogue() {
        if !takes_no_arguments(declared.args.as_ref()) {
            continue;
        }
        let Some(action) = Action::parse(declared.name, None) else { continue };
        // The palette never lists the key that opened it.
        if action == Action::TogglePalette {
            continue;
        }
        let mut entry = Entry::new(
            declared.name.to_owned(),
            declared.title.to_owned(),
            declared.description.to_owned(),
            declared.category.to_owned(),
            declared.keywords,
            keymap.keys_for(declared.name, None),
            Run::Here(action),
        );
        entry.chips = keymap.chips_for(declared.name, None);
        all.push(entry);
    }

    for action in &keymap.actions {
        // A block method: bindable, but not a thing to show in a list.
        if action.title.is_empty() || !action.takes_no_arguments() {
            continue;
        }
        let mut entry = Entry::new(
            action.name.clone(),
            action.title.clone(),
            action.description.clone(),
            // The reference files an action from the configuration file with
            // no category of its own under "Actions".
            if action.category.is_empty() { "Actions".to_owned() } else { action.category.clone() },
            &action.keywords,
            keymap.keys_for(&action.name, None),
            Run::There(action.name.clone()),
        );
        entry.chips = keymap.chips_for(&action.name, None);
        // Only the configuration file's own say where they came from; a
        // block creator's source is an identifier, not a place to look.
        if action.kind == "lua" {
            entry.source = action.source.clone().unwrap_or_default();
        }
        all.push(entry);
    }

    all.sort_by(|one, two| {
        category_rank(&one.category)
            .cmp(&category_rank(&two.category))
            .then_with(|| one.category.cmp(&two.category))
            .then_with(|| one.title.cmp(&two.title))
    });
    all
}

/// Where a group of actions belongs in a list.
///
/// Alphabetical would put this client's own panels above everything a person
/// came to the palette for, so the groups that act on what is on screen come
/// first, then the server's own, then the client's.
pub fn category_rank(category: &str) -> u8 {
    match category {
        "Pane" => 0,
        "Tab" => 1,
        "Session" => 2,
        "View" => 3,
        // Whatever the configuration file and the blocks call their groups.
        "Keys" => 7,
        "App" => 8,
        "Other" => 9,
        _ => 5,
    }
}

/// The entries a query matches, best first.
///
/// Every word of the query has to appear somewhere in the entry, so typing
/// more words narrows the list; what the words appear *in* decides the order,
/// a title beating a name and a name beating a description.
pub fn search<'a>(all: &'a [Entry], query: &str) -> Vec<&'a Entry> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return all.iter().collect();
    }
    let words: Vec<&str> = query.split_whitespace().collect();

    let mut found: Vec<(u8, &Entry)> = all
        .iter()
        .filter(|entry| words.iter().all(|word| entry.haystack.contains(word)))
        .map(|entry| (rank(entry, &query, &words), entry))
        .collect();
    // Stable, so entries of the same rank keep the order `entries` put them
    // in: by category, then by title.
    found.sort_by_key(|(rank, _)| *rank);
    found.into_iter().map(|(_, entry)| entry).collect()
}

/// A run of text that is either what the search matched or is not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub matched: bool,
}

/// Splits `text` into the runs a query matched and the runs between them, so
/// a row can draw the matched letters differently.
///
/// The search is by whole words, so each word is marked where it first
/// appears in the text. A word that only occurs in an entry's name or
/// keywords marks nothing here.
pub fn highlight(text: &str, query: &str) -> Vec<Piece> {
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = chars.iter().copied().map(fold).collect();
    let mut marked = vec![false; chars.len()];
    for word in query.split_whitespace() {
        let word: Vec<char> = word.chars().map(fold).collect();
        if word.is_empty() || word.len() > lower.len() {
            continue;
        }
        if let Some(at) = lower.windows(word.len()).position(|window| window == word.as_slice()) {
            marked[at..at + word.len()].iter_mut().for_each(|mark| *mark = true);
        }
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for (c, matched) in chars.into_iter().zip(marked) {
        match pieces.last_mut() {
            Some(last) if last.matched == matched => last.text.push(c),
            _ => pieces.push(Piece { text: c.to_string(), matched }),
        }
    }
    pieces
}

/// How well an entry answers a query. Lower is better.
fn rank(entry: &Entry, query: &str, words: &[&str]) -> u8 {
    let title = entry.title.to_lowercase();
    let name = entry.name.to_lowercase();
    if title.starts_with(query) {
        0
    } else if title.contains(query) {
        1
    } else if words.iter().all(|word| title.contains(word)) {
        2
    } else if name.contains(query) || words.iter().all(|word| name.contains(word)) {
        3
    } else {
        4
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn keymap(value: Value) -> Keymap {
        serde_json::from_value(value).expect("a keymap")
    }

    fn resolved() -> Keymap {
        keymap(json!({
            "bindings": [
                {"keys": ["cmd+d"], "action": "pane.split.right", "source": "super"},
                {"keys": ["shift+cmd+w"], "action": "pane.close", "source": "super"},
                {"keys": ["ctrl+b", "s"], "action": "ask_name", "source": "init.lua:12"},
                {"keys": ["cmd+[Digit1]"], "action": "client.tab.goto",
                 "args": {"index": 1}, "source": "super"},
                {"keys": ["ctrl+shift+x"], "action": "pane.close", "mode": "resize"},
            ],
            "diagnostics": [],
            "actions": [
                {"name": "ask_name", "kind": "lua", "title": "Ask a Name",
                 "description": "Asks for a name.", "source": "init.lua:3"},
                {"name": "dev_layout", "kind": "lua", "title": "Development Layout",
                 "category": "Layouts", "keywords": "panes arrange"},
                {"name": "com.superlogical.terminal.reset", "kind": "block",
                 "title": "Reset Terminal"},
                // A block method: no title, and its args are its input schema.
                {"name": "com.superlogical.terminal.write", "kind": "block",
                 "args": {"type": "object", "properties": {"text": {"type": "string"}},
                          "required": ["text"]}},
                // An action of the server's that needs an argument.
                {"name": "goto_host", "kind": "lua", "title": "Go to Host",
                 "args": {"type": "object", "properties": {"host": {"type": "string"}},
                          "required": ["host"]}},
            ],
            "config": {"path": "init.lua", "exists": true, "instance_id": "i", "hash": "h"},
        }))
    }

    fn named<'a>(entries: &'a [Entry], name: &str) -> Option<&'a Entry> {
        entries.iter().find(|entry| entry.name == name)
    }

    #[test]
    fn both_halves_of_the_keymap_are_listed() {
        let all = entries(&resolved());

        // This client's own, with the key the server resolved for it.
        let split = named(&all, "pane.split.right").expect("our own action");
        assert_eq!(split.title, "Split Pane Right");
        assert_eq!(split.keys, vec!["Super+D"]);
        assert_eq!(split.run, Run::Here(Action::Split(crate::actions::Direction::Right)));

        // The configuration file's, which is the server's to run.
        let lua = named(&all, "ask_name").expect("a configuration file action");
        assert_eq!(lua.run, Run::There("ask_name".to_owned()));
        assert_eq!(lua.keys, vec!["Ctrl+B then S"]);
        assert_eq!(lua.subtitle(), "Asks for a name.");
        // An action the file gave no category is filed under Actions.
        assert_eq!(lua.category, "Actions");

        // A block action, which has a title and no arguments.
        assert!(named(&all, "com.superlogical.terminal.reset").is_some());
    }

    #[test]
    fn what_cannot_be_run_from_a_list_is_left_out() {
        let all = entries(&resolved());
        // A block method has no title: bindable, not for a menu.
        assert!(named(&all, "com.superlogical.terminal.write").is_none());
        // Required arguments, ours and the server's alike.
        assert!(named(&all, "goto_host").is_none());
        assert!(named(&all, "pane.split").is_none());
        assert!(named(&all, "client.tab.goto").is_none());
        assert!(named(&all, "client.scroll.lines").is_none());
        // And the palette doesn't list the key that opens the palette.
        assert!(named(&all, "client.palette.toggle").is_none());
    }

    #[test]
    fn a_binding_with_arguments_belongs_to_the_arguments_it_was_bound_with() {
        let keymap = resolved();
        // `cmd+[Digit1]` goes to tab 1, and is not the key for tab 2.
        assert_eq!(
            keymap.keys_for("client.tab.goto", Some(&json!({"index": 1}))),
            vec!["Super+[Digit1]"]
        );
        assert!(keymap.keys_for("client.tab.goto", Some(&json!({"index": 2}))).is_empty());
        // A binding in a mode is one this client can never run, so it isn't
        // shown as the key for anything.
        assert_eq!(keymap.keys_for("pane.close", None), vec!["Shift+Super+W"]);
    }

    #[test]
    fn the_search_narrows_by_word_and_orders_by_where_it_matched() {
        let all = entries(&resolved());

        // Nothing typed: everything, grouped.
        assert_eq!(search(&all, "").len(), all.len());

        // A title match beats a keyword match.
        let found = search(&all, "layout");
        assert_eq!(found.first().map(|entry| entry.name.as_str()), Some("dev_layout"));

        // Every word has to appear somewhere.
        let found = search(&all, "split down");
        assert!(
            found.iter().all(|entry| entry.name.contains("split")),
            "{:?}",
            found.iter().map(|entry| &entry.name).collect::<Vec<_>>()
        );
        assert!(found.iter().any(|entry| entry.name == "pane.split.down"));
        assert!(search(&all, "split sideways").is_empty());

        // A keyword the title doesn't have still finds it: "arrange" is only
        // in `dev_layout`'s keywords.
        assert_eq!(search(&all, "arrange").len(), 1);

        // And a name is searchable, which is how a dotted action is found.
        assert!(
            search(&all, "terminal.reset")
                .iter()
                .any(|entry| entry.name == "com.superlogical.terminal.reset")
        );
    }

    #[test]
    fn the_letters_a_query_matched_are_surfaced() {
        let pieces = highlight("Split Pane Right", "spl pane");
        let shown: Vec<(&str, bool)> =
            pieces.iter().map(|piece| (piece.text.as_str(), piece.matched)).collect();
        assert_eq!(
            shown,
            vec![("Spl", true), ("it ", false), ("Pane", true), (" Right", false)]
        );
        // Nothing typed, nothing marked.
        let none = highlight("Close", "");
        assert_eq!(none.len(), 1);
        assert!(!none[0].matched);
    }

    #[test]
    fn a_configuration_action_names_its_source_and_keys_come_as_chips() {
        let all = entries(&resolved());
        let lua = named(&all, "ask_name").unwrap();
        assert_eq!(lua.label(), "Actions \u{b7} init.lua:3");
        // `ctrl+b` then `s`: a sequence is one chip per key.
        assert_eq!(lua.chips, vec![vec!["ctrl+b".to_owned(), "s".to_owned()]]);
        let split = named(&all, "pane.split.right").unwrap();
        assert_eq!(split.chips, vec![vec!["super+d".to_owned()]]);
        assert_eq!(split.label(), "Pane");
    }

    #[test]
    fn an_empty_keymap_still_lists_this_clients_own_actions() {
        let all = entries(&Keymap::default());
        assert!(all.len() > 10, "our own actions don't depend on the server");
        assert!(all.iter().all(|entry| entry.keys.is_empty()));
        assert!(named(&all, "client.settings").is_some());
    }
}
