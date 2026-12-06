//! The actions this client performs itself, and the keys it binds them to.
//!
//! Rex keeps the keymap: the client declares the actions it can perform and
//! the keys it ships with, the server stacks the configuration file and the
//! person's own shortcuts on top, and the resolved list comes back from
//! `client.keymap`. So the names here are not ours to invent — they are the
//! ones Rex's own clients use, so that a binding someone wrote in `init.lua`
//! for Rex for Mac means the same thing here.

use serde::Serialize;
use serde_json::{Value, json};

/// Where to put a new pane, or which way to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
    /// Whichever way leaves the better shape. Only for a split.
    Auto,
}

impl Direction {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// How far to move a pane's view of its scrollback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scroll {
    /// Rows. Negative goes back through the scrollback.
    Lines(f32),
    /// Screenfuls, where 0.5 is half a page.
    Pages(f32),
    Top,
    Bottom,
    /// To the previous or next shell prompt, from the OSC 133 marks a shell
    /// with integration leaves behind.
    Prompt { forward: bool },
}

/// One of the client's own actions, with its arguments already read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Split(Direction),
    ClosePane,
    ZoomPane,
    FocusPane(Direction),
    FocusNextPane,
    FocusPreviousPane,
    Paste,
    NewTab,
    CloseTab,
    NextTab,
    PreviousTab,
    /// Tabs count from 1, and -1 is the last.
    GotoTab(i64),
    Scroll(Scroll),
    UndoClose,
    /// Rebuild the focused pane's grid from the server's own screen.
    Resync,
    /// Send the key that ran this to the server, for a Lua function bound to
    /// it. The server reports every such binding under this name.
    ForwardKey,
}

impl Action {
    /// Reads an action by the name and arguments a binding carries.
    ///
    /// Returns `None` for a name this client doesn't perform, which is then
    /// the server's to run.
    pub fn parse(name: &str, args: Option<&Value>) -> Option<Self> {
        let direction = || {
            args?
                .get("direction")
                .and_then(Value::as_str)
                .and_then(Direction::parse)
        };
        let number = |key: &str, fallback: f32| {
            args.and_then(|args| args.get(key))
                .and_then(Value::as_f64)
                .map(|count| count as f32)
                .unwrap_or(fallback)
        };

        Some(match name {
            "pane.split" => Self::Split(direction()?),
            "pane.split.left" => Self::Split(Direction::Left),
            "pane.split.right" => Self::Split(Direction::Right),
            "pane.split.up" => Self::Split(Direction::Up),
            "pane.split.down" => Self::Split(Direction::Down),
            "pane.split.auto" => Self::Split(Direction::Auto),
            "pane.close" => Self::ClosePane,
            "pane.zoom" => Self::ZoomPane,
            "pane.focus" => Self::FocusPane(direction()?),
            "pane.focus.left" => Self::FocusPane(Direction::Left),
            "pane.focus.right" => Self::FocusPane(Direction::Right),
            "pane.focus.up" => Self::FocusPane(Direction::Up),
            "pane.focus.down" => Self::FocusPane(Direction::Down),
            "pane.focus_next" => Self::FocusNextPane,
            "pane.focus_previous" => Self::FocusPreviousPane,
            "pane.paste" => Self::Paste,
            "client.tab.new" => Self::NewTab,
            "client.tab.close" => Self::CloseTab,
            "client.tab.next" => Self::NextTab,
            "client.tab.previous" => Self::PreviousTab,
            "client.tab.goto" => {
                Self::GotoTab(args?.get("index").and_then(Value::as_i64)?)
            }
            "client.scroll.page_up" => Self::Scroll(Scroll::Pages(-1.0)),
            "client.scroll.page_down" => Self::Scroll(Scroll::Pages(1.0)),
            "client.scroll.lines" => Self::Scroll(Scroll::Lines(number("count", 1.0))),
            "client.scroll.pages" => Self::Scroll(Scroll::Pages(number("count", 1.0))),
            "client.scroll.top" => Self::Scroll(Scroll::Top),
            "client.scroll.bottom" => Self::Scroll(Scroll::Bottom),
            "client.prompt.previous" => Self::Scroll(Scroll::Prompt { forward: false }),
            "client.prompt.next" => Self::Scroll(Scroll::Prompt { forward: true }),
            "client.undo_close" => Self::UndoClose,
            "client.resync" => Self::Resync,
            "client.key.forward" => Self::ForwardKey,
            _ => return None,
        })
    }

    /// Whether holding the key down should run it again.
    fn repeats(&self) -> bool {
        matches!(self, Self::Scroll(_) | Self::FocusPane(_))
    }
}

/// One action, as `client.keymap` wants it declared.
///
/// The server keeps the list for `client.inspect` and `client.perform`, and
/// uses it to warn about a binding to an action no client has.
#[derive(Debug, Clone, Serialize)]
pub struct Declared {
    pub name: &'static str,
    pub kind: &'static str,
    pub title: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub category: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub repeats: bool,
}

fn declare(name: &'static str, title: &'static str, category: &'static str) -> Declared {
    Declared {
        name,
        kind: "client",
        title,
        category,
        args: None,
        repeats: Action::parse(name, None).is_some_and(|action| action.repeats()),
    }
}

/// The same, for an action that takes arguments.
fn declare_with(
    name: &'static str,
    title: &'static str,
    category: &'static str,
    args: Value,
) -> Declared {
    Declared { args: Some(args), ..declare(name, title, category) }
}

fn one_of(values: &[&str]) -> Value {
    json!({ "type": "string", "enum": values })
}

/// Every action this client performs, to declare to `client.keymap`.
pub fn catalogue() -> Vec<Declared> {
    let directions = one_of(&["left", "right", "up", "down"]);
    vec![
        declare_with(
            "pane.split",
            "Split Pane",
            "Pane",
            json!({
                "type": "object",
                "properties": {
                    "direction": one_of(&["left", "right", "up", "down", "auto"]),
                },
                "required": ["direction"],
            }),
        ),
        declare("pane.split.left", "Split Pane Left", "Pane"),
        declare("pane.split.right", "Split Pane Right", "Pane"),
        declare("pane.split.up", "Split Pane Up", "Pane"),
        declare("pane.split.down", "Split Pane Down", "Pane"),
        declare("pane.split.auto", "Split Pane Best Fit", "Pane"),
        declare("pane.close", "Close Pane", "Pane"),
        declare("pane.zoom", "Zoom Pane", "Pane"),
        declare_with(
            "pane.focus",
            "Focus Pane",
            "Pane",
            json!({
                "type": "object",
                "properties": { "direction": directions },
                "required": ["direction"],
            }),
        ),
        declare("pane.focus.left", "Focus Pane Left", "Pane"),
        declare("pane.focus.right", "Focus Pane Right", "Pane"),
        declare("pane.focus.up", "Focus Pane Up", "Pane"),
        declare("pane.focus.down", "Focus Pane Down", "Pane"),
        declare("pane.focus_next", "Focus Next Pane", "Pane"),
        declare("pane.focus_previous", "Focus Previous Pane", "Pane"),
        declare("pane.paste", "Paste into Pane", "Pane"),
        declare("client.tab.new", "New Tab", "Tab"),
        declare("client.tab.close", "Close Tab", "Tab"),
        declare("client.tab.next", "Show Next Tab", "Tab"),
        declare("client.tab.previous", "Show Previous Tab", "Tab"),
        declare_with(
            "client.tab.goto",
            "Go to Tab",
            "Tab",
            json!({
                "type": "object",
                "properties": { "index": { "type": "integer" } },
                "required": ["index"],
            }),
        ),
        declare("client.scroll.page_up", "Scroll Page Up", "View"),
        declare("client.scroll.page_down", "Scroll Page Down", "View"),
        declare_with(
            "client.scroll.lines",
            "Scroll by Lines",
            "View",
            json!({
                "type": "object",
                "properties": { "count": { "type": "integer" } },
                "required": ["count"],
            }),
        ),
        declare_with(
            "client.scroll.pages",
            "Scroll by Pages",
            "View",
            json!({
                "type": "object",
                "properties": { "count": { "type": "number" } },
                "required": ["count"],
            }),
        ),
        declare("client.scroll.top", "Scroll to Top", "View"),
        declare("client.scroll.bottom", "Scroll to Bottom", "View"),
        declare("client.prompt.previous", "Jump to Previous Prompt", "View"),
        declare("client.prompt.next", "Jump to Next Prompt", "View"),
        declare("client.undo_close", "Undo Close", "Session"),
        declare("client.resync", "Resync Terminal", "Pane"),
    ]
}

/// A key this client binds out of the box, as `client.keymap`'s `defaults`
/// wants it.
#[derive(Debug, Clone, Serialize)]
pub struct Bound {
    pub keys: Vec<&'static str>,
    pub action: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
}

fn bind(key: &'static str, action: &'static str) -> Bound {
    Bound { keys: vec![key], action, args: None }
}

fn bind_with(key: &'static str, action: &'static str, args: Value) -> Bound {
    Bound { keys: vec![key], action, args: Some(args) }
}

/// The keys this client ships with, beneath the configuration file and
/// anything a person set themselves.
///
/// `ctrl+shift` rather than Rex for Mac's `cmd`: on a Linux desktop `cmd` is
/// the window manager's, and a terminal must leave plain `ctrl` to the
/// programs running in it.
pub fn default_bindings() -> Vec<Bound> {
    let mut bound = vec![
        bind("ctrl+shift+d", "pane.split.right"),
        bind("ctrl+shift+e", "pane.split.down"),
        bind("ctrl+shift+enter", "pane.split.auto"),
        bind("ctrl+shift+w", "pane.close"),
        bind("ctrl+shift+z", "pane.zoom"),
        bind("ctrl+shift+left", "pane.focus.left"),
        bind("ctrl+shift+right", "pane.focus.right"),
        bind("ctrl+shift+up", "pane.focus.up"),
        bind("ctrl+shift+down", "pane.focus.down"),
        bind("ctrl+shift+]", "pane.focus_next"),
        bind("ctrl+shift+[", "pane.focus_previous"),
        bind("ctrl+shift+v", "pane.paste"),
        bind("ctrl+shift+t", "client.tab.new"),
        bind("ctrl+alt+w", "client.tab.close"),
        bind("ctrl+tab", "client.tab.next"),
        bind("ctrl+shift+tab", "client.tab.previous"),
        bind("shift+pageup", "client.scroll.page_up"),
        bind("shift+pagedown", "client.scroll.page_down"),
        bind("ctrl+shift+home", "client.scroll.top"),
        bind("ctrl+shift+end", "client.scroll.bottom"),
        bind("ctrl+alt+up", "client.prompt.previous"),
        bind("ctrl+alt+down", "client.prompt.next"),
        bind("ctrl+shift+u", "client.undo_close"),
        bind("ctrl+shift+r", "client.resync"),
    ];
    // Ctrl+Shift+1 through 9 go to a tab by its place, and 0 to the last.
    for (key, index) in [
        ("ctrl+shift+1", 1),
        ("ctrl+shift+2", 2),
        ("ctrl+shift+3", 3),
        ("ctrl+shift+4", 4),
        ("ctrl+shift+5", 5),
        ("ctrl+shift+6", 6),
        ("ctrl+shift+7", 7),
        ("ctrl+shift+8", 8),
        ("ctrl+shift+9", 9),
        ("ctrl+shift+0", -1),
    ] {
        bound.push(bind_with(key, "client.tab.goto", json!({ "index": index })));
    }
    bound
}

/// The `client.keymap` request this client makes.
pub fn keymap_request() -> Value {
    json!({
        "actions": catalogue(),
        "defaults": [{ "name": "default", "bindings": default_bindings() }],
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_default_binding_names_an_action_we_perform() {
        for bound in default_bindings() {
            assert!(
                Action::parse(bound.action, bound.args.as_ref()).is_some(),
                "{} is bound by default but not performed",
                bound.action
            );
        }
    }

    #[test]
    fn every_declared_action_can_be_read_back() {
        for declared in catalogue() {
            // An action that takes arguments can't be read without them, so
            // give it the ones its schema requires.
            let args = declared.args.as_ref().map(|schema| {
                let mut args = json!({});
                for (field, _) in schema["properties"].as_object().expect("properties") {
                    args[field] = match field.as_str() {
                        "direction" => json!("right"),
                        "index" => json!(2),
                        _ => json!(1),
                    };
                }
                args
            });
            assert!(
                Action::parse(declared.name, args.as_ref()).is_some(),
                "{} is declared but not performed",
                declared.name
            );
        }
    }

    #[test]
    fn an_action_this_client_does_not_have_is_the_servers() {
        // A block method, a block action, and a configuration file action.
        for name in [
            "com.superlogical.terminal.reset",
            "com.superlogical.terminal.write",
            "dev_layout",
        ] {
            assert_eq!(Action::parse(name, None), None, "{name}");
        }
    }

    #[test]
    fn arguments_are_read_from_the_binding() {
        assert_eq!(
            Action::parse("pane.split", Some(&json!({"direction": "down"}))),
            Some(Action::Split(Direction::Down))
        );
        assert_eq!(
            Action::parse("client.scroll.lines", Some(&json!({"count": -5}))),
            Some(Action::Scroll(Scroll::Lines(-5.0)))
        );
        assert_eq!(
            Action::parse("client.tab.goto", Some(&json!({"index": -1}))),
            Some(Action::GotoTab(-1))
        );
        // An action that needs arguments and has none is not performable.
        assert_eq!(Action::parse("pane.split", None), None);
        assert_eq!(Action::parse("client.tab.goto", None), None);
    }

    #[test]
    fn the_request_carries_the_actions_and_the_default_layer() {
        let request = keymap_request();
        assert!(request["actions"].as_array().is_some_and(|all| all.len() > 20));
        assert_eq!(request["defaults"][0]["name"], "default");
        assert!(request["defaults"][0]["bindings"].as_array().is_some());
        // The server rejects a top-level `bindings` list, and a client_id.
        assert!(request.get("bindings").is_none());
        assert!(request.get("client_id").is_none());
    }
}
