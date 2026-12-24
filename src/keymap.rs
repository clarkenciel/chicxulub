//! Turning an iced key event into a `client.key` argument.
//!
//! The client sends keys, not escape sequences: the server runs Lua bindings
//! first and then encodes the key for the program, so there is no key encoder
//! here. Rex names a physical key after its W3C `KeyboardEvent.code` in
//! snake_case, and iced names the same key after the same code in PascalCase,
//! so the mapping is mostly mechanical. The exceptions are listed in
//! [`code_name`].

use crate::actions::Action;
use iced::keyboard::key::{Code, Physical};
use iced::keyboard::{Key, Modifiers};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

/// What happened to a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyAction {
    Press,
    Release,
    Repeat,
}

/// The `key` argument of `client.key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyEvent {
    /// The physical key, named after its W3C code in snake_case.
    pub key: String,
    /// Modifiers held down, joined with `+` in the order Rex expects.
    pub mods: String,
    /// The modifiers the layout used to produce `text`.
    pub consumed_mods: String,
    /// The text the key typed. Empty for keys that type nothing.
    pub text: String,
    /// The code point the key types without shift, or 0.
    pub unshifted_codepoint: u32,
    /// True while the key is part of an unfinished composition.
    pub composing: bool,
    pub action: KeyAction,
}

/// Rex's name for a physical key. Returns `unidentified` for a key it has no
/// name for, which is what the server expects.
pub fn code_name(physical: Physical) -> String {
    let Physical::Code(code) = physical else {
        return "unidentified".to_owned();
    };

    // iced follows winit, which calls the Meta keys Super. Rex follows the W3C
    // code, which calls them Meta.
    match code {
        Code::SuperLeft => return "meta_left".to_owned(),
        Code::SuperRight => return "meta_right".to_owned(),
        _ => {}
    }

    snake_case(&format!("{code:?}"))
}

/// `KeyA` to `key_a`, `Digit1` to `digit_1`, `F1` to `f1`.
///
/// A separator goes before an uppercase letter that follows a lowercase letter
/// or a digit, and before a digit that follows a lowercase letter. That last
/// rule is why `Digit1` splits and `F1` doesn't.
fn snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous: Option<char> = None;

    for current in name.chars() {
        let boundary = match previous {
            Some(previous) => {
                (current.is_ascii_uppercase()
                    && (previous.is_ascii_lowercase() || previous.is_ascii_digit()))
                    || (current.is_ascii_digit() && previous.is_ascii_lowercase())
            }
            None => false,
        };
        if boundary {
            out.push('_');
        }
        out.extend(current.to_lowercase());
        previous = Some(current);
    }
    out
}

/// The modifiers held down, in the order Rex documents.
pub fn mods_string(modifiers: Modifiers) -> String {
    let mut parts = Vec::new();
    if modifiers.shift() {
        parts.push("shift");
    }
    if modifiers.control() {
        parts.push("ctrl");
    }
    if modifiers.alt() {
        parts.push("alt");
    }
    if modifiers.logo() {
        parts.push("super");
    }
    parts.join("+")
}

/// The text a key really typed, with control characters dropped.
///
/// iced takes its `text` from winit's `text_with_all_modifiers()`, so Ctrl+F
/// arrives as `U+0006` and Enter as `\r`. Those are *encodings* of a key, not
/// text the key typed, and passing them on makes the server encode the wrong
/// thing: given `key_f` + `ctrl` + text `U+0006` it emits `CSI 6;5u`, the Kitty
/// form of "ctrl + U+0006", instead of the plain `0x06` byte a shell reads as
/// `forward-char`. Left empty, the server encodes the key itself and gets it
/// right.
fn typed_text(text: Option<&str>) -> String {
    let text = text.unwrap_or_default();
    if text.chars().all(is_control) {
        return String::new();
    }
    text.to_owned()
}

/// C0 controls and DEL, which no key "types".
fn is_control(c: char) -> bool {
    (c as u32) < 0x20 || c == '\u{7f}'
}

/// The code point a key types without shift, or 0 when it types nothing.
fn unshifted_codepoint(key: &Key) -> u32 {
    match key {
        Key::Character(text) => text.chars().next().map_or(0, |c| {
            // `key` already has the layout applied, so lower-case it to get
            // what the key types unshifted.
            c.to_lowercase().next().unwrap_or(c) as u32
        }),
        _ => 0,
    }
}

/// Builds the `key` argument for `client.key`.
///
/// `consumed_mods` is approximated: the server wants the modifiers the layout
/// used to produce `text`, and shift is the only one we can tell from what iced
/// reports. A dead key or an input method would need more, which is why
/// `composing` is wired through.
pub fn key_event(
    physical: Physical,
    key: &Key,
    modifiers: Modifiers,
    text: Option<&str>,
    action: KeyAction,
) -> KeyEvent {
    let text = typed_text(text);
    let unshifted = unshifted_codepoint(key);

    let consumed = if modifiers.shift()
        && !text.is_empty()
        && text.chars().next().map(|c| c as u32) != Some(unshifted)
    {
        "shift".to_owned()
    } else {
        String::new()
    };

    KeyEvent {
        key: code_name(physical),
        mods: mods_string(modifiers),
        consumed_mods: consumed,
        text,
        unshifted_codepoint: unshifted,
        composing: false,
        action,
    }
}

// ---------------------------------------------------------------------------
// The keymap
// ---------------------------------------------------------------------------

/// One resolved binding, as `client.keymap` returns it.
///
/// `keys` has one element per key of a sequence, in the order pressed, each in
/// the server's own standard spelling.
#[derive(Debug, Clone, Deserialize)]
pub struct Binding {
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    pub keys: Vec<String>,
    pub action: String,
    #[serde(default)]
    pub args: Option<Value>,
    #[serde(default)]
    pub source: Option<String>,
    /// The mode this binding belongs to. A binding in a mode applies only
    /// while that mode is active, and this client enters none, so they are
    /// skipped.
    #[serde(default)]
    pub mode: Option<String>,
    /// The kind of block this binding belongs to, as its creator's name. The
    /// server matches the key and performs the action, so this client only has
    /// to leave the key alone while a block of that kind has focus.
    #[serde(default)]
    pub block_type: Option<String>,
}

/// Something the server wants shown about the keymap: a binding to an action
/// no client has, a key it couldn't read.
#[derive(Debug, Clone, Deserialize)]
pub struct Diagnostic {
    pub severity: String,
    pub message: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
}

/// The configuration file a keymap came from, and how to tell whether a
/// keymap already held is still current.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct KeymapConfig {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub exists: bool,
    /// The ID of the server process. A new value means the server restarted.
    #[serde(default)]
    pub instance_id: String,
    /// The SHA-256 of the configuration file. Empty when there is none.
    #[serde(default)]
    pub hash: String,
}

/// An action a key can be bound to, as the server describes it.
///
/// The reply lists the server's own: the configuration file's, then every
/// block creator's methods and actions. It never repeats the ones this client
/// declared, so the command palette holds both lists side by side.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ActionInfo {
    pub name: String,
    /// `client`, `lua`, or `block`.
    #[serde(default)]
    pub kind: String,
    /// What to show a person. A block *method* has none, and the reference
    /// says to bind it but not to show it in a menu.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub keywords: String,
    /// A JSON Schema of the arguments it takes, when it describes any.
    #[serde(default)]
    pub args: Option<Value>,
    #[serde(default)]
    pub source: Option<String>,
    /// The keys that perform it inside a block of its kind: the block's own
    /// defaults, as the configuration file changed them.
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    pub keys: Vec<ActionKey>,
}

/// One key that performs an action inside a block.
#[derive(Debug, Clone, Deserialize)]
pub struct ActionKey {
    /// The character the key types, such as `G` or `ctrl+f`, or its name.
    pub key: String,
    #[serde(default)]
    pub args: Option<Value>,
}

impl ActionInfo {
    /// The keys that perform it with no arguments, spelled as an ordinary
    /// binding's are, for [`describe_keys`] and [`chip_keys`].
    pub fn own_keys(&self) -> Vec<Vec<String>> {
        self.keys
            .iter()
            .filter(|key| key.args.is_none())
            .map(|key| vec![block_key_as_binding(&key.key)])
            .collect()
    }

    /// The kind of block it is for, or `None` for a configuration file's own.
    pub fn block_type(&self) -> Option<&str> {
        (self.kind == "block").then(|| self.name.rsplit_once('.')).flatten().map(|(creator, _)| creator)
    }

    /// Whether it can be run with no arguments at all.
    ///
    /// A schema with required fields can't: the palette has nothing to put in
    /// them, and the server would refuse the call. Rex's own answer to those
    /// is a separate action per direction, such as `pane.split.left`, and
    /// those are what the palette lists.
    pub fn takes_no_arguments(&self) -> bool {
        let Some(schema) = &self.args else { return true };
        match schema.get("required").and_then(Value::as_array) {
            Some(required) => required.is_empty(),
            None => true,
        }
    }
}

/// What each key does for this client.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Keymap {
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    pub bindings: Vec<Binding>,
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    pub diagnostics: Vec<Diagnostic>,
    /// The server's own actions: the configuration file's, and each block
    /// creator's. Left out of the reply when there are none.
    #[serde(default, deserialize_with = "crate::session::null_as_empty")]
    pub actions: Vec<ActionInfo>,
    #[serde(default)]
    pub config: KeymapConfig,
}

impl Keymap {
    /// The keys bound to an action, in the order the server would try them,
    /// each ready to show a person.
    ///
    /// A binding in a mode is skipped, as the dispatcher skips it: this client
    /// enters no modes, so those keys never run.
    pub fn keys_for(&self, action: &str, args: Option<&Value>) -> Vec<String> {
        self.bound(action, args).map(|binding| describe_keys(&binding.keys)).collect()
    }

    /// The same bindings as [`Keymap::keys_for`], spelled for key chips: one
    /// list per binding, one lowercase entry per key of its sequence.
    pub fn chips_for(&self, action: &str, args: Option<&Value>) -> Vec<Vec<String>> {
        self.bound(action, args).map(|binding| chip_keys(&binding.keys)).collect()
    }

    fn bound<'a>(
        &'a self,
        action: &'a str,
        args: Option<&'a Value>,
    ) -> impl Iterator<Item = &'a Binding> {
        self.bindings
            .iter()
            .filter(move |binding| {
                // A block's own keys are listed with its action instead, and
                // written another way.
                binding.mode.is_none() && binding.block_type.is_none() && binding.action == action
            })
            .filter(move |binding| match (args, &binding.args) {
                // An action bound with arguments is a different thing on each
                // of them: `client.tab.goto` with 1 is not the key for 2.
                (Some(wanted), Some(held)) => held == wanted,
                (None, None) => true,
                _ => false,
            })
    }
}

impl Keymap {
    /// The binding a key would start, without starting it.
    ///
    /// The first key of a sequence counts, so this answers "is this key the
    /// keymap's or the program's", which is what the settings panel's probe
    /// asks. Bindings are in the order the server would try them, and the
    /// first that matches is the one that would run.
    ///
    /// A binding that belongs to a kind of block is not this client's to run,
    /// so it is not an answer.
    pub fn lookup(&self, pressed: &Pressed) -> Option<&Binding> {
        self.bindings.iter().find(|binding| {
            binding.mode.is_none()
                && binding.block_type.is_none()
                && binding
                    .keys
                    .first()
                    .is_some_and(|key| pressed.matches(&KeySpec::parse(key)))
        })
    }
}

/// A binding's keys as a person reads them: `Shift+Super+P`, or
/// `Ctrl+B then C` for a sequence.
pub fn describe_keys(keys: &[String]) -> String {
    let described: Vec<String> = keys.iter().map(|key| describe_key(key)).collect();
    described.join(" then ")
}

/// A binding's keys as key chips are labelled: one entry per key of the
/// sequence, in Linux's lowercase names (`ctrl+shift+c`, never a symbol for
/// Command).
pub fn chip_keys(keys: &[String]) -> Vec<String> {
    keys.iter().map(|key| describe_key(key).to_lowercase()).collect()
}

/// One key of a binding, from the server's spelling to a readable one.
///
/// Spellings the server couldn't read are kept as written, so they are shown
/// as written too — that is the only hint a person gets that the key does
/// nothing.
fn describe_key(key: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = key;
    while let Some((part, tail)) = rest.split_once('+') {
        if tail.is_empty() {
            break;
        }
        parts.push(
            match part {
                "ctrl" => "Ctrl",
                "alt" => "Alt",
                "shift" => "Shift",
                // The server's name for it is Command's; this platform's name
                // for the same key is Super.
                "cmd" => "Super",
                other => other,
            }
            .to_owned(),
        );
        rest = tail;
    }
    parts.push(match rest {
        "esc" => "Esc".to_owned(),
        "enter" => "Enter".to_owned(),
        "tab" => "Tab".to_owned(),
        "space" => "Space".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Delete".to_owned(),
        "insert" => "Insert".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "pageup" => "Page Up".to_owned(),
        "pagedown" => "Page Down".to_owned(),
        "up" => "\u{2191}".to_owned(),
        "down" => "\u{2193}".to_owned(),
        "left" => "\u{2190}".to_owned(),
        "right" => "\u{2192}".to_owned(),
        // A physical key, named by its W3C code. `[Digit1]` reads better as
        // the digit it usually is, with the brackets kept so it is clear the
        // key is named by its place.
        other => match other.strip_prefix('[').and_then(|name| name.strip_suffix(']')) {
            Some(code) => format!("[{code}]"),
            None => other.to_uppercase(),
        },
    });
    parts.join("+")
}

/// One key of a binding, read from the server's spelling of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySpec {
    pub mods: Modifiers,
    pub key: KeyRef,
}

/// Which key a binding names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRef {
    /// A physical key, written `[KeyD]`, or a named key such as `pageup`.
    /// Both come down to a W3C code in snake case, which is what
    /// [`code_name`] gives for a pressed key.
    Code(String),
    /// A character the key types without shift, which follows the keyboard
    /// layout. Bindings match on the unshifted code point.
    Char(char),
    /// A spelling the server kept as written because it couldn't read it, or
    /// one this client doesn't know. It matches nothing, so the key goes to
    /// the program as usual.
    Unreadable,
}

impl KeySpec {
    /// Reads one key of a binding.
    ///
    /// The spellings are the server's own standard ones, which a probe against
    /// a live server settled: modifiers `ctrl`, `alt`, `shift` and `cmd` in
    /// that order, then a character, a named key, or a physical key in square
    /// brackets. Anything else is [`KeyRef::Unreadable`].
    pub fn parse(spelling: &str) -> Self {
        let mut mods = Modifiers::empty();
        let mut rest = spelling;

        // Modifiers are separated by `+`, and so is a `+` key, so a part is a
        // modifier only while something follows it.
        while let Some((part, tail)) = rest.split_once('+') {
            if tail.is_empty() {
                break;
            }
            match part {
                "ctrl" => mods |= Modifiers::CTRL,
                "alt" => mods |= Modifiers::ALT,
                "shift" => mods |= Modifiers::SHIFT,
                // The server spells the Super key `cmd`, whatever the
                // platform calls it.
                "cmd" => mods |= Modifiers::LOGO,
                // A lock or a side, which this client doesn't match on, or a
                // name it doesn't know.
                _ => return Self { mods, key: KeyRef::Unreadable },
            }
            rest = tail;
        }

        Self { mods, key: KeyRef::parse(rest) }
    }
}

impl KeyRef {
    fn parse(name: &str) -> Self {
        if let Some(code) = name.strip_prefix('[').and_then(|name| name.strip_suffix(']')) {
            return Self::Code(snake_case(code));
        }
        if let Some(code) = named_code(name) {
            return Self::Code(code.to_owned());
        }
        let mut chars = name.chars();
        match (chars.next(), chars.next()) {
            (Some(one), None) => Self::Char(one),
            _ => Self::Unreadable,
        }
    }
}

/// The W3C code a named key stands for.
///
/// Short: the server reads a character, one of these names, or a physical key
/// in brackets, and nothing else — which a probe against a live server
/// settled. `capslock` and the numpad keys are *not* among them, so a binding
/// for one has to name it as `[CapsLock]`.
fn named_code(name: &str) -> Option<&'static str> {
    Some(match name {
        "esc" => "escape",
        "enter" => "enter",
        "tab" => "tab",
        "space" => "space",
        "backspace" => "backspace",
        "delete" => "delete",
        "insert" => "insert",
        "home" => "home",
        "end" => "end",
        "pageup" => "page_up",
        "pagedown" => "page_down",
        "up" => "arrow_up",
        "down" => "arrow_down",
        "left" => "arrow_left",
        "right" => "arrow_right",
        // f1 to f25, which are their own code names.
        _ => {
            let number = name.strip_prefix('f')?;
            let number: u8 = number.parse().ok()?;
            if !(1..=25).contains(&number) {
                return None;
            }
            return Some(F_KEYS[number as usize - 1]);
        }
    })
}

const F_KEYS: [&str; 25] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13",
    "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24", "f25",
];

/// A key of a block's, in the spelling an ordinary binding would have.
///
/// The two formats differ in how they treat a letter: a block's names the
/// character typed, so `G` is what a binding calls `shift+g`.
fn block_key_as_binding(key: &str) -> String {
    let (mods, name) = split_mods(key);
    let mut parts: Vec<&str> =
        mods.iter().map(|part| if *part == "super" { "cmd" } else { *part }).collect();
    let mut chars = name.chars();
    let name = match (chars.next(), chars.next()) {
        (Some(one), None) if one.is_uppercase() => {
            // `shift` comes before `cmd` in the server's order.
            let at = parts.iter().position(|part| *part == "cmd").unwrap_or(parts.len());
            parts.insert(at, "shift");
            one.to_lowercase().to_string()
        }
        _ => block_key_name(name).to_owned(),
    };
    parts.push(&name);
    parts.join("+")
}

/// The modifiers before a key's name, and the name, which can be `+` itself.
fn split_mods(spelling: &str) -> (Vec<&str>, &str) {
    let mut mods = Vec::new();
    let mut rest = spelling;
    while let Some((part, tail)) = rest.split_once('+') {
        if tail.is_empty() || part.is_empty() {
            break;
        }
        mods.push(part);
        rest = tail;
    }
    (mods, rest)
}

/// Names a block writes differently from a binding.
fn block_key_name(name: &str) -> &str {
    match name {
        "pgup" => "pageup",
        "pgdown" => "pagedown",
        "escape" => "esc",
        other => other,
    }
}

/// The key that was pressed, in the shape a binding is matched against.
#[derive(Debug, Clone)]
pub struct Pressed {
    pub code: String,
    pub unshifted: Option<char>,
    pub mods: Modifiers,
    /// The character it types with shift applied, which is what a block's
    /// own keys are written as.
    pub typed: Option<char>,
}

impl Pressed {
    pub fn new(physical: Physical, key: &Key, mods: Modifiers) -> Self {
        let unshifted = char::from_u32(unshifted_codepoint(key));
        let typed = match key {
            Key::Character(text) if mods.shift() => text.chars().next().map(|ch| {
                // A desktop may name the key without its shift. A letter's
                // other case is known; anything else needs `typing`.
                ch.to_uppercase().next().unwrap_or(ch)
            }),
            Key::Character(text) => text.chars().next(),
            _ => None,
        };
        Self { code: code_name(physical), unshifted, mods, typed }
    }

    /// The same key, with the text the desktop says it typed. Ctrl turns that
    /// into a control character, which names nothing.
    pub fn typing(mut self, text: Option<&str>) -> Self {
        if let Some(ch) = typed_text(text).chars().next() {
            self.typed = Some(ch);
        }
        self
    }

    /// Whether a block's own key is this one. A spelling this client can't
    /// read is not: the key then goes to the block all the same, unless a
    /// binding of the client's has it.
    fn matches_block_key(&self, spelling: &str) -> bool {
        let (names, name) = split_mods(spelling);
        let mut mods = Modifiers::empty();
        for part in names {
            mods |= match part {
                "ctrl" => Modifiers::CTRL,
                "alt" => Modifiers::ALT,
                "shift" => Modifiers::SHIFT,
                "super" => Modifiers::LOGO,
                _ => return false,
            };
        }
        match KeyRef::parse(block_key_name(name)) {
            KeyRef::Code(code) => code == self.code && mods == self.mods,
            // The character already says whether shift was held.
            KeyRef::Char(wanted) => {
                self.typed == Some(wanted)
                    && mods - Modifiers::SHIFT == self.mods - Modifiers::SHIFT
            }
            KeyRef::Unreadable => false,
        }
    }

    /// Whether this key is a modifier on its own, which starts nothing and
    /// finishes nothing.
    pub fn is_modifier(&self) -> bool {
        matches!(
            self.code.as_str(),
            "shift_left"
                | "shift_right"
                | "control_left"
                | "control_right"
                | "alt_left"
                | "alt_right"
                | "meta_left"
                | "meta_right"
                | "caps_lock"
                | "num_lock"
                | "fn"
                | "fn_lock"
        )
    }

    /// This key, spelled the way a binding for it would be written.
    ///
    /// The settings panel shows it for the last key pressed, which is the
    /// only way to find out what a desktop lets through: a Super chord the
    /// compositor took never arrives here at all, and nothing else in the
    /// client can tell that apart from a key that did nothing.
    pub fn spelling(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.mods.control() {
            parts.push("ctrl".to_owned());
        }
        if self.mods.alt() {
            parts.push("alt".to_owned());
        }
        if self.mods.shift() {
            parts.push("shift".to_owned());
        }
        if self.mods.logo() {
            parts.push("cmd".to_owned());
        }
        // A binding names the unshifted character when there is one, and the
        // physical key otherwise.
        parts.push(match self.unshifted {
            Some(ch) if !ch.is_control() && ch != ' ' => ch.to_string(),
            _ => named_spelling(&self.code)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("[{}]", pascal_case(&self.code))),
        });
        parts.join("+")
    }

    /// Whether a binding's key is this one.
    ///
    /// The modifiers must match exactly, except that a binding naming a
    /// character never carries the shift that produced it: Rex's own
    /// documentation says to "write the key without shift applied", so
    /// `ctrl+shift+=` is how a US layout spells plus.
    pub fn matches(&self, spec: &KeySpec) -> bool {
        if self.mods != spec.mods {
            return false;
        }
        match &spec.key {
            KeyRef::Code(code) => *code == self.code,
            KeyRef::Char(wanted) => self.unshifted == Some(*wanted),
            KeyRef::Unreadable => false,
        }
    }
}

/// What to do with a key.
#[derive(Debug, Clone, PartialEq)]
pub enum Dispatch {
    /// Nothing is bound to it: send it to the server, which runs its own Lua
    /// bindings and then gives it to the program.
    Send { prefix: Vec<String> },
    /// One of this client's own actions.
    Perform(Action),
    /// An action of the server's: one from the configuration file, or a
    /// block's. It goes through `client.action` so that it keeps its place
    /// among the keys typed around it.
    Server { action: String, args: Option<Value> },
    /// The first keys of a sequence. Nothing happens until it finishes.
    Pending,
}

/// Matches keys against the keymap, and remembers an unfinished sequence.
///
/// The server keeps no state between keys: waiting for the rest of a sequence
/// is the client's job.
#[derive(Debug, Default)]
pub struct Dispatcher {
    keymap: Arc<Keymap>,
    /// The keys of a sequence so far, in the server's spelling, so they can go
    /// back to it as `prefix`.
    pending: Vec<String>,
    /// The parsed form of `pending`, to match the next key against.
    matched: Vec<KeySpec>,
    /// The kind of block that has focus, as its creator's name.
    block_type: Option<String>,
}

impl Dispatcher {
    pub fn set_keymap(&mut self, keymap: Arc<Keymap>) {
        self.keymap = keymap;
        self.clear();
    }

    pub fn keymap(&self) -> &Keymap {
        &self.keymap
    }

    /// Says which kind of block the next keys are typed into.
    pub fn set_block_type(&mut self, block_type: Option<&str>) {
        if self.block_type.as_deref() != block_type {
            self.block_type = block_type.map(str::to_owned);
        }
    }

    /// Whether a sequence is half typed.
    pub fn is_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    fn clear(&mut self) {
        self.pending.clear();
        self.matched.clear();
    }

    /// What to do with a key press.
    pub fn dispatch(&mut self, pressed: &Pressed) -> Dispatch {
        // A modifier on its own is not a key a binding can name, and it must
        // not break a sequence that is half typed.
        if pressed.is_modifier() {
            return Dispatch::Send { prefix: Vec::new() };
        }

        let depth = self.matched.len();
        // The first binding this key could be the next step of, kept as the
        // binding spelled it so that the next key is matched against the same
        // thing and the server gets its own spelling back as `prefix`.
        let mut starts_longer: Option<(String, KeySpec)> = None;

        for binding in &self.keymap.bindings {
            // Modes are a set of bindings a client turns on; this one turns
            // none on, so a binding in one can never run.
            if binding.mode.is_some() || binding.keys.len() <= depth {
                continue;
            }
            if let Some(block_type) = &binding.block_type {
                // The block's own key, in its own block: the server matches it
                // and performs the action, or the block takes it as text. In
                // any other block it is not bound at all.
                if self.block_type.as_ref() == Some(block_type)
                    && pressed.matches_block_key(&binding.keys[depth])
                {
                    self.clear();
                    return Dispatch::Send { prefix: Vec::new() };
                }
                continue;
            }
            let specs: Vec<KeySpec> =
                binding.keys.iter().map(|key| KeySpec::parse(key)).collect();
            if specs[..depth] != self.matched[..] || !pressed.matches(&specs[depth]) {
                continue;
            }
            if binding.keys.len() > depth + 1 {
                // The key starts a longer sequence. Keep looking: a binding
                // further down the list may finish here instead.
                let spec = specs.into_iter().nth(depth).expect("just matched");
                starts_longer.get_or_insert((binding.keys[depth].clone(), spec));
                continue;
            }

            let prefix = binding.keys[..depth].to_vec();
            let action = binding.action.clone();
            let args = binding.args.clone();
            self.clear();
            return match Action::parse(&action, args.as_ref()) {
                // A key bound to a Lua function comes back under this name,
                // and the way to perform it is to send the key on with the
                // keys before it.
                Some(Action::ForwardKey) => Dispatch::Send { prefix },
                Some(action) => Dispatch::Perform(action),
                // An action of the server's. A sequence's earlier keys never
                // reach it: they only chose the action.
                None => Dispatch::Server { action, args },
            };
        }

        if let Some((spelling, spec)) = starts_longer {
            // Remember the key and wait for the rest.
            self.pending.push(spelling);
            self.matched.push(spec);
            return Dispatch::Pending;
        }

        // Nothing matched. A sequence that went nowhere ends here, and only
        // this last key goes to the program, as the server's own notes say.
        self.clear();
        Dispatch::Send { prefix: Vec::new() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::key::Named;

    fn name(code: Code) -> String {
        code_name(Physical::Code(code))
    }

    fn pressed(code: Code, key: Key, mods: Modifiers) -> Pressed {
        Pressed::new(Physical::Code(code), &key, mods)
    }

    fn spelled(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    #[test]
    fn a_binding_is_shown_the_way_this_platform_names_its_keys() {
        // The server's `cmd` is this platform's Super, whatever Rex for Mac
        // prints on the key.
        assert_eq!(describe_keys(&spelled(&["shift+cmd+p"])), "Shift+Super+P");
        assert_eq!(describe_keys(&spelled(&["alt+cmd+left"])), "Alt+Super+\u{2190}");
        assert_eq!(describe_keys(&spelled(&["cmd+pageup"])), "Super+Page Up");
        // A physical key keeps its brackets: it is bound by its place, not by
        // what the layout prints on it.
        assert_eq!(describe_keys(&spelled(&["cmd+[Digit1]"])), "Super+[Digit1]");
        // A sequence reads as one thing after another.
        assert_eq!(describe_keys(&spelled(&["ctrl+b", "s"])), "Ctrl+B then S");
        // A spelling the server couldn't read is shown as written, because
        // that is the only hint a person gets that the key does nothing.
        assert_eq!(describe_keys(&spelled(&["capslock"])), "CAPSLOCK");
    }

    #[test]
    fn a_pressed_key_is_spelled_the_way_a_binding_for_it_would_be() {
        // Modifiers in the server's own order, and the unshifted character.
        assert_eq!(
            pressed(Code::KeyP, Key::Character("P".into()), Modifiers::SHIFT | Modifiers::LOGO)
                .spelling(),
            "shift+cmd+p"
        );
        assert_eq!(
            pressed(Code::KeyD, Key::Character("d".into()), Modifiers::LOGO).spelling(),
            "cmd+d"
        );
        // A key that types nothing is named, and one with no name is given by
        // its place, which is exactly how a binding has to name it.
        assert_eq!(
            pressed(Code::PageUp, Key::Named(Named::PageUp), Modifiers::SHIFT).spelling(),
            "shift+pageup"
        );
        assert_eq!(
            pressed(Code::ArrowLeft, Key::Named(Named::ArrowLeft), Modifiers::ALT | Modifiers::LOGO)
                .spelling(),
            "alt+cmd+left"
        );
        assert_eq!(
            pressed(Code::CapsLock, Key::Named(Named::CapsLock), Modifiers::empty())
                .spelling(),
            "[CapsLock]"
        );
        assert_eq!(
            pressed(Code::F5, Key::Named(Named::F5), Modifiers::empty()).spelling(),
            "f5"
        );
    }

    #[test]
    fn a_key_can_be_looked_up_without_running_anything() {
        let keymap: Keymap = serde_json::from_value(serde_json::json!({
            "bindings": [
                {"keys": ["cmd+d"], "action": "pane.split.right", "source": "super"},
                {"keys": ["ctrl+b", "s"], "action": "ask_name"},
                {"keys": ["ctrl+shift+x"], "action": "pane.close", "mode": "resize"},
            ],
            "diagnostics": [],
        }))
        .expect("a keymap");

        let found = keymap
            .lookup(&pressed(Code::KeyD, Key::Character("d".into()), Modifiers::LOGO))
            .expect("the binding for it");
        assert_eq!(found.action, "pane.split.right");

        // The first key of a sequence counts: it is the keymap's, not the
        // program's, even though nothing runs yet.
        let found = keymap
            .lookup(&pressed(Code::KeyB, Key::Character("b".into()), Modifiers::CTRL))
            .expect("the start of the sequence");
        assert_eq!(found.keys.len(), 2);

        // A binding in a mode is one this client can never run.
        assert!(
            keymap
                .lookup(&pressed(
                    Code::KeyX,
                    Key::Character("x".into()),
                    Modifiers::CTRL | Modifiers::SHIFT
                ))
                .is_none()
        );
        // And a key nothing binds is the program's.
        assert!(
            keymap
                .lookup(&pressed(Code::KeyA, Key::Character("a".into()), Modifiers::empty()))
                .is_none()
        );
    }

    #[test]
    fn letters_digits_and_function_keys_follow_the_w3c_code() {
        assert_eq!(name(Code::KeyA), "key_a");
        assert_eq!(name(Code::KeyZ), "key_z");
        // A digit after a word splits, a digit after a lone letter doesn't.
        assert_eq!(name(Code::Digit0), "digit_0");
        assert_eq!(name(Code::Digit9), "digit_9");
        assert_eq!(name(Code::F1), "f1");
        assert_eq!(name(Code::F12), "f12");
        assert_eq!(name(Code::Numpad0), "numpad_0");
    }

    #[test]
    fn multi_word_codes_split_on_each_word() {
        assert_eq!(name(Code::ArrowDown), "arrow_down");
        assert_eq!(name(Code::BracketLeft), "bracket_left");
        assert_eq!(name(Code::IntlBackslash), "intl_backslash");
        assert_eq!(name(Code::PageDown), "page_down");
        assert_eq!(name(Code::CapsLock), "caps_lock");
        assert_eq!(name(Code::ContextMenu), "context_menu");
        assert_eq!(name(Code::AudioVolumeDown), "audio_volume_down");
        assert_eq!(name(Code::MediaPlayPause), "media_play_pause");
        assert_eq!(name(Code::NumpadMemoryAdd), "numpad_memory_add");
        assert_eq!(name(Code::LaunchApp1), "launch_app_1");
        assert_eq!(name(Code::FnLock), "fn_lock");
        assert_eq!(name(Code::NonConvert), "non_convert");
    }

    #[test]
    fn the_meta_keys_are_renamed_from_iceds_super() {
        // iced follows winit and calls these Super; Rex wants the W3C name.
        assert_eq!(name(Code::SuperLeft), "meta_left");
        assert_eq!(name(Code::SuperRight), "meta_right");
    }

    #[test]
    fn single_word_codes_are_just_lower_cased() {
        assert_eq!(name(Code::Enter), "enter");
        assert_eq!(name(Code::Tab), "tab");
        assert_eq!(name(Code::Space), "space");
        assert_eq!(name(Code::Escape), "escape");
        assert_eq!(name(Code::Backspace), "backspace");
        assert_eq!(name(Code::Fn), "fn");
    }

    #[test]
    fn an_unknown_physical_key_is_unidentified() {
        assert_eq!(
            code_name(Physical::Unidentified(
                iced::keyboard::key::NativeCode::Unidentified
            )),
            "unidentified"
        );
    }

    #[test]
    fn mods_are_joined_in_rexs_order() {
        let all = Modifiers::SHIFT | Modifiers::CTRL | Modifiers::ALT | Modifiers::LOGO;
        assert_eq!(mods_string(all), "shift+ctrl+alt+super");
        assert_eq!(mods_string(Modifiers::CTRL), "ctrl");
        assert_eq!(mods_string(Modifiers::empty()), "");
    }

    #[test]
    fn a_plain_letter_reports_its_text_and_unshifted_codepoint() {
        let event = key_event(
            Physical::Code(Code::KeyN),
            &Key::Character("n".into()),
            Modifiers::empty(),
            Some("n"),
            KeyAction::Press,
        );
        assert_eq!(event.key, "key_n");
        assert_eq!(event.text, "n");
        assert_eq!(event.unshifted_codepoint, 'n' as u32);
        assert_eq!(event.consumed_mods, "");
    }

    #[test]
    fn a_shifted_letter_reports_shift_as_consumed() {
        let event = key_event(
            Physical::Code(Code::KeyN),
            &Key::Character("N".into()),
            Modifiers::SHIFT,
            Some("N"),
            KeyAction::Press,
        );
        assert_eq!(event.text, "N");
        // The layout used shift to turn n into N.
        assert_eq!(event.unshifted_codepoint, 'n' as u32);
        assert_eq!(event.consumed_mods, "shift");
    }

    #[test]
    fn ctrl_combinations_type_nothing_but_keep_the_codepoint() {
        // Bindings such as ctrl+n match on the unshifted code point, so it has
        // to survive even when the key types no text.
        let event = key_event(
            Physical::Code(Code::KeyN),
            &Key::Character("n".into()),
            Modifiers::CTRL,
            None,
            KeyAction::Press,
        );
        assert_eq!(event.mods, "ctrl");
        assert_eq!(event.text, "");
        assert_eq!(event.unshifted_codepoint, 'n' as u32);
    }

    #[test]
    fn an_arrow_key_types_no_text() {
        let event = key_event(
            Physical::Code(Code::ArrowUp),
            &Key::Named(iced::keyboard::key::Named::ArrowUp),
            Modifiers::empty(),
            None,
            KeyAction::Press,
        );
        assert_eq!(event.key, "arrow_up");
        assert_eq!(event.text, "");
        assert_eq!(event.unshifted_codepoint, 0);
    }

    #[test]
    fn the_action_serializes_as_rex_spells_it() {
        assert_eq!(serde_json::to_string(&KeyAction::Press).unwrap(), "\"press\"");
        assert_eq!(serde_json::to_string(&KeyAction::Repeat).unwrap(), "\"repeat\"");
        assert_eq!(
            serde_json::to_string(&KeyAction::Release).unwrap(),
            "\"release\""
        );
    }

    #[test]
    fn a_ctrl_combination_types_no_text() {
        // iced reports winit's text_with_all_modifiers, so ctrl+f arrives as
        // U+0006. Passing that on makes the server emit CSI 6;5u instead of
        // the 0x06 byte a shell acts on.
        let event = key_event(
            Physical::Code(Code::KeyF),
            &Key::Character("f".into()),
            Modifiers::CTRL,
            Some("\u{6}"),
            KeyAction::Press,
        );
        assert_eq!(event.text, "", "the control character must not be sent as text");
        assert_eq!(event.key, "key_f");
        assert_eq!(event.mods, "ctrl");
        assert_eq!(event.unshifted_codepoint, 'f' as u32);
    }

    #[test]
    fn enter_tab_and_backspace_type_no_text_either() {
        for (code, named, raw) in [
            (Code::Enter, Named::Enter, "\r"),
            (Code::Tab, Named::Tab, "\t"),
            (Code::Backspace, Named::Backspace, "\u{8}"),
            (Code::Escape, Named::Escape, "\u{1b}"),
        ] {
            let event = key_event(
                Physical::Code(code),
                &Key::Named(named),
                Modifiers::empty(),
                Some(raw),
                KeyAction::Press,
            );
            assert_eq!(event.text, "", "{code:?} should carry no text");
        }
    }

    #[test]
    fn ordinary_text_still_comes_through() {
        for (ch, raw) in [("a", "a"), ("A", "A"), ("é", "é"), ("1", "1")] {
            let event = key_event(
                Physical::Code(Code::KeyA),
                &Key::Character(ch.into()),
                Modifiers::empty(),
                Some(raw),
                KeyAction::Press,
            );
            assert_eq!(event.text, raw);
        }
    }
}

#[cfg(test)]
mod keymap_tests {
    use super::*;
    use crate::actions::{Direction, Scroll};
    use serde_json::json;

    fn spec(spelling: &str) -> KeySpec {
        KeySpec::parse(spelling)
    }

    fn letter(ch: char, mods: Modifiers) -> Pressed {
        let code = format!("Key{}", ch.to_uppercase());
        Pressed {
            code: snake_case(&code),
            unshifted: Some(ch),
            mods,
            typed: Some(if mods.shift() { ch.to_ascii_uppercase() } else { ch }),
        }
    }

    fn named(code: Code, mods: Modifiers) -> Pressed {
        Pressed { code: code_name(Physical::Code(code)), unshifted: None, mods, typed: None }
    }

    #[test]
    fn a_spelling_splits_into_modifiers_and_a_key() {
        assert_eq!(
            spec("ctrl+shift+d"),
            KeySpec { mods: Modifiers::CTRL | Modifiers::SHIFT, key: KeyRef::Char('d') }
        );
        assert_eq!(spec("d"), KeySpec { mods: Modifiers::empty(), key: KeyRef::Char('d') });
        // `cmd` is what the server calls the Super key.
        assert_eq!(
            spec("cmd+k"),
            KeySpec { mods: Modifiers::LOGO, key: KeyRef::Char('k') }
        );
        assert_eq!(
            spec("ctrl+alt+shift+cmd+x"),
            KeySpec {
                mods: Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT | Modifiers::LOGO,
                key: KeyRef::Char('x'),
            }
        );
    }

    #[test]
    fn a_named_key_becomes_its_w3c_code() {
        assert_eq!(spec("pageup").key, KeyRef::Code("page_up".into()));
        assert_eq!(spec("esc").key, KeyRef::Code("escape".into()));
        assert_eq!(spec("up").key, KeyRef::Code("arrow_up".into()));
        assert_eq!(spec("f12").key, KeyRef::Code("f12".into()));
        assert_eq!(spec("shift+tab").key, KeyRef::Code("tab".into()));
    }

    #[test]
    fn a_physical_key_keeps_its_place_on_the_keyboard() {
        assert_eq!(spec("ctrl+[KeyD]").key, KeyRef::Code("key_d".into()));
        assert_eq!(spec("[ArrowUp]").key, KeyRef::Code("arrow_up".into()));
        assert_eq!(spec("[Numpad0]").key, KeyRef::Code("numpad_0".into()));
    }

    #[test]
    fn a_plus_key_is_not_a_modifier_separator() {
        assert_eq!(
            spec("ctrl++"),
            KeySpec { mods: Modifiers::CTRL, key: KeyRef::Char('+') }
        );
    }

    #[test]
    fn a_spelling_we_cannot_read_matches_nothing() {
        // The server keeps a spelling it can't read as written, and so do
        // names this client has no meaning for. Either way the key must
        // reach the program rather than do something arbitrary.
        for spelling in ["totally_not_a_key", "capslock", "ctrl+numpad_0", "hyper+d"] {
            let spec = spec(spelling);
            assert_eq!(spec.key, KeyRef::Unreadable, "{spelling}");
            assert!(!letter('d', spec.mods).matches(&spec), "{spelling}");
        }
    }

    #[test]
    fn a_letter_matches_the_key_it_types_unshifted() {
        let spec = spec("ctrl+shift+d");
        assert!(letter('d', Modifiers::CTRL | Modifiers::SHIFT).matches(&spec));
        // The same physical key on a layout that types something else is not
        // this binding: bindings follow the layout.
        assert!(!letter('e', Modifiers::CTRL | Modifiers::SHIFT).matches(&spec));
        // And the modifiers have to be exactly these.
        assert!(!letter('d', Modifiers::CTRL).matches(&spec));
        assert!(
            !letter('d', Modifiers::CTRL | Modifiers::SHIFT | Modifiers::ALT).matches(&spec)
        );
    }

    fn keymap(bindings: Value) -> Arc<Keymap> {
        Arc::new(
            serde_json::from_value(json!({
                "bindings": bindings,
                "diagnostics": [],
                "config": {"path": "init.lua", "exists": false, "generation": 1,
                           "instance_id": "i", "hash": ""},
            }))
            .expect("a keymap"),
        )
    }

    #[test]
    fn a_bound_key_performs_the_clients_own_action() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+shift+d"], "action": "pane.split.right"},
            {"keys": ["shift+pageup"], "action": "client.scroll.page_up"},
            {"keys": ["ctrl+shift+1"], "action": "client.tab.goto", "args": {"index": 1}},
        ])));

        assert_eq!(
            dispatcher.dispatch(&letter('d', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Perform(Action::Split(Direction::Right))
        );
        assert_eq!(
            dispatcher.dispatch(&named(Code::PageUp, Modifiers::SHIFT)),
            Dispatch::Perform(Action::Scroll(Scroll::Pages(-1.0)))
        );
        assert_eq!(
            dispatcher.dispatch(&letter('1', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Perform(Action::GotoTab(1))
        );
    }

    #[test]
    fn an_unbound_key_goes_to_the_server() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+shift+d"], "action": "pane.split.right"}
        ])));
        assert_eq!(
            dispatcher.dispatch(&letter('a', Modifiers::empty())),
            Dispatch::Send { prefix: Vec::new() }
        );
        assert_eq!(
            dispatcher.dispatch(&letter('d', Modifiers::CTRL)),
            Dispatch::Send { prefix: Vec::new() }
        );
    }

    /// The server matches a block's own keys, so this client only gets out of
    /// their way, and only while a block of that kind has focus.
    #[test]
    fn a_blocks_own_key_is_bound_only_in_its_own_kind_of_block() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+g"], "action": "com.example.rename", "block_type": "com.example"},
            {"keys": ["G"], "action": "com.example.last", "block_type": "com.example"},
            {"keys": ["ctrl+g"], "action": "pane.split.right"},
            {"keys": ["shift+g"], "action": "pane.split.down"},
        ])));
        let send = Dispatch::Send { prefix: Vec::new() };
        let ctrl_g = letter('g', Modifiers::CTRL);
        let shift_g = letter('g', Modifiers::SHIFT);

        // Anywhere else the binding isn't there, and the next one is.
        for elsewhere in [None, Some("com.superlogical.terminal")] {
            dispatcher.set_block_type(elsewhere);
            assert_eq!(
                dispatcher.dispatch(&ctrl_g),
                Dispatch::Perform(Action::Split(Direction::Right))
            );
            assert_eq!(
                dispatcher.dispatch(&shift_g),
                Dispatch::Perform(Action::Split(Direction::Down))
            );
        }

        // In its own block it comes before the client's, and goes to the server.
        dispatcher.set_block_type(Some("com.example"));
        assert_eq!(dispatcher.dispatch(&ctrl_g), send);
        // `G` is the character, which is `g` with shift and not `g` alone.
        assert_eq!(dispatcher.dispatch(&shift_g), send);
        assert_eq!(dispatcher.dispatch(&letter('g', Modifiers::empty())), send);
        assert!(!letter('g', Modifiers::empty()).matches_block_key("G"));
    }

    #[test]
    fn a_blocks_keys_are_read_as_the_characters_they_type() {
        // `?` is on a different key on every layout; the text says which.
        let slash = Pressed::new(
            Physical::Code(Code::Slash),
            &Key::Character("/".into()),
            Modifiers::SHIFT,
        );
        assert!(slash.typing(Some("?")).matches_block_key("?"));
        assert!(letter('k', Modifiers::LOGO).matches_block_key("super+k"));
        assert!(letter('k', Modifiers::LOGO).matches_block_key("super+[KeyK]"));
        assert!(!letter('k', Modifiers::empty()).matches_block_key("super+k"));
        // Ctrl types a control character, which is no name for a key.
        assert!(letter('f', Modifiers::CTRL).typing(Some("\u{6}")).matches_block_key("ctrl+f"));
        assert!(named(Code::PageDown, Modifiers::empty()).matches_block_key("pgdown"));
        assert!(named(Code::Enter, Modifiers::empty()).matches_block_key("enter"));
        assert!(!named(Code::Enter, Modifiers::empty()).matches_block_key("nonsense"));
    }

    #[test]
    fn an_actions_own_keys_are_shown_in_a_bindings_spelling() {
        let action: ActionInfo = serde_json::from_value(json!({
            "name": "com.example.rename", "kind": "block", "title": "Rename Note",
            "keys": [{"key": "G"}, {"key": "ctrl+f"}, {"key": "pgdown"}, {"key": "super+K"},
                     {"key": "x", "args": {"by": 2}}],
        }))
        .expect("an action");
        assert_eq!(action.block_type(), Some("com.example"));
        // The one with arguments does something else.
        assert_eq!(
            action.own_keys(),
            [["shift+g"], ["ctrl+f"], ["pagedown"], ["shift+cmd+k"]]
        );
    }

    #[test]
    fn an_action_this_client_does_not_have_goes_to_the_server_by_name() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+shift+r"], "action": "com.superlogical.terminal.reset"},
            {"keys": ["ctrl+shift+l"], "action": "dev_layout", "args": {"wide": true}},
        ])));

        assert_eq!(
            dispatcher.dispatch(&letter('r', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Server {
                action: "com.superlogical.terminal.reset".into(),
                args: None
            }
        );
        assert_eq!(
            dispatcher.dispatch(&letter('l', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Server {
                action: "dev_layout".into(),
                args: Some(json!({"wide": true}))
            }
        );
    }

    #[test]
    fn a_key_bound_to_a_lua_function_is_sent_on() {
        // The server reports every key bound to a Lua function as a binding
        // for `client.key.forward`, and the way to perform it is to send the
        // key.
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+shift+n"], "action": "client.key.forward"}
        ])));
        assert_eq!(
            dispatcher.dispatch(&letter('n', Modifiers::CTRL | Modifiers::SHIFT)),
            Dispatch::Send { prefix: Vec::new() }
        );
    }

    #[test]
    fn a_sequence_waits_for_its_last_key() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+b", "c"], "action": "client.tab.new"},
            {"keys": ["ctrl+b", "x"], "action": "pane.close"},
        ])));

        assert_eq!(
            dispatcher.dispatch(&letter('b', Modifiers::CTRL)),
            Dispatch::Pending
        );
        assert!(dispatcher.is_pending());
        // A modifier pressed in between is not part of the sequence.
        assert_eq!(
            dispatcher.dispatch(&named(Code::ShiftLeft, Modifiers::SHIFT)),
            Dispatch::Send { prefix: Vec::new() }
        );
        assert!(dispatcher.is_pending(), "a modifier must not break a sequence");
        assert_eq!(
            dispatcher.dispatch(&letter('c', Modifiers::empty())),
            Dispatch::Perform(Action::NewTab)
        );
        assert!(!dispatcher.is_pending());

        // The other branch of the same prefix.
        assert_eq!(dispatcher.dispatch(&letter('b', Modifiers::CTRL)), Dispatch::Pending);
        assert_eq!(
            dispatcher.dispatch(&letter('x', Modifiers::empty())),
            Dispatch::Perform(Action::ClosePane)
        );
    }

    #[test]
    fn a_sequence_bound_to_lua_sends_its_earlier_keys_as_a_prefix() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+b", "r"], "action": "client.key.forward"}
        ])));
        assert_eq!(dispatcher.dispatch(&letter('b', Modifiers::CTRL)), Dispatch::Pending);
        assert_eq!(
            dispatcher.dispatch(&letter('r', Modifiers::empty())),
            Dispatch::Send { prefix: vec!["ctrl+b".to_owned()] },
            "the server needs the keys before it, in its own spelling"
        );
    }

    #[test]
    fn a_sequence_that_goes_nowhere_sends_only_its_last_key() {
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+b", "c"], "action": "client.tab.new"}
        ])));
        assert_eq!(dispatcher.dispatch(&letter('b', Modifiers::CTRL)), Dispatch::Pending);
        assert_eq!(
            dispatcher.dispatch(&letter('q', Modifiers::empty())),
            Dispatch::Send { prefix: Vec::new() },
            "the keys of an abandoned sequence never reach the program"
        );
        assert!(!dispatcher.is_pending());
    }

    #[test]
    fn a_binding_on_a_key_wins_over_a_sequence_starting_with_it() {
        // The server keeps both and warns, so whichever it lists first is the
        // one to run.
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["ctrl+b"], "action": "pane.zoom"},
            {"keys": ["ctrl+b", "c"], "action": "client.tab.new"},
        ])));
        assert_eq!(
            dispatcher.dispatch(&letter('b', Modifiers::CTRL)),
            Dispatch::Perform(Action::ZoomPane)
        );
    }

    #[test]
    fn a_binding_in_a_mode_never_runs() {
        // Modes are a set of bindings a client turns on, and this one turns
        // none on, so the key belongs to the program.
        let mut dispatcher = Dispatcher::default();
        dispatcher.set_keymap(keymap(json!([
            {"keys": ["left"], "action": "pane.focus.left", "mode": "resize"}
        ])));
        assert_eq!(
            dispatcher.dispatch(&named(Code::ArrowLeft, Modifiers::empty())),
            Dispatch::Send { prefix: Vec::new() }
        );
    }

    #[test]
    fn a_null_binding_list_is_read_as_none() {
        // The reference documents these arrays as "array of objects or null".
        let keymap: Keymap = serde_json::from_value(json!({
            "bindings": null, "diagnostics": null, "config": {}
        }))
        .expect("a keymap with nulls");
        assert!(keymap.bindings.is_empty());
        assert!(keymap.diagnostics.is_empty());
    }

}

/// The server's own name for a key, given its W3C code. The reverse of
/// [`named_code`], for the keys it has a short name for.
fn named_spelling(code: &str) -> Option<&'static str> {
    Some(match code {
        "escape" => "esc",
        "enter" => "enter",
        "tab" => "tab",
        "space" => "space",
        "backspace" => "backspace",
        "delete" => "delete",
        "insert" => "insert",
        "home" => "home",
        "end" => "end",
        "page_up" => "pageup",
        "page_down" => "pagedown",
        "arrow_up" => "up",
        "arrow_down" => "down",
        "arrow_left" => "left",
        "arrow_right" => "right",
        _ => F_KEYS.iter().find(|name| **name == code).copied()?,
    })
}

/// `key_a` back to `KeyA`, so a physical key can be written the way a binding
/// writes it. The reverse of [`snake_case`].
fn pascal_case(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut upper = true;
    for ch in code.chars() {
        if ch == '_' {
            upper = true;
            continue;
        }
        if upper {
            out.extend(ch.to_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}
