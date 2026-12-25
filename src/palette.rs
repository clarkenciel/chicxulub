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
use crate::creators::Creators;
use crate::keymap::{Keymap, chip_keys, describe_keys};
use serde_json::Value;
use std::borrow::Borrow;
use std::collections::HashMap;

/// What running an entry does.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    /// One of this client's own actions, performed here.
    Here(Action),
    /// An action of the server's, performed with `client.action`.
    There(String),
    /// Make a block of this flavor in a new pane, beside the focused one.
    Make(String),
    /// Show this session, window or pane and give it the focus. Only the
    /// entries for the things themselves carry it, and they cannot be built
    /// without it: the constructors take the place and make the entry from it.
    Focus(Place),
}

/// Where a session, window or pane is, in the terms the server focuses by.
///
/// A window is named with its session and a pane with both, because that is
/// everything it takes to bring one to the screen from another session. The
/// place also makes the entry's id, so an id is stable and a session's can
/// never be mistaken for a block's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Place {
    Session { session_id: String },
    Window { session_id: String, window_id: String },
    Pane { session_id: String, window_id: String, block_id: String },
}

impl Place {
    pub fn kind(&self) -> Kind {
        match self {
            Place::Session { .. } => Kind::Session,
            Place::Window { .. } => Kind::Window,
            Place::Pane { .. } => Kind::Pane,
        }
    }

    /// What recency is keyed by. Each kind has its own prefix, and a command's
    /// id is a dotted action name, which has no slash, so no two kinds can
    /// produce the same id.
    pub fn id(&self) -> String {
        match self {
            Place::Session { session_id } => format!("session/{session_id}"),
            Place::Window { session_id, window_id } => format!("window/{session_id}/{window_id}"),
            Place::Pane { block_id, .. } => pane_id(block_id),
        }
    }
}

/// What the client knows about a session, window or pane, before it is made
/// into an entry. Cheap to build and to compare, which is the point of it:
/// the client builds these on every event that might change the corpus, and
/// only a different list is worth the work of making entries from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub place: Place,
    /// A session's or a window's name; a pane's title.
    pub title: String,
    /// A pane's whole working directory. Empty for the others.
    pub directory: String,
    /// A pane's running program. Empty for the others.
    pub program: String,
}

impl Target {
    pub fn entry(&self) -> Entry {
        match &self.place {
            Place::Session { session_id } => Entry::session(session_id, &self.title),
            Place::Window { session_id, window_id } => {
                Entry::window(session_id, window_id, &self.title)
            }
            Place::Pane { session_id, window_id, block_id } => Entry::pane(
                session_id,
                window_id,
                block_id,
                &self.title,
                &self.directory,
                &self.program,
            ),
        }
    }
}

/// The id of the entry for a pane. A pane is identified by its block alone, so
/// the history, which only keeps block ids, can name one without knowing where
/// it lives now.
pub fn pane_id(block_id: &str) -> String {
    format!("pane/{block_id}")
}

/// What an entry is. The order is the order the kinds break a tie in, and the
/// order of the tags in the reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Command,
    Session,
    Window,
    Pane,
}

/// A thing an entry can be matched on. A hit reports the letters it matched
/// per field, so a row marks the ones it actually shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    /// A command's title, a pane's title, or a session's or window's name.
    Title,
    /// A command's dotted action name.
    Name,
    Keywords,
    Category,
    Directory,
    Program,
}

/// One searchable field, prepared once when the entry is built so that a
/// keystroke never lowercases or classifies the corpus again.
#[derive(Debug, Clone)]
struct Searchable {
    field: Field,
    /// Percent. How much a match in this field is worth against the title.
    weight: i32,
    /// The field lowercased, one char per char of the original so that an index
    /// into it is an index into the text a row draws.
    lower: Vec<char>,
    /// Whether each char starts a word, decided on the original's case, which
    /// is the only place a camelCase boundary can be seen.
    starts: Vec<bool>,
}

impl Searchable {
    fn new(field: Field, weight: i32, text: &str) -> Self {
        let chars: Vec<char> = text.chars().collect();
        let starts = chars
            .iter()
            .enumerate()
            .map(|(at, c)| match at.checked_sub(1).map(|before| chars[before]) {
                None => true,
                Some(before) => {
                    matches!(before, ' ' | '/' | '-' | '_' | '.')
                        || (before.is_lowercase() && c.is_uppercase())
                }
            })
            .collect();
        Self { field, weight, lower: chars.iter().map(|c| fold(*c)).collect(), starts }
    }
}

/// The lowercase of a char, as a single char so indices stay aligned. A char
/// whose lowercase is several (rare) keeps its first.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// One line of the palette.
#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: Kind,
    /// What recency is keyed by: the action name for a command, and the
    /// place's own id (see [`Place::id`]) for the rest.
    pub id: String,
    /// The action's full name, such as `pane.split.right`. For a session or a
    /// window this is its name, and for a pane its title.
    pub name: String,
    pub title: String,
    pub keywords: String,
    /// A pane's working directory.
    pub directory: String,
    /// A pane's running program.
    pub program: String,
    pub description: String,
    pub category: String,
    /// Every key bound to it, ready to show.
    pub keys: Vec<String>,
    /// The same keys as chips: one list per binding, one label per key.
    pub chips: Vec<Vec<String>>,
    /// Where a configuration file declared the action (`init.lua:12`), or the
    /// plugin a block to make comes from. Empty for every other.
    pub source: String,
    pub run: Run,
    /// What the search matches against, normalised at construction.
    fields: Vec<Searchable>,
    /// The title lowercased, for the last tie-break.
    sort_name: String,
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
        let fields = vec![
            Searchable::new(Field::Title, 100, &title),
            Searchable::new(Field::Name, 70, &name),
            Searchable::new(Field::Keywords, 70, keywords),
            Searchable::new(Field::Category, 50, &category),
        ];
        Self {
            kind: Kind::Command,
            id: name.clone(),
            sort_name: title.to_lowercase(),
            name,
            title,
            keywords: keywords.to_owned(),
            directory: String::new(),
            program: String::new(),
            description,
            category,
            keys,
            chips: Vec::new(),
            source: String::new(),
            run,
            fields,
        }
    }

    /// An entry for a thing to go to. Its id, its kind and what Enter does
    /// all come from the place, so none of them can be left unset.
    fn target(place: Place, title: String, fields: Vec<Searchable>) -> Self {
        Self {
            kind: place.kind(),
            id: place.id(),
            sort_name: title.to_lowercase(),
            name: title.clone(),
            title,
            keywords: String::new(),
            directory: String::new(),
            program: String::new(),
            description: String::new(),
            category: String::new(),
            keys: Vec::new(),
            chips: Vec::new(),
            source: String::new(),
            run: Run::Focus(place),
            fields,
        }
    }

    pub fn session(session_id: &str, name: &str) -> Self {
        Self::target(
            Place::Session { session_id: session_id.to_owned() },
            name.to_owned(),
            vec![Searchable::new(Field::Title, 90, name)],
        )
    }

    pub fn window(session_id: &str, window_id: &str, name: &str) -> Self {
        Self::target(
            Place::Window { session_id: session_id.to_owned(), window_id: window_id.to_owned() },
            name.to_owned(),
            vec![Searchable::new(Field::Title, 90, name)],
        )
    }

    pub fn pane(
        session_id: &str,
        window_id: &str,
        block_id: &str,
        title: &str,
        directory: &str,
        program: &str,
    ) -> Self {
        let place = Place::Pane {
            session_id: session_id.to_owned(),
            window_id: window_id.to_owned(),
            block_id: block_id.to_owned(),
        };
        let mut entry = Self::target(
            place,
            title.to_owned(),
            vec![
                Searchable::new(Field::Title, 100, title),
                Searchable::new(Field::Program, 85, program),
                Searchable::new(Field::Directory, 60, directory),
            ],
        );
        entry.directory = directory.to_owned();
        entry.program = program.to_owned();
        entry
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
///
/// `focused` is the creator of the block that has focus. A block's action
/// runs on the focused block, so one for another kind of block could only
/// fail, and isn't listed.
pub fn entries(keymap: &Keymap, focused: Option<&str>) -> Vec<Entry> {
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
        if action.kind == "block" && (focused.is_none() || action.block_type() != focused) {
            continue;
        }
        // The keys inside the block first, since that is where it has focus.
        let mut chips: Vec<Vec<String>> =
            action.own_keys().iter().map(|keys| chip_keys(keys)).collect();
        chips.extend(keymap.chips_for(&action.name, None));
        let mut keys: Vec<String> =
            action.own_keys().iter().map(|keys| describe_keys(keys)).collect();
        keys.extend(keymap.keys_for(&action.name, None));
        let mut entry = Entry::new(
            action.name.clone(),
            action.title.clone(),
            action.description.clone(),
            // The reference files an action from the configuration file with
            // no category of its own under "Actions".
            if action.category.is_empty() { "Actions".to_owned() } else { action.category.clone() },
            &action.keywords,
            keys,
            Run::There(action.name.clone()),
        );
        entry.chips = chips;
        // Only the configuration file's own say where they came from; a
        // block creator's source is an identifier, not a place to look.
        if action.kind == "lua" {
            entry.source = action.source.clone().unwrap_or_default();
        }
        all.push(entry);
    }

    sort(&mut all);
    all
}

/// The kinds of block the server can make, as commands that make one.
pub fn blocks(creators: &Creators) -> Vec<Entry> {
    let offered = creators.offered().map(|(creator, flavor)| {
        let mut entry = Entry::new(
            flavor.flavor.clone(),
            format!("New pane: {}", flavor.title()),
            flavor.description.clone(),
            "Pane".to_owned(),
            "open create block",
            Vec::new(),
            Run::Make(flavor.flavor.clone()),
        );
        // Two plugins may well use the same title.
        entry.source = creator.plugin.clone().unwrap_or_default();
        entry
    });
    offered.collect()
}

/// Every command the palette lists: the actions, and the blocks to make.
pub fn commands(keymap: &Keymap, focused: Option<&str>, creators: &Creators) -> Vec<Entry> {
    let mut all = entries(keymap, focused);
    all.extend(blocks(creators));
    sort(&mut all);
    all
}

fn sort(all: &mut [Entry]) {
    all.sort_by(|one, two| {
        category_rank(&one.category)
            .cmp(&category_rank(&two.category))
            .then_with(|| one.category.cmp(&two.category))
            .then_with(|| one.title.cmp(&two.title))
    });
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

/// Where an entry is in the recents, by the entry's `id`. Position 0 is the
/// most recent. It is passed in because the client owns the history and this
/// module stays pure.
pub type Recency = HashMap<String, usize>;

/// An entry a query matched, with why.
#[derive(Debug, Clone)]
pub struct Hit<'a> {
    pub entry: &'a Entry,
    /// Where `entry` is in the list that was ranked, so a caller that holds
    /// its entries behind something cheaper to copy than an `Entry` can find
    /// that again.
    pub index: usize,
    pub score: i32,
    /// `(field, char index)` for every letter any term matched, sorted.
    marks: Vec<(Field, usize)>,
}

impl Hit<'_> {
    /// The char indices of `field` the query matched, ascending, for
    /// `pieces`.
    pub fn marks(&self, field: Field) -> Vec<usize> {
        self.marks.iter().filter(|(of, _)| *of == field).map(|(_, at)| *at).collect()
    }

    /// Every letter matched, in every field, for a hit that is carried away
    /// from the entries it borrows.
    pub fn all_marks(&self) -> &[(Field, usize)] {
        &self.marks
    }
}

/// The entries a query matches, best first, by score alone. An empty query
/// matches everything: the recents first in recency order, then the rest as
/// given.
///
/// Every term of the query has to match some field of the entry, so typing
/// more words narrows the list. An entry's score is the sum, over terms, of
/// the best field for that term. Summing across fields as well would let a word
/// that happens to appear in a title, a path and a program beat a better title
/// match.
///
/// Equal scores are broken by recency, then kind, then name, so that the list
/// does not shuffle between keystrokes on one query.
pub fn rank<'a, E: Borrow<Entry>>(all: &'a [E], query: &str, recency: &Recency) -> Vec<Hit<'a>> {
    let terms: Vec<Vec<char>> =
        query.split_whitespace().map(|term| term.chars().map(fold).collect()).collect();
    let recent = |entry: &Entry| recency.get(&entry.id).copied();

    if terms.is_empty() {
        let mut hits: Vec<Hit<'a>> = all
            .iter()
            .enumerate()
            .map(|(index, entry)| Hit { entry: entry.borrow(), index, score: 0, marks: Vec::new() })
            .collect();
        // `sort_by_key` is stable, so everything outside the recents stays in
        // the order it was given.
        hits.sort_by_key(|hit| recent(hit.entry).unwrap_or(usize::MAX));
        return hits;
    }

    let mut scratch = Scratch::default();
    let mut hits: Vec<Hit<'a>> = all
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| score_entry(entry.borrow(), index, &terms, &mut scratch))
        .collect();
    hits.sort_by(|one, two| {
        two.score
            .cmp(&one.score)
            .then_with(|| {
                recent(one.entry).unwrap_or(usize::MAX).cmp(&recent(two.entry).unwrap_or(usize::MAX))
            })
            .then_with(|| one.entry.kind.cmp(&two.entry.kind))
            .then_with(|| one.entry.sort_name.cmp(&two.entry.sort_name))
            // A total order, so the same query is always the same list.
            .then_with(|| one.entry.id.cmp(&two.entry.id))
    });
    hits
}

fn score_entry<'a>(
    entry: &'a Entry,
    index: usize,
    terms: &[Vec<char>],
    scratch: &mut Scratch,
) -> Option<Hit<'a>> {
    let mut total = 0;
    let mut marks: Vec<(Field, usize)> = Vec::new();
    for term in terms {
        let mut best: Option<(i32, Field, Vec<usize>)> = None;
        for field in &entry.fields {
            let Some((raw, at)) = scratch.score(term, &field.lower, &field.starts) else {
                continue;
            };
            // A long field can drive a raw score below zero through gaps. Left
            // alone, a weight below 100% would then *raise* it, so a poor match
            // is floored first.
            let weighted = raw.max(1) * field.weight / 100;
            if best.as_ref().is_none_or(|(held, ..)| weighted > *held) {
                best = Some((weighted, field.field, at));
            }
        }
        let (score, field, at) = best?;
        total += score;
        marks.extend(at.into_iter().map(|at| (field, at)));
    }
    marks.sort_by_key(|(field, at)| (*field as u8, *at));
    marks.dedup();
    Some(Hit { entry, index, score: total, marks })
}

// The scoring table. Everything is per matched char, in the units fzf uses.
const BASE: i32 = 16;
const WORD_START: i32 = 12;
const PREFIX: i32 = 16;
/// Per char already in the run, so the third char of a run earns 3 times as
/// much as the second, up to `RUN_CAP` chars.
const RUN: i32 = 8;
const RUN_CAP: usize = 3;
const FIRST_GAP: i32 = 3;
const NEXT_GAP: i32 = 1;
const LEADING_GAP: i32 = 1;

const NONE: i32 = i32::MIN / 2;

/// Buffers for the dynamic programme, kept between fields so that scoring a
/// corpus allocates once.
#[derive(Default)]
struct Scratch {
    score: Vec<i32>,
    /// Where each state came from: `(previous position << 2) | previous run`.
    from: Vec<u32>,
}

impl Scratch {
    /// The best way to lay `query` over `hay` as a subsequence, and the
    /// indices it uses. `starts` says which positions begin a word.
    ///
    /// `M[i][j][r]` is the best score with `query[i]` matched at `hay[j]` and
    /// `r` chars (capped at `RUN_CAP`) matched consecutively ending there. The
    /// run is part of the state because its bonus compounds, and it only
    /// takes the three values the cap allows, so the table is exact.
    fn score(&mut self, query: &[char], hay: &[char], starts: &[bool]) -> Option<(i32, Vec<usize>)> {
        let (n, m) = (query.len(), hay.len());
        if n == 0 || n > m {
            return None;
        }
        // Most fields a term cannot match at all, and checking is far cheaper
        // than filling the table.
        let mut rest = query.iter().peekable();
        for c in hay {
            if rest.peek() == Some(&c) {
                rest.next();
            }
        }
        if rest.peek().is_some() {
            return None;
        }

        let at = |i: usize, j: usize, r: usize| (i * m + j) * RUN_CAP + (r - 1);
        self.score.clear();
        self.score.resize(n * m * RUN_CAP, NONE);
        self.from.clear();
        self.from.resize(n * m * RUN_CAP, 0);

        for (i, &wanted) in query.iter().enumerate() {
            // The best way to have matched `..i` ending at `k`, plus `k`, over
            // the `k` far enough back to be a gap rather than a run. Skipping
            // `j - k - 1` chars costs `FIRST_GAP + NEXT_GAP * (j - k - 2)`,
            // which is linear in `k` and `j`, so a running maximum of
            // `best + NEXT_GAP * k` is all the gap needs.
            let mut gap: Option<(i32, usize, usize)> = None;
            for j in 0..m {
                if i > 0 && j >= 2 {
                    let k = j - 2;
                    for r in 1..=RUN_CAP {
                        let held = self.score[at(i - 1, k, r)];
                        let key = held + NEXT_GAP * k as i32;
                        if held > NONE && gap.is_none_or(|(best, ..)| key > best) {
                            gap = Some((key, k, r));
                        }
                    }
                }
                if wanted != hay[j] {
                    continue;
                }
                let here = BASE
                    + if starts[j] { WORD_START } else { 0 }
                    + if j == 0 { PREFIX } else { 0 };
                if i == 0 {
                    let cell = at(0, j, 1);
                    self.score[cell] = here - LEADING_GAP * j as i32;
                    continue;
                }
                if let Some((best, k, r)) = gap {
                    let cell = at(i, j, 1);
                    let value = best - NEXT_GAP * j as i32 - (FIRST_GAP - 2 * NEXT_GAP) + here;
                    if value > self.score[cell] {
                        self.score[cell] = value;
                        self.from[cell] = ((k << 2) | r) as u32;
                    }
                }
                if j >= 1 {
                    for r in 1..=RUN_CAP {
                        let held = self.score[at(i - 1, j - 1, r)];
                        if held <= NONE {
                            continue;
                        }
                        let cell = at(i, j, (r + 1).min(RUN_CAP));
                        let value = held + RUN * r as i32 + here;
                        if value > self.score[cell] {
                            self.score[cell] = value;
                            self.from[cell] = (((j - 1) << 2) | r) as u32;
                        }
                    }
                }
            }
        }

        let mut best: Option<(i32, usize, usize)> = None;
        for j in 0..m {
            for r in 1..=RUN_CAP {
                let held = self.score[at(n - 1, j, r)];
                if held > NONE && best.is_none_or(|(top, ..)| held > top) {
                    best = Some((held, j, r));
                }
            }
        }
        let (score, mut j, mut r) = best?;
        let mut indices = vec![0; n];
        for i in (0..n).rev() {
            indices[i] = j;
            let back = self.from[at(i, j, r)] as usize;
            (j, r) = (back >> 2, back & 3);
        }
        Some((score, indices))
    }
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
/// This scores `text` as a lone field with the same scorer the search uses,
/// so what is marked is what a search of that field would have matched. It
/// exists for rows that have no `Hit` to hand: the palette reads `Hit::marks`,
/// but a prompt's pick list is filtered by `prompt.rs` with its own matcher,
/// so its rows still come here to be marked.
pub fn highlight(text: &str, query: &str) -> Vec<Piece> {
    let field = Searchable::new(Field::Title, 100, text);
    let mut scratch = Scratch::default();
    let mut marked: Vec<usize> = Vec::new();
    for term in query.split_whitespace() {
        let term: Vec<char> = term.chars().map(fold).collect();
        if let Some((_, at)) = scratch.score(&term, &field.lower, &field.starts) {
            marked.extend(at);
        }
    }
    pieces(text, &marked)
}

/// Splits `text` into runs by whether their chars' indices are in `marks`.
/// The indices are what `Hit::marks` returns, in chars rather than bytes.
pub fn pieces(text: &str, marks: &[usize]) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for (at, c) in text.chars().enumerate() {
        let matched = marks.contains(&at);
        match out.last_mut() {
            Some(last) if last.matched == matched => last.text.push(c),
            _ => out.push(Piece { text: c.to_string(), matched }),
        }
    }
    out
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

    /// The entries a query matches, best first, with no history.
    fn search<'a>(all: &'a [Entry], query: &str) -> Vec<&'a Entry> {
        rank(all, query, &Recency::new()).into_iter().map(|hit| hit.entry).collect()
    }

    /// A pane, with the places it needs filled in by its block alone.
    fn pane(block: &str, title: &str, directory: &str, program: &str) -> Entry {
        Entry::pane("s", "w", block, title, directory, program)
    }

    #[test]
    fn both_halves_of_the_keymap_are_listed() {
        let all = entries(&resolved(), Some("com.superlogical.terminal"));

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

    /// A block's action runs on the focused block, so it is only offered where
    /// it can work.
    #[test]
    fn a_blocks_action_is_listed_only_while_its_kind_has_focus() {
        let reset = "com.superlogical.terminal.reset";
        assert!(named(&entries(&resolved(), Some("com.superlogical.terminal")), reset).is_some());
        for elsewhere in [None, Some("com.superlogical.fs"), Some("com.superlogical")] {
            let all = entries(&resolved(), elsewhere);
            assert!(named(&all, reset).is_none(), "listed for {elsewhere:?}");
            // The configuration file's own go anywhere.
            assert!(named(&all, "ask_name").is_some());
        }
    }

    #[test]
    fn a_block_to_make_is_a_command_among_the_others() {
        let creators: Creators = serde_json::from_value(json!({ "creators": [
            { "name": "com.superlogical.fs", "flavors": [
                { "flavor": "com.superlogical.fs.browser", "title": "File browser", "ui": ["terminal"] },
            ] },
            { "name": "com.example", "plugin": "demo", "flavors": [
                { "flavor": "com.example.note", "title": "Note", "description": "Keeps a name.", "ui": ["terminal"] },
            ] },
        ] }))
        .unwrap();
        let all = commands(&resolved(), None, &creators);
        let note = named(&all, "com.example.note").expect("the plugin's block");
        assert_eq!(note.title, "New pane: Note");
        assert_eq!(note.label(), "Pane \u{b7} demo");
        assert_eq!(note.subtitle(), "Keeps a name.");
        assert_eq!(note.run, Run::Make("com.example.note".to_owned()));
        assert_eq!(named(&all, "com.superlogical.fs.browser").unwrap().label(), "Pane");
        assert_eq!(search(&all, "browser")[0].name, "com.superlogical.fs.browser");
        // With the rest of its group, not after everything else.
        let at = |name: &str| all.iter().position(|entry| entry.name == name).unwrap();
        assert!(at("com.example.note") < at("client.settings"));
        assert_eq!(all.len(), entries(&resolved(), None).len() + 2);
    }

    #[test]
    fn what_cannot_be_run_from_a_list_is_left_out() {
        let all = entries(&resolved(), Some("com.superlogical.terminal"));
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
        let all = entries(&resolved(), Some("com.superlogical.terminal"));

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
        let all = entries(&resolved(), Some("com.superlogical.terminal"));
        let lua = named(&all, "ask_name").unwrap();
        assert_eq!(lua.label(), "Actions \u{b7} init.lua:3");
        // `ctrl+b` then `s`: a sequence is one chip per key.
        assert_eq!(lua.chips, vec![vec!["ctrl+b".to_owned(), "s".to_owned()]]);
        let split = named(&all, "pane.split.right").unwrap();
        assert_eq!(split.chips, vec![vec!["super+d".to_owned()]]);
        assert_eq!(split.label(), "Pane");
    }

    fn command(name: &str, title: &str, category: &str, keywords: &str) -> Entry {
        Entry::new(
            name.to_owned(),
            title.to_owned(),
            String::new(),
            category.to_owned(),
            keywords,
            Vec::new(),
            Run::There(name.to_owned()),
        )
    }

    /// The score of `query` against one field of text, or `None`.
    fn score(query: &str, text: &str) -> Option<i32> {
        let field = Searchable::new(Field::Title, 100, text);
        let query: Vec<char> = query.chars().map(fold).collect();
        Scratch::default().score(&query, &field.lower, &field.starts).map(|(score, _)| score)
    }

    fn titles<'a>(hits: &[Hit<'a>]) -> Vec<&'a str> {
        hits.iter().map(|hit| hit.entry.title.as_str()).collect()
    }

    fn pane_corpus() -> Vec<Entry> {
        vec![
            command("pane.close", "Close Pane", "Pane", ""),
            command("pane.unclose", "Unclose Pane", "Pane", ""),
            command("pane.focus", "Focus Pane Down", "Pane", ""),
            command("pane.zoom", "Zoom Pane", "Pane", ""),
        ]
    }

    #[test]
    fn an_acronym_puts_the_title_it_spells_first() {
        let all = pane_corpus();
        let found = rank(&all, "cpn", &Recency::new());
        assert_eq!(found.first().map(|hit| hit.entry.title.as_str()), Some("Close Pane"));
        // Matching the initials of words must beat the letters scattered
        // through a longer title.
        assert!(score("cpn", "Close Pane").unwrap() > score("cpn", "Unclose Pane").unwrap());
    }

    #[test]
    fn a_prefix_beats_the_same_letters_later() {
        let all = pane_corpus();
        let found = rank(&all, "close", &Recency::new());
        assert_eq!(titles(&found), vec!["Close Pane", "Unclose Pane"]);
    }

    #[test]
    fn a_run_beats_the_same_letters_scattered() {
        assert!(score("clos", "Close").unwrap() > score("clos", "Cool Lost Ship").unwrap());
    }

    #[test]
    fn two_words_both_have_to_match() {
        let all = pane_corpus();
        let found = rank(&all, "close pa", &Recency::new());
        assert_eq!(titles(&found), vec!["Close Pane", "Unclose Pane"]);
        assert!(rank(&all, "close zzz", &Recency::new()).is_empty());
    }

    #[test]
    fn a_title_beats_a_directory_that_matches_as_well() {
        let by_title = pane("a", "build", "/home/x", "zsh");
        let by_directory = pane("b", "zsh", "build", "zsh");
        let all = [by_directory, by_title];
        let found = rank(&all, "build", &Recency::new());
        assert_eq!(found[0].entry.id, "pane/a");
        assert!(found[0].score > found[1].score);
        assert_eq!(found[1].marks(Field::Directory), vec![0, 1, 2, 3, 4]);
        assert!(found[1].marks(Field::Title).is_empty());
    }

    #[test]
    fn a_word_in_every_field_does_not_outscore_a_better_title() {
        // The first pane says `ssh` in its title, directory and program; the
        // second only in its title but as a prefix. Summing fields would let
        // the first win.
        let all = [
            pane("a", "my ssh", "/ssh", "ssh"),
            pane("b", "ssh", "/home", "zsh"),
        ];
        let found = rank(&all, "ssh", &Recency::new());
        assert_eq!(found[0].entry.id, "pane/b");
    }

    #[test]
    fn a_prefix_never_scores_below_a_mid_word_match() {
        let query = "abc";
        let prefix = score(query, "abcxx").unwrap();
        for text in ["xabcx", "xxabc", "x abc", "xAbc", "x-abc", "xxxxxxabc"] {
            assert!(prefix >= score(query, text).unwrap(), "{text}");
        }
        for (query, text) in [("clos", "Close"), ("pa", "Pane")] {
            assert!(score(query, text).unwrap() >= score(query, &format!("x{text}")).unwrap());
        }
    }

    #[test]
    fn inserting_a_gap_never_raises_the_score() {
        // The filler is a plain letter: a `-` would make the next char a word
        // start, which is a bonus the table is right to give.
        for (query, text) in [("abc", "abc"), ("clos", "close"), ("cpn", "Close Pane")] {
            for at in 1..text.chars().count() {
                let gapped: String = text
                    .chars()
                    .enumerate()
                    .flat_map(|(i, c)| if i == at { vec!['x', c] } else { vec![c] })
                    .collect();
                let now = score(query, &gapped).unwrap();
                assert!(now <= score(query, text).unwrap(), "{gapped}");
            }
        }
        // One big gap costs less than the same skipped chars split in two.
        assert!(score("abc", "axxxxbc").unwrap() > score("abc", "axxbxxc").unwrap());
    }

    #[test]
    fn an_entry_that_fails_any_term_is_never_returned() {
        let all = pane_corpus();
        for query in ["close q", "q", "pane zebra", "zoom close"] {
            let found = rank(&all, query, &Recency::new());
            assert!(found.is_empty(), "{query}: {:?}", titles(&found));
        }
        // Letters out of order are not a match either.
        assert!(score("nap", "Pane").is_none());
    }

    #[test]
    fn case_is_ignored_on_both_sides() {
        let all = [command("a.b", "SplitPane Right", "Pane", "")];
        for query in ["SPLIT", "splitpane", "sPr", "SplitPane RIGHT"] {
            assert_eq!(rank(&all, query, &Recency::new()).len(), 1, "{query}");
        }
        // A camelCase boundary counts as a word start.
        assert!(score("pr", "SplitPane Right").unwrap() > score("pr", "Splitpane right").unwrap());
    }

    #[test]
    fn fields_are_lowercased_when_the_entry_is_built() {
        let entry = pane("p", "Build", "/Home/Dan", "Cargo");
        assert!(
            entry.fields.iter().all(|field| field.lower.iter().all(|c| !c.is_uppercase())),
            "a keystroke must not have to lowercase the corpus"
        );
    }

    #[test]
    fn the_letters_matched_come_back_as_indices() {
        let all = [command("pane.close", "Close Pane", "Pane", "")];
        let found = rank(&all, "cpn", &Recency::new());
        assert_eq!(found[0].marks(Field::Title), vec![0, 6, 8]);
        let pieces = pieces("Close Pane", &found[0].marks(Field::Title));
        assert_eq!(pieces.iter().filter(|piece| piece.matched).count(), 3);
    }

    #[test]
    fn a_place_makes_the_entry_that_goes_there_and_no_two_kinds_share_an_id() {
        // The same text as a session, a window and a block must still be
        // three different keys in the history.
        let session = Entry::session("x", "Alpha");
        let window = Entry::window("x", "x", "Alpha");
        let block = Entry::pane("x", "x", "x", "Alpha", "", "");
        let ids = [&session.id, &window.id, &block.id];
        assert_eq!(ids.iter().collect::<std::collections::HashSet<_>>().len(), 3);
        assert_eq!(block.id, pane_id("x"));
        // And each says where it goes, and is the kind that place is.
        for entry in [&session, &window, &block] {
            let Run::Focus(place) = &entry.run else { panic!("{:?} has nowhere to go", entry.run) };
            assert_eq!(place.kind(), entry.kind);
            assert_eq!(place.id(), entry.id);
        }
        // A command's name has no slash, so it cannot be any of them.
        assert!(entries(&resolved(), Some("com.superlogical.terminal")).iter().all(|entry| !entry.id.contains('/')));
    }

    #[test]
    fn a_tie_goes_to_recency_then_kind_then_name() {
        let all = [
            pane("p-b", "Alpha", "", ""),
            Entry::session("s", "Alpha"),
            Entry::window("s", "w", "Alpha"),
            command("c", "Alpha", "", ""),
            pane("p-a", "Alpha", "", ""),
        ];
        let ids = |recency: &Recency| -> Vec<String> {
            rank(&all, "alpha", recency).iter().map(|hit| hit.entry.id.clone()).collect()
        };
        // Scores are equal except for the session and window's weight, so
        // compare only inside each weight class.
        let order = ids(&Recency::new());
        assert_eq!(order[..3], ["c", "pane/p-a", "pane/p-b"]);
        assert_eq!(order[3..], ["session/s", "window/s/w"]);
        // The more recent comes first, ahead of kind.
        let recency: Recency = [("pane/p-b".to_owned(), 0), ("c".to_owned(), 1)].into();
        assert_eq!(ids(&recency)[..3], ["pane/p-b", "c", "pane/p-a"]);
        // And asking again is the same list.
        assert_eq!(ids(&recency), ids(&recency));
    }

    #[test]
    fn an_empty_query_lists_the_recents_first() {
        let all = [
            command("a", "Alpha", "", ""),
            command("b", "Beta", "", ""),
            command("c", "Gamma", "", ""),
            command("d", "Delta", "", ""),
        ];
        let recency: Recency = [("c".to_owned(), 0), ("b".to_owned(), 1)].into();
        let ids: Vec<&str> =
            rank(&all, "  ", &recency).iter().map(|hit| hit.entry.id.as_str()).collect::<Vec<_>>()
                .into_iter()
                .collect();
        assert_eq!(ids, vec!["c", "b", "a", "d"]);
    }

    #[test]
    fn the_real_catalogue_ranks_what_a_person_would_expect() {
        let all = entries(&Keymap::default(), None);
        let first = |query: &str| {
            rank(&all, query, &Recency::new()).first().map(|hit| hit.entry.title.clone())
        };
        assert_eq!(first("cpn").as_deref(), Some("Close Pane"));
        assert_eq!(first("set").as_deref(), Some("Settings\u{2026}"));
        // A prefix of the title outranks the same letters as an initialism
        // spread over its words.
        let found = rank(&all, "sp", &Recency::new());
        assert!(found[0].entry.title.starts_with("Split"));
    }

    #[test]
    fn an_empty_keymap_still_lists_this_clients_own_actions() {
        let all = entries(&Keymap::default(), None);
        assert!(all.len() > 10, "our own actions don't depend on the server");
        assert!(all.iter().all(|entry| entry.keys.is_empty()));
        assert!(named(&all, "client.settings").is_some());
    }
}
