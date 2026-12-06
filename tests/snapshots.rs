//! What the renderer actually draws.
//!
//! Every one of these would have failed on a bug that the model-level tests
//! passed through: a pane drawn at the canvas origin instead of its own, a
//! cursor and cell backgrounds swallowed by a clip region. They assert on
//! pixels, so the only way to pass is to put colour on the screen.
//!
//! ```sh
//! cargo test --features snapshots --test snapshots
//! ```
//!
//! Each test leaves a PNG in `target/snapshots/`; open one to see the frame it
//! checked. See [`common/snapshot.rs`] for the harness.

#![cfg(feature = "snapshots")]

#[path = "common/snapshot.rs"]
mod snapshot;

use chicxulub::session::{Pane, SessionView};
use chicxulub::terminal::Rgb;
use chicxulub::ui::{self, Message};
use iced::{Point, Rectangle};
use snapshot::{Grid, Scene, WINDOW, assert_filled, cell_bounds, inset, middle, pane_bounds};

/// The blocks of the captured three-way split, left to right.
const LEFT: &str = "block:01a24884-9214-7ca5-8204-4b46c19b9ef7";
const RIGHT_TOP: &str = "block:01a24884-924c-708c-9df6-abb117147514";
const RIGHT_BOTTOM: &str = "block:01a24884-927f-7e63-a3b2-d2a0421fa189";
const FLOATING: &str = "block:01a24884-f9a8-7434-8b6f-5a248433406b";

const RED: Rgb = [0xff, 0x00, 0x00];
const GREEN: Rgb = [0x00, 0xc0, 0x00];
const BLUE: Rgb = [0x00, 0x00, 0xff];
const YELLOW: Rgb = [0xf0, 0xd0, 0x20];
const INK: Rgb = [0xff, 0xff, 0xff];
const DARK: Rgb = [0x10, 0x10, 0x14];

/// The borders `src/ui.rs` draws round every pane.
const FOCUSED_BORDER: Rgb = [0x5b, 0x90, 0xd0];
const PLAIN_BORDER: Rgb = [0x30, 0x30, 0x38];

/// The captured `session.view`: two windows, a tiled layer split three ways, a
/// floating layer, and a zoom.
fn captured() -> SessionView {
    serde_json::from_str(include_str!("fixtures/view.json")).expect("the captured session.view")
}

/// The same view with the zoom cleared and the floating layer dropped, so all
/// three tiled panes are drawn side by side.
fn three_panes() -> SessionView {
    let mut view = captured();
    let window = &mut view.windows[0];
    window.zoomed_block_id = None;
    window.tiled_zoomed_block_id = None;
    window.layers.truncate(1);
    view
}

/// A window split top and bottom, with `focused` holding focus.
fn stacked(focused: &str) -> SessionView {
    serde_json::from_str(&format!(
        r#"{{"revision":1,"session_id":"session:snap","label":"snap",
             "active_window_id":"window:w",
             "windows":[{{"window_id":"window:w","label":"one",
               "focused_block_id":"{focused}",
               "layers":[{{"layer_id":"layer:l","kind":"tiled","bounds":[0,0,1,1],
                 "layout":{{"rect":[0,0,1,1],"split":{{"split_id":"split:s",
                   "direction":"vertical","ratio":0.5,
                   "before":{{"rect":[0,0,1,0.5],"block_id":"block:top"}},
                   "after":{{"rect":[0,0.5,1,0.5],"block_id":"block:bottom"}}}}}},
                 "blocks":[
                   {{"block_id":"block:top","creator_name":"com.superlogical.terminal"}},
                   {{"block_id":"block:bottom","creator_name":"com.superlogical.terminal"}}]}}]}}]}}"#
    ))
    .expect("a stacked view")
}

fn panes(view: &SessionView) -> Vec<Pane> {
    view.active_window().expect("an active window").panes()
}

/// Where a block's pane lands on screen.
fn bounds_of(view: &SessionView, block_id: &str) -> Rectangle {
    let pane = panes(view)
        .into_iter()
        .find(|pane| pane.block_id == block_id)
        .unwrap_or_else(|| panic!("{block_id} is not drawn"));
    pane_bounds(&pane, WINDOW)
}

/// A scene where every pane of `view` has a background of its own.
fn painted(view: SessionView, colors: &[(&str, Rgb)]) -> Scene {
    let mut scene = Scene::new()
        .sessions(&[("session:snap", "snap")], "session:snap")
        .resized(WINDOW)
        .view(view.clone());
    for (block_id, background) in colors {
        let bounds = bounds_of(&view, block_id);
        scene = scene.block(block_id, Grid::filling(bounds).background(*background));
    }
    scene
}

// ---------------------------------------------------------------------------

/// The one that two separate `with_clip` bugs would have failed: once because
/// every pane drew at the canvas origin, and once because the clip swallowed
/// every mesh inside it. Both left the grids perfectly correct.
#[test]
fn every_pane_draws_in_its_own_rectangle() {
    let view = three_panes();
    let scene = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    );
    let render = scene.render("three-panes");

    for (block_id, background, what) in [
        (LEFT, RED, "the left pane"),
        (RIGHT_TOP, GREEN, "the top-right pane"),
        (RIGHT_BOTTOM, BLUE, "the bottom-right pane"),
    ] {
        assert_filled(
            &render,
            middle(bounds_of(&view, block_id)),
            background,
            what,
        );
    }
}

/// A pane's own background covers its whole rectangle, right out to the border.
#[test]
fn a_panes_background_reaches_its_edges() {
    let view = three_panes();
    let render = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    )
    .render("pane-edges");

    let bounds = bounds_of(&view, RIGHT_BOTTOM);
    // Two pixels inside the border on every side.
    assert_filled(
        &render,
        inset(bounds, 2.0),
        BLUE,
        "the bottom-right pane's full rectangle",
    );
}

/// The cursor is a rectangle, and rectangles are exactly what the clip bug
/// dropped. Nothing else is drawn, so the top-left cell is the cursor or
/// nothing at all.
#[test]
fn the_cursor_is_drawn_in_the_top_left_cell() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block(
            "block:top",
            Grid::filling(bounds).background(DARK).foreground(INK),
        )
        .block(
            "block:bottom",
            Grid::filling(bounds_of(&view, "block:bottom")).background(DARK),
        );
    let render = scene.render("cursor");

    assert_filled(
        &render,
        inset(cell_bounds(bounds, 0, 0), 1.5),
        INK,
        "the cursor's cell",
    );
    assert_filled(
        &render,
        inset(cell_bounds(bounds, 2, 0), 1.5),
        DARK,
        "a cell the cursor is not in",
    );
}

/// A cell's own background, which is what an editor's selection is made of.
#[test]
fn a_cells_background_colour_is_drawn() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let render = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block(
            "block:top",
            Grid::filling(bounds)
                .background(DARK)
                .foreground(INK)
                // Two blank rows, then four cells of magenta, then a reset.
                .feed(b"\r\n\r\n\x1b[48;2;200;0;200m    \x1b[0m".to_vec()),
        )
        .block(
            "block:bottom",
            Grid::filling(bounds_of(&view, "block:bottom")).background(DARK),
        )
        .render("cell-background");

    for col in 0..4 {
        assert_filled(
            &render,
            inset(cell_bounds(bounds, col, 2), 1.5),
            [200, 0, 200],
            &format!("the coloured cell at column {col}"),
        );
    }
    assert_filled(
        &render,
        inset(cell_bounds(bounds, 6, 2), 1.5),
        DARK,
        "the cell past the colour",
    );
}

/// Glyphs reach the screen. A missing monospace font shows up here as a blank
/// row rather than as a silently empty terminal.
#[test]
fn text_reaches_the_screen() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let render = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block(
            "block:top",
            Grid::filling(bounds)
                .background(DARK)
                .foreground(INK)
                .feed(b"HELLO".to_vec()),
        )
        .block(
            "block:bottom",
            Grid::filling(bounds_of(&view, "block:bottom")).background(DARK),
        )
        .render("text");

    let (cell_w, cell_h) = ui::cell_size();
    let written = Rectangle {
        x: bounds.x,
        y: bounds.y,
        width: cell_w * 5.0,
        height: cell_h,
    };
    let ink = render.ink(written, DARK);
    assert!(
        ink > 0.05,
        "no glyphs were drawn for \"HELLO\": {:.1}% of the row is not background{}",
        ink * 100.0,
        render.sketch()
    );
    assert!(
        render.contains(written, INK),
        "the glyphs are not the foreground colour{}",
        render.sketch()
    );

    // The row below was never written to. A glyph's antialiased bottom edge
    // does reach into it, so what matters is that there is far less there
    // than on the row that was written.
    let empty = Rectangle {
        y: bounds.y + cell_h,
        ..written
    };
    let spill = render.ink(empty, DARK);
    assert!(
        spill < ink / 4.0,
        "the text landed on the wrong row: {:.1}% ink on the written row, \
         {:.1}% on the one below{}",
        ink * 100.0,
        spill * 100.0,
        render.sketch()
    );
}

/// Focus is visible. At the edge the two panes share, the lower pane draws
/// last, so the line there is its border and follows its focus.
#[test]
fn a_panes_border_brightens_when_it_has_focus() {
    for (focused, border, what) in [
        ("block:bottom", FOCUSED_BORDER, "focused"),
        ("block:top", PLAIN_BORDER, "unfocused"),
    ] {
        let view = stacked(focused);
        let bounds = bounds_of(&view, "block:bottom");
        let render = Scene::new()
            .resized(WINDOW)
            .view(view.clone())
            .block("block:top", Grid::filling(bounds).background(DARK))
            .block("block:bottom", Grid::filling(bounds).background(DARK))
            .render(&format!("border-{what}"));

        // A strip along the top edge of the lower pane, away from its corners.
        let edge = Rectangle {
            x: bounds.x + bounds.width * 0.25,
            y: bounds.y - 0.5,
            width: bounds.width * 0.5,
            height: 1.0,
        };
        assert!(
            render.contains(edge, border),
            "the {what} pane's border is not #{:02x}{:02x}{:02x}: found {:?}{}",
            border[0],
            border[1],
            border[2],
            render.colors(edge),
            render.sketch(),
        );
    }
}

/// A floating layer is drawn over the tiled one, at its own place.
#[test]
fn a_floating_layer_draws_over_the_tiled_panes() {
    let mut view = captured();
    view.windows[0].zoomed_block_id = None;
    view.windows[0].tiled_zoomed_block_id = None;

    let render = painted(
        view.clone(),
        &[
            (LEFT, RED),
            (RIGHT_TOP, GREEN),
            (RIGHT_BOTTOM, BLUE),
            (FLOATING, YELLOW),
        ],
    )
    .render("floating");

    let floating = bounds_of(&view, FLOATING);
    assert_filled(&render, middle(floating), YELLOW, "the floating pane");

    // The tiled pane it sits on is still itself everywhere else. The floating
    // layer covers the window from 0.2 to 0.7 across and 0.2 to 0.6 down, so
    // the bottom-left corner of the left pane is clear of it.
    let left = bounds_of(&view, LEFT);
    let corner = Rectangle {
        x: left.x + 8.0,
        y: left.y + left.height * 0.8,
        width: left.width * 0.1,
        height: left.height * 0.1,
    };
    assert_filled(&render, corner, RED, "the tiled pane beside the floating one");
}

/// A zoomed block fills the window, hiding the panes it was split with.
#[test]
fn a_zoomed_block_fills_the_window() {
    // The captured view zooms the left block in the tiled layer.
    let view = captured();
    let zoomed = view.windows[0]
        .tiled_zoomed_block_id
        .clone()
        .expect("a tiled zoom");
    assert_eq!(zoomed, LEFT);

    let render = painted(view.clone(), &[(LEFT, RED), (FLOATING, YELLOW)]).render("zoom");

    // Without the zoom this corner belongs to the bottom-right pane.
    let canvas = snapshot::canvas_bounds(WINDOW);
    let corner = Rectangle {
        x: canvas.x + canvas.width * 0.8,
        y: canvas.y + canvas.height * 0.8,
        width: canvas.width * 0.1,
        height: canvas.height * 0.1,
    };
    assert_filled(&render, corner, RED, "the zoomed block");
}

/// Clicking a pane asks the server to focus it. The canvas has no widget per
/// pane, so this is the only test that the click arithmetic matches the
/// drawing.
#[test]
fn clicking_a_pane_focuses_it() {
    let view = three_panes();
    let scene = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    );

    let target = bounds_of(&view, RIGHT_BOTTOM);
    let (render, messages, ()) = scene.act("click", |ui| {
        ui.point_at(Point::new(
            target.x + target.width / 2.0,
            target.y + target.height / 2.0,
        ));
        let _ = ui.simulate(iced_test::simulator::click());
    });

    let focused: Vec<String> = messages
        .iter()
        .filter_map(|message| match message {
            Message::FocusBlock(block_id) => Some(block_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        focused,
        vec![RIGHT_BOTTOM.to_owned()],
        "clicking the bottom-right pane should focus it{}",
        render.sketch()
    );
}

/// Before anything is connected the UI says so, in the tab strip and on the
/// canvas. An empty window used to be indistinguishable from a broken client.
#[test]
fn the_status_is_shown_while_nothing_is_attached() {
    let scene = Scene::new().resized(WINDOW);
    let (render, _, found) = scene.act("status", |ui| ui.find("connecting…").is_ok());
    assert!(found, "the tab strip should carry the status");

    // And the canvas draws it too, at its top-left corner.
    let canvas = snapshot::canvas_bounds(WINDOW);
    let corner = Rectangle {
        x: canvas.x,
        y: canvas.y,
        width: 200.0,
        height: 30.0,
    };
    let background = chicxulub::terminal::Palette::default().background;
    assert!(
        render.ink(corner, background) > 0.0,
        "the canvas should show the status too{}",
        render.sketch()
    );
}

/// A client that shows one of several sessions has to name the one it picked,
/// even when that session has no windows at all.
#[test]
fn the_session_strip_names_every_session() {
    let mut view = captured();
    view.windows.clear();
    view.active_window_id = None;

    let scene = Scene::new()
        .sessions(
            &[
                ("session:01a24884-9214-7963-aaaa-000000000001", "work"),
                ("session:01a24884-9214-7963-aaaa-000000000002", ""),
            ],
            "session:01a24884-9214-7963-aaaa-000000000001",
        )
        .resized(WINDOW)
        .view(view);

    let (_, _, (labelled, bare)) = scene.act("sessions", |ui| {
        (
            ui.find("work").is_ok(),
            // A session without a label shows a short form of its ID.
            ui.find("session 01a24884").is_ok(),
        )
    });
    assert!(labelled, "the labelled session should be named");
    assert!(bare, "an unlabelled session should still be named");
}

// ---------------------------------------------------------------------------
// Milestone 4: what the server knows about a terminal besides its screen
// ---------------------------------------------------------------------------

/// A block with one Program Status record in `state`.
fn reporting(state: &str, extra: serde_json::Value) -> chicxulub::blockinfo::BlockInfo {
    let mut info = chicxulub::blockinfo::BlockInfo::default();
    let mut record = serde_json::json!({"state": state, "updated_at": "2026-12-05T10:00:00Z"});
    for (key, value) in extra.as_object().expect("an object of extra fields") {
        record[key] = value.clone();
    }
    info.apply_status_change(Some(&serde_json::json!({"id": "", "record": record})));
    info
}

/// A quiet terminal shows nothing over its output, and a busy one shows a
/// badge in the colour of what it is doing.
#[test]
fn a_status_badge_appears_only_when_a_program_reports_one() {
    let view = three_panes();
    let bounds = bounds_of(&view, LEFT);

    // The badge sits in the pane's top-right corner, so that is where to look.
    let corner = Rectangle {
        x: bounds.x + bounds.width - 120.0,
        y: bounds.y + 2.0,
        width: 116.0,
        height: 20.0,
    };

    let quiet = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    )
    .render("badge-none");
    assert_eq!(
        quiet.ink(corner, RED),
        0.0,
        "an idle terminal should have nothing drawn over it{}",
        quiet.sketch()
    );

    let busy = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    )
    .info(
        LEFT,
        reporting("error", serde_json::json!({"app": "cargo", "msg": "build failed"})),
    )
    .render("badge-error");

    // `error` is drawn in the palette's red, which is not the pane's red.
    assert!(
        busy.contains(corner, [0xc8, 0x4c, 0x4c]),
        "an error should raise a badge in the pane's corner{}",
        busy.sketch()
    );
}

/// The badge's colour is the state's, so the four states are told apart at a
/// glance rather than by reading.
#[test]
fn each_state_has_its_own_badge_colour() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let corner = Rectangle {
        x: bounds.x + bounds.width - 200.0,
        y: bounds.y + 2.0,
        width: 196.0,
        height: 20.0,
    };

    for (state, badge) in [
        ("error", [0xc8u8, 0x4c, 0x4c]),
        ("blocked", [0xd4, 0xa0, 0x4f]),
        ("working", [0x5b, 0x90, 0xd0]),
        ("done", [0x7f, 0xb3, 0x5e]),
    ] {
        let render = Scene::new()
            .resized(WINDOW)
            .view(view.clone())
            .block("block:top", Grid::filling(bounds).background(DARK))
            .block(
                "block:bottom",
                Grid::filling(bounds_of(&view, "block:bottom")).background(DARK),
            )
            .info(
                "block:top",
                reporting(state, serde_json::json!({"app": "cargo"})),
            )
            .render(&format!("badge-state-{state}"));

        assert!(
            render.contains(corner, badge),
            "a {state} badge should be #{:02x}{:02x}{:02x}{}",
            badge[0],
            badge[1],
            badge[2],
            render.sketch()
        );
    }
}

/// Splitting a window is what makes a pane's own name worth the space it
/// costs; a single pane is already named by its tab.
#[test]
fn a_pane_is_named_only_when_it_shares_the_window() {
    let mut named = chicxulub::blockinfo::BlockInfo::default();
    named.set_pwd(Some(&serde_json::json!({"pwd": "/home/danny/dev/chicxulub"})));

    let split = three_panes();
    let bounds = bounds_of(&split, LEFT);
    let corner = Rectangle {
        x: bounds.x + bounds.width - 120.0,
        y: bounds.y + 2.0,
        width: 116.0,
        height: 20.0,
    };
    let many = painted(
        split.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)],
    )
    .info(LEFT, named.clone())
    .render("pane-name-split");
    assert!(
        many.ink(corner, RED) > 0.0,
        "a pane sharing its window should carry its name{}",
        many.sketch()
    );

    // The same block alone in its window: the tab names it, so the pane
    // doesn't.
    let alone = stacked("block:top");
    let mut only = alone.clone();
    only.windows[0].layers[0].layout = serde_json::from_str(
        r#"{"rect":[0,0,1,1],"block_id":"block:top"}"#,
    )
    .expect("a single-block layout");

    let single_bounds = bounds_of(&only, "block:top");
    let single_corner = Rectangle {
        x: single_bounds.x + single_bounds.width - 120.0,
        y: single_bounds.y + 2.0,
        width: 116.0,
        height: 20.0,
    };
    let one = Scene::new()
        .resized(WINDOW)
        .view(only.clone())
        .block("block:top", Grid::filling(single_bounds).background(RED))
        .info("block:top", named)
        .render("pane-name-single");
    assert_eq!(
        one.ink(single_corner, RED),
        0.0,
        "the only pane in a window should not be labelled over its output{}",
        one.sketch()
    );
}

/// A window tab shows what its focused terminal calls itself, because Rex
/// names a new window after its own ID.
#[test]
fn a_tab_is_named_after_its_focused_terminal() {
    let view = three_panes();
    let mut info = chicxulub::blockinfo::BlockInfo::default();
    info.set_title(Some(&serde_json::json!({"title": "cargo test"})));

    let scene = painted(view.clone(), &[(LEFT, RED)]).info(LEFT, info);
    let (_, _, (titled, fallback)) = scene.act("tab-title", |ui| {
        (
            ui.find("cargo test").is_ok(),
            // The window's own auto-generated label is gone from the tab.
            ui.find("Window b80f9ead").is_ok(),
        )
    });
    assert!(titled, "the tab should carry the terminal's title");
    assert!(!fallback, "the server's placeholder label should give way to it");
}

/// A dev server running in a pane is worth saying so, since nothing else on
/// screen does.
#[test]
fn a_listening_port_is_shown_on_its_pane() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");

    let mut info = chicxulub::blockinfo::BlockInfo::default();
    info.set_ports(Some(&serde_json::json!({
        "status": "ok",
        "ports": [{"port": 3000, "address": "127.0.0.1", "protocol": "tcp",
                   "first_seen_at": "2026-12-05T10:00:00Z"}],
        "processes": [],
    })));

    let render = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::filling(bounds).background(DARK))
        .block(
            "block:bottom",
            Grid::filling(bounds_of(&view, "block:bottom")).background(DARK),
        )
        .info("block:top", info)
        .render("ports");

    // The chip's own background, which is neither the pane's nor a state's.
    let corner = Rectangle {
        x: bounds.x + bounds.width - 120.0,
        y: bounds.y + 2.0,
        width: 116.0,
        height: 20.0,
    };
    assert!(
        render.contains(corner, [0x2a, 0x2a, 0x34]),
        "a listening port should raise a chip in the pane's corner{}",
        render.sketch()
    );
}

/// A label is "a name a person chooses", so a window someone named keeps its
/// name even when the terminal behind it has something to say.
#[test]
fn a_window_label_a_person_chose_beats_the_terminals_name() {
    let view = captured();
    // The capture's second window was renamed "Second"; its first still has
    // the label the server generated.
    let renamed = &view.windows[1];
    assert_eq!(renamed.label, "Second");
    let block = renamed.focused_block_id.clone().expect("a focused block");

    let mut info = chicxulub::blockinfo::BlockInfo::default();
    info.set_title(Some(&serde_json::json!({"title": "cargo test"})));

    let scene = painted(view.clone(), &[(LEFT, RED)]).info(&block, info);
    let (_, _, (chosen, overridden)) = scene.act("tab-chosen-label", |ui| {
        (ui.find("Second").is_ok(), ui.find("cargo test").is_ok())
    });
    assert!(chosen, "the name a person gave the window should stand");
    assert!(!overridden, "the terminal should not talk over it");
}


// ---------------------------------------------------------------------------
// Smooth scrolling
// ---------------------------------------------------------------------------

/// Fills `lines` rows, each with a background colour of its own, so a row can
/// be told from its neighbours by colour alone. Returns the bytes and the
/// colour of each line, oldest first.
fn striped(cols: usize, lines: usize) -> (Vec<u8>, Vec<Rgb>) {
    let palette = chicxulub::terminal::Palette::default();
    let mut bytes = Vec::new();
    let mut colors = Vec::new();
    for line in 0..lines {
        // Walk the 6×6×6 cube, so no two lines in a screenful match.
        let index = 16 + (line % 200) as u8;
        bytes.extend_from_slice(format!("\x1b[48;5;{index}m").as_bytes());
        bytes.extend(std::iter::repeat_n(b'#', cols));
        bytes.extend_from_slice(b"\x1b[0m\r\n");
        colors.push(palette.ansi[index as usize]);
    }
    (bytes, colors)
}

/// A window split in two, with the lower pane holding `lines` of striped
/// output and enough scrollback to scroll through.
fn scrollable_pane(lines: usize) -> (Scene, Rectangle, Rectangle) {
    let view = stacked("block:bottom");
    let above = bounds_of(&view, "block:top");
    let bounds = bounds_of(&view, "block:bottom");
    let grid = Grid::filling(bounds);
    let (bytes, _) = striped(grid.cols, lines);

    let scene = Scene::new()
        .resized(WINDOW)
        .view(view)
        .block("block:top", Grid::filling(above).background(DARK))
        .block(
            "block:bottom",
            Grid::filling(bounds).background(DARK).foreground(INK).feed(bytes),
        );
    (scene, bounds, above)
}

fn wheel(block_id: &str, pixels: f32) -> Message {
    Message::Wheel {
        block_id: block_id.to_owned(),
        delta: iced::mouse::ScrollDelta::Pixels { x: 0.0, y: pixels },
    }
}

/// The colour of a band of a pane, `y` pixels from its top.
fn band(render: &snapshot::Render, pane: Rectangle, y: f32, height: f32) -> Rgb {
    render
        .dominant(Rectangle {
            x: pane.x + 20.0,
            y: pane.y + y,
            width: pane.width - 40.0,
            height,
        })
        .0
}

/// The middle of a pane's row `row`.
fn row_color(render: &snapshot::Render, pane: Rectangle, row: usize) -> Rgb {
    let (_, cell_h) = ui::cell_size();
    band(render, pane, row as f32 * cell_h + cell_h * 0.3, cell_h * 0.4)
}

/// A whole-row scroll brings the line above into view and pushes the rest down.
#[test]
fn the_wheel_scrolls_back_through_the_scrollback() {
    let (mut scene, bounds, _) = scrollable_pane(60);
    let (_, cell_h) = ui::cell_size();

    let live = scene.render("scroll-live");
    let was_first = row_color(&live, bounds, 0);
    let was_second = row_color(&live, bounds, 1);

    scene.send_message(wheel("block:bottom", cell_h));
    let back = scene.render("scroll-one-row");

    for (row, before, what) in [(1, was_first, "first"), (2, was_second, "second")] {
        let found = row_color(&back, bounds, row);
        assert!(
            snapshot::near(found, before, snapshot::TOLERANCE),
            "the {what} row should have moved down one: expected {before:?} at row \
             {row}, found {found:?}{}",
            back.sketch()
        );
    }
    let lead = row_color(&back, bounds, 0);
    assert!(
        !snapshot::near(lead, was_first, snapshot::TOLERANCE)
            && !snapshot::near(lead, DARK, snapshot::TOLERANCE),
        "the top row should be the line from scrollback above the view, \
         found {lead:?}{}",
        back.sketch()
    );
}

/// The point of the exercise: a scroll of less than a row moves the grid by a
/// fraction of a cell, and the row above the view fills the gap it opens.
#[test]
fn a_fractional_scroll_moves_the_grid_by_part_of_a_row() {
    let (mut scene, bounds, _) = scrollable_pane(60);
    let (_, cell_h) = ui::cell_size();

    let live = scene.render("scroll-whole");
    let first = row_color(&live, bounds, 0);
    let second = row_color(&live, bounds, 1);
    assert!(
        !snapshot::near(first, second, snapshot::TOLERANCE),
        "the stripes have to differ for this test to say anything"
    );

    // A third of a row: too little to change which lines are on screen, and
    // enough to move every one of them down by six pixels.
    let step = (cell_h / 3.0).floor();
    scene.send_message(wheel("block:bottom", step));
    let render = scene.render("scroll-fraction");

    // The gap at the very top holds the row from scrollback, which is neither
    // of the rows that were there.
    let gap = band(&render, bounds, 1.0, step - 2.0);
    assert!(
        !snapshot::near(gap, first, snapshot::TOLERANCE)
            && !snapshot::near(gap, second, snapshot::TOLERANCE)
            && !snapshot::near(gap, DARK, snapshot::TOLERANCE),
        "the gap a fractional scroll opens should hold the row above the view, \
         not {first:?} or {second:?}: found {gap:?}{}",
        render.sketch()
    );

    // And what was the first row has moved down by exactly that much.
    let moved = band(&render, bounds, step + cell_h * 0.3, cell_h * 0.4);
    assert!(
        snapshot::near(moved, first, snapshot::TOLERANCE),
        "the first row should have moved down {step} pixels: expected \
         {first:?}, found {moved:?}{}",
        render.sketch()
    );
}

/// Nothing a fractional scroll cuts in half may escape its pane.
///
/// Backgrounds are clamped rectangles and glyphs are drawn inside a clip, and
/// this is what says both held: the pane above keeps its own colour right up
/// to the edge the two share, while the scrolled pane still fills its own.
#[test]
fn a_cut_row_stays_inside_its_pane() {
    let (mut scene, bounds, above) = scrollable_pane(60);
    let (_, cell_h) = ui::cell_size();

    scene.send_message(wheel("block:bottom", cell_h * 2.5));
    let render = scene.render("scroll-clipped");

    // The band just above the border the two panes share. The border is a
    // pixel wide, so the probe stops short of it.
    let probe = Rectangle {
        x: above.x + 20.0,
        y: above.y + above.height - cell_h - 2.0,
        width: above.width - 40.0,
        height: cell_h,
    };
    assert_filled(&render, probe, DARK, "the pane above a scrolled pane");

    // The scrolled pane's own last row is still drawn, so the clamping didn't
    // simply drop it.
    let last = band(&render, bounds, bounds.height - 4.0, 2.0);
    assert!(
        !snapshot::near(last, DARK, snapshot::TOLERANCE),
        "the scrolled pane's last row should still be drawn, found {last:?}{}",
        render.sketch()
    );
}

// ---------------------------------------------------------------------------
// Prompts from Lua actions
// ---------------------------------------------------------------------------

/// A question a Lua action asked is shown over the panes, and answering it
/// closes it. It has the keyboard while it is open, so it had better be the
/// thing on screen.
#[test]
fn a_prompt_is_shown_over_the_panes_and_answered() {
    let view = three_panes();
    let scene = painted(view, &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)])
        .prompt(snapshot::prompt_from(serde_json::json!({
            "call_id": "1",
            "action": "new_branch",
            "prompt": {
                "kind": "input",
                "title": "New branch",
                "placeholder": "feature/…",
                "value": "feature/",
                "confirm": "Create branch",
            },
            "timeout_ms": 300000,
        })));

    let (render, messages, found) = scene.act("prompt-input", |ui| {
        (
            ui.find("New branch").is_ok(),
            ui.find("Create branch").is_ok(),
            ui.find("new_branch").is_ok(),
        )
    });
    let (title, confirm, action) = found;
    assert!(title, "the question should be on screen");
    assert!(confirm, "so should the control that answers it");
    assert!(action, "and the action that asked, so it makes sense");
    assert!(messages.is_empty(), "drawing it answers nothing");

    // It covers the panes: the middle of the window is the card, not a
    // terminal's background.
    let middle_of_window = Rectangle {
        x: WINDOW.width * 0.4,
        y: WINDOW.height * 0.45,
        width: WINDOW.width * 0.2,
        height: WINDOW.height * 0.1,
    };
    for (background, what) in [(RED, "the left pane"), (GREEN, "a right pane")] {
        assert!(
            !render.contains(middle_of_window, background),
            "{what} shows through the prompt{}",
            render.sketch()
        );
    }
}

/// A `pick` prompt lists its items, and clicking one answers it.
#[test]
fn a_pick_prompt_lists_its_items_and_a_click_chooses_one() {
    let view = three_panes();
    let scene = painted(view, &[(LEFT, RED)]).prompt(snapshot::prompt_from(
        serde_json::json!({
            "call_id": "2",
            "action": "open_project",
            "prompt": {
                "kind": "pick",
                "title": "Open project",
                "items": [
                    {"id": "/src/rex", "title": "rex", "subtitle": "~/src/rex"},
                    {"id": "/src/chicxulub", "title": "chicxulub"},
                ],
            },
            "timeout_ms": 300000,
        }),
    ));

    let (_, messages, _) = scene.act("prompt-pick", |ui| {
        assert!(ui.find("Open project").is_ok(), "the question");
        assert!(ui.find("~/src/rex").is_ok(), "an item's second line");
        ui.click("chicxulub").expect("clicking the second item");
    });

    let answered = messages.iter().any(|message| {
        matches!(message, Message::PromptPicked(id) if id == "/src/chicxulub")
    });
    assert!(answered, "clicking an item should choose it: {messages:?}");
}

/// A key the keymap binds to one of this client's actions never reaches the
/// program, and asks the server for the action instead.
#[test]
fn a_bound_key_asks_for_its_action_instead_of_typing() {
    use chicxulub::actions::{Action, Direction};
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::Code;

    let view = stacked("block:top");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK));
    let mut wired = snapshot::Wired::new(scene);
    wired.keymap(serde_json::json!([
        {"keys": ["ctrl+shift+d"], "action": "pane.split.right"},
        {"keys": ["ctrl+shift+r"], "action": "com.superlogical.terminal.reset"},
    ]));

    wired.press(Code::KeyD, "d", Modifiers::CTRL | Modifiers::SHIFT);
    assert_eq!(
        wired.drain(),
        vec![Command::Act(Action::Split(Direction::Right))],
        "a bound key should ask for its action, and type nothing"
    );

    // An action this client doesn't have goes back to the server by name.
    wired.press(Code::KeyR, "r", Modifiers::CTRL | Modifiers::SHIFT);
    assert_eq!(
        wired.drain(),
        vec![Command::ServerAction {
            action: "com.superlogical.terminal.reset".to_owned(),
            args: None,
        }]
    );

    // And an unbound key is still the program's.
    wired.press(Code::KeyA, "a", Modifiers::empty());
    let sent = wired.drain();
    assert!(
        matches!(sent.as_slice(), [Command::Key { .. }]),
        "an unbound key should go to the program: {sent:?}"
    );
}

/// While a prompt is open the keyboard is its own: a key typed into the
/// question must not also reach the terminal behind it.
#[test]
fn a_key_typed_into_a_prompt_does_not_reach_the_terminal() {
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::Code;

    let view = stacked("block:top");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(view)
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK))
        .prompt(snapshot::prompt_from(serde_json::json!({
            "call_id": "3",
            "prompt": {"kind": "input", "title": "Your name"},
            "timeout_ms": 1000,
        })));
    let mut wired = snapshot::Wired::new(scene);

    wired.press(Code::KeyA, "a", Modifiers::empty());
    assert!(
        wired.drain().is_empty(),
        "a key belongs to the question while it is open"
    );
}

/// A key bound to a scroll action moves this client's own view of the
/// scrollback, and asks the server for nothing at all.
#[test]
fn a_scroll_binding_moves_the_view_without_telling_the_server() {
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let (scene, bounds, _) = scrollable_pane(60);
    let mut wired = snapshot::Wired::new(scene);
    wired.keymap(serde_json::json!([
        {"keys": ["shift+pageup"], "action": "client.scroll.page_up"},
        {"keys": ["shift+pagedown"], "action": "client.scroll.page_down"},
    ]));

    let live = wired.render("scroll-binding-live");
    let was_first = row_color(&live, bounds, 0);

    wired.press_named(Code::PageUp, Named::PageUp, Modifiers::SHIFT);
    assert!(
        wired.drain().is_empty(),
        "scrolling is the client's own: the server hears nothing about it"
    );

    let back = wired.render("scroll-binding-back");
    let now_first = row_color(&back, bounds, 0);
    assert!(
        !snapshot::near(now_first, was_first, snapshot::TOLERANCE),
        "a page up should have moved the view{}",
        back.sketch()
    );

    // And back down again, to exactly where it was.
    wired.press_named(Code::PageDown, Named::PageDown, Modifiers::SHIFT);
    let down = wired.render("scroll-binding-down");
    assert!(
        snapshot::near(row_color(&down, bounds, 0), was_first, snapshot::TOLERANCE),
        "a page down should have brought it back{}",
        down.sketch()
    );
}
