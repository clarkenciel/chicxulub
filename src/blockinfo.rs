//! What the server knows about a terminal besides its screen.
//!
//! The server parses both Rex escape-sequence protocols itself, so none of
//! this comes off the data stream: the client reads it with block methods and
//! follows it with block events. OSC 7501 and OSC 7577 are never parsed here.
//!
//! Each field is read once when a block becomes visible and then kept current
//! by its event, which is the pattern every one of these methods documents
//! ("call it once and then follow the … event").
//!
//! Shapes come from the server's `block_creator.list`, not from the API
//! reference, which documents the methods but not the block events' payloads;
//! they are written down in `docs/protocol-findings.md`.

use serde::Deserialize;
use serde_json::Value;

/// Between the running program and its directory in a generated name.
const SEPARATOR: &str = "—";

/// Everything the client knows about one terminal block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockInfo {
    /// What the server calls the block, for one that isn't a shell. The last
    /// resort for a label: a plugin's block may report no title and no process.
    pub name: String,
    /// The title a program set, as `title` and `title_changed` report it.
    pub title: String,
    /// The directory a program reported: a `file://` URL from OSC 7, or a
    /// plain path. Not checked by the server, so not necessarily real.
    pub pwd: String,
    /// Program Status records, root first, each parent before its children.
    pub status: Vec<StatusRecord>,
    /// The TCP ports programs in the terminal are listening on.
    pub ports: Vec<Port>,
    /// How complete [`BlockInfo::ports`] is.
    pub ports_status: PortsStatus,
    /// The process the terminal started, usually a shell. It never changes,
    /// so it is read once and `process_changed` doesn't carry it.
    pub child: Option<Process>,
    /// The process in the foreground: the shell at its prompt, or the command
    /// it is running.
    pub foreground: Option<Process>,
}

impl BlockInfo {
    /// What to call this terminal.
    ///
    /// `title` and `pwd` hold only what a *program* chose to report, and a
    /// shell without shell integration reports neither — so a client that
    /// trusted them alone would label every pane with nothing. The foreground
    /// process is what the server knows regardless.
    ///
    /// Failing a title, the name is generated the way Rex's own clients
    /// generate one: "the running program and its directory". A shell waiting
    /// at its prompt is not running anything, so there the directory stands
    /// alone rather than being prefixed with "zsh".
    pub fn label(&self) -> String {
        if !self.title.is_empty() {
            return self.title.clone();
        }
        let directory = self.directory();
        match (self.running(), directory.is_empty()) {
            (Some(running), false) => format!("{} {SEPARATOR} {directory}", running.label()),
            (Some(running), true) => running.label().to_owned(),
            (None, false) => directory.to_owned(),
            // Nothing is running and nowhere is known: the shell's own name
            // beats an empty tab.
            (None, true) => self
                .foreground
                .as_ref()
                .map(Process::label)
                .filter(|label| !label.is_empty())
                .unwrap_or(&self.name)
                .to_owned(),
        }
    }

    /// The command the terminal is running, if it is running one.
    ///
    /// The shell sitting at its prompt is the foreground process too, so a
    /// command is a foreground process that isn't the one the terminal
    /// started.
    pub fn running(&self) -> Option<&Process> {
        let foreground = self.foreground.as_ref()?;
        match &self.child {
            Some(child) if child.pid == foreground.pid => None,
            _ => Some(foreground),
        }
    }

    /// The last part of the terminal's directory: the one a program reported
    /// if it did, and otherwise where its process actually is.
    pub fn directory(&self) -> &str {
        let reported = last_path_segment(&self.pwd);
        if !reported.is_empty() {
            return reported;
        }
        self.foreground
            .as_ref()
            .or(self.child.as_ref())
            .map(|process| last_path_segment(&process.cwd))
            .unwrap_or_default()
    }

    /// The whole working directory, where [`BlockInfo::directory`] keeps only
    /// its last part: what the palette searches and shows after a pane's
    /// title. The `file://` scheme and the host an OSC 7 URL carries are not
    /// part of a path, so they go.
    pub fn path(&self) -> String {
        let reported = match self.pwd.strip_prefix("file://") {
            // The host ends where the path starts.
            Some(rest) => rest.find('/').map_or("", |at| &rest[at..]),
            None => self.pwd.as_str(),
        };
        if !reported.is_empty() {
            return reported.to_owned();
        }
        self.foreground
            .as_ref()
            .or(self.child.as_ref())
            .map(|process| process.cwd.clone())
            .unwrap_or_default()
    }

    /// Applies the `process` reply, which carries both processes.
    pub fn set_process(&mut self, payload: Option<&Value>) {
        let Some(payload) = payload else { return };
        self.child = process_field(payload, "child");
        self.foreground = process_field(payload, "foreground");
    }

    /// Applies a `process_changed` event, which carries only the foreground
    /// one — the terminal's own child never changes.
    pub fn set_foreground(&mut self, payload: Option<&Value>) {
        let Some(payload) = payload else { return };
        self.foreground = process_field(payload, "foreground");
    }

    /// The one record worth showing, when several are reported.
    ///
    /// The states are ordered by how much they want a person: an error or a
    /// program waiting for an answer beats one quietly working. Ties go to the
    /// record reported last, because that is the one that just changed.
    pub fn headline(&self) -> Option<&StatusRecord> {
        self.status
            .iter()
            .filter(|record| record.state != State::Idle)
            .max_by(|a, b| {
                a.state
                    .urgency()
                    .cmp(&b.state.urgency())
                    .then_with(|| a.updated_at.cmp(&b.updated_at))
            })
    }

    /// Applies a `title_changed` event.
    pub fn set_title(&mut self, payload: Option<&Value>) {
        self.title = string_field(payload, "title");
    }

    /// Applies a `pwd_changed` event.
    pub fn set_pwd(&mut self, payload: Option<&Value>) {
        self.pwd = string_field(payload, "pwd");
    }

    /// Applies a `program_status_changed` event: one record created or
    /// replaced whole.
    ///
    /// The event's own `id` is authoritative — it is always present, as an
    /// empty string for the root record, while the record's own `id` is left
    /// out for the root.
    pub fn apply_status_change(&mut self, payload: Option<&Value>) {
        let Some(payload) = payload else { return };
        let change = match serde_json::from_value::<StatusChange>(payload.clone()) {
            Ok(change) => change,
            Err(error) => {
                // A status that can't be read must not look like a program
                // with no status.
                eprintln!("chicxulub: unreadable program status {payload}: {error}");
                return;
            }
        };
        let mut record = change.record;
        record.id = change.id;

        match self.status.iter().position(|held| held.id == record.id) {
            Some(index) => self.status[index] = record,
            None => self.status.push(record),
        }
        // The server sorts by id with each parent before its children, which
        // a plain sort reproduces: "build" sorts before "build/test".
        self.status.sort_by(|a, b| a.id.cmp(&b.id));
    }

    /// Applies the `program_status` reply, which carries every record.
    pub fn set_statuses(&mut self, reply: &Value) {
        let Some(records) = reply.get("records").and_then(Value::as_array) else {
            eprintln!("chicxulub: program_status reply has no records array: {reply}");
            return;
        };
        for record in records {
            // The reply's records carry their own id and leave it out for the
            // root, which is the shape the event wraps.
            let id = record.get("id").and_then(Value::as_str).unwrap_or_default();
            self.apply_status_change(Some(&serde_json::json!({ "id": id, "record": record })));
        }
    }

    /// Applies a `program_status_removed` event.
    pub fn apply_status_removal(&mut self, payload: Option<&Value>) {
        let Some(ids) = payload
            .and_then(|payload| payload.get("ids"))
            .and_then(Value::as_array)
        else {
            return;
        };
        let ids: Vec<&str> = ids.iter().filter_map(Value::as_str).collect();
        self.status.retain(|record| !ids.contains(&record.id.as_str()));
    }

    /// Applies a `ports_changed` event, or the `ports` reply, which carry the
    /// whole list and so replace it.
    pub fn set_ports(&mut self, payload: Option<&Value>) {
        let Some(payload) = payload else { return };
        let Ok(reply) = serde_json::from_value::<PortsReply>(payload.clone()) else {
            return;
        };
        self.ports_status = reply.status;
        // A port whose protocol we don't know is skipped, as the schema says.
        self.ports = reply
            .ports
            .into_iter()
            .filter(|port| port.protocol == "tcp")
            .collect();
    }
}

/// One process in a terminal, as `process` and `process_changed` describe it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
pub struct Process {
    pub pid: u32,
    /// The executable's file name, such as `zsh`.
    #[serde(default)]
    pub name: String,
    /// The first argument as the process shows it now, such as `-zsh` for a
    /// login shell.
    #[serde(default)]
    pub argv0: String,
    /// For an interpreter such as node or python, the script it is running.
    #[serde(default)]
    pub script: String,
    /// Where the process actually is. Left out if it can't be read.
    #[serde(default)]
    pub cwd: String,
}

impl Process {
    /// What to call this process: "the first of script, argv0, and name that
    /// is present", as the reference puts it.
    ///
    /// A script is named by its file rather than by the interpreter running
    /// it, and a login shell's leading `-` is a convention for the shell, not
    /// part of its name.
    pub fn label(&self) -> &str {
        if !self.script.is_empty() {
            return last_path_segment(&self.script);
        }
        if !self.argv0.is_empty() {
            return self.argv0.trim_start_matches('-');
        }
        &self.name
    }
}

fn process_field(payload: &Value, field: &str) -> Option<Process> {
    serde_json::from_value(payload.get(field)?.clone()).ok()
}

/// How complete a ports list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortsStatus {
    /// Every process in the terminal was looked at.
    Ok,
    /// This server cannot list ports for this terminal.
    Unsupported,
    /// Some processes could not be looked at, so ports may be missing. Also
    /// the fallback for a value we don't know.
    #[default]
    #[serde(other)]
    Partial,
}

/// One listening socket.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Port {
    pub port: u16,
    pub address: String,
    #[serde(default)]
    pub protocol: String,
    #[serde(default)]
    pub pid: Option<u32>,
}

#[derive(Deserialize)]
struct PortsReply {
    #[serde(default)]
    status: PortsStatus,
    #[serde(default)]
    ports: Vec<Port>,
}

/// One Program Status record, as OSC 7501 reported it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct StatusRecord {
    /// A slash separates a parent from a child, as in `build/test`. Empty for
    /// the root record, which holds the reports that give no ID.
    #[serde(default)]
    pub id: String,
    pub state: State,
    /// What a blocked program is waiting for.
    #[serde(default)]
    pub kind: Option<Blocked>,
    /// How far along, 0 to 100. Only `working` and `blocked` have one.
    #[serde(default)]
    pub progress: Option<u8>,
    /// The program's own name for itself, such as `cargo`.
    #[serde(default)]
    pub app: String,
    /// `app`, or the nearest parent's.
    #[serde(default)]
    pub effective_app: String,
    /// A short label, such as a task's name. Plain text from the program.
    #[serde(default)]
    pub title: String,
    /// One line describing the status. Plain text from the program; show it,
    /// don't interpret it.
    #[serde(default)]
    pub msg: String,
    /// When the report arrived, by the server's clock (RFC 3339).
    #[serde(default)]
    pub updated_at: String,
}

impl StatusRecord {
    /// A short line for a badge: the program, then what it is doing.
    pub fn summary(&self) -> String {
        let who = if !self.effective_app.is_empty() {
            &self.effective_app
        } else {
            &self.app
        };
        let what = if !self.msg.is_empty() {
            &self.msg
        } else if !self.title.is_empty() {
            &self.title
        } else {
            self.state.label()
        };

        let mut out = match (who.is_empty(), self.id.is_empty()) {
            (true, _) => what.to_owned(),
            (false, true) => format!("{who}: {what}"),
            (false, false) => format!("{who} {}: {what}", self.id),
        };
        if let Some(progress) = self.progress {
            out.push_str(&format!(" {progress}%"));
        }
        if self.state == State::Blocked
            && let Some(kind) = self.kind
        {
            out.push_str(&format!(" ({})", kind.label()));
        }
        out
    }
}

/// What a program says it is doing. A value we don't know is `idle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Working,
    Done,
    /// Waiting for the user.
    Blocked,
    Error,
    #[default]
    #[serde(other)]
    Idle,
}

impl State {
    /// How much this state wants a person's attention. Higher wins.
    pub fn urgency(self) -> u8 {
        match self {
            State::Idle => 0,
            State::Done => 1,
            State::Working => 2,
            State::Blocked => 3,
            State::Error => 4,
        }
    }

    /// Whether a pane in this state wants the person, which is what raises a
    /// notice for it: it is waiting for them, or it failed.
    pub fn wants_attention(self) -> bool {
        matches!(self, State::Blocked | State::Error)
    }

    pub fn label(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Working => "working",
            State::Done => "done",
            State::Blocked => "blocked",
            State::Error => "error",
        }
    }
}

/// What a blocked program is waiting for. A value we don't know is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Blocked {
    Permission,
    Question,
    /// A password or other credential.
    Auth,
    #[serde(other)]
    Unknown,
}

impl Blocked {
    pub fn label(self) -> &'static str {
        match self {
            Blocked::Permission => "permission",
            Blocked::Question => "question",
            Blocked::Auth => "auth",
            Blocked::Unknown => "waiting",
        }
    }
}

/// A `program_status_changed` payload.
#[derive(Deserialize)]
struct StatusChange {
    /// Always present, as an empty string for the root record.
    #[serde(default)]
    id: String,
    record: StatusRecord,
}

fn string_field(payload: Option<&Value>, field: &str) -> String {
    payload
        .and_then(|payload| payload.get(field))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The last part of a path or `file://` URL, for a short label.
fn last_path_segment(pwd: &str) -> &str {
    let path = pwd.strip_prefix("file://").unwrap_or(pwd);
    // A file:// URL carries a host before the path; everything after the first
    // slash of the path is what we want the tail of.
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((_, tail)) if !tail.is_empty() => tail,
        // The root directory, or a bare name.
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_whole_directory_loses_the_scheme_and_host_of_an_osc_7_url() {
        let at = |pwd: &str| BlockInfo { pwd: pwd.to_owned(), ..BlockInfo::default() }.path();
        assert_eq!(at("file://host/home/dan/dev"), "/home/dan/dev");
        assert_eq!(at("file:///home/dan"), "/home/dan");
        assert_eq!(at("/srv/www"), "/srv/www");
        assert_eq!(at(""), "");
    }

    #[test]
    fn a_status_report_creates_then_replaces_one_record() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "working", "app": "cargo", "msg": "building",
                       "progress": 40, "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert_eq!(info.status.len(), 1);
        assert_eq!(info.status[0].state, State::Working);
        assert_eq!(info.status[0].progress, Some(40));

        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "done", "app": "cargo",
                       "updated_at": "2026-12-05T10:00:05Z"},
            "reason": "report",
        })));
        assert_eq!(info.status.len(), 1, "a report replaces its record");
        assert_eq!(info.status[0].state, State::Done);
        // The new record replaces the old one whole, so a field the latest
        // report left out is gone rather than kept.
        assert_eq!(info.status[0].progress, None);
        assert_eq!(info.status[0].msg, "");
    }

    #[test]
    fn the_events_id_wins_over_the_records_own() {
        // The root record leaves its own `id` out; the event always carries it.
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "working", "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert_eq!(info.status[0].id, "");

        info.apply_status_change(Some(&json!({
            "id": "build/test",
            "record": {"state": "working", "updated_at": "2026-12-05T10:00:01Z"},
            "reason": "report",
        })));
        assert_eq!(info.status.len(), 2);
        assert_eq!(info.status[1].id, "build/test");
    }

    #[test]
    fn records_stay_sorted_with_each_parent_before_its_children() {
        let mut info = BlockInfo::default();
        for id in ["build/test", "", "build"] {
            info.apply_status_change(Some(&json!({
                "id": id,
                "record": {"state": "working", "updated_at": "2026-12-05T10:00:00Z"},
                "reason": "report",
            })));
        }
        let ids: Vec<&str> = info.status.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["", "build", "build/test"]);
    }

    #[test]
    fn a_removal_drops_the_records_it_names() {
        let mut info = BlockInfo::default();
        for id in ["", "build", "build/test"] {
            info.apply_status_change(Some(&json!({
                "id": id,
                "record": {"state": "working", "updated_at": "2026-12-05T10:00:00Z"},
                "reason": "report",
            })));
        }
        info.apply_status_removal(Some(&json!({"ids": ["", "build/test"], "reason": "prompt"})));
        let ids: Vec<&str> = info.status.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["build"]);
    }

    #[test]
    fn the_headline_is_the_record_that_most_wants_a_person() {
        let mut info = BlockInfo::default();
        for (id, state) in [("a", "working"), ("b", "error"), ("c", "done")] {
            info.apply_status_change(Some(&json!({
                "id": id,
                "record": {"state": state, "updated_at": "2026-12-05T10:00:00Z"},
                "reason": "report",
            })));
        }
        assert_eq!(info.headline().unwrap().id, "b");

        // Blocked beats working, and an error beats blocked.
        info.apply_status_removal(Some(&json!({"ids": ["b"], "reason": "clear"})));
        info.apply_status_change(Some(&json!({
            "id": "d",
            "record": {"state": "blocked", "kind": "permission",
                       "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert_eq!(info.headline().unwrap().id, "d");
    }

    #[test]
    fn an_idle_terminal_has_no_headline() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "idle", "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert!(info.headline().is_none());
    }

    #[test]
    fn a_state_or_kind_we_do_not_know_falls_back() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "from_the_future", "kind": "also_new",
                       "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "a_new_reason",
        })));
        // An unknown state is idle, so it never raises a badge on its own.
        assert_eq!(info.status[0].state, State::Idle);
        assert_eq!(info.status[0].kind, Some(Blocked::Unknown));
        assert!(info.headline().is_none());
    }

    #[test]
    fn a_summary_names_the_program_and_what_it_is_doing() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "working", "effective_app": "cargo", "msg": "building",
                       "progress": 40, "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert_eq!(info.headline().unwrap().summary(), "cargo: building 40%");

        info.apply_status_change(Some(&json!({
            "id": "deploy",
            "record": {"state": "blocked", "kind": "auth", "app": "terraform",
                       "title": "sign in", "updated_at": "2026-12-05T10:00:01Z"},
            "reason": "report",
        })));
        assert_eq!(
            info.headline().unwrap().summary(),
            "terraform deploy: sign in (auth)"
        );
    }

    #[test]
    fn a_report_with_nothing_but_a_state_still_reads() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({
            "id": "",
            "record": {"state": "error", "updated_at": "2026-12-05T10:00:00Z"},
            "reason": "report",
        })));
        assert_eq!(info.headline().unwrap().summary(), "error");
    }

    #[test]
    fn ports_replace_the_whole_list_and_skip_protocols_we_do_not_know() {
        let mut info = BlockInfo::default();
        info.set_ports(Some(&json!({
            "status": "ok",
            "ports": [
                {"port": 3000, "address": "127.0.0.1", "protocol": "tcp",
                 "first_seen_at": "2026-12-05T10:00:00Z", "pid": 42},
                {"port": 9000, "address": "::", "protocol": "quic",
                 "first_seen_at": "2026-12-05T10:00:00Z"},
            ],
            "processes": [],
        })));
        assert_eq!(info.ports_status, PortsStatus::Ok);
        assert_eq!(info.ports.len(), 1);
        assert_eq!(info.ports[0].port, 3000);

        // The event carries the whole list, so an empty one clears it.
        info.set_ports(Some(&json!({"status": "ok", "ports": [], "processes": []})));
        assert!(info.ports.is_empty());
    }

    #[test]
    fn an_unknown_ports_status_is_treated_as_partial() {
        let mut info = BlockInfo::default();
        info.set_ports(Some(&json!({"status": "something_else", "ports": [],
                                    "processes": []})));
        assert_eq!(info.ports_status, PortsStatus::Partial);
    }

    #[test]
    fn a_label_prefers_the_title_and_falls_back_to_the_directory() {
        let mut info = BlockInfo::default();
        assert_eq!(info.label(), "");

        info.set_pwd(Some(&json!({"pwd": "file://studio/home/danny/dev/chicxulub"})));
        assert_eq!(info.label(), "chicxulub");

        info.set_pwd(Some(&json!({"pwd": "/home/danny/dev/rex/"})));
        assert_eq!(info.label(), "rex");

        info.set_title(Some(&json!({"title": "cargo test"})));
        assert_eq!(info.label(), "cargo test");

        // An empty title falls back again rather than showing nothing.
        info.set_title(Some(&json!({"title": ""})));
        assert_eq!(info.label(), "rex");
    }

    #[test]
    fn the_root_directory_is_its_own_label() {
        let mut info = BlockInfo::default();
        info.set_pwd(Some(&json!({"pwd": "/"})));
        assert_eq!(info.label(), "");
    }

    /// A shell with no shell integration reports no title and no directory,
    /// which is the ordinary case and used to leave every pane nameless.
    #[test]
    fn a_terminal_is_named_after_what_it_is_running() {
        let mut info = BlockInfo::default();
        info.set_process(Some(&json!({
            "child": {"pid": 100, "name": "zsh", "argv0": "-zsh",
                      "cwd": "/home/danny/dev/chicxulub"},
            "foreground": {"pid": 100, "name": "zsh", "argv0": "-zsh",
                           "cwd": "/home/danny/dev/chicxulub"},
        })));
        // Nothing is running: the shell is its own foreground process, so the
        // directory says more than "zsh" would.
        assert!(info.running().is_none());
        assert_eq!(info.label(), "chicxulub");

        // A command starts. Rex's own clients generate "the running program
        // and its directory", and so do we.
        info.set_foreground(Some(&json!({
            "foreground": {"pid": 200, "name": "hx", "argv0": "hx",
                           "cwd": "/home/danny/dev/chicxulub"},
        })));
        assert_eq!(info.running().map(Process::label), Some("hx"));
        assert_eq!(info.label(), "hx — chicxulub");

        // And when it exits, the directory comes back.
        info.set_foreground(Some(&json!({
            "foreground": {"pid": 100, "name": "zsh", "argv0": "-zsh",
                           "cwd": "/home/danny/dev/chicxulub"},
        })));
        assert_eq!(info.label(), "chicxulub");
    }

    #[test]
    fn a_title_a_program_set_still_wins() {
        let mut info = BlockInfo::default();
        info.set_process(Some(&json!({
            "child": {"pid": 100, "name": "zsh"},
            "foreground": {"pid": 200, "name": "hx", "argv0": "hx"},
        })));
        assert_eq!(info.label(), "hx");

        info.set_title(Some(&json!({"title": "edit: ui.rs"})));
        assert_eq!(info.label(), "edit: ui.rs", "a program that says so wins");
    }

    #[test]
    fn a_process_is_named_by_its_script_then_its_argv0_then_its_name() {
        let script = Process {
            pid: 1,
            name: "python3.12".into(),
            argv0: "python3".into(),
            script: "/home/danny/bin/deploy.py".into(),
            cwd: String::new(),
        };
        assert_eq!(script.label(), "deploy.py");

        // A login shell's leading dash is a convention, not its name.
        let login = Process { argv0: "-zsh".into(), ..script.clone() };
        let login = Process { script: String::new(), ..login };
        assert_eq!(login.label(), "zsh");

        let bare = Process {
            pid: 1,
            name: "cargo".into(),
            argv0: String::new(),
            script: String::new(),
            cwd: String::new(),
        };
        assert_eq!(bare.label(), "cargo");
    }

    #[test]
    fn a_reported_directory_is_preferred_to_where_the_process_is() {
        let mut info = BlockInfo::default();
        info.set_process(Some(&json!({
            "child": {"pid": 100, "name": "zsh"},
            "foreground": {"pid": 100, "name": "zsh", "cwd": "/home/danny/real"},
        })));
        assert_eq!(info.directory(), "real");

        // A program that reports one has said something deliberate.
        info.set_pwd(Some(&json!({"pwd": "file:///home/danny/reported"})));
        assert_eq!(info.directory(), "reported");
    }

    #[test]
    fn a_terminal_with_no_processes_left_is_nameless_rather_than_wrong() {
        let mut info = BlockInfo::default();
        info.set_process(Some(&json!({
            "child": {"pid": 100, "name": "zsh", "cwd": "/home/danny"},
            "foreground": {"pid": 100, "name": "zsh", "cwd": "/home/danny"},
        })));
        assert_eq!(info.label(), "danny");

        // The program exited: `foreground` is null and the child is gone.
        info.set_process(Some(&json!({"child": null, "foreground": null})));
        assert_eq!(info.label(), "");
    }

    #[test]
    fn a_malformed_payload_changes_nothing() {
        let mut info = BlockInfo::default();
        info.apply_status_change(Some(&json!({"id": "", "record": {"no": "state"}})));
        info.apply_status_change(None);
        info.apply_status_removal(Some(&json!({"ids": "not an array"})));
        info.set_ports(Some(&json!({"ports": "not an array"})));
        info.set_process(None);
        info.set_foreground(Some(&json!({"foreground": "not a process"})));
        assert_eq!(info, BlockInfo::default());
    }

    #[test]
    fn the_real_program_status_reply_lands_in_block_info() {
        let reply: Value = serde_json::from_str(
            r#"{"records":[{"state":"working","app":"cargo","effective_app":"cargo","msg":"Building chicxulub","updated_at":"2026-12-06T14:18:12.604672986-08:00","owner":{"pid":638291,"name":"bash"}}]}"#,
        )
        .unwrap();
        let mut info = BlockInfo::default();
        info.set_statuses(&reply);
        assert_eq!(info.status.len(), 1);
        let record = info.headline().expect("a headline record");
        assert_eq!(record.state, State::Working);
        assert_eq!(record.app, "cargo");
        assert_eq!(record.msg, "Building chicxulub");
    }
}
