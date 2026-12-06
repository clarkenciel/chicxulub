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
use chicxulub::theme;
use chicxulub::ui::{self, Message};
use chicxulub::backend;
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
const FOCUSED_BORDER: Rgb = theme::Theme::dark().fg;
const PLAIN_BORDER: Rgb = theme::Theme::dark().line;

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

/// A block's pane, as the model draws it.
fn pane_of(view: &SessionView, block_id: &str) -> Pane {
    panes(view)
        .into_iter()
        .find(|pane| pane.block_id == block_id)
        .unwrap_or_else(|| panic!("{block_id} is not drawn"))
}

/// Where a block's whole pane lands on screen: border, header and grid.
fn frame_of(view: &SessionView, block_id: &str) -> Rectangle {
    pane_bounds(&pane_of(view, block_id), WINDOW)
}

/// Where a block's grid lands on screen: the pane less its border, header and
/// inset. What a grid is sized to, and what its cells are placed in.
fn bounds_of(view: &SessionView, block_id: &str) -> Rectangle {
    snapshot::grid_bounds(&pane_of(view, block_id), WINDOW)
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
            origin: chicxulub::backend::Origin::Key,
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

// ---------------------------------------------------------------------------
// The command palette and the settings panel
// ---------------------------------------------------------------------------

/// The panels sit over the panes, and a key the keymap binds to one of them
/// opens it without the server hearing anything about it.
fn panelled() -> snapshot::Wired {
    let scene = Scene::new()
        .resized(WINDOW)
        .view(stacked("block:top"))
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK));
    let mut wired = snapshot::Wired::new(scene);
    // The two layers this client ships with, as the server would resolve
    // them: Super for everything, and one key for the palette that no
    // desktop takes.
    wired.keymap(serde_json::json!([
        {"keys": ["shift+cmd+p"], "action": "client.palette.toggle", "source": "super"},
        {"keys": ["ctrl+shift+p"], "action": "client.palette.toggle", "source": "fallback"},
        {"keys": ["cmd+,"], "action": "client.settings", "source": "super"},
        {"keys": ["cmd+d"], "action": "pane.split.right", "source": "super"},
        {"keys": ["shift+cmd+w"], "action": "pane.close", "source": "super"},
        {"keys": ["ask"], "action": "ask_name", "source": "init.lua:12"},
    ]));
    wired
}

/// The middle of the window, where a panel's card is and a pane is not.
fn over_the_panes() -> Rectangle {
    Rectangle {
        x: WINDOW.width * 0.35,
        y: WINDOW.height * 0.4,
        width: WINDOW.width * 0.3,
        height: WINDOW.height * 0.2,
    }
}

#[test]
fn the_command_palette_opens_on_its_key_and_runs_what_is_chosen() {
    use chicxulub::actions::Action;
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::Code;

    let mut wired = panelled();
    wired.press(Code::KeyP, "p", Modifiers::SHIFT | Modifiers::LOGO);
    assert!(
        wired.drain().is_empty(),
        "opening the palette is the client's own business"
    );

    let (render, _, found) = wired.scene.act("palette", |ui| {
        (
            ui.find("Close Pane").is_ok(),
            ui.find("Shift+Super+W").is_ok(),
            ui.find("Command Palette\u{2026}").is_ok(),
            ui.find("New Session").is_ok(),
        )
    });
    let (action, keys, itself, far_down) = found;
    assert!(action, "the palette should list this client's actions");
    assert!(keys, "with the key that runs each one, so it teaches them");
    assert!(!itself, "and never the key that opened it");
    // Every action is in the list, not the first screenful of it: a list cut
    // short shows one group and makes the rest look missing.
    assert!(far_down, "an action in a later group is still in the list");
    assert!(
        render.ink(over_the_panes(), DARK) > 0.05,
        "the palette should be drawn over the panes{}",
        render.sketch()
    );

    // Typing narrows it: an action too far down the list to be shown is one
    // search away, with its own key beside it.
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteTyped("split right".to_owned()));
    let (_, _, found) = wired.scene.act("palette-search", |ui| {
        (
            ui.find("Split Pane Right").is_ok(),
            ui.find("Super+D").is_ok(),
            ui.find("Close Pane").is_ok(),
        )
    });
    assert_eq!(
        found,
        (true, true, false),
        "what was typed should narrow the list to what matches"
    );

    // Including the way into the settings, which is a search away rather
    // than in the first screenful: the groups that act on what is on screen
    // come first.
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteTyped("settings".to_owned()));
    let (_, _, found) = wired
        .scene
        .act("palette-settings", |ui| ui.find("Settings\u{2026}").is_ok());
    assert!(found, "the settings should be in the palette");

    // And the first match is the one Return runs.
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteTyped("close pane".to_owned()));
    let (_, _, found) = wired.scene.act("palette-narrowed", |ui| {
        (ui.find("Close Pane").is_ok(), ui.find("Split Pane Right").is_ok())
    });
    assert_eq!(found, (true, false), "what was typed should narrow the list");

    wired.press_named(Code::Enter, iced::keyboard::key::Named::Enter, Modifiers::empty());
    assert_eq!(
        wired.drain(),
        vec![Command::Act(Action::ClosePane)],
        "Return should run the highlighted action"
    );
    let (_, _, still_open) = wired
        .scene
        .act("palette-closed", |ui| ui.find("Close Pane").is_ok());
    assert!(!still_open, "and close the palette behind it");
}

/// An action of the server's — the configuration file's, or a block's — is run
/// by name, and says it came from the palette.
#[test]
fn a_palette_entry_for_the_servers_own_action_goes_back_by_name() {
    use chicxulub::backend::{Command, Origin};
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::Code;

    let mut wired = panelled();
    // The server's actions come with the keymap; this client never declares
    // them and can't perform them itself.
    wired.scene.send(chicxulub::backend::Event::Keymap(std::sync::Arc::new(
        serde_json::from_value(serde_json::json!({
            "bindings": [{"keys": ["shift+cmd+p"], "action": "client.palette.toggle"}],
            "diagnostics": [],
            "actions": [{"name": "ask_name", "kind": "lua", "title": "Ask a Name",
                         "source": "init.lua:3"}],
            "config": {"path": "init.lua", "exists": true, "instance_id": "i", "hash": "h"},
        }))
        .expect("a keymap"),
    )));

    wired.press(Code::KeyP, "p", Modifiers::SHIFT | Modifiers::LOGO);
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteRan("ask_name".to_owned()));
    assert_eq!(
        wired.drain(),
        vec![Command::ServerAction {
            action: "ask_name".to_owned(),
            args: None,
            origin: Origin::Palette,
        }],
        "a configuration file action is the server's to run, from the palette"
    );
}

/// While a panel is open the keyboard is its own, and Esc gives it back.
#[test]
fn a_key_typed_into_a_panel_does_not_reach_the_terminal() {
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = panelled();
    wired.press(Code::KeyP, "p", Modifiers::CTRL | Modifiers::SHIFT);
    wired.press(Code::KeyA, "a", Modifiers::empty());
    assert!(
        wired.drain().is_empty(),
        "a key belongs to the palette while it is open"
    );

    wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
    wired.press(Code::KeyA, "a", Modifiers::empty());
    assert!(
        matches!(wired.drain().as_slice(), [Command::Key { .. }]),
        "and goes back to the program once it is closed"
    );
}

/// The settings panel says what each key does, and its probe says what this
/// client actually receives — the only way to find out whether the desktop
/// let a Super chord through.
#[test]
fn the_settings_panel_shows_the_keymap_and_probes_a_key() {
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = panelled();
    wired.press(Code::Comma, ",", Modifiers::LOGO);

    let (render, _, found) = wired.scene.act("settings", |ui| {
        (
            ui.find("Settings").is_ok(),
            ui.find("Super+D").is_ok(),
            ui.find("Split Pane Right").is_ok(),
            ui.find("Press any key to see what this client receives. Esc closes this panel.")
                .is_ok(),
        )
    });
    let (title, keys, action, hint) = found;
    assert!(title, "the panel should name itself");
    assert!(keys && action, "and say what each key does");
    assert!(hint, "and invite the probe, which is what it is for");
    assert!(
        render.ink(over_the_panes(), DARK) > 0.05,
        "the panel should be drawn over the panes{}",
        render.sketch()
    );

    // A bound key: the probe names it as a binding would, and says what it
    // would do.
    wired.press(Code::KeyD, "d", Modifiers::LOGO);
    let (_, _, found) = wired.scene.act("settings-probe", |ui| {
        (
            ui.find("Super+D \u{00b7} cmd+d").is_ok(),
            ui.find("Split Pane Right \u{2014} from super").is_ok(),
        )
    });
    assert_eq!(found, (true, true), "the probe should report the key it saw");

    // An unbound one: it would go to the program, and nothing was performed.
    wired.press(Code::KeyQ, "q", Modifiers::LOGO);
    let (_, _, found) = wired.scene.act("settings-probe-unbound", |ui| {
        (
            ui.find("Super+Q \u{00b7} cmd+q").is_ok(),
            ui.find("nothing is bound to it: it goes to the program").is_ok(),
        )
    });
    assert_eq!(found, (true, true));
    assert!(
        wired.drain().is_empty(),
        "the probe performs nothing and sends nothing"
    );

    wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
    let (_, _, still_open) = wired
        .scene
        .act("settings-closed", |ui| ui.find("Press any key").is_ok());
    assert!(!still_open, "Esc should close it");
}

/// Switching session must not send the old session's panes a size.
///
/// The backend tells the UI which grids went and which arrived before it
/// sends the new view, so for a moment the UI holds the old view with every
/// one of its blocks forgotten. Sizing them then asks the server about blocks
/// that belong to a session it is no longer on, and it refuses every time.
#[test]
fn switching_session_does_not_resize_the_session_left_behind() {
    use chicxulub::backend::{Command, Event};

    let old = stacked("block:top");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(old.clone())
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK));
    let mut wired = snapshot::Wired::new(scene);
    wired.drain();

    let new: SessionView = serde_json::from_str(
        r#"{"revision":1,"session_id":"session:other","label":"other",
            "active_window_id":"window:o",
            "windows":[{"window_id":"window:o","label":"one","focused_block_id":"block:new",
              "layers":[{"layer_id":"layer:o","kind":"tiled","bounds":[0,0,1,1],
                "layout":{"rect":[0,0,1,1],"block_id":"block:new"},
                "blocks":[{"block_id":"block:new","creator_name":"com.superlogical.terminal"}]}]}]}"#,
    )
    .expect("another session's view");

    // The order `apply_view` sends them in.
    for gone in ["block:top", "block:bottom"] {
        wired.scene.send(Event::BlockGone { block_id: gone.to_owned() });
    }
    wired.scene = std::mem::take(&mut wired.scene)
        .block("block:new", Grid::sized(20, 5).background(DARK));
    wired.scene.send(Event::View(std::sync::Arc::new(new)));

    let sent = wired.drain();
    let stale: Vec<_> = sent
        .iter()
        .filter(|command| {
            matches!(command, Command::Resize { block_id, .. }
                if block_id == "block:top" || block_id == "block:bottom")
        })
        .collect();
    assert!(stale.is_empty(), "the old session's panes were resized: {stale:?}");
}

// ---------------------------------------------------------------------------
// Renaming the session
// ---------------------------------------------------------------------------

/// A session strip with two sessions, and a key bound to the rename action
/// the way a person would bind it, since none ships.
fn renameable() -> snapshot::Wired {
    let scene = Scene::new()
        .resized(WINDOW)
        .sessions(&[("session:one", "work"), ("session:two", "play")], "session:one")
        .view(stacked("block:top"))
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK));
    let mut wired = snapshot::Wired::new(scene);
    wired.keymap(serde_json::json!([
        {"keys": ["cmd+r"], "action": "session.rename", "source": "init.lua:3"},
        {"keys": ["shift+cmd+p"], "action": "client.palette.toggle", "source": "super"},
    ]));
    wired
}

/// The field opens over the panes on the action's key, holds the name the
/// session has now, and Enter sends exactly that unless it was edited.
#[test]
fn renaming_a_session_opens_a_field_holding_its_name_and_enter_sends_it() {
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = renameable();
    wired.press(Code::KeyR, "r", Modifiers::LOGO);
    assert!(wired.drain().is_empty(), "opening the field is the client's own business");

    let (render, _, found) = wired.scene.act("naming-open", |ui| {
        ui.find("Rename Session").is_ok()
    });
    assert!(found, "the field should name what it is for");
    assert!(
        render.ink(over_the_panes(), DARK) > 0.05,
        "the field should be drawn over the panes{}",
        render.sketch()
    );

    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    assert_eq!(
        wired.drain(),
        vec![Command::RenameSession("work".to_owned())],
        "Enter alone keeps the name it was opened with"
    );
    let (_, _, open) = wired.scene.act("naming-done", |ui| ui.find("Rename Session").is_ok());
    assert!(!open, "and closes the field");
}

/// What is typed is what is sent, and an empty field is sent as empty: that is
/// how the server is asked for the name it generated.
#[test]
fn a_typed_name_is_sent_and_a_cleared_field_asks_for_the_generated_one() {
    use chicxulub::backend::Command;
    use chicxulub::ui::Message;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = renameable();
    wired.press(Code::KeyR, "r", Modifiers::LOGO);
    wired.scene.send_message(Message::RenameTyped("deploys".to_owned()));
    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    assert_eq!(wired.drain(), vec![Command::RenameSession("deploys".to_owned())]);

    wired.press(Code::KeyR, "r", Modifiers::LOGO);
    wired.scene.send_message(Message::RenameTyped(String::new()));
    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    assert_eq!(wired.drain(), vec![Command::RenameSession(String::new())]);
}

/// Esc leaves the session as it was, and while the field is open the keys are
/// its own.
#[test]
fn escape_cancels_a_rename_and_keys_do_not_reach_the_terminal() {
    use chicxulub::ui::Message;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = renameable();
    wired.press(Code::KeyR, "r", Modifiers::LOGO);
    wired.press(Code::KeyA, "a", Modifiers::empty());
    wired.scene.send_message(Message::RenameTyped("never".to_owned()));
    assert!(wired.drain().is_empty(), "a key belongs to the field while it is open");

    wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    assert!(
        !wired.drain().iter().any(|command| matches!(command, chicxulub::backend::Command::RenameSession(_))),
        "nothing is renamed once it is cancelled"
    );
    let (_, _, open) = wired.scene.act("naming-cancelled", |ui| ui.find("Rename Session").is_ok());
    assert!(!open, "and the field is gone");
}

/// It is an action like the rest, so the palette lists it and opens the field.
#[test]
fn the_palette_lists_rename_session_and_running_it_opens_the_field() {
    use chicxulub::ui::Message;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::Code;

    let mut wired = renameable();
    wired.press(Code::KeyP, "p", Modifiers::SHIFT | Modifiers::LOGO);
    wired.scene.send_message(Message::PaletteTyped("rename".to_owned()));
    let (_, _, listed) = wired.scene.act("renaming-listed", |ui| ui.find("Rename Session\u{2026}").is_ok());
    assert!(listed, "the palette should list it");

    wired.scene.send_message(Message::PaletteRan("session.rename".to_owned()));
    let (_, _, open) = wired.scene.act("renaming-opened", |ui| ui.find("Rename Session").is_ok());
    assert!(open, "and running it should open the field");
}

/// Return reaches the palette twice: the search field's own `on_submit`, and
/// the key listener, which hears every key whether or not a widget took it
/// first. One keystroke must still run one action.
#[test]
fn returning_in_the_palette_runs_the_action_once() {
    use chicxulub::actions::Action;
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = panelled();
    wired.press(Code::KeyP, "p", Modifiers::SHIFT | Modifiers::LOGO);
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteTyped("close pane".to_owned()));

    // Both halves of the same keystroke, in the order iced delivers them.
    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    wired
        .scene
        .send_message(chicxulub::ui::Message::PaletteRan("pane.close".to_owned()));

    assert_eq!(
        wired.drain(),
        vec![Command::Act(Action::ClosePane)],
        "one Return should close one pane, not two"
    );
}

// ---------------------------------------------------------------------------
// Elevation: a zero-blur shadow has to be a hard offset
// ---------------------------------------------------------------------------

/// The design system's elevation is hard offset shadows, never blurs, and a
/// zero `blur_radius` makes `iced_wgpu`'s shadow alpha
/// `1 - smoothstep(0, 0, d)`, which WGSL leaves undefined. This is the
/// tripwire: if a driver renders it as nothing, a solid block or garbage, this
/// fails on the first pixel it checks.
#[test]
fn a_container_shadow_with_no_blur_is_a_hard_offset() {
    use iced::widget::container;
    let t = theme::Theme::dark();
    let shadow = t.panel_shadow;
    for (radius, name) in [(0.0, "shadow-square"), (8.0, "shadow-rounded")] {
        let boxed = container(iced::widget::Space::new())
            .width(100)
            .height(60)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(theme::color(t.fg))),
                border: iced::Border { radius: radius.into(), ..Default::default() },
                shadow: shadow.to_iced(),
                ..Default::default()
            });
        let render = snapshot::render_element(
            container(boxed).padding(40).width(300).height(200).into(),
            name,
        );
        // The box is (40,40)-(140,100); the shadow is the same shape moved by
        // (4,4), so it shows as a band four wide on the right and the bottom.
        let ground = render.at(Point::new(10.0, 10.0));
        assert_ne!(ground, shadow.color, "{name}: the ground is not the shadow");
        let at = |x: f32, y: f32| render.at(Point::new(x, y));
        assert_eq!(at(90.0, 70.0), t.fg, "{name}: the box itself");
        assert_eq!(at(142.0, 70.0), shadow.color, "{name}: right band");
        assert_eq!(at(143.5, 70.0), shadow.color, "{name}: right band, outer edge");
        assert_eq!(at(90.0, 102.0), shadow.color, "{name}: bottom band");
        assert_eq!(at(90.0, 103.5), shadow.color, "{name}: bottom band, outer edge");
        // Nothing past the offset, so no blur, and nothing on the near sides.
        assert_eq!(at(144.5, 70.0), ground, "{name}: past the right band");
        assert_eq!(at(90.0, 104.5), ground, "{name}: below the bottom band");
        assert_eq!(at(38.0, 70.0), ground, "{name}: left of the box");
        assert_eq!(at(90.0, 38.0), ground, "{name}: above the box");
        assert_eq!(at(142.0, 42.0), ground, "{name}: above the shadow's top");
    }
}

// ---------------------------------------------------------------------------
// The pane area: gap, frame, header
// ---------------------------------------------------------------------------

fn tokens() -> theme::Theme {
    theme::Theme::dark()
}

/// A strip of one device pixel's width or height, centred on `at`.
fn strip(at: f32, along: f32, length: f32, horizontal: bool) -> Rectangle {
    if horizontal {
        Rectangle { x: along, y: at - 0.25, width: length, height: 0.5 }
    } else {
        Rectangle { x: at - 0.25, y: along, width: 0.5, height: length }
    }
}

/// The header row of a pane: inside the frame, 32 tall.
fn header_of(frame: Rectangle) -> Rectangle {
    Rectangle {
        x: frame.x + 2.0,
        y: frame.y + 2.0,
        width: frame.width - 4.0,
        height: theme::metrics::PANE_HEADER_HEIGHT,
    }
}

/// The scene of two stacked panes, each given a grid, with `info` on the top.
fn stacked_scene(focused: &str) -> (SessionView, Scene) {
    let view = stacked(focused);
    let scene = Scene::new()
        .sessions(&[("session:snap", "snap")], "session:snap")
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::filling(bounds_of(&view, "block:top")).background(DARK))
        .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
    (view, scene)
}

/// Nothing is drawn in the gap, and the margin round the panes is the same
/// ground: `pane-gap` between neighbours, and the window's own padding
/// outside.
#[test]
fn the_gap_between_panes_and_the_margin_round_them_are_window_ground() {
    let (view, scene) = stacked_scene("block:top");
    let render = scene.render("gap-and-margin");
    let ground = tokens().window_ground;
    let top = frame_of(&view, "block:top");
    let bottom = frame_of(&view, "block:bottom");

    let gap = Rectangle {
        x: top.x + 20.0,
        y: top.y + top.height,
        width: top.width - 40.0,
        height: bottom.y - (top.y + top.height),
    };
    assert_eq!(gap.height, theme::metrics::PANE_GAP, "pane-gap between neighbours");
    assert_filled(&render, gap, ground, "the gap between the panes");

    let canvas = snapshot::canvas_bounds(WINDOW);
    assert_eq!(top.x, canvas.x, "an outer edge takes no inset");
    assert_eq!(bottom.y + bottom.height, canvas.y + canvas.height);
    let margin = theme::space::S2;
    for (bounds, what) in [
        (Rectangle { x: 0.0, y: top.y + 20.0, width: margin, height: 100.0 }, "the left margin"),
        (
            Rectangle { x: WINDOW.width - margin, y: top.y + 20.0, width: margin, height: 100.0 },
            "the right margin",
        ),
        (
            Rectangle { x: 100.0, y: WINDOW.height - margin, width: 200.0, height: margin },
            "the bottom margin",
        ),
    ] {
        assert_filled(&render, bounds, ground, what);
    }
}

/// Focus is a 2px `fg` border, an unfocused pane keeps a 1px `line` one, and
/// the content never moves between the two.
#[test]
fn a_focused_panes_border_is_fg_and_an_unfocused_ones_is_line() {
    for (focused, name) in [("block:top", "border-focus-top"), ("block:bottom", "border-focus-bottom")] {
        let (view, scene) = stacked_scene(focused);
        let render = scene.render(name);
        for (block, is_focused) in [("block:top", focused == "block:top"), ("block:bottom", focused == "block:bottom")] {
            let frame = frame_of(&view, block);
            let mid = frame.x + frame.width / 2.0;
            // Down the top edge, a logical pixel at a time (two device pixels
            // each; 0.1 and 0.6 are the two device pixels of the first).
            let first = render.at(Point::new(mid, frame.y + 0.1));
            let last_of_first = render.at(Point::new(mid, frame.y + 0.6));
            let last_of_second = render.at(Point::new(mid, frame.y + 1.6));
            let past = render.at(Point::new(mid, frame.y + 2.1));
            if is_focused {
                assert_eq!([first, last_of_second], [tokens().fg; 2], "{block}: a 2px fg border");
                assert_ne!(past, tokens().fg, "{block}: and no more than 2px");
            } else {
                assert_eq!([first, last_of_first], [tokens().line; 2], "{block}: a 1px line border");
                assert_ne!(render.at(Point::new(mid, frame.y + 1.1)), tokens().line, "{block}: and no more than 1px");
            }
            // The left edge is the same border.
            let side = render.at(Point::new(frame.x + 0.1, frame.y + frame.height / 2.0));
            assert_eq!(side, if is_focused { tokens().fg } else { tokens().line }, "{block}: left edge");
        }
    }
}

/// A floating layer always has the 2px `fg` border, focused or not, and
/// `panel-shadow` offset by four to the right and below.
#[test]
fn a_floating_layer_has_an_fg_border_and_a_shadow_even_when_unfocused() {
    let mut view = captured();
    view.windows[0].zoomed_block_id = None;
    view.windows[0].tiled_zoomed_block_id = None;
    // `captured` focuses the left pane; the floating layer is not it.
    let render = painted(
        view.clone(),
        &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE), (FLOATING, YELLOW)],
    )
    .render("floating-border");

    let frame = frame_of(&view, FLOATING);
    let mid = frame.x + frame.width / 2.0;
    assert_eq!(render.at(Point::new(mid, frame.y + 0.1)), tokens().fg, "border, outer pixel");
    assert_eq!(render.at(Point::new(mid, frame.y + 1.6)), tokens().fg, "border, inner pixel");

    let shadow = tokens().panel_shadow;
    let side = Point::new(frame.x + frame.width + 2.0, frame.y + frame.height / 2.0);
    let below = Point::new(frame.x + frame.width / 2.0, frame.y + frame.height + 2.0);
    assert_eq!(render.at(side), shadow.color, "the shadow to the right");
    assert_eq!(render.at(below), shadow.color, "the shadow below");
    // And not on the near sides.
    let above = render.at(Point::new(mid, frame.y - 2.0));
    assert_ne!(above, shadow.color, "no shadow above");
}

/// The header is `bg` and the body is `term-bg`; in the dark theme the two
/// tokens share a value, so this holds the header to the token it is
/// specified with and the body to its own.
#[test]
fn the_header_is_bg_and_the_body_around_the_grid_is_term_bg() {
    let (view, scene) = stacked_scene("block:bottom");
    let render = scene.render("header-and-body");
    let frame = frame_of(&view, "block:top");
    let header = header_of(frame);
    // The middle of the row: clear of the title at the left and the status
    // icon and controls at the right.
    let quiet = Rectangle { x: header.x + header.width * 0.4, width: header.width * 0.2, ..header };
    assert_filled(&render, quiet, tokens().bg, "the header");

    // The inset ring between the grid and the frame, below the header.
    let grid = bounds_of(&view, "block:top");
    let ring = Rectangle { x: frame.x + 2.0, y: grid.y + 20.0, width: 6.0, height: 40.0 };
    assert_filled(&render, ring, tokens().term_bg, "the body's inset");
    // The grid itself is the terminal's own background.
    assert_filled(&render, middle(grid), DARK, "the grid");
}

/// A pane's controls reserve their space whether they show or not, so the
/// header never shifts when the pointer arrives.
#[test]
fn the_controls_take_the_same_width_shown_or_hidden() {
    let (view, scene) = stacked_scene("block:bottom");
    let mut scene = scene.info("block:top", reporting("blocked", serde_json::json!({"app": "claude"})));
    let frame = frame_of(&view, "block:top");
    let header = header_of(frame);
    let controls_width = chicxulub::panes::CONTROLS_WIDTH;
    let controls = Rectangle {
        x: header.x + header.width - 4.0 - controls_width,
        width: controls_width,
        ..header
    };
    // The icon sits just left of the controls, past the row's 8px gap.
    let icon = Rectangle { x: controls.x - 8.0 - 16.0, width: 16.0, ..header };

    let hidden = scene.render("controls-hidden");
    scene.send_message(Message::HoverPane("block:top".to_owned()));
    let shown = scene.render("controls-shown");

    assert_eq!(hidden.ink(controls, tokens().bg), 0.0, "nothing is drawn while hidden");
    assert!(shown.ink(controls, tokens().bg) > 0.0, "the controls draw while hovered");
    // Four 24px buttons: ink in each slot, none outside the reserved width.
    let reach = shown.ink_bounds(controls, tokens().bg).expect("ink");
    assert!(reach.x >= controls.x && reach.x + reach.width <= controls.x + controls.width);
    assert_eq!(
        hidden.ink_bounds(icon, tokens().bg),
        shown.ink_bounds(icon, tokens().bg),
        "the status icon must not move when the controls appear"
    );
    assert!(hidden.ink_bounds(icon, tokens().bg).is_some(), "the icon is there to compare");

    // Leaving hides them again.
    scene.send_message(Message::UnhoverPane("block:top".to_owned()));
    assert_eq!(scene.render("controls-left").ink(controls, tokens().bg), 0.0);
}

/// A focused pane shows its controls without a hover.
#[test]
fn a_focused_pane_shows_its_controls() {
    let (view, scene) = stacked_scene("block:top");
    let render = scene.render("controls-focused");
    let header = header_of(frame_of(&view, "block:top"));
    let width = chicxulub::panes::CONTROLS_WIDTH;
    let controls = Rectangle { x: header.x + header.width - 4.0 - width, width, ..header };
    assert!(render.ink(controls, tokens().bg) > 0.0);
}

/// The header carries one status icon, 16px, in the state's colour, and
/// nothing at all for a quiet terminal.
#[test]
fn the_header_carries_a_status_icon_for_each_state_and_none_for_idle() {
    let t = tokens();
    let (view, scene) = stacked_scene("block:bottom");
    let frame = frame_of(&view, "block:top");
    let header = header_of(frame);
    let width = chicxulub::panes::CONTROLS_WIDTH;
    // Hidden controls (the pane is not hovered or focused) are spaces, so
    // the icon is the last thing in the row, before them.
    let icon = Rectangle {
        x: header.x + header.width - 4.0 - width - 8.0 - 16.0,
        width: 16.0,
        ..header
    };

    let quiet = stacked_scene("block:bottom").1.render("icon-none");
    assert_eq!(quiet.ink(icon, t.bg), 0.0, "an idle terminal has no icon{}", quiet.sketch());
    let idle = stacked_scene("block:bottom")
        .1
        .info("block:top", reporting("idle", serde_json::json!({})))
        .render("icon-idle");
    assert_eq!(idle.ink(icon, t.bg), 0.0, "idle shows nothing{}", idle.sketch());

    for (state, color) in [
        ("blocked", t.status_blocked),
        ("error", t.status_error),
        ("working", t.status_working),
        ("done", t.status_done),
    ] {
        let render = scene_with_state(state).render(&format!("icon-{state}"));
        assert!(render.contains(icon, color), "a {state} icon should be #{:02x}{:02x}{:02x}{}", color[0], color[1], color[2], render.sketch());
        let reach = render.ink_bounds(icon, t.bg).expect("ink");
        assert!(reach.width <= 16.0 && reach.height <= 16.0, "{state}: at most 16px, got {reach:?}");
    }
    // Rolled up: blocked beats error beats working beats done.
    let mut info = chicxulub::blockinfo::BlockInfo::default();
    for state in ["done", "working", "error", "blocked"] {
        info.apply_status_change(Some(&serde_json::json!({
            "id": state,
            "record": {"state": state, "updated_at": "2026-12-05T10:00:00Z"},
        })));
    }
    let render = stacked_scene("block:bottom").1.info("block:top", info).render("icon-rollup");
    assert!(render.contains(icon, t.status_blocked), "blocked wins{}", render.sketch());
}

/// The part of a header where the chips go: clear of the title's start, the
/// rounded corners and the controls, so only a chip can put ink there.
fn between_title_and_controls(header: Rectangle) -> Rectangle {
    let end = header.x + header.width - 4.0 - chicxulub::panes::CONTROLS_WIDTH - 2.0;
    let start = header.x + header.width * 0.3;
    Rectangle { x: start, y: header.y + 4.0, width: end - start, height: header.height - 8.0 }
}

fn scene_with_state(state: &str) -> Scene {
    stacked_scene("block:bottom")
        .1
        .info("block:top", reporting(state, serde_json::json!({"app": "cargo"})))
}

/// The scroll position and the listening ports are small muted text in the
/// header, between the title and the status icon.
#[test]
fn a_listening_port_and_a_scrolled_back_pane_are_said_in_the_header() {
    let (view, scene) = stacked_scene("block:bottom");
    let mut info = chicxulub::blockinfo::BlockInfo::default();
    info.set_ports(Some(&serde_json::json!({
        "status": "ok",
        "ports": [{"port": 3000, "address": "127.0.0.1", "protocol": "tcp",
                   "first_seen_at": "2026-12-05T10:00:00Z"}],
        "processes": [],
    })));
    let chip = between_title_and_controls(header_of(frame_of(&view, "block:top")));

    let quiet = scene.render("ports-none");
    assert_eq!(quiet.ink(chip, tokens().bg), 0.0);
    let loud = stacked_scene("block:bottom").1.info("block:top", info).render("ports-shown");
    assert!(loud.ink(chip, tokens().bg) > 0.0, "the port is said in the header{}", loud.sketch());
}

/// A block another client owns says whose size it follows, and a click on
/// the note takes the block.
#[test]
fn an_owner_chip_names_the_owner_and_clicking_it_takes_the_block() {
    let mut view = stacked("block:bottom");
    view.windows[0].layers[0].blocks[0].owner = Some("client:laptop".to_owned());
    let mut scene = Scene::new()
        .sessions(&[("session:snap", "snap")], "session:snap")
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::filling(bounds_of(&view, "block:top")).background(DARK))
        .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
    let chip = between_title_and_controls(header_of(frame_of(&view, "block:top")));

    // Until this client knows who it is, nothing says the owner is another.
    assert_eq!(scene.render("owner-unknown").ink(chip, tokens().bg), 0.0);

    scene.send(backend::Event::Client {
        id: "client:me".to_owned(),
        labels: [("client:laptop".to_owned(), "laptop".to_owned())].into(),
    });
    let (render, messages, found) = scene.act("owner-chip", |ui| {
        let found = ui.find("Size from laptop").is_ok();
        let _ = ui.click("Size from laptop");
        found
    });
    assert!(found, "the chip names the owner");
    assert!(render.ink(chip, tokens().bg) > 0.0);
    assert!(
        messages.iter().any(|message| matches!(message, Message::OwnBlock(id) if id == "block:top")),
        "clicking it takes the block: {messages:?}"
    );

    // Mine is nobody else's.
    scene.send(backend::Event::Client { id: "client:laptop".to_owned(), labels: Default::default() });
    assert_eq!(scene.render("owner-mine").ink(chip, tokens().bg), 0.0);
}

/// A zoomed pane's border is double: two `fg` lines with a gap between.
#[test]
fn a_zoomed_pane_has_a_double_border() {
    let view = captured();
    let render = painted(view.clone(), &[(LEFT, RED)]).render("zoomed-border");
    let frame = frame_of(&view, LEFT);
    let mid = frame.x + frame.width / 2.0;
    let at = |dy: f32| render.at(Point::new(mid, frame.y + dy));
    assert_eq!(at(0.1), tokens().fg, "the outer line");
    assert_ne!(at(1.1), tokens().fg, "the gap between");
    assert_eq!(at(2.1), tokens().fg, "the inner line");
    assert_ne!(at(3.1), tokens().fg, "and nothing past it");
}

/// The server is told the size the grid really has: the pane less its frame,
/// its header and its inset on every side.
#[test]
fn the_size_sent_to_the_server_accounts_for_the_frame_header_and_inset() {
    use chicxulub::backend::{Command, Event};

    let view = stacked("block:top");
    let mut wired = snapshot::Wired::new(Scene::new());
    wired.scene.send_message(Message::WindowResized(WINDOW));
    wired.scene.send(Event::View(std::sync::Arc::new(view)));
    wired.scene = std::mem::take(&mut wired.scene)
        .block("block:top", Grid::sized(20, 5).background(DARK))
        .block("block:bottom", Grid::sized(20, 5).background(DARK));

    let sent = wired.drain();
    let size = |wanted: &str| {
        sent.iter()
            .find_map(|command| match command {
                Command::Resize { block_id, cols, rows, cell_width_px, cell_height_px }
                    if block_id == wanted =>
                {
                    Some((*cols, *rows, *cell_width_px, *cell_height_px))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no resize for {wanted} in {sent:?}"))
    };
    // By hand: the window is 1024x768 and the strips take 60, so the panes
    // get 1024-16 by 768-60-8 = 1008x700. Each stacked pane is half the height
    // less half a gap on the shared edge: 346 tall (350 - 4). The grid is that
    // less 2+2 of frame, 32 of header and 8+8 of inset in height, and 4 of
    // frame and 16 of inset in width, in cells of 8x16.
    let (cols, rows, cell_w, cell_h) = size("block:top");
    assert_eq!((cell_w, cell_h), (8, 16));
    assert_eq!(cols, ((1008.0 - 4.0 - 16.0) / 8.0_f32).floor() as u16);
    assert_eq!(rows, ((346.0 - 4.0 - 32.0 - 16.0) / 16.0_f32).floor() as u16);
    assert_eq!((cols, rows), (123, 18));
    assert_eq!(size("block:bottom").0, 123);
}

/// The type is wired: the UI font is Noto Sans and the grid's is Hack, and a
/// cell is 8 by 16.
#[test]
fn a_cell_is_hacks_advance_by_sixteen_pixels() {
    let (width, height) = ui::cell_size();
    assert_eq!((width, height), (8.0, 16.0));
}
