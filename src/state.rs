//! What this client remembers between runs.
//!
//! This is state, not configuration: nothing in it is something a person
//! writes, so it lives under `$XDG_STATE_HOME` and not in a config directory,
//! and no setting is ever read from it. It holds what the palette needs to
//! open on what was last used, the shape the tabs were last left in (in the
//! title bar or the sidebar, and the sidebar as the tree or the rail), and
//! whether the panel icon was turned off. Each is switched by an action,
//! never written in a file.
//!
//! Persistence must never be able to stop the client launching. Reading
//! therefore cannot fail: a file that is missing, unreadable, truncated or
//! garbage gives empty state, and a bad one costs one line on stderr.
//! Writing is atomic, so a crash part way through leaves the last good file
//! rather than half of a new one.

use crate::palette;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

/// How many of each recency list are kept, so the file cannot grow without
/// bound. Far more than a palette can show at once, and few enough to read.
pub const CAP: usize = 50;

/// The file's name, inside the client's own directory.
const FILE: &str = "state.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
// A file from an older client lacks what was added since; that is not a
// reason to throw away the rest.
#[serde(default)]
pub struct State {
    /// Block ids of the panes last focused, the most recent first.
    pub recent_panes: Vec<String>,
    /// Names of the actions last run from the palette, the most recent first.
    pub recent_actions: Vec<String>,
    /// Whether the sidebar was the rail when the client last closed.
    pub sidebar_collapsed: bool,
    /// Whether sessions and tabs are in the VerticalTabs sidebar rather than
    /// in the title bar (HorizontalTabs, the default). A file from before the
    /// choice existed has neither, and so opens on the default.
    pub vertical_tabs: bool,
    /// Whether the person took the icon out of the panel. Off by choice
    /// rather than on, so that a file from before the icon existed opens
    /// with it, as the default is.
    pub panel_icon_off: bool,
}

/// Moves `id` to the front of `list`, and cuts the list to [`CAP`]. Says
/// whether anything changed, so that asking again for what is already first
/// does not mark the state as needing a save.
fn touch(list: &mut Vec<String>, id: &str) -> bool {
    if list.first().is_some_and(|first| first == id) {
        return false;
    }
    list.retain(|held| held != id);
    list.insert(0, id.to_owned());
    list.truncate(CAP);
    true
}

impl State {
    pub fn touch_pane(&mut self, block_id: &str) -> bool {
        touch(&mut self.recent_panes, block_id)
    }

    pub fn touch_action(&mut self, name: &str) -> bool {
        touch(&mut self.recent_actions, name)
    }

    /// Forgets the panes `exists` denies. A pane that has gone is history and
    /// not an error, so nothing is said about it.
    pub fn forget_panes(&mut self, exists: impl Fn(&str) -> bool) -> bool {
        let before = self.recent_panes.len();
        self.recent_panes.retain(|block_id| exists(block_id));
        self.recent_panes.len() != before
    }

    /// Where the palette's entries are in the history, keyed the way entries
    /// are. The two lists are kept apart, so there is no record of whether a
    /// pane was used before an action; they take turns, most recent of each
    /// first, which is the fairest order the data allows.
    pub fn recency(&self) -> palette::Recency {
        let mut recency = palette::Recency::new();
        let panes = self.recent_panes.iter().map(|block_id| palette::pane_id(block_id));
        let actions = self.recent_actions.iter().cloned();
        let mut panes = panes.peekable();
        let mut actions = actions.peekable();
        let mut position = 0;
        while panes.peek().is_some() || actions.peek().is_some() {
            for id in [panes.next(), actions.next()].into_iter().flatten() {
                // The first place wins if a list repeats itself.
                recency.entry(id).or_insert(position);
                position += 1;
            }
        }
        recency
    }

    /// Cuts both lists to [`CAP`], for a file that was edited or written by a
    /// client that kept more.
    fn capped(mut self) -> Self {
        self.recent_panes.truncate(CAP);
        self.recent_actions.truncate(CAP);
        self
    }
}

/// Where the state file is, from the two environment variables that decide
/// it. `$XDG_STATE_HOME` counts only when it is an absolute path, as the
/// base-directory specification says, and `~/.local/state` is the fallback.
/// `None` when neither exists to say.
pub fn locate(xdg_state_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg_state_home
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local").join("state"))
        })?;
    Some(base.join("chicxulub").join(FILE))
}

/// The state file of the person running this, if they have a place for one.
pub fn default_path() -> Option<PathBuf> {
    locate(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"))
}

/// Where a run keeps its state, and whether it may write there. One value
/// rather than a path and a flag, so that the two cannot disagree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    /// Reading is always allowed; this is only about writing.
    pub writable: bool,
}

/// Decides the [`Location`] of a run. A path named on the command line is the
/// state file itself and is written even by a screenshot run: naming it is
/// the way to say that this run is meant to touch exactly that file, and it
/// is what makes persistence testable at all. Without one, the file is the
/// person's own, and a screenshot run is a test harness rather than a
/// session, so it must not change what the next real launch remembers.
pub fn resolve(
    explicit: Option<PathBuf>,
    screenshot: bool,
    xdg_state_home: Option<OsString>,
    home: Option<OsString>,
) -> Option<Location> {
    match explicit {
        Some(path) => Some(Location { path, writable: true }),
        None => locate(xdg_state_home, home).map(|path| Location { path, writable: !screenshot }),
    }
}

/// Reads the state at `path`. Never fails: whatever is wrong with the file,
/// the client starts with nothing remembered.
pub fn load(path: &Path) -> State {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        // The first run, or a state directory that was cleared. Normal.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return State::default(),
        Err(error) => {
            eprintln!("chicxulub: ignoring {}: {error}", path.display());
            return State::default();
        }
    };
    match serde_json::from_slice::<State>(&bytes) {
        Ok(state) => state.capped(),
        Err(error) => {
            eprintln!("chicxulub: ignoring {}: {error}", path.display());
            State::default()
        }
    }
}

/// Writes the state to `path` atomically: a temporary file in the same
/// directory, flushed, then renamed over the target. A rename within one
/// directory is atomic, so a reader (or the next launch after a crash) sees
/// the old file or the new one and never a part of either. The directory is
/// made if it is missing.
pub fn save(path: &Path, state: &State) -> std::io::Result<()> {
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    // Named for the process, so two clients saving at once do not write into
    // each other's temporary file; whichever renames last wins, whole.
    let temporary = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(&serde_json::to_vec_pretty(&state.clone().capped())?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// [`save`], for a caller with nothing to do about a failure: it says so once
/// and goes on.
pub fn save_or_say(path: &Path, state: &State) {
    if let Err(error) = save(path, state) {
        eprintln!("chicxulub: could not save {}: {error}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory of this test's own, empty. Named for the test, because
    /// tests run in parallel and a shared name would let them see each other.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("chicxulub-state-{}-{test}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn os(text: &str) -> Option<OsString> {
        Some(OsString::from(text))
    }

    fn sample() -> State {
        State {
            recent_panes: vec!["block:b".to_owned(), "block:a".to_owned()],
            recent_actions: vec!["pane.close".to_owned()],
            sidebar_collapsed: true,
            vertical_tabs: false,
            panel_icon_off: false,
        }
    }

    #[test]
    fn what_was_saved_is_what_is_loaded() {
        let dir = scratch("round-trip");
        let path = dir.join("state.json");
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path), sample());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_file_is_empty_state() {
        let dir = scratch("missing-file");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir.join("state.json")), State::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loading_from_a_missing_path_creates_nothing() {
        let dir = scratch("load-creates-nothing");
        let path = dir.join("chicxulub").join("state.json");
        assert_eq!(load(&path), State::default());
        assert!(!dir.exists(), "reading must leave no trace, not even an empty directory");
    }

    #[test]
    fn a_missing_directory_is_made_on_save_and_is_empty_state_on_load() {
        let dir = scratch("missing-dir");
        let path = dir.join("deeper").join("still").join("state.json");
        assert_eq!(load(&path), State::default());
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path), sample());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_explicit_path_is_used_in_preference_to_xdg_state_home() {
        let dir = scratch("explicit-over-xdg");
        let explicit = dir.join("mine.json");
        let chosen = resolve(Some(explicit.clone()), false, os("/xdg"), os("/home/dan")).unwrap();
        assert_eq!(chosen.path, explicit);
        // And it needs neither variable to exist.
        assert_eq!(resolve(Some(explicit.clone()), false, None, None).unwrap().path, explicit);
    }

    #[test]
    fn an_explicit_path_is_written_even_for_a_screenshot_run() {
        let explicit = scratch("explicit-screenshot").join("mine.json");
        let chosen = resolve(Some(explicit), true, os("/xdg"), os("/home/dan")).unwrap();
        assert!(chosen.writable);
    }

    #[test]
    fn without_an_explicit_path_a_screenshot_run_writes_nothing_and_makes_no_directory() {
        let dir = scratch("screenshot-default");
        let chosen = resolve(None, true, Some(dir.clone().into_os_string()), None).unwrap();
        assert_eq!(chosen.path, dir.join("chicxulub").join("state.json"));
        assert!(!chosen.writable);
        assert!(!dir.exists(), "deciding must leave no trace");
        // A real session, by contrast, may write the same file.
        assert!(resolve(None, false, Some(dir.into_os_string()), None).unwrap().writable);
    }

    #[test]
    fn an_explicit_path_in_a_missing_directory_is_silent_to_load_and_made_on_write() {
        let dir = scratch("explicit-missing-dir");
        let explicit = dir.join("not").join("yet").join("state.json");
        let chosen = resolve(Some(explicit.clone()), true, None, None).unwrap();
        assert_eq!(load(&chosen.path), State::default());
        assert!(!dir.exists(), "loading must not create the directory");
        save(&chosen.path, &sample()).unwrap();
        assert_eq!(load(&explicit), sample());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_of_garbage_is_ignored_and_does_not_stop_the_client() {
        let dir = scratch("garbage");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        for garbage in [
            &b"\x00\xff\xfe not json at all"[..],
            b"{\"recent_panes\": [\"block:a\"",
            b"",
            b"[1, 2, 3]",
            b"{\"recent_panes\": 7}",
            b"null",
        ] {
            std::fs::write(&path, garbage).unwrap();
            assert_eq!(load(&path), State::default(), "{:?}", String::from_utf8_lossy(garbage));
        }
        // And the next save puts a good file over it.
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path), sample());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unreadable_path_is_ignored_too() {
        // A directory where the file should be cannot be read as one.
        let dir = scratch("unreadable");
        let path = dir.join("state.json");
        std::fs::create_dir_all(&path).unwrap();
        assert_eq!(load(&path), State::default());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_from_an_older_client_keeps_what_it_has() {
        let dir = scratch("older");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        std::fs::write(&path, br#"{"recent_actions": ["a"], "something_newer": 1}"#).unwrap();
        let loaded = load(&path);
        assert_eq!(loaded.recent_actions, vec!["a"]);
        assert!(loaded.recent_panes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_replaces_the_file_whole_and_leaves_no_temporary_behind() {
        let dir = scratch("atomic");
        let path = dir.join("state.json");
        save(&path, &sample()).unwrap();
        let mut second = sample();
        second.recent_actions.push("pane.zoom".to_owned());
        save(&path, &second).unwrap();
        assert_eq!(load(&path), second);
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["state.json"], "a temporary file was left behind");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file_and_no_temporary() {
        let dir = scratch("failed-save");
        let path = dir.join("state.json");
        save(&path, &sample()).unwrap();
        // The target is made a directory, so the rename must fail.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(save(&path, &sample()).is_err());
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_list_is_capped_when_touched_and_when_loaded() {
        let mut state = State::default();
        for at in 0..CAP + 20 {
            state.touch_pane(&format!("block:{at}"));
            state.touch_action(&format!("action.{at}"));
        }
        assert_eq!(state.recent_panes.len(), CAP);
        assert_eq!(state.recent_actions.len(), CAP);
        // The newest is first, and the oldest are what went.
        assert_eq!(state.recent_panes[0], format!("block:{}", CAP + 19));
        assert!(!state.recent_panes.contains(&"block:0".to_owned()));

        // A file written by something that kept more is cut on the way in.
        let dir = scratch("cap");
        let path = dir.join("state.json");
        std::fs::create_dir_all(&dir).unwrap();
        let long = State {
            recent_panes: (0..500).map(|at| format!("block:{at}")).collect(),
            ..State::default()
        };
        std::fs::write(&path, serde_json::to_vec(&long).unwrap()).unwrap();
        assert_eq!(load(&path).recent_panes.len(), CAP);
        // And on the way out.
        let mut oversized = long.clone();
        oversized.recent_actions = (0..500).map(|at| format!("a.{at}")).collect();
        save(&path, &oversized).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("block:50\""), "the file holds more than the cap");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn touching_moves_to_the_front_without_repeating_and_says_whether_it_changed() {
        let mut state = State::default();
        assert!(state.touch_pane("block:a"));
        assert!(state.touch_pane("block:b"));
        assert!(!state.touch_pane("block:b"), "already first: nothing to save");
        assert!(state.touch_pane("block:a"));
        assert_eq!(state.recent_panes, vec!["block:a", "block:b"]);
    }

    #[test]
    fn a_pane_that_no_longer_exists_is_dropped() {
        let mut state = sample();
        assert!(state.forget_panes(|block_id| block_id == "block:a"));
        assert_eq!(state.recent_panes, vec!["block:a"]);
        assert!(!state.forget_panes(|_| true));
    }

    #[test]
    fn the_history_is_keyed_the_way_entries_are_and_the_two_lists_take_turns() {
        let state = State {
            recent_panes: vec!["block:p0".to_owned(), "block:p1".to_owned()],
            recent_actions: vec!["a0".to_owned(), "a1".to_owned(), "a2".to_owned()],
            sidebar_collapsed: false,
            vertical_tabs: false,
            panel_icon_off: false,
        };
        let recency = state.recency();
        let order = |id: &str| recency[id];
        assert_eq!(order(&palette::pane_id("block:p0")), 0);
        assert_eq!(order("a0"), 1);
        assert_eq!(order(&palette::pane_id("block:p1")), 2);
        assert_eq!(order("a1"), 3);
        assert_eq!(order("a2"), 4);
    }

    #[test]
    fn the_path_follows_xdg_state_home_then_home_and_ignores_a_relative_one() {
        assert_eq!(
            locate(os("/xdg"), os("/home/dan")),
            Some(PathBuf::from("/xdg/chicxulub/state.json"))
        );
        assert_eq!(
            locate(None, os("/home/dan")),
            Some(PathBuf::from("/home/dan/.local/state/chicxulub/state.json"))
        );
        // The specification says a relative path there is to be ignored.
        assert_eq!(
            locate(os("relative"), os("/home/dan")),
            Some(PathBuf::from("/home/dan/.local/state/chicxulub/state.json"))
        );
        assert_eq!(locate(os(""), os("/home/dan")), locate(None, os("/home/dan")));
        assert_eq!(locate(None, None), None);
    }
}
