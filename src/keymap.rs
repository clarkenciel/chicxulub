//! Turning an iced key event into a `client.key` argument.
//!
//! The client sends keys, not escape sequences: the server runs Lua bindings
//! first and then encodes the key for the program, so there is no key encoder
//! here. Rex names a physical key after its W3C `KeyboardEvent.code` in
//! snake_case, and iced names the same key after the same code in PascalCase,
//! so the mapping is mostly mechanical. The exceptions are listed in
//! [`code_name`].

use iced::keyboard::key::{Code, Physical};
use iced::keyboard::{Key, Modifiers};
use serde::Serialize;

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
    let text = text.unwrap_or_default().to_owned();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn name(code: Code) -> String {
        code_name(Physical::Code(code))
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
}
