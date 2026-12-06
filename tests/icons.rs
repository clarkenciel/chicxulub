//! The drawn icons, as pixels: each puts its own colour on screen, and only
//! its own. Colour and coverage assertions, no golden images.
//!
//! ```sh
//! cargo test --features snapshots --test icons
//! ```

#![cfg(feature = "snapshots")]

#[path = "common/snapshot.rs"]
mod snapshot;

use chicxulub::blockinfo::State;
use chicxulub::icons::{self, Glyph};
use chicxulub::theme::{self, Theme};
use iced::{Element, Rectangle};
use snapshot::{Render, render_widget};

const PAD: f32 = 8.0;

fn theme() -> Theme {
    Theme::dark()
}

fn boxed(size: f32, width: f32) -> Rectangle {
    Rectangle { x: PAD, y: PAD, width, height: size }
}

fn square(size: f32) -> Rectangle {
    boxed(size, size)
}

fn draw(name: &str, widget: Element<'_, ()>) -> Render {
    render_widget(name, theme().term_bg, PAD, widget)
}

#[test]
fn each_status_icon_shows_its_own_colour_and_no_other() {
    let t = theme();
    let cases = [
        (State::Working, "working", t.status_working),
        (State::Blocked, "blocked", t.status_blocked),
        (State::Done, "done", t.status_done),
        (State::Error, "error", t.status_error),
    ];
    for (state, label, own) in cases {
        let icon = icons::status_badge::<()>(state, &t).expect("a status icon");
        let render = draw(&format!("icon-status-{label}"), icon);
        let area = square(16.0);
        assert!(render.contains(area, own), "{label}: its own colour is missing{}", render.sketch());
        for (_, other_label, other) in cases.iter().filter(|(s, ..)| *s != state) {
            assert!(
                !render.contains(area, *other),
                "{label} icon shows the {other_label} colour{}",
                render.sketch()
            );
        }
        assert!(render.ink(area, t.term_bg) > 0.1, "{label} drew almost nothing");
    }
}

#[test]
fn idle_shows_nothing() {
    assert!(icons::status_badge::<()>(State::Idle, &theme()).is_none());
    // And an empty ground really is empty, so the other tests mean something.
    let render = draw("icon-idle-ground", iced::widget::Space::new().into());
    assert_eq!(render.ink(square(16.0), theme().term_bg), 0.0);
}

#[test]
fn blocked_icon_has_ink_dots_on_yellow() {
    let t = theme();
    let icon = icons::status_badge::<()>(State::Blocked, &t).unwrap();
    let render = draw("icon-blocked-dots", icon);
    let area = square(16.0);
    assert!(render.contains(area, t.pop_yellow), "no yellow{}", render.sketch());
    assert!(render.contains(area, t.pop_ink), "no pop_ink dots{}", render.sketch());
    // The dots sit in the middle of the bubble, so the centre column has ink.
    let centre = Rectangle { x: PAD + 6.0, y: PAD + 5.0, width: 4.0, height: 4.0 };
    assert!(render.contains(centre, t.pop_ink), "the middle dot is missing{}", render.sketch());
}

#[test]
fn done_check_is_stroke_only() {
    let t = theme();
    let icon = icons::status_badge::<()>(State::Done, &t).unwrap();
    let render = draw("icon-done-check", icon);
    let area = square(16.0);
    let ink = render.ink(area, t.term_bg);
    assert!(ink > 0.1 && ink < 0.5, "a check covers {ink:.2} of its box{}", render.sketch());
    // The inside of the V is empty: no fill between the strokes.
    let hollow = Rectangle { x: PAD + 6.0, y: PAD + 5.0, width: 2.0, height: 2.0 };
    assert_eq!(render.ink(hollow, t.term_bg), 0.0, "the check was filled{}", render.sketch());
}

#[test]
fn blocked_bubble_is_a_filled_block_unlike_the_check() {
    let t = theme();
    let bubble = draw("icon-fill-bubble", icons::status_badge::<()>(State::Blocked, &t).unwrap());
    let check = draw("icon-fill-check", icons::status_badge::<()>(State::Done, &t).unwrap());
    let area = square(16.0);
    assert!(bubble.ink(area, t.term_bg) > 2.0 * check.ink(area, t.term_bg));
}

#[test]
fn working_hammer_is_tilted() {
    // Rotated -35 degrees (anticlockwise) about (7.5, 8): the upright handle's
    // foot (7.5, 14.5) swings right, to about (11.2, 13.7), so the bottom-right
    // has more ink than the bottom-left.
    let t = theme();
    let render = draw("icon-working-tilt", icons::status_badge::<()>(State::Working, &t).unwrap());
    let ink = render.ink_bounds(square(16.0), t.term_bg).expect("a hammer");
    assert!(ink.height > 8.0 && ink.width > 6.0, "{ink:?}");
    let lower_left = Rectangle { x: PAD, y: PAD + 12.0, width: 6.0, height: 4.0 };
    let lower_right = Rectangle { x: PAD + 10.0, y: PAD + 12.0, width: 6.0, height: 4.0 };
    assert!(render.ink(lower_right, t.term_bg) > render.ink(lower_left, t.term_bg), "{}", render.sketch());
}

#[test]
fn every_glyph_draws_in_the_colour_it_was_given() {
    let t = theme();
    let color = t.fg;
    let all = [
        (Glyph::ChevronDown, "chevron-down"),
        (Glyph::ChevronUp, "chevron-up"),
        (Glyph::ChevronRight, "chevron-right"),
        (Glyph::Minimize, "minimize"),
        (Glyph::Maximize, "maximize"),
        (Glyph::Close, "close"),
        (Glyph::SidebarPanel, "sidebar"),
        (Glyph::Plus, "plus"),
        (Glyph::Palette, "palette"),
        (Glyph::SplitRight, "split-right"),
        (Glyph::SplitDown, "split-down"),
        (Glyph::Zoom, "zoom"),
    ];
    for (kind, label) in all {
        // Two sizes, to see the geometry scale with the box.
        for size in [14.0, 28.0] {
            let render = draw(
                &format!("icon-glyph-{label}-{size}"),
                icons::glyph::<()>(kind, size, theme::color(color)),
            );
            let area = square(size);
            assert!(render.contains(area, color), "{label}@{size} has no {color:?}{}", render.sketch());
            let ink = render.ink(area, t.term_bg);
            assert!(ink > 0.03, "{label}@{size} drew almost nothing ({ink:.3})");
            assert!(ink < 0.9, "{label}@{size} fills its whole box ({ink:.3})");
            // Nothing escapes the box it was given.
            let wider = Rectangle { x: 0.0, y: 0.0, width: size + 2.0 * PAD, height: size + 2.0 * PAD };
            let found = render.ink_bounds(wider, t.term_bg).unwrap();
            assert!(found.x >= PAD - 1.0 && found.y >= PAD - 1.0, "{label}@{size} leaks out: {found:?}");
            assert!(
                found.x + found.width <= PAD + size + 1.0 && found.y + found.height <= PAD + size + 1.0,
                "{label}@{size} leaks out: {found:?}"
            );
        }
    }
}

#[test]
fn filled_glyphs_are_heavier_than_stroked_ones() {
    let t = theme();
    let ink = |kind, name: &str| {
        draw(name, icons::glyph::<()>(kind, 14.0, theme::color(t.fg))).ink(square(14.0), t.term_bg)
    };
    assert!(ink(Glyph::Plus, "icon-weight-plus") > ink(Glyph::Close, "icon-weight-close"));
}

#[test]
fn stroke_width_scales_with_the_size() {
    // A 1.5-unit stroke is 1.5px at 14px and 3px at 28px, so the bigger
    // glyph's ink share stays comparable. An unscaled 1.5px stroke would leave
    // it near a quarter; antialiasing inflates the small one.
    let t = theme();
    let share = |size: f32, name: &str| {
        draw(name, icons::glyph::<()>(Glyph::SidebarPanel, size, theme::color(t.fg)))
            .ink(square(size), t.term_bg)
    };
    let (small, large) = (share(14.0, "icon-scale-small"), share(28.0, "icon-scale-large"));
    assert!(large > 0.6 * small && large < 1.2 * small, "{small:.3} vs {large:.3}");
}

#[test]
fn bell_is_yellow_and_eighteen_pixels() {
    let t = theme();
    let render = draw("icon-bell", icons::bell::<()>(theme::color(t.pop_yellow)));
    let area = square(18.0);
    assert!(render.contains(area, t.pop_yellow), "{}", render.sketch());
    let ink = render.ink_bounds(area, t.term_bg).unwrap();
    assert!(ink.height > 14.0 && ink.width > 11.0, "{ink:?}");
    assert!(!render.contains(area, t.pop_ink));
    // The clapper hangs below the lip, in the bottom-middle.
    let clapper = Rectangle { x: PAD + 7.0, y: PAD + 15.0, width: 4.0, height: 3.0 };
    assert!(render.ink(clapper, t.term_bg) > 0.0, "{}", render.sketch());
}

#[test]
fn pointer_is_an_accent_arrow_pointing_right() {
    let t = theme();
    let render = draw("icon-pointer", icons::pointer::<()>(&t));
    let area = boxed(13.0, 15.0);
    assert!(render.contains(area, t.accent), "{}", render.sketch());
    let ink = render.ink_bounds(area, t.term_bg).unwrap();
    assert!(ink.width > 11.0 && ink.height > 9.0, "{ink:?}");
    // Pointing right: the tip is on the right edge, vertically centred, and
    // the shaft's end (the left) is the wide part.
    let left_column = Rectangle { x: PAD, y: PAD, width: 3.0, height: 13.0 };
    let right_column = Rectangle { x: PAD + 12.0, y: PAD, width: 3.0, height: 13.0 };
    assert!(render.ink(left_column, t.term_bg) > render.ink(right_column, t.term_bg), "{}", render.sketch());
}
