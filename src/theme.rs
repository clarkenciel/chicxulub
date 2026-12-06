//! The design system's tokens (`docs/design-system/tokens.json`), dark theme.
//!
//! Values are transcribed from `tokens.css`; the tests at the bottom parse
//! `tokens.json` so the two cannot drift apart unnoticed. Only the dark theme
//! exists. A light one would be a second constructor next to [`Theme::dark`],
//! and call sites that read fields off a [`Theme`] would pick it up for free.

use crate::terminal::Rgb;
use iced::font::{Family, Weight};
use iced::{Color, Font, Shadow, Vector};

/// An [`Rgb`] as an opaque iced colour.
pub fn color(rgb: Rgb) -> Color {
    Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}

/// A hard-offset shadow: no blur, just a copy of the shape moved by an offset
/// and filled with one colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HardShadow {
    pub offset: [f32; 2],
    pub color: Rgb,
}

impl HardShadow {
    /// The same shadow as an iced one, with `blur_radius: 0.0`.
    pub fn to_iced(self) -> Shadow {
        Shadow {
            color: color(self.color),
            offset: Vector::new(self.offset[0], self.offset[1]),
            blur_radius: 0.0,
        }
    }
}

/// Every colour and shadow token of one theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    /// The window behind the panes: title bar, tab strip and the gaps between
    /// panes. Translucent so the compositor can blur the wallpaper through it.
    /// RGB part; the alpha is [`Theme::window_ground_alpha`].
    pub window_ground: Rgb,
    /// Alpha of `window_ground` (0.85 in dark).
    pub window_ground_alpha: f32,
    /// Opaque stand-in for `window_ground` when the compositor has no blur or
    /// translucency is off.
    pub chrome: Rgb,
    /// Surfaces that hold UI text: pane headers, the command palette, prompts,
    /// menus.
    pub bg: Rgb,
    /// Behind the terminal grid. ANSI colours and `fg` are checked against it.
    pub term_bg: Rgb,
    /// The active tab, the selected row in a list, kbd chips, notices.
    pub raised: Rgb,
    /// Text, and the ink outline on focused panes and pop shapes.
    pub fg: Rgb,
    /// Secondary text on bg, term-bg and raised: unfocused pane titles,
    /// categories, hints.
    pub muted: Rgb,
    /// Text on window-ground: inactive tab labels and the host's second line.
    pub chrome_muted: Rgb,
    /// Idle pane borders, dividers, input borders. Decorative only.
    pub line: Rgb,
    /// Keyboard focus rings and hyperlinks on hover. Never a fill behind text.
    pub accent: Rgb,
    /// The 2px keyboard focus ring, 2px outside the control (= `accent`).
    pub focus_ring: Rgb,
    /// Errors, a lost connection, the close control on hover. Outline or text
    /// only, never a fill.
    pub danger: Rgb,
    /// Something finished well: the done check mark. Stroke or text only.
    pub success: Rgb,
    /// Pop shadow: under the primary button.
    pub pop_pink: Rgb,
    /// Pop face: a blocked program, the current search match, the one primary
    /// button.
    pub pop_yellow: Rgb,
    /// Pop face: the working hammer.
    pub pop_cyan: Rgb,
    /// Text on a pop fill.
    pub pop_ink: Rgb,
    /// Selected cells in the terminal. Selected text is drawn in `fg`.
    pub selection_bg: Rgb,
    /// Every search match in the terminal, with `fg` text.
    pub search_match: Rgb,
    /// The match search is on, with `pop_ink` text and an `fg` outline
    /// (= `pop_yellow`).
    pub search_current: Rgb,
    /// The terminal cursor block, bar or underline (= `fg`).
    pub cursor: Rgb,
    /// The character under a block cursor (= `term_bg`).
    pub cursor_text: Rgb,
    /// Program Status working: the hammer icon's fill (= `pop_cyan`).
    pub status_working: Rgb,
    /// Program Status blocked: the speech bubble's fill (= `pop_yellow`).
    pub status_blocked: Rgb,
    /// Program Status done: a bare check mark (= `success`).
    pub status_done: Rgb,
    /// Program Status error: the Memphis x icon's fill (= `danger`).
    pub status_error: Rgb,
    /// ANSI 0..=15 as text on `term_bg`. 0 is kept dark on purpose because
    /// programs use black as a background; 7 likewise stays low in light.
    pub ansi: [Rgb; 16],
    /// Under the primary button.
    pub pop_shadow_sm: HardShadow,
    /// Under a pane or tab while it is dragged to a new place.
    pub pop_shadow_lg: HardShadow,
    /// Under floating layers, the palette, informational notices and the
    /// notification tray. Dark uses stone, not white ink.
    pub panel_shadow: HardShadow,
    /// Under surfaces that ask for input or a choice: prompts, context menus
    /// and the rail's tab selector.
    pub accent_shadow: HardShadow,
}

impl Theme {
    /// The dark theme.
    pub const fn dark() -> Self {
        let window_ground = [0x0c, 0x0a, 0x09];
        let chrome = [0x0c, 0x0a, 0x09];
        let bg = [0x1c, 0x19, 0x17];
        let term_bg = [0x1c, 0x19, 0x17];
        let fg = [0xf5, 0xf5, 0xf4];
        let accent = [0x60, 0xa5, 0xfa];
        let danger = [0xf8, 0x71, 0x71];
        let success = [0x4a, 0xde, 0x80];
        let pop_pink = [0xf4, 0x72, 0xb6];
        let pop_yellow = [0xfa, 0xcc, 0x15];
        let pop_cyan = [0x22, 0xd3, 0xee];
        Self {
            window_ground,
            window_ground_alpha: 0.85,
            chrome,
            bg,
            term_bg,
            raised: [0x29, 0x25, 0x24],
            fg,
            muted: [0xa8, 0xa2, 0x9e],
            chrome_muted: [0xa8, 0xa2, 0x9e],
            line: [0x44, 0x40, 0x3c],
            accent,
            focus_ring: accent,
            danger,
            success,
            pop_pink,
            pop_yellow,
            pop_cyan,
            pop_ink: [0x0c, 0x0a, 0x09],
            selection_bg: [0x1e, 0x40, 0xaf],
            search_match: [0x71, 0x3f, 0x12],
            search_current: pop_yellow,
            cursor: fg,
            cursor_text: term_bg,
            status_working: pop_cyan,
            status_blocked: pop_yellow,
            status_done: success,
            status_error: danger,
            ansi: [
                [0x57, 0x53, 0x4e],
                [0xf8, 0x71, 0x71],
                [0x4a, 0xde, 0x80],
                [0xfa, 0xcc, 0x15],
                [0x60, 0xa5, 0xfa],
                [0xf4, 0x72, 0xb6],
                [0x22, 0xd3, 0xee],
                [0xd6, 0xd3, 0xd1],
                [0x8f, 0x87, 0x81],
                [0xfc, 0xa5, 0xa5],
                [0x86, 0xef, 0xac],
                [0xfd, 0xe0, 0x47],
                [0x93, 0xc5, 0xfd],
                [0xf9, 0xa8, 0xd4],
                [0x67, 0xe8, 0xf9],
                [0xfa, 0xfa, 0xf9],
            ],
            pop_shadow_sm: HardShadow { offset: [3.0, 3.0], color: pop_pink },
            pop_shadow_lg: HardShadow { offset: [4.0, 4.0], color: pop_cyan },
            panel_shadow: HardShadow { offset: [4.0, 4.0], color: [0x57, 0x53, 0x4e] },
            accent_shadow: HardShadow { offset: [4.0, 4.0], color: accent },
        }
    }

    /// `window_ground` with its alpha, for a translucent window.
    pub fn window_ground_color(&self) -> Color {
        let [r, g, b] = self.window_ground;
        Color::from_rgba8(r, g, b, self.window_ground_alpha)
    }

    /// `chrome` as an iced colour: window ground when it can't be translucent.
    pub fn chrome_color(&self) -> Color {
        color(self.chrome)
    }
}

/// Spacing scale, in logical pixels.
pub mod space {
    /// Inside chips and badges; between a glyph and its label.
    pub const S1: f32 = 4.0;
    /// The pane gap and window padding; between tabs and controls.
    pub const S2: f32 = 8.0;
    /// Pane header and tab side padding.
    pub const S3: f32 = 12.0;
    /// Palette and prompt padding.
    pub const S4: f32 = 16.0;
    /// Between groups in a prompt or dialog.
    pub const S6: f32 = 24.0;
    /// Empty-state padding.
    pub const S8: f32 = 32.0;
}

/// Radii, sizes and opacities, in logical pixels.
pub mod metrics {
    /// Every control: tabs, buttons, badges, kbd chips, inputs.
    pub const RADIUS_POP: f32 = 4.0;
    /// Panes, floating layers, the palette and prompts.
    pub const RADIUS_PANE: f32 = 8.0;
    /// The integrated title bar: host, tabs, palette button, window controls.
    pub const TITLEBAR_HEIGHT: f32 = 44.0;
    /// Tabs and window controls inside the title bar.
    pub const TAB_HEIGHT: f32 = 32.0;
    /// A pane's header row.
    pub const PANE_HEADER_HEIGHT: f32 = 32.0;
    /// The gap between panes and around the pane area; also the resize hit area.
    pub const PANE_GAP: f32 = 8.0;
    /// Padding between a pane's border and its terminal grid.
    pub const PANE_INSET: f32 = 8.0;
    /// The command palette and prompts.
    pub const PALETTE_WIDTH: f32 = 560.0;
    /// Fixed width of a floating Notice.
    pub const NOTICE_WIDTH: f32 = 360.0;
    /// A tab's widest; longer titles end in an ellipsis.
    pub const TAB_MAX_WIDTH: f32 = 240.0;
    /// A minimized floating layer's tab entry and stale records.
    pub const OPACITY_HIDDEN: f32 = 0.6;
    /// Disabled buttons and actions that do not apply.
    pub const OPACITY_DISABLED: f32 = 0.3;
}

/// The UI font: "Noto Sans" (weight is set per style).
pub const FONT_SANS: Font = Font {
    family: Family::Name("Noto Sans"),
    weight: Weight::Normal,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// The terminal font: "Hack".
pub const FONT_MONO: Font = Font {
    family: Family::Name("Hack"),
    weight: Weight::Normal,
    stretch: iced::font::Stretch::Normal,
    style: iced::font::Style::Normal,
};

/// One named step of the type scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Family and weight together.
    pub font: Font,
    /// Font size in logical pixels.
    pub size: f32,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// CSS-style numeric weight (400, 600, ...), as in tokens.json.
    pub weight: u16,
}

const fn weighted(base: Font, weight: u16) -> Font {
    Font {
        weight: match weight {
            600 => Weight::Semibold,
            700 => Weight::Bold,
            800 => Weight::ExtraBold,
            _ => Weight::Normal,
        },
        ..base
    }
}

const fn style(base: Font, weight: u16, size: f32, line_height: f32) -> TextStyle {
    TextStyle { font: weighted(base, weight), size, line_height, weight }
}

/// Prompt and dialog titles, empty states.
pub const HEADING: TextStyle = style(FONT_SANS, 700, 18.0, 24.0);
/// Pane header titles and the active tab.
pub const PANE_TITLE: TextStyle = style(FONT_SANS, 600, 13.0, 16.0);
/// Inactive tabs, palette rows, notices, menus.
pub const BODY: TextStyle = style(FONT_SANS, 400, 13.0, 18.0);
/// The host's second line, palette categories, status words, owner notes.
pub const SMALL: TextStyle = style(FONT_SANS, 400, 11.0, 14.0);
/// Labels on a pop fill: the primary button.
pub const POP_LABEL: TextStyle = style(FONT_SANS, 800, 13.0, 16.0);
/// The terminal grid: Plasma's fixed-width default, Hack 10pt.
pub const TERMINAL: TextStyle = style(FONT_MONO, 400, 13.33, 16.0);
/// Key chips in the palette and hints.
pub const KBD: TextStyle = style(FONT_MONO, 400, 11.0, 14.0);

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    const TOKENS: &str = include_str!("../docs/design-system/tokens.json");

    fn tokens() -> Value {
        serde_json::from_str(TOKENS).expect("tokens.json parses")
    }

    fn hex(text: &str) -> Rgb {
        let digits = text.strip_prefix('#').unwrap_or_else(|| panic!("not a hex colour: {text}"));
        let n = u32::from_str_radix(digits, 16).unwrap();
        [(n >> 16) as u8, (n >> 8) as u8, n as u8]
    }

    /// Pixels out of "4px" / "13.33px".
    fn px(text: &str) -> f32 {
        text.trim_end_matches("px").parse().unwrap()
    }

    /// The dark value of a token entry, following `{alias}` references.
    fn dark_value(all: &[Value], entry: &Value) -> Value {
        let value = &entry["value"];
        let value = if value.is_object() { &value["dark"] } else { value };
        if let Some(alias) = value.as_str().and_then(|v| v.strip_prefix('{')) {
            let alias = alias.trim_end_matches('}');
            let target = all.iter().find(|t| t["name"] == alias).expect("alias target");
            return dark_value(all, target);
        }
        value.clone()
    }

    fn by_name(theme: &Theme, name: &str) -> Rgb {
        let ansi = |n: &str| theme.ansi[n.parse::<usize>().unwrap()];
        if let Some(n) = name.strip_prefix("ansi-") {
            return ansi(n);
        }
        match name {
            "chrome" => theme.chrome,
            "bg" => theme.bg,
            "term-bg" => theme.term_bg,
            "raised" => theme.raised,
            "fg" => theme.fg,
            "muted" => theme.muted,
            "chrome-muted" => theme.chrome_muted,
            "line" => theme.line,
            "accent" => theme.accent,
            "focus-ring" => theme.focus_ring,
            "danger" => theme.danger,
            "success" => theme.success,
            "pop-pink" => theme.pop_pink,
            "pop-yellow" => theme.pop_yellow,
            "pop-cyan" => theme.pop_cyan,
            "pop-ink" => theme.pop_ink,
            "selection-bg" => theme.selection_bg,
            "search-match" => theme.search_match,
            "search-current" => theme.search_current,
            "cursor" => theme.cursor,
            "cursor-text" => theme.cursor_text,
            "status-working" => theme.status_working,
            "status-blocked" => theme.status_blocked,
            "status-done" => theme.status_done,
            "status-error" => theme.status_error,
            other => panic!("token {other} has no field in Theme"),
        }
    }

    #[test]
    fn every_dark_colour_matches_tokens_json() {
        let theme = Theme::dark();
        let json = tokens();
        let all = json["color"]["tokens"].as_array().unwrap();
        let mut checked = 0;
        for entry in all {
            let name = entry["name"].as_str().unwrap();
            let value = dark_value(all, entry);
            let value = value.as_str().unwrap();
            if name == "window-ground" {
                assert_eq!(value, "rgba(12, 10, 9, 0.85)");
                assert_eq!(theme.window_ground, [12, 10, 9]);
                assert_eq!(theme.window_ground_alpha, 0.85);
                continue;
            }
            assert_eq!(by_name(&theme, name), hex(value), "token {name}");
            checked += 1;
        }
        assert_eq!(checked, all.len() - 1);
    }

    #[test]
    fn aliases_follow_their_targets() {
        let t = Theme::dark();
        assert_eq!(t.status_working, t.pop_cyan);
        assert_eq!(t.status_blocked, t.pop_yellow);
        assert_eq!(t.status_done, t.success);
        assert_eq!(t.status_error, t.danger);
        assert_eq!(t.focus_ring, t.accent);
        assert_eq!(t.cursor, t.fg);
        assert_eq!(t.cursor_text, t.term_bg);
        assert_eq!(t.search_current, t.pop_yellow);
    }

    #[test]
    fn window_ground_is_translucent() {
        let c = Theme::dark().window_ground_color();
        assert_eq!(c.a, 0.85);
        assert_eq!(Theme::dark().chrome_color().a, 1.0);
    }

    #[test]
    fn shadows_match_tokens_json() {
        let json = tokens();
        let all = json["shadow"]["tokens"].as_array().unwrap();
        let theme = Theme::dark();
        for entry in all {
            let name = entry["name"].as_str().unwrap();
            let value = dark_value(all, entry);
            let parts: Vec<&str> = value.as_str().unwrap().split_whitespace().collect();
            assert_eq!(parts[2], "0", "{name} has a blur");
            let expect = HardShadow { offset: [px(parts[0]), px(parts[1])], color: hex(parts[3]) };
            let got = match name {
                "pop-shadow-sm" => theme.pop_shadow_sm,
                "pop-shadow-lg" => theme.pop_shadow_lg,
                "panel-shadow" => theme.panel_shadow,
                "accent-shadow" => theme.accent_shadow,
                other => panic!("shadow {other} unmapped"),
            };
            assert_eq!(got, expect, "{name}");
            assert_eq!(got.to_iced().blur_radius, 0.0);
        }
    }

    #[test]
    fn metrics_match_tokens_json() {
        let json = tokens();
        let mut expected: Vec<(String, f32)> = Vec::new();
        for group in ["spacing", "radius", "size", "opacity"] {
            for entry in json[group]["tokens"].as_array().unwrap() {
                let name = entry["name"].as_str().unwrap().to_owned();
                let value = entry["value"].as_str().unwrap();
                expected.push((name, px(value)));
            }
        }
        for (name, value) in expected {
            let ours = match name.as_str() {
                "space-1" => space::S1,
                "space-2" => space::S2,
                "space-3" => space::S3,
                "space-4" => space::S4,
                "space-6" => space::S6,
                "space-8" => space::S8,
                "radius-pop" => metrics::RADIUS_POP,
                "radius-pane" => metrics::RADIUS_PANE,
                "titlebar-height" => metrics::TITLEBAR_HEIGHT,
                "tab-height" => metrics::TAB_HEIGHT,
                "pane-header-height" => metrics::PANE_HEADER_HEIGHT,
                "pane-gap" => metrics::PANE_GAP,
                "pane-inset" => metrics::PANE_INSET,
                "palette-width" => metrics::PALETTE_WIDTH,
                "notice-width" => metrics::NOTICE_WIDTH,
                "tab-max-width" => metrics::TAB_MAX_WIDTH,
                "opacity-hidden" => metrics::OPACITY_HIDDEN,
                "opacity-disabled" => metrics::OPACITY_DISABLED,
                other => panic!("metric {other} unmapped"),
            };
            assert_eq!(ours, value, "{name}");
        }
    }

    #[test]
    fn type_scale_matches_tokens_json() {
        let json = tokens();
        let mut seen = 0;
        for group in json["type"]["groups"].as_array().unwrap() {
            let mono = group["family"] == "mono";
            for entry in group["styles"].as_array().unwrap() {
                let name = entry["name"].as_str().unwrap();
                let ours = match name {
                    "heading" => HEADING,
                    "pane-title" => PANE_TITLE,
                    "body" => BODY,
                    "small" => SMALL,
                    "pop-label" => POP_LABEL,
                    "terminal" => TERMINAL,
                    "kbd" => KBD,
                    other => panic!("type style {other} unmapped"),
                };
                assert_eq!(ours.size, px(entry["fontSize"].as_str().unwrap()), "{name}");
                assert_eq!(ours.line_height, px(entry["lineHeight"].as_str().unwrap()), "{name}");
                assert_eq!(u64::from(ours.weight), entry["fontWeight"].as_u64().unwrap(), "{name}");
                let family = if mono { Family::Name("Hack") } else { Family::Name("Noto Sans") };
                assert_eq!(ours.font.family, family, "{name}");
                seen += 1;
            }
        }
        assert_eq!(seen, 7);
    }

    fn luminance(rgb: Rgb) -> f64 {
        let lin = |c: u8| {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
    }

    /// WCAG 2 contrast ratio.
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn dark_theme_holds_the_contrast_the_readme_claims() {
        let t = Theme::dark();
        let at_least = |name: &str, fg: Rgb, bg: Rgb, min: f64| {
            let got = contrast(fg, bg);
            // The README rounds to one decimal (accent on raised is 5.97, pop-ink on
            // pink 7.46), so allow half of the last digit.
            assert!(got + 0.05 >= min, "{name}: {got:.2}:1, wanted {min}:1");
        };
        at_least("fg on term-bg", t.fg, t.term_bg, 16.0);
        for (name, ground) in [("bg", t.bg), ("term-bg", t.term_bg), ("raised", t.raised)] {
            at_least(&format!("muted on {name}"), t.muted, ground, 6.0);
        }
        at_least("accent on raised", t.accent, t.raised, 6.0);
        at_least("pop-ink on yellow", t.pop_ink, t.pop_yellow, 12.9);
        at_least("pop-ink on cyan", t.pop_ink, t.pop_cyan, 10.9);
        at_least("pop-ink on pink", t.pop_ink, t.pop_pink, 7.5);
        for index in (1..=6).chain(8..=15) {
            at_least(&format!("ansi-{index}"), t.ansi[index], t.term_bg, 4.5);
        }
    }
}
