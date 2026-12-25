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
        .sessions(&[(view.session_id.as_str(), "snap")], &view.session_id)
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
        cell: (0, 0),
        shift: false,
    }
}

/// The colour of a band of a pane, `y` pixels from its top.
fn band(render: &snapshot::Render, pane: Rectangle, y: f32, height: f32) -> Rgb {
    // The row's own colour, not the white of the `#` drawn over it: how much of
    // a band the glyphs cover depends on how wide the pane is.
    render
        .colors(Rectangle {
            x: pane.x + 20.0,
            y: pane.y + y,
            width: pane.width - 40.0,
            height,
        })
        .into_iter()
        .map(|(color, _)| color)
        .find(|color| !snapshot::near(*color, INK, 24))
        .unwrap_or(INK)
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
    // Probed just inside the grid's own bottom edge: the pane's inset and
    // frame below it hold no rows, whatever the padding happens to be.
    let grid_bottom = bounds.height - 2.0 - chicxulub::panes::body_padding().bottom;
    let last = band(&render, bounds, grid_bottom - 4.0, 2.0);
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
            ui.find("create branch").is_ok(),
            ui.find("esc").is_ok(),
        )
    });
    let (title, confirm, cancel) = found;
    assert!(title, "the question should be on screen");
    assert!(confirm, "so should the hint for the key that answers it");
    assert!(cancel, "and the one that cancels: there are no buttons");
    assert!(messages.is_empty(), "drawing it answers nothing");

    // It covers the panes: under the title bar the window is the card, not a
    // terminal's background.
    let middle_of_window = Rectangle { x: 260.0, y: 46.0, width: 500.0, height: 34.0 };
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
            ui.find("shift+super+w").is_ok(),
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
            ui.find("super+d").is_ok(),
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
            ui.find("super+d").is_ok(),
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
            ui.find("Super+D").is_ok() && ui.find("cmd+d").is_ok(),
            ui.find("Split Pane Right \u{2014} from super").is_ok(),
        )
    });
    assert_eq!(found, (true, true), "the probe should report the key it saw");

    // An unbound one: it would go to the program, and nothing was performed.
    wired.press(Code::KeyQ, "q", Modifiers::LOGO);
    let (_, _, found) = wired.scene.act("settings-probe-unbound", |ui| {
        (
            ui.find("Super+Q").is_ok() && ui.find("cmd+q").is_ok(),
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
    let ground = snapshot::window_ground();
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
    // Five 24px buttons: ink in each slot, none outside the reserved width.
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

/// The listening ports are small muted text in the header, between the title
/// and the status icon. The scroll position takes the same place, but only
/// under `--debug-overlays`; see the test below.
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

/// How far a pane is scrolled back is a debugging aid: its header says so
/// only under `--debug-overlays`, and only once the pane is scrolled back.
#[test]
fn the_scrollback_counter_is_drawn_only_with_debug_overlays() {
    let (_, cell_h) = ui::cell_size();
    let view = stacked("block:bottom");
    let chip = between_title_and_controls(header_of(frame_of(&view, "block:bottom")));

    let (mut hidden, _, _) = scrollable_pane(60);
    hidden.send_message(wheel("block:bottom", cell_h * 3.0));
    let render = hidden.render("scrolled-counter-off");
    assert_eq!(render.ink(chip, tokens().bg), 0.0, "no counter without the flag{}", render.sketch());

    let (shown, _, _) = scrollable_pane(60);
    let mut shown = shown.debug_overlays();
    let live = shown.render("scrolled-counter-live");
    assert_eq!(live.ink(chip, tokens().bg), 0.0, "no counter while at the bottom{}", live.sketch());
    shown.send_message(wheel("block:bottom", cell_h * 3.0));
    let render = shown.render("scrolled-counter-on");
    assert!(render.ink(chip, tokens().bg) > 0.0, "the counter is drawn with the flag{}", render.sketch());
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
    // By hand: the window is 1024x768, the sidebar takes 208 across and the
    // control strip 32 down, and 8 is left on the right and the bottom, so the
    // panes get 1024-208-8 by 768-32-8 = 808x728. Each stacked pane is half
    // the height less half a gap on the shared edge: 360 tall (364 - 4). The
    // grid is that less 2+2 of frame, 32 of header and 8+8 of inset in height,
    // and 4 of frame and 16 of inset in width, in cells of 8x16.
    let (cols, rows, cell_w, cell_h) = size("block:top");
    assert_eq!((cell_w, cell_h), (8, 16));
    assert_eq!(cols, ((808.0 - 4.0 - 16.0) / 8.0_f32).floor() as u16);
    assert_eq!(rows, ((360.0 - 4.0 - 32.0 - 16.0) / 16.0_f32).floor() as u16);
    assert_eq!((cols, rows), (98, 19));
    assert_eq!(size("block:bottom").0, 98);
}

/// The type is wired: the UI font is Noto Sans and the grid's is Hack, and a
/// cell is 8 by 16.
#[test]
fn a_cell_is_hacks_advance_by_sixteen_pixels() {
    let (width, height) = ui::cell_size();
    assert_eq!((width, height), (8.0, 16.0));
}

// ---------------------------------------------------------------------------
// The sidebar, the rail, the fly-out and the control strip
// ---------------------------------------------------------------------------

/// A window of `blocks` (one or two, side by side) with `focused` marked.
fn window_json(id: &str, label: &str, focused: &str, blocks: &[&str]) -> String {
    let leaf = |rect: &str, block: &str| format!(r#"{{"rect":{rect},"block_id":"{block}"}}"#);
    let layout = match blocks {
        [one] => leaf("[0,0,1,1]", one),
        [left, right] => format!(
            r#"{{"rect":[0,0,1,1],"split":{{"split_id":"split:{id}","direction":"horizontal",
                "ratio":0.5,"before":{},"after":{}}}}}"#,
            leaf("[0,0,0.5,1]", left),
            leaf("[0.5,0,0.5,1]", right),
        ),
        _ => panic!("one or two blocks"),
    };
    let listed: Vec<String> = blocks
        .iter()
        .map(|block| {
            format!(r#"{{"block_id":"{block}","creator_name":"com.superlogical.terminal"}}"#)
        })
        .collect();
    format!(
        r#"{{"window_id":"{id}","label":"{label}","focused_block_id":"{focused}",
            "layers":[{{"layer_id":"layer:{id}","kind":"tiled","bounds":[0,0,1,1],
              "layout":{layout},"blocks":[{}]}}]}}"#,
        listed.join(",")
    )
}

fn tree_view(session_id: &str, label: &str, active: &str, windows: &[String]) -> SessionView {
    serde_json::from_str(&format!(
        r#"{{"revision":1,"session_id":"{session_id}","label":"{label}",
            "active_window_id":"{active}","windows":[{}]}}"#,
        windows.join(",")
    ))
    .expect("a session view")
}

const CURRENT: &str = "session:cur";
const AGENTS: &str = "session:ag";

/// Four sessions, `work` shown. Its first window's focused pane is done while
/// another pane in that window is blocked; its second window is working. So
/// the session row says blocked, and the first window row says done.
fn side_scene() -> Scene {
    side_scene_in(Scene::new())
}

/// The same four sessions, in the title bar.
fn tabs_scene() -> Scene {
    side_scene_in(Scene::horizontal())
}

fn side_scene_in(scene: Scene) -> Scene {
    let mut scene = scene
        .sessions(
            &[(CURRENT, "work"), (AGENTS, "Agents"), ("session:se", "Servers"), ("session:sh", "Shell")],
            CURRENT,
        )
        .resized(WINDOW)
        // The sessions that are not shown, as they were last seen. The shown
        // one goes last because the last view sent is the one on screen.
        .view(tree_view(
            AGENTS,
            "Agents",
            "window:logs",
            &[window_json("window:logs", "logs", "block:l", &["block:l"])],
        ))
        .view(tree_view(
            CURRENT,
            "work",
            "window:one",
            &[
                window_json("window:one", "one", "block:a", &["block:a", "block:b"]),
                window_json("window:two", "two", "block:c", &["block:c"]),
            ],
        ))
        .block("block:a", Grid::sized(20, 5).background(DARK))
        .block("block:b", Grid::sized(20, 5).background(DARK))
        .info("block:a", reporting("done", serde_json::json!({})))
        .info("block:b", reporting("blocked", serde_json::json!({"kind": "question"})))
        .info("block:c", reporting("working", serde_json::json!({})));
    scene.send(backend::Event::Status(backend::Status::Online));
    scene
}

fn collapse(scene: &mut Scene) {
    scene.send_message(Message::Perform(chicxulub::actions::Action::ToggleSidebar));
}

fn near(a: Rgb, b: Rgb) -> bool {
    snapshot::near(a, b, snapshot::TOLERANCE)
}

/// The sidebar is 208 wide and the rail 52, and the panes start where they end.
#[test]
fn the_sidebar_is_208_wide_and_the_rail_52() {
    let ground = snapshot::window_ground();
    for (open, side, name) in [(true, 208.0, "sidebar-expanded"), (false, 52.0, "sidebar-rail")] {
        let mut scene = side_scene();
        if !open {
            collapse(&mut scene);
        }
        let render = scene.render(name);
        let canvas = snapshot::canvas_bounds_beside(WINDOW, side);
        assert_eq!(canvas.x, side);
        let mid = canvas.y + canvas.height / 2.0;
        assert_filled(
            &render,
            Rectangle { x: side - 6.0, y: mid, width: 4.0, height: 20.0 },
            ground,
            "just left of the panes",
        );
        assert!(
            !near(render.at(Point::new(side + 0.5, mid)), ground),
            "the pane's frame starts at x = {side}{}",
            render.sketch()
        );
    }
    // And the pane is sized for it.
    assert_eq!(snapshot::canvas_bounds_beside(WINDOW, ui::SIDEBAR_WIDTH).width, 1024.0 - 208.0 - 8.0);
    assert_eq!(snapshot::canvas_bounds_beside(WINDOW, ui::RAIL_WIDTH).width, 1024.0 - 52.0 - 8.0);
}

/// The panes still start 8px from the window's right and bottom edges, and
/// below the 32px control strip.
#[test]
fn the_pane_area_keeps_its_margin_and_sits_under_the_control_strip() {
    let ground = snapshot::window_ground();
    let render = side_scene().render("pane-area-margins");
    let canvas = snapshot::canvas_bounds(WINDOW);
    assert_eq!(canvas.y, 32.0, "the control strip is 32 tall");
    assert_eq!(canvas.x + canvas.width, WINDOW.width - 8.0);
    assert_eq!(canvas.y + canvas.height, WINDOW.height - 8.0);

    assert_filled(&render, Rectangle { x: 400.0, y: 4.0, width: 300.0, height: 24.0 }, ground, "the strip");
    for (bounds, what) in [
        (Rectangle { x: WINDOW.width - 8.0, y: 200.0, width: 8.0, height: 100.0 }, "the right margin"),
        (Rectangle { x: 400.0, y: WINDOW.height - 8.0, width: 200.0, height: 8.0 }, "the bottom margin"),
    ] {
        assert_filled(&render, bounds, ground, what);
    }
    // The frame is there up to the margin and from the strip.
    assert!(!near(render.at(Point::new(WINDOW.width - 9.0, 300.0)), ground), "frame at the right");
    assert!(!near(render.at(Point::new(500.0, WINDOW.height - 9.0)), ground), "frame at the bottom");
    assert!(!near(render.at(Point::new(500.0, 32.5)), ground), "frame under the strip");
}

/// The shown session's own row. Its name is also the first line of the host
/// block, which comes first in the tree, so a search by text finds that; the
/// row is found from its first window instead: 30px up.
fn shown_row(ui: &mut iced_test::Simulator<'_, Message>) -> Rectangle {
    let one = ui.find("one").expect("the first window").bounds();
    Rectangle { x: 32.0, y: one.y - 30.0, width: 100.0, height: 16.0 }
}

/// The shown session's row is `fg` and the others `chrome-muted`.
#[test]
fn the_active_session_row_is_fg_and_the_others_chrome_muted() {
    let t = tokens();
    let (render, _, (active, other, folded)) = side_scene().act("rows-colour-sessions", |ui| {
        (
            shown_row(ui),
            ui.find("Agents").expect("another session").bounds(),
            ui.find("Servers").expect("a third").bounds(),
        )
    });
    assert!(render.contains(active, t.fg), "the active row's text is fg");
    assert!(!render.contains(active, t.chrome_muted), "and not muted");
    for bounds in [other, folded] {
        assert!(render.contains(bounds, t.chrome_muted), "an inactive row's text is chrome-muted");
        assert!(!render.contains(bounds, t.fg), "and not fg");
    }
    // The shown window is bold fg too, the other one muted.
    let (render, _, (one, two)) = side_scene().act("rows-colour-windows", |ui| {
        (ui.find("one").unwrap().bounds(), ui.find("two").unwrap().bounds())
    });
    assert!(render.contains(one, t.fg) && !render.contains(one, t.chrome_muted));
    assert!(render.contains(two, t.chrome_muted) && !render.contains(two, t.fg));
}

/// A session's icon is the most urgent of all its windows' panes; a window's
/// is its focused pane's. They disagree here, on purpose.
#[test]
fn a_session_row_shows_the_most_urgent_status_and_a_window_row_its_focused_panes() {
    let t = tokens();
    let (render, _, (session, first, second)) = side_scene().act("rows-status", |ui| {
        (
            shown_row(ui),
            ui.find("one").unwrap().bounds(),
            ui.find("two").unwrap().bounds(),
        )
    });
    let icon_of = |label: Rectangle| Rectangle { x: 160.0, y: label.y, width: 48.0, height: label.height };

    let session = icon_of(session);
    assert!(render.contains(session, t.status_blocked), "blocked beats done and working");
    assert!(!render.contains(session, t.status_done));

    let first = icon_of(first);
    assert!(render.contains(first, t.status_done), "the focused pane is done");
    assert!(!render.contains(first, t.status_blocked), "though another pane is blocked");

    let second = icon_of(second);
    assert!(render.contains(second, t.status_working));
}

/// An idle session shows no icon.
#[test]
fn an_idle_session_shows_no_status_icon() {
    let (render, _, bounds) = side_scene().act("rows-idle", |ui| ui.find("Agents").unwrap().bounds());
    let icon = Rectangle { x: 172.0, y: bounds.y, width: 16.0, height: bounds.height };
    assert!(render.ink(icon, snapshot::window_ground()) < 0.001, "nothing in the status slot");
}

/// The host dot is solid `fg` while attached and a `danger` ring, hollow,
/// when the connection is lost.
#[test]
fn the_host_dot_is_fg_connected_and_a_danger_ring_when_not() {
    let t = tokens();
    let dot = Rectangle { x: 8.0, y: 8.0, width: 24.0, height: 36.0 };
    let centre = Point::new(17.0, 26.0);

    let render = side_scene().render("host-dot-attached");
    assert!(render.contains(dot, t.fg), "a solid fg dot");
    assert!(!render.contains(dot, t.danger));
    assert!(near(render.at(centre), t.fg), "filled in the middle");

    let mut lost = side_scene();
    lost.send(backend::Event::Status(backend::Status::Reconnecting {
        attempt: 1,
        reason: "gone".to_owned(),
        retry_in: std::time::Duration::from_secs(1),
    }));
    let render = lost.render("host-dot-lost-expanded");
    assert!(render.contains(dot, t.danger), "a danger ring");
    assert!(!render.contains(Rectangle { x: 8.0, y: 8.0, width: 8.0, height: 36.0 }, t.fg));
    assert!(near(render.at(centre), snapshot::window_ground()), "hollow: the ground shows through");

    // The rail's dot follows the same rule.
    collapse(&mut lost);
    let render = lost.render("host-dot-lost-rail");
    assert!(render.contains(Rectangle { x: 8.0, y: 8.0, width: 16.0, height: 24.0 }, t.danger));
}

/// Collapsed, hovering a session floats its windows over the panes. The panes
/// do not move, and the panel has no border.
#[test]
fn the_fly_out_draws_over_the_panes_without_moving_them() {
    let t = tokens();
    let mut scene = side_scene();
    collapse(&mut scene);
    let calm = scene.render("fly-out-closed");
    scene.send_message(Message::HoverRail(AGENTS.to_owned()));
    let (flown, _, (head, leaf)) = scene.act("fly-out-open", |ui| {
        (ui.find("Agents").unwrap().bounds(), ui.find("logs").unwrap().bounds())
    });

    assert!(head.x >= 56.0 && head.x < 256.0, "the panel's header is at 56 on, got {head:?}");
    assert!(leaf.y > head.y, "its windows are under it");
    // Inside the panel: `bg`, drawn over what was the panes.
    let panel = Rectangle { x: 60.0, y: head.y, width: 4.0, height: leaf.y - head.y };
    assert_filled(&flown, panel, t.bg, "the fly-out's own background");
    assert!(!near(calm.at(Point::new(62.0, head.y + 4.0)), t.bg), "where the pane was");

    // Everything the panel does not cover is as it was: the panes did not move.
    let beside = Rectangle { x: 300.0, y: 32.0, width: WINDOW.width - 308.0, height: WINDOW.height - 40.0 };
    assert_eq!(calm.colors(beside), flown.colors(beside), "the panes are where they were");
    let edge = |render: &snapshot::Render| render.at(Point::new(52.5, 500.0));
    assert_eq!(edge(&calm), edge(&flown), "and so is the left edge of the first");
    assert!(!near(edge(&flown), snapshot::window_ground()), "which is the pane's frame");
}

/// Enter can arrive before exit: only the item the pointer left stops being
/// hovered, and the panel stays while either the item or the panel is.
#[test]
fn the_fly_out_stays_while_the_pointer_is_on_the_item_or_the_panel() {
    let mut scene = side_scene();
    collapse(&mut scene);
    let open = |scene: &Scene, name: &str| scene.act(name, |ui| ui.find("logs").is_ok()).2;

    scene.send_message(Message::HoverRail(AGENTS.to_owned()));
    assert!(open(&scene, "fly-hover-item"));
    // The pointer crosses to the panel: it enters it, and leaves the item.
    scene.send_message(Message::HoverFly(AGENTS.to_owned()));
    scene.send_message(Message::UnhoverRail(AGENTS.to_owned()));
    assert!(open(&scene, "fly-hover-panel"), "the panel keeps it open");
    scene.send_message(Message::UnhoverFly(AGENTS.to_owned()));
    assert!(!open(&scene, "fly-left"), "leaving both closes it");

    // Onto another item: its enter arrives before the first one's exit.
    scene.send_message(Message::HoverRail(AGENTS.to_owned()));
    scene.send_message(Message::HoverRail("session:se".to_owned()));
    scene.send_message(Message::UnhoverRail(AGENTS.to_owned()));
    let (_, _, shown) = scene.act("fly-next-item", |ui| ui.find("Servers").is_ok());
    assert!(shown, "the exit of the old item does not close the new one's panel");
}

/// A window of the fly-out is a click away, and a session that is not shown is
/// shown first.
#[test]
fn clicking_a_fly_out_window_switches_to_it() {
    use chicxulub::backend::Command;
    let mut scene = side_scene();
    collapse(&mut scene);
    scene.send_message(Message::HoverRail(AGENTS.to_owned()));
    let mut wired = snapshot::Wired::new(scene);
    let (_, _, clicked) = wired.scene.act("fly-click-find", |ui| ui.click("logs").is_ok());
    assert!(clicked);
    // `act` hands back the messages; feed them as the runtime would.
    let (_, messages, _) = wired.scene.act("fly-click-messages", |ui| {
        let _ = ui.click("logs");
    });
    for message in messages {
        wired.scene.send_message(message);
    }
    let sent = wired.drain();
    assert!(
        matches!(sent.as_slice(), [Command::SelectSession(id), Command::FocusWindow(window)]
            if id == AGENTS && window == "window:logs"),
        "{sent:?}"
    );
}

/// The rail names a session by its first letter, two when they share it, and
/// by number when it has no name.
#[test]
fn the_rail_names_sessions_by_initial_and_disambiguates() {
    use chicxulub::session::SessionSummary;
    let sessions: Vec<SessionSummary> = [("a", "work"), ("b", "Servers"), ("c", "Shell"), ("d", ""), ("e", "agents")]
        .iter()
        .map(|(id, label)| SessionSummary { session_id: (*id).to_owned(), label: (*label).to_owned() })
        .collect();
    let letters: Vec<String> =
        (0..sessions.len()).map(|i| chicxulub::sidebar::rail_letters(&sessions, i)).collect();
    assert_eq!(letters, ["W", "Se", "Sh", "4", "A"]);
}

/// The control strip is 32 tall, and the close control fills `danger` under
/// the pointer, with the glyph in `bg`.
#[test]
fn the_close_control_turns_danger_on_hover() {
    let t = tokens();
    // 8 of margin, then the close control's own 2 either side of its 24.
    let centre = Point::new(WINDOW.width - 8.0 - 2.0 - 12.0, 16.0);
    let rim = Point::new(centre.x, centre.y + 9.0);

    let render = side_scene().render("close-rest");
    assert!(near(render.at(rim), t.raised), "raised at rest");
    let (render, _, _) = side_scene().act("close-hover", |ui| ui.point_at(centre));
    assert!(near(render.at(rim), t.danger), "danger under the pointer");
    assert!(
        render.contains(Rectangle { x: centre.x - 6.0, y: centre.y - 6.0, width: 12.0, height: 12.0 }, t.bg),
        "with the glyph in bg"
    );

    // Minimize is a circle of its own, `line` on hover; none of them is wired.
    // Each control takes 28 (its own 2 of margin either side) and a gap of 4.
    let minimize = Point::new(centre.x - 2.0 * 32.0, 16.0);
    let (render, _, _) = side_scene().act("minimize-hover", |ui| ui.point_at(minimize));
    assert!(near(render.at(Point::new(minimize.x, minimize.y + 9.0)), t.line));
}

/// The control strip, and what its buttons say.
#[test]
fn the_window_controls_send_messages_of_their_own_and_nothing_answers_them() {
    let (_, messages, ()) = side_scene().act("controls-click", |ui| {
        for x in [WINDOW.width - 8.0 - 2.0 - 12.0 - 56.0, WINDOW.width - 8.0 - 2.0 - 12.0 - 28.0, WINDOW.width - 22.0] {
            ui.point_at(Point::new(x, 16.0));
            let _ = ui.simulate(iced_test::simulator::click());
        }
    });
    let kinds: Vec<&str> = messages
        .iter()
        .filter_map(|message| match message {
            Message::WindowMinimize => Some("minimize"),
            Message::WindowMaximize => Some("maximize"),
            Message::WindowClose => Some("close"),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, ["minimize", "maximize", "close"]);
    let mut scene = side_scene();
    for message in messages {
        scene.send_message(message);
    }
}

/// The palette button says its key, read from the keymap, and has no
/// parenthesis when nothing is bound.
#[test]
fn the_palette_button_names_its_key_from_the_keymap() {
    let mut wired = snapshot::Wired::new(side_scene());
    assert_eq!(wired.scene.app().palette_key(), None, "no parenthesis without a binding");
    wired.keymap(serde_json::json!([
        {"keys": ["ctrl+shift+p"], "action": "client.palette.toggle", "source": "fallback"},
    ]));
    assert_eq!(wired.scene.app().palette_key().as_deref(), Some("Ctrl+Shift+P"));

}

/// Folding hides a session's windows and leaves its row, and the rail and
/// the tree are one toggle apart. Settings has no button, only the palette.
#[test]
fn folding_and_toggling_are_actions_and_settings_is_in_the_palette() {
    use chicxulub::actions::{Action, catalogue};
    let mut scene = side_scene();
    let shown = |scene: &Scene, name: &str| scene.act(name, |ui| ui.find("one").is_ok()).2;
    assert!(shown(&scene, "fold-open"));
    scene.send_message(Message::Perform(Action::FoldSession));
    assert!(!shown(&scene, "fold-closed"), "a folded session shows only its own row");
    assert!(scene.act("fold-row", |ui| ui.find("work").is_ok()).2);
    scene.send_message(Message::ToggleFold(CURRENT.to_owned()));
    assert!(shown(&scene, "fold-reopened"));

    for name in ["client.sidebar.toggle", "session.fold", "client.settings", "session.new", "client.tab.new"] {
        assert!(catalogue().iter().any(|declared| declared.name == name), "{name} is declared");
    }
    let entries = chicxulub::palette::entries(&Default::default(), None);
    assert!(entries.iter().any(|entry| entry.name == "client.settings"), "Settings is in the palette");
    assert!(
        !scene.act("no-settings-button", |ui| ui.find("settings").is_ok()).2,
        "and the bar has no settings text button"
    );
}

/// New tab on a row opens a window in that session; New session is the
/// action that was already there.
#[test]
fn the_new_buttons_send_the_actions_they_name() {
    use chicxulub::actions::Action;
    use chicxulub::backend::Command;
    let mut wired = snapshot::Wired::new(side_scene());
    wired.scene.send_message(Message::NewTabIn(CURRENT.to_owned()));
    wired.scene.send_message(Message::NewTabIn(AGENTS.to_owned()));
    wired.scene.send_message(Message::Perform(Action::NewSession));
    let sent = wired.drain();
    assert!(matches!(
        sent.as_slice(),
        [
            Command::Act(Action::NewTab),
            Command::NewTabIn(id),
            Command::Act(Action::NewSession),
        ] if id == AGENTS
    ), "{sent:?}");
}

// ---------------------------------------------------------------------------
// Sessions that are not shown are live
// ---------------------------------------------------------------------------

const SERVERS: &str = "session:se";

/// [`side_scene`], where `Servers` is read in the background rather than
/// shown: two windows, one of them holding a blocked pane. No grid is given
/// to either, because nothing opens a stream for a session that is not shown.
fn live_scene() -> Scene {
    side_scene()
        .outline(tree_view(
            SERVERS,
            "Servers",
            "window:db",
            &[
                window_json("window:db", "database", "block:d", &["block:d"]),
                window_json("window:web", "frontend", "block:w", &["block:w"]),
            ],
        ))
        .info("block:d", reporting("working", serde_json::json!({})))
        .info("block:w", reporting("blocked", serde_json::json!({"kind": "question"})))
}

/// [`live_scene`] with the database pane named and placed, as a shell
/// reports itself.
fn named_scene() -> snapshot::Wired {
    let mut info = reporting("working", serde_json::json!({}));
    info.title = "psql prod".to_owned();
    info.pwd = "file://h/srv/db".to_owned();
    let mut wired = snapshot::Wired::new(live_scene().info("block:d", info));
    wired.scene.send_message(Message::Perform(chicxulub::actions::Action::TogglePalette));
    wired
}

/// The palette lists the things themselves beside the commands, each with its
/// kind tag and where it lives: the reason the palette exists.
#[test]
fn the_palette_lists_sessions_windows_and_panes_with_their_tags_and_places() {
    let mut wired = named_scene();

    wired.scene.send_message(Message::PaletteTyped("servers".to_owned()));
    let (_, _, session) = wired.scene.act("palette-session", |ui| {
        (ui.find("Servers").is_ok(), ui.find("session").is_ok())
    });
    assert_eq!(session, (true, true), "a session, tagged, found by its name");

    wired.scene.send_message(Message::PaletteTyped("database".to_owned()));
    let (_, _, window) = wired.scene.act("palette-window", |ui| {
        (ui.find("database").is_ok(), ui.find("window").is_ok(), ui.find("in Servers").is_ok())
    });
    assert_eq!(window, (true, true, true), "a window, tagged, and the session it is in");

    wired.scene.send_message(Message::PaletteTyped("psql".to_owned()));
    let (render, _, pane) = wired.scene.act("palette-pane", |ui| {
        (
            ui.find("psql prod").is_ok(),
            ui.find("pane").is_ok(),
            ui.find("/srv/db").is_ok(),
            ui.find("Servers \u{203a} database").is_ok(),
        )
    });
    assert_eq!(pane, (true, true, true, true), "a pane: title, tag, directory, and Session › window");
    // It is working, and its row says so with the status icon.
    let t = tokens();
    let row = Rectangle { x: DIALOG_LEFT_OF_LIST, y: 40.0 + 44.0 + 4.0, width: 560.0, height: 36.0 };
    assert!(render.contains(row, t.status_working), "the pane's row shows what it is doing{}", render.sketch());
}

/// Where the palette card's left edge is: centred, 560 wide.
const DIALOG_LEFT_OF_LIST: f32 = (1024.0 - 560.0) / 2.0;

/// Return on a row that is a pane in another session goes there: the session,
/// then its window, then the pane, which is what a notice's click does too.
#[test]
fn returning_on_a_pane_in_another_session_goes_to_it() {
    use chicxulub::backend::Command;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    let mut wired = named_scene();
    wired.scene.send_message(Message::PaletteTyped("psql".to_owned()));
    wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
    assert_eq!(
        wired.drain(),
        vec![
            Command::SelectSession(SERVERS.to_owned()),
            Command::FocusWindow("window:db".to_owned()),
            Command::FocusBlock("block:d".to_owned()),
        ]
    );
}

/// A session that is not shown lists its windows, and its row says what its
/// most urgent pane is doing: the point of the sidebar.
#[test]
fn a_session_not_shown_lists_its_windows_and_shows_a_blocked_icon() {
    let t = tokens();
    let (render, _, (row, database, frontend)) = live_scene().act("other-session-live", |ui| {
        (
            ui.find("Servers").expect("the session").bounds(),
            ui.find("database").expect("its first window").bounds(),
            ui.find("frontend").expect("its second window").bounds(),
        )
    });
    let icon_of = |label: Rectangle| Rectangle { x: 160.0, y: label.y, width: 48.0, height: label.height };

    assert!(render.contains(icon_of(row), t.status_blocked), "the row says blocked{}", render.sketch());
    assert!(!render.contains(icon_of(row), t.status_working), "not the working one beside it");
    assert!(render.contains(icon_of(database), t.status_working), "the window of a working pane");
    assert!(render.contains(icon_of(frontend), t.status_blocked), "the window of a blocked pane");
    // Its windows sit under its row.
    assert!(database.y > row.y && frontend.y > database.y);
}

/// Before anything has been read about a session, its row is blank rather
/// than wrong; a later outline fills it in.
#[test]
fn an_outline_arriving_later_fills_a_session_row_in() {
    let before = side_scene().act("other-session-unread", |ui| ui.find("Servers").unwrap().bounds());
    assert!(
        before.2.height > 0.0 && before.0.ink(Rectangle { x: 172.0, y: before.2.y, width: 16.0, height: before.2.height }, snapshot::window_ground()) < 0.001,
        "no icon yet"
    );
    let mut scene = side_scene();
    assert!(scene.act("other-session-absent", |ui| ui.find("database").is_err()).2);
    scene = live_scene();
    assert!(scene.act("other-session-present", |ui| ui.find("database").is_ok()).2);
}

/// The outline of a session replaces the one before it, so a window that
/// closed is gone and the icon follows what is left.
#[test]
fn a_newer_outline_replaces_the_old_one() {
    let t = tokens();
    let mut scene = live_scene();
    scene.send(backend::Event::Outline(std::sync::Arc::new(tree_view(
        SERVERS,
        "Servers",
        "window:db",
        &[window_json("window:db", "database", "block:d", &["block:d"])],
    ))));
    let (render, _, (row, gone)) = scene.act("other-session-replaced", |ui| {
        (ui.find("Servers").unwrap().bounds(), ui.find("frontend").is_err())
    });
    assert!(gone, "the closed window is no longer listed");
    let icon = Rectangle { x: 160.0, y: row.y, width: 48.0, height: row.height };
    assert!(render.contains(icon, t.status_working));
    assert!(!render.contains(icon, t.status_blocked), "the blocked pane went with its window");
}

/// A block's info for a session that is not shown is kept, so its icon is
/// right when the session is, and it follows what the block reports.
#[test]
fn a_status_change_in_a_session_not_shown_moves_its_row() {
    let t = tokens();
    let mut scene = live_scene();
    scene.send(backend::Event::Info {
        block_id: "block:w".to_owned(),
        info: std::sync::Arc::new(reporting("done", serde_json::json!({}))),
    });
    let (render, _, row) = scene.act("other-session-calmed", |ui| ui.find("Servers").unwrap().bounds());
    let icon = Rectangle { x: 160.0, y: row.y, width: 48.0, height: row.height };
    assert!(!render.contains(icon, t.status_blocked));
    assert!(render.contains(icon, t.status_working), "working is now the most urgent");
}

/// The host block's first line is the active session, the second the host.
#[test]
fn the_host_blocks_first_line_is_the_active_sessions_name() {
    let (_, _, first) = side_scene().act("host-first-line", |ui| ui.find("work").unwrap().bounds());
    assert!(first.y < 36.0, "the first match is in the host block, not a row: {first:?}");
    let (_, _, first) = {
        let mut scene = side_scene();
        scene.send(backend::Event::Sessions {
            sessions: vec![
                chicxulub::session::SessionSummary { session_id: CURRENT.into(), label: "work".into() },
                chicxulub::session::SessionSummary { session_id: AGENTS.into(), label: "Agents".into() },
            ],
            current: AGENTS.to_owned(),
        });
        scene.act("host-first-line-other", |ui| ui.find("Agents").unwrap().bounds())
    };
    assert!(first.y < 36.0, "and it follows the active session: {first:?}");
}

// ---------------------------------------------------------------------------
// HorizontalTabs: sessions and tabs in the title bar, the default
// ---------------------------------------------------------------------------

mod horizontal_tabs {
    use super::*;
    use chicxulub::backend::Command;
    use chicxulub::menu::Target;
    use snapshot::Wired;

    const BAR: f32 = 44.0;

    /// The picker's box: after the 8px padding, the 24px dot and a gap.
    fn picker() -> Rectangle {
        Rectangle { x: 36.0, y: 4.0, width: 200.0, height: 36.0 }
    }

    /// A tab's label's row, widened to the whole tab, which ends at most
    /// `tab-max-width` further on.
    fn tab_of(label: Rectangle) -> Rectangle {
        Rectangle { x: label.x - 12.0, y: 6.0, width: 200.0, height: 32.0 }
    }

    #[test]
    fn the_default_layout_puts_the_tabs_in_a_44px_title_bar_over_the_panes() {
        let ground = snapshot::window_ground();
        let render = tabs_scene().render("htabs-layout");
        // No sidebar: the panes start 8px from the left, under the bar.
        assert_filled(&render, Rectangle { x: 0.0, y: 200.0, width: 8.0, height: 200.0 }, ground, "the left margin");
        assert!(!near(render.at(Point::new(8.5, 300.0)), ground), "the frame starts at x = 8{}", render.sketch());
        assert!(!near(render.at(Point::new(500.0, BAR + 0.5)), ground), "and at y = 44");
        assert_filled(&render, Rectangle { x: 600.0, y: 0.0, width: 200.0, height: 4.0 }, ground, "the bar's top");
        assert_filled(&render, Rectangle { x: WINDOW.width - 8.0, y: 200.0, width: 8.0, height: 100.0 }, ground, "the right margin");
    }

    #[test]
    fn the_bar_names_the_session_and_its_windows_and_no_other_session() {
        let (_, _, (session, one, two, agents)) = tabs_scene().act("htabs-names", |ui| {
            (
                ui.find("work").map(|found| found.bounds()),
                ui.find("one").map(|found| found.bounds()),
                ui.find("two").map(|found| found.bounds()),
                ui.find("Agents").is_ok(),
            )
        });
        let (session, one, two) = (session.unwrap(), one.unwrap(), two.unwrap());
        assert!(session.x >= picker().x && session.y < BAR, "the session names the picker: {session:?}");
        assert!(one.x > session.x + session.width, "the tabs follow the picker");
        assert!(two.x > one.x + one.width, "in their order");
        assert!(one.y < BAR && two.y < BAR, "in the title bar");
        assert!(!agents, "the other sessions wait in the picker's menu");
    }

    #[test]
    fn the_active_tab_is_raised_in_fg_and_the_others_are_chrome_muted() {
        let t = tokens();
        let (render, _, (one, two)) = tabs_scene().act("htabs-active", |ui| {
            (ui.find("one").unwrap().bounds(), ui.find("two").unwrap().bounds())
        });
        assert!(render.contains(one, t.fg) && !render.contains(one, t.chrome_muted), "the active label is fg");
        assert!(render.contains(two, t.chrome_muted) && !render.contains(two, t.fg), "another is muted");
        // `raised` just left of the active label, inside its tab; the ground
        // behind an inactive one.
        let before = |label: Rectangle| Point::new(label.x - 6.0, label.y + label.height / 2.0);
        assert!(near(render.at(before(one)), t.raised), "the active tab is raised");
        assert!(near(render.at(before(two)), snapshot::window_ground()), "an inactive one has no box");
    }

    /// A tab carries its window's status; the picker carries the most urgent
    /// status of the *other* sessions, and nothing for the shown one.
    #[test]
    fn the_picker_shows_the_status_elsewhere_and_each_tab_its_own() {
        let t = tokens();
        let scene = tabs_scene();
        let (render, _, two) = scene.act("htabs-status-calm", |ui| ui.find("two").unwrap().bounds());
        assert!(!render.contains(picker(), t.status_blocked), "a blocked pane here is not news elsewhere");
        assert!(render.contains(tab_of(two), t.status_working), "the second window is working");

        let scene = scene.info("block:l", reporting("blocked", serde_json::json!({"kind": "question"})));
        let render = scene.render("htabs-status-elsewhere");
        assert!(render.contains(picker(), t.status_blocked), "Agents is blocked, and the picker says so");
    }

    #[test]
    fn the_picker_opens_a_menu_of_every_session_and_enter_switches() {
        let mut wired = Wired::new(tabs_scene());
        let (_, messages, ()) = wired.scene.act("htabs-picker-click", |ui| {
            ui.point_at(Point::new(picker().x + 20.0, 22.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        let opened = messages.iter().find(|message| {
            matches!(message, Message::Menu(chicxulub::menu::Msg::Open { target: Target::Picker, .. }))
        });
        let opened = opened.cloned().expect("a click on the picker asks for its menu");
        wired.scene.send_message(opened);
        let menu = wired.scene.app().menu().expect("the picker's menu is open");
        assert_eq!(menu.at.x, picker().x, "its left edge is the picker's");
        let (render, _, found) = wired.scene.act("htabs-picker-open", |ui| {
            ["Agents", "Servers", "Shell", "New session", "2 tabs", "1 tab"].map(|text| ui.find(text).is_ok())
        });
        assert!(found.iter().all(|found| *found), "every session, its tab count and New session: {found:?}{}", render.sketch());

        // Down, down: past the current session to Agents.
        use iced::keyboard::{Modifiers, key::Code, key::Named};
        wired.drain();
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        assert_eq!(wired.drain(), vec![Command::SelectSession(AGENTS.to_owned())]);
        assert!(wired.scene.app().menu().is_none(), "and the menu closes");
    }

    #[test]
    fn a_tab_shows_its_close_button_when_active_or_hovered_and_it_closes_that_window() {
        let ground = snapshot::window_ground();
        let mut wired = Wired::new(tabs_scene());
        let (calm, _, two) = wired.scene.act("htabs-close-calm", |ui| ui.find("two").unwrap().bounds());
        // "two" is short, so its tab is held at its 96px minimum: the label's
        // 12px padding and 1px border, then 96 on, less the 4px padding and
        // the 20px slot, is where the close button goes.
        let slot = Rectangle { x: two.x - 13.0 + 96.0 - 1.0 - 4.0 - 20.0, y: 12.0, width: 20.0, height: 20.0 };
        let calm_ink = calm.ink(slot, ground);
        wired.scene.send_message(Message::HoverTab("window:two".to_owned()));
        let hovered = wired.scene.render("htabs-close-hovered");
        let hovered_ink = hovered.ink(slot, ground);
        assert!(calm_ink < 0.001, "an inactive tab's close slot is empty: {calm_ink}");
        assert!(hovered_ink > calm_ink, "the pointer shows it{}", hovered.sketch());

        wired.drain();
        wired.scene.send_message(Message::CloseWindow("window:two".to_owned()));
        assert_eq!(wired.drain(), vec![Command::CloseWindow("window:two".to_owned())]);
    }

    /// Too many tabs for the row: the ones that do not fit fold into "+N",
    /// which carries their most urgent status, and the active one stays.
    #[test]
    fn tabs_that_do_not_fit_fold_into_a_more_button_and_the_active_one_stays() {
        let t = tokens();
        let names: Vec<String> = (0..14).map(|n| format!("window number {n:02}")).collect();
        let windows: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(n, name)| window_json(&format!("window:{n}"), name, &format!("block:{n}"), &[&format!("block:{n}")]))
            .collect();
        let mut scene = Scene::horizontal()
            .sessions(&[(CURRENT, "work")], CURRENT)
            .resized(WINDOW)
            .view(tree_view(CURRENT, "work", "window:12", &windows))
            .info("block:9", reporting("blocked", serde_json::json!({"kind": "question"})));
        scene.send(backend::Event::Status(backend::Status::Online));
        let (render, _, (first, active, last)) = scene.act("htabs-overflow", |ui| {
            (
                ui.find("window number 00").is_ok(),
                ui.find("window number 12").map(|found| found.bounds()),
                ui.find("window number 13").is_ok(),
            )
        });
        assert!(first, "the first tab stays");
        let active = active.expect("the active tab is kept in the row");
        assert!(active.y < BAR);
        assert!(!last, "a tab past the room is folded away");
        // The folded ones hold a blocked window, so the "+N" button shows it,
        // after the active tab and before the + button.
        let after = Rectangle { x: active.x + active.width, y: 4.0, width: 200.0, height: 36.0 };
        assert!(render.contains(after, t.status_blocked), "the fold shows the blocked tab it holds{}", render.sketch());
    }

    #[test]
    fn the_tab_layout_switches_to_the_sidebar_and_back() {
        let mut scene = tabs_scene();
        scene.send_message(Message::Perform(chicxulub::actions::Action::ToggleTabLayout));
        let (_, _, host) = scene.act("htabs-switched", |ui| ui.find("Agents").map(|found| found.bounds()));
        let host = host.expect("the sidebar lists every session");
        assert!(host.x < ui::SIDEBAR_WIDTH && host.y > BAR, "in the sidebar: {host:?}");
        scene.send_message(Message::Perform(chicxulub::actions::Action::ToggleTabLayout));
        let (_, _, agents) = scene.act("htabs-switched-back", |ui| ui.find("Agents").is_ok());
        assert!(!agents, "and back to the title bar");
    }
}

// ---------------------------------------------------------------------------
// The design system's components: dialog, palette, prompt, button, kbd
// ---------------------------------------------------------------------------

mod components {
    use super::*;
    use chicxulub::components::{self, Button};
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};

    const T: theme::Theme = theme::Theme::dark();

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn area(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle { x, y, width, height }
    }

    /// Where a dialog floating over the window has its left edge and top.
    const DIALOG_LEFT: f32 = (1024.0 - 560.0) / 2.0;
    const DIALOG_TOP: f32 = 40.0;
    /// The first row of a list: under the 44px search row, inside 4px of
    /// padding.
    const FIRST_ROW: f32 = DIALOG_TOP + 44.0 + 4.0;

    fn palette_open(query: &str) -> snapshot::Wired {
        let mut wired = panelled();
        wired.press(Code::KeyP, "p", Modifiers::SHIFT | Modifiers::LOGO);
        wired.scene.send_message(Message::PaletteTyped(query.to_owned()));
        wired
    }

    fn pick_prompt() -> snapshot::Wired {
        let scene = Scene::new()
            .resized(WINDOW)
            .view(stacked("block:top"))
            .block("block:top", Grid::sized(20, 5).background(DARK))
            .block("block:bottom", Grid::sized(20, 5).background(DARK))
            .prompt(snapshot::prompt_from(serde_json::json!({
                "call_id": "9",
                "prompt": {
                    "kind": "pick",
                    "title": "Open project",
                    "items": [
                        {"id": "/src/rex", "title": "rex-term", "subtitle": "~/src"},
                        {"id": "/src/server", "title": "rex-server", "subtitle": "~/src"},
                    ],
                },
                "timeout_ms": 300000,
            })));
        snapshot::Wired::new(scene)
    }

    /// The widest run of pixels near `rgb` along any one row of `bounds`, in
    /// logical pixels. A line under text is a long run; a glyph never is.
    fn longest_run(render: &snapshot::Render, bounds: Rectangle, rgb: Rgb) -> f32 {
        let mut longest = 0.0f32;
        let mut y = bounds.y;
        while y < bounds.y + bounds.height {
            let (mut run, mut x) = (0.0f32, bounds.x);
            while x < bounds.x + bounds.width {
                if snapshot::near(render.at(p(x, y)), rgb, 40) {
                    run += 0.5;
                    longest = longest.max(run);
                } else {
                    run = 0.0;
                }
                x += 0.5;
            }
            y += 0.5;
        }
        longest
    }

    #[test]
    fn the_dialog_is_560_wide_with_a_one_pixel_line_border() {
        let dialog = components::dialog::<()>(
            iced::widget::Space::new().width(iced::Length::Fill).height(100),
            T.panel_shadow,
        );
        let render = snapshot::render_widget("dialog-edge", [0x30, 0x60, 0x30], 20.0, dialog);
        // Left edge: one pixel of line, then the background.
        assert_eq!(render.at(p(20.25, 70.0)), T.line, "the border");
        assert_eq!(render.at(p(21.25, 70.0)), T.bg, "and then the inside");
        // The right edge is 560 on: 20 + 560.
        assert_eq!(render.at(p(579.5, 70.0)), T.line, "the right border");
        assert_eq!(render.at(p(578.5, 70.0)), T.bg);
        assert_ne!(render.at(p(580.5, 70.0)), T.line, "and it stops there");
    }

    #[test]
    fn surfaces_that_ask_for_a_choice_carry_the_accent_shadow_and_the_rest_the_panel_shadow() {
        // The right edge of the dialog is at 792; the shadow is the same shape
        // moved by 4, so it shows as a band 4 wide just beyond it.
        let edge = DIALOG_LEFT + 560.0;
        assert_ne!(T.accent_shadow.color, T.panel_shadow.color, "else nothing below tells them apart");

        // The palette and the prompt both ask for input or a choice.
        let wired = palette_open("pane");
        let palette = wired.render("shadow-of-palette");
        assert_eq!(palette.at(p(edge + 2.0, 120.0)), T.accent_shadow.color);
        assert_ne!(palette.at(p(edge + 6.0, 120.0)), T.accent_shadow.color, "no blur past it");

        let wired = pick_prompt();
        let prompt = wired.render("shadow-of-prompt");
        assert_eq!(prompt.at(p(edge + 2.0, 100.0)), T.accent_shadow.color);

        // A panel that only shows or edits settings stays neutral, so the
        // accent does not leak into every dialog.
        let mut wired = panelled();
        wired.press(Code::Comma, ",", Modifiers::LOGO);
        let settings = wired.render("shadow-of-settings");
        assert_eq!(settings.at(p(edge + 2.0, 200.0)), T.panel_shadow.color);
    }

    #[test]
    fn a_selected_palette_row_has_no_box_and_no_ring_only_the_arrow_in_its_slot() {
        let wired = palette_open("");
        let render = wired.render("palette-row-arrow");
        let left = DIALOG_LEFT + 4.0;
        // Neither the first, selected row nor the second has a ring, a box or
        // a coloured stripe on its side.
        for top in [FIRST_ROW, FIRST_ROW + 32.0] {
            assert_eq!(render.at(p(left + 0.25, top + 16.0)), T.bg, "no ring, left");
            assert_eq!(render.at(p(300.0, top + 0.25)), T.bg, "no ring, top");
            assert_eq!(render.at(p(left + 4.0, top + 6.0)), T.bg, "no box inside");
        }
        // The arrow sits in the 15px slot 8 in from the row's edge: on the
        // selected row, and only there.
        let slot = |top: f32| area(left + 8.0, top, 15.0, 32.0);
        assert!(render.contains(slot(FIRST_ROW), T.accent), "the arrow\n{}", render.sketch());
        assert!(!render.contains(slot(FIRST_ROW + 32.0), T.accent), "the slot is empty on the next row");
    }

    /// One palette row on its own, 560 wide, with its top left at (20, 20).
    fn lone_row(name: &str, row: components::ListRow<'_, ()>) -> snapshot::Render {
        let widget = iced::widget::container(row.view()).width(iced::Length::Fixed(560.0)).into();
        snapshot::render_widget(name, T.bg, 20.0, widget)
    }

    fn palette_row(kind: components::RowKind, title: &str) -> components::ListRow<'static, ()> {
        components::ListRow::new(components::Rows::Palette { kind }, title, ())
    }

    /// The x of every point along a lone row where a key chip's fill shows. A
    /// line near the chip's top is used, which is above its letters, so only
    /// the fill (`raised`) is ever there.
    fn chip_xs(render: &snapshot::Render) -> Vec<f32> {
        (0..1120)
            .map(|step| 20.0 + step as f32 * 0.5)
            .filter(|x| render.at(p(*x, 29.0)) == T.raised)
            .collect()
    }

    /// Whether `render` has the muted colour anywhere in `bounds`.
    fn has_muted(render: &snapshot::Render, bounds: Rectangle) -> bool {
        longest_run(render, bounds, T.muted) > 0.0
    }

    #[test]
    fn every_kind_of_palette_row_draws_its_tag_in_a_52px_column_and_the_title_after_it() {
        use components::RowKind;
        // Row left is 20; the slot starts 8 in and is 15 wide, then 8 of gap.
        let column = area(20.0 + 8.0 + 15.0 + 8.0, 20.0, 52.0, 32.0);
        for kind in [RowKind::Command, RowKind::Session, RowKind::Window, RowKind::Pane] {
            let render = lone_row(&format!("kind-{}", kind.tag()), palette_row(kind, "Title"));
            assert!(has_muted(&render, column), "{} is tagged in the column\n{}", kind.tag(), render.sketch());
            // The title starts after the column and its 8px gap, whatever the
            // word before it.
            assert!(
                !render.contains(area(20.0 + 8.0 + 15.0 + 8.0 + 52.0, 20.0, 7.0, 32.0), T.fg),
                "{}: nothing of the title inside the gap",
                kind.tag()
            );
            assert!(
                render.contains(area(20.0 + 8.0 + 15.0 + 8.0 + 52.0 + 8.0, 20.0, 40.0, 32.0), T.fg),
                "{}: the title follows",
                kind.tag()
            );
        }
    }

    #[test]
    fn a_pane_row_adds_its_directory_and_the_right_hand_side_runs_status_chips_then_place() {
        use components::RowKind;
        let right = 20.0 + 560.0;
        let mut pane = palette_row(RowKind::Pane, "cargo test");
        pane.sub = "~/src/rex".to_owned();
        pane.status = chicxulub::blockinfo::State::Working;
        pane.keys = vec!["ctrl+b".to_owned(), "c".to_owned()];
        pane.label = components::place_pane("Agents", "tests");
        let render = lone_row("pane-row", pane);
        // The directory is muted text after the title, well left of the right
        // hand side.
        assert!(has_muted(&render, area(20.0 + 91.0 + 70.0, 20.0, 80.0, 32.0)), "the directory\n{}", render.sketch());
        // The place is the last thing on the row: muted pixels right of the
        // chips, which are drawn on `raised`.
        let chips = chip_xs(&render);
        let chips_right = *chips.last().expect("the chips");
        assert!(
            has_muted(&render, area(chips_right + 1.0, 20.0, right - chips_right - 1.0, 32.0)),
            "the place comes after the chips\n{}",
            render.sketch()
        );
        let first_chip = chips[0];
        assert!(
            render.contains(area(first_chip - 22.0, 20.0, 20.0, 32.0), T.status_working),
            "the status icon is just before the chips\n{}",
            render.sketch()
        );
    }

    /// How many pixels of `bounds` are near `rgb`: more ink where the weight
    /// is heavier, whatever the shape.
    fn ink(render: &snapshot::Render, bounds: Rectangle, rgb: Rgb) -> usize {
        let mut count = 0;
        let mut y = bounds.y;
        while y < bounds.y + bounds.height {
            let mut x = bounds.x;
            while x < bounds.x + bounds.width {
                if snapshot::near(render.at(p(x, y)), rgb, 40) {
                    count += 1;
                }
                x += 0.5;
            }
            y += 0.5;
        }
        count
    }

    /// A pane row titled `cargo` whose directory is `/home/dan/dev`, with the
    /// given letters of each marked.
    fn matched_pane(
        name: &str,
        title: std::ops::Range<usize>,
        sub: Vec<std::ops::Range<usize>>,
    ) -> snapshot::Render {
        let mut pane = palette_row(components::RowKind::Pane, "cargo");
        pane.emphasis = vec![title];
        pane.sub = "/home/dan/dev".to_owned();
        pane.sub_emphasis = sub;
        lone_row(name, pane)
    }

    // The title starts at 20 + 8 + 15 + 8 + 52 + 8 = 111 and `cargo` is about
    // 40 wide, so the directory starts near 159 and its first four letters,
    // `/hom`, are inside 160..190; the title's own letters are inside
    // 111..150.
    const SUB_FIRST: (f32, f32) = (160.0, 28.0);
    const SUB_LATER: (f32, f32) = (215.0, 40.0);
    const TITLE_AT: (f32, f32) = (111.0, 38.0);

    fn sub_area(at: (f32, f32)) -> Rectangle {
        area(at.0, 24.0, at.1, 24.0)
    }

    #[test]
    fn a_pane_found_by_its_directory_draws_the_matched_run_bold_underlined_and_muted() {
        let render = matched_pane("sub-match", 0..0, vec![0..4]);
        let plain = matched_pane("sub-plain", 0..0, vec![]);
        assert!(
            longest_run(&render, sub_area(SUB_FIRST), T.muted) >= 20.0,
            "the matched run is underlined in muted\n{}",
            render.sketch()
        );
        assert!(longest_run(&render, sub_area(SUB_LATER), T.muted) < 10.0, "the rest is not");
        assert!(longest_run(&plain, sub_area(SUB_FIRST), T.muted) < 10.0, "nothing without a match");
        // It is muted, not promoted: no `fg` anywhere in the directory.
        assert!(!render.contains(sub_area(SUB_FIRST), T.fg), "the run keeps its colour");
        assert!(!render.contains(sub_area(SUB_LATER), T.fg));
        // The title is not emphasised.
        assert!(longest_run(&render, area(TITLE_AT.0, 20.0, TITLE_AT.1, 24.0), T.fg) < 12.0, "title is plain");
        // Heavier than the same letters at 400: more ink above the underline.
        let above = |render: &snapshot::Render| ink(render, area(SUB_FIRST.0, 22.0, SUB_FIRST.1, 12.0), T.muted);
        assert!(above(&render) > above(&plain), "the matched run is bold");
    }

    /// A row whose title and directory are both `cargo`, with the given
    /// letters of one of them marked. Two letters of five leave a plain tail,
    /// which is the thing a whole-word bold would get wrong.
    fn cargo_row(name: &str, in_title: bool, marked: std::ops::Range<usize>) -> snapshot::Render {
        let mut pane = palette_row(components::RowKind::Pane, "cargo");
        pane.sub = "cargo".to_owned();
        if in_title {
            pane.emphasis = vec![marked];
        } else {
            pane.sub_emphasis = vec![marked];
        }
        lone_row(name, pane)
    }

    #[test]
    fn the_letters_after_a_matched_run_are_not_bold_in_the_title_or_the_directory() {
        // Ink above the underline over the whole word: bold letters carry more
        // of it than regular ones. If a word took the weight of its first
        // letter, marking two letters of five would weigh as much as marking
        // all five; it must weigh clearly less, but more than marking none.
        for (field, in_title, region) in [
            // The regions stop above the underline, which a shorter run
            // draws shorter and which would otherwise muddy the weights.
            ("title", true, area(111.0, 24.0, 45.0, 14.0)),
            ("directory", false, area(158.0, 26.0, 35.0, 11.0)),
        ] {
            let colour = if in_title { T.fg } else { T.muted };
            let none = ink(&cargo_row(&format!("tail-{field}-none"), in_title, 0..0), region, colour);
            let some = ink(&cargo_row(&format!("tail-{field}-some"), in_title, 0..2), region, colour);
            let all = ink(&cargo_row(&format!("tail-{field}-all"), in_title, 0..5), region, colour);
            assert!(all > none, "{field}: bold weighs more than regular ({all} vs {none})");
            assert!(some > none, "{field}: the matched letters are bold ({some} vs {none})");
            assert!(
                ((some - none) as f32) < (all - none) as f32 * 0.7,
                "{field}: the tail stays regular, so two bold letters weigh well under five (none {none}, two {some}, five {all})"
            );
        }
    }

    #[test]
    fn a_pane_found_by_its_title_is_unchanged_and_the_directory_stays_plain() {
        let render = matched_pane("sub-title", 0..5, vec![]);
        assert!(longest_run(&render, area(TITLE_AT.0, 20.0, TITLE_AT.1, 24.0), T.fg) >= 28.0, "title underlined");
        assert!(longest_run(&render, sub_area(SUB_FIRST), T.muted) < 10.0);
        assert!(longest_run(&render, sub_area(SUB_LATER), T.muted) < 10.0);
    }

    #[test]
    fn a_pane_matched_in_both_shows_both() {
        let render = matched_pane("sub-both", 0..5, vec![0..4]);
        assert!(longest_run(&render, area(TITLE_AT.0, 20.0, TITLE_AT.1, 24.0), T.fg) >= 28.0, "title");
        assert!(longest_run(&render, sub_area(SUB_FIRST), T.muted) >= 20.0, "directory");
    }

    #[test]
    fn a_pick_row_has_no_directory_and_draws_none() {
        let mut pick = components::ListRow::new(components::Rows::Pick { marked: false }, "cargo", ());
        pick.emphasis = vec![0..5];
        let render = lone_row("sub-pick", pick);
        assert!(!has_muted(&render, area(160.0, 20.0, 300.0, 32.0)), "nothing muted after the title\n{}", render.sketch());
    }

    #[test]
    fn directory_ranges_out_of_range_or_overlapping_behave_like_the_titles() {
        let clean = matched_pane("sub-clean", 0..0, vec![2..6]);
        let messy = matched_pane("sub-messy", 0..0, vec![4..6, 2..5, 3..4, 40..90, 13..99]);
        let whole = area(20.0, 20.0, 560.0, 32.0);
        assert_eq!(ink(&clean, whole, T.muted), ink(&messy, whole, T.muted), "overlaps merge");
        // Past the end of the directory marks nothing and does not panic.
        let past = matched_pane("sub-past", 0..0, vec![50..60]);
        let plain = matched_pane("sub-nothing", 0..0, vec![]);
        assert_eq!(ink(&past, whole, T.muted), ink(&plain, whole, T.muted));
        assert_ne!(ink(&clean, whole, T.muted), ink(&plain, whole, T.muted), "and a real range does show");
    }

    #[test]
    fn session_and_window_rows_say_where_they_live_without_chips() {
        use components::RowKind;
        let mut window = palette_row(RowKind::Window, "cargo");
        window.label = components::place_window("Agents");
        let render = lone_row("window-row", window);
        assert!(chip_xs(&render).is_empty(), "a window has no key chips");
        assert!(has_muted(&render, area(20.0 + 400.0, 20.0, 160.0, 32.0)), "in Agents\n{}", render.sketch());

        let mut session = palette_row(RowKind::Session, "Agents");
        session.label = components::place_session("rex.local", 2);
        let render = lone_row("session-row", session);
        assert!(has_muted(&render, area(20.0 + 380.0, 20.0, 180.0, 32.0)), "host and clients\n{}", render.sketch());
    }

    #[test]
    fn a_selected_row_goes_bold_and_nothing_moves() {
        use components::RowKind;
        let plain = lone_row("row-rest", palette_row(RowKind::Command, "Split"));
        let mut chosen = palette_row(RowKind::Command, "Split");
        chosen.selected = true;
        let chosen = lone_row("row-chosen", chosen);
        let ink = |render: &snapshot::Render| {
            let mut count = 0;
            let mut x = 20.0 + 91.0;
            while x < 20.0 + 160.0 {
                let mut y = 20.0;
                while y < 52.0 {
                    if snapshot::near(render.at(p(x, y)), T.fg, 40) {
                        count += 1;
                    }
                    y += 0.5;
                }
                x += 0.5;
            }
            count
        };
        assert!(ink(&chosen) > ink(&plain), "bold has more ink: {} vs {}", ink(&chosen), ink(&plain));
        assert!(!plain.contains(area(28.0, 20.0, 15.0, 32.0), T.accent), "no arrow at rest");
        assert!(chosen.contains(area(28.0, 20.0, 15.0, 32.0), T.accent), "an arrow when chosen");
        // The kind column does not move.
        assert!(has_muted(&chosen, area(51.0, 20.0, 52.0, 32.0)));
    }

    #[test]
    fn the_letters_a_search_matched_are_drawn_bold_and_underlined() {
        // "close" matches the first word of "Close Pane" and not the second.
        let wired = palette_open("close");
        let render = wired.render("match-underline");
        // 4 of list padding, then the slot's 8 and 15, the kind column's 52,
        // and 8 of gap before each.
        let text_left = DIALOG_LEFT + 4.0 + 8.0 + 15.0 + 8.0 + 52.0 + 8.0;
        let underline = |from: f32, to: f32| {
            longest_run(&render, area(text_left + from, FIRST_ROW + 4.0, to - from, 24.0), T.fg)
        };
        let matched = underline(2.0, 32.0);
        let unmatched = underline(44.0, 70.0);
        assert!(matched >= 24.0, "the matched letters are underlined: {matched}\n{}", render.sketch());
        assert!(unmatched < 12.0, "the rest is not: {unmatched}");
    }

    #[test]
    fn the_search_row_is_44_tall_with_only_a_bottom_border() {
        let wired = palette_open("");
        let render = wired.render("search-row");
        // Down the middle, away from text: the dialog's own top border, the
        // row's background, and then its one rule 44px below the top.
        assert_eq!(render.at(p(600.0, DIALOG_TOP + 0.25)), T.line, "the dialog's edge");
        assert_eq!(render.at(p(600.0, DIALOG_TOP + 20.0)), T.bg);
        assert_eq!(render.at(p(600.0, DIALOG_TOP + 42.25)), T.bg);
        assert_eq!(render.at(p(600.0, DIALOG_TOP + 43.25)), T.line, "the bottom border");
        assert_eq!(render.at(p(600.0, DIALOG_TOP + 44.75)), T.bg, "and nothing under it");
        // No box round the field: just the dialog's own one-pixel edge at the
        // side, and the background right up to it.
        assert_eq!(render.at(p(DIALOG_LEFT + 0.25, DIALOG_TOP + 20.0)), T.line);
        assert_eq!(render.at(p(DIALOG_LEFT + 1.25, DIALOG_TOP + 20.0)), T.bg);
        assert_eq!(render.at(p(DIALOG_LEFT + 8.0, DIALOG_TOP + 20.0)), T.bg);
    }

    #[test]
    fn a_primary_button_is_yellow_with_a_pink_band_and_presses_by_three() {
        let button = || Button::primary("Restore").on_press(()).into();
        let rest = snapshot::render_widget("button-primary-rest", [0x20, 0x20, 0x30], 20.0, button());
        // Box (20,20), 32 high. Fill inside the 2px `fg` border.
        assert_eq!(rest.at(p(20.5, 36.0)), T.fg, "the 2px outline");
        assert_eq!(rest.at(p(22.5, 30.0)), T.pop_yellow, "the fill");
        // The shadow is a band 3px wide at the bottom, and moves with nothing.
        assert_eq!(rest.at(p(40.0, 52.0 + 1.5)), T.pop_shadow_sm.color, "the band below");
        assert!(rest.contains(area(20.0, 52.0, 60.0, 3.0), T.pop_shadow_sm.color));

        let held = snapshot::render_widget_with(
            "button-primary-held",
            [0x20, 0x20, 0x30],
            20.0,
            button(),
            |ui| {
                ui.point_at(p(40.0, 36.0));
                let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
                    iced::mouse::Button::Left,
                ))]);
            },
        );
        // Moved by (3,3): the outline's corner is now at (23,23), and the old
        // corner shows the ground.
        assert_eq!(held.at(p(23.5, 40.0)), T.fg, "the outline has moved right");
        assert_eq!(held.at(p(20.5, 40.0)), [0x20, 0x20, 0x30], "and left its place");
        assert_eq!(held.at(p(40.0, 23.5)), T.fg, "and down");
        assert_eq!(held.at(p(40.0, 20.5)), [0x20, 0x20, 0x30]);
        // It has pressed into its shadow: no pink left anywhere.
        assert!(!held.contains(area(0.0, 0.0, 200.0, 100.0), T.pop_shadow_sm.color));
    }

    #[test]
    fn a_danger_button_is_never_filled() {
        let danger = Button::danger("Close window").on_press(()).into();
        let render = snapshot::render_widget("button-danger", [0x20, 0x20, 0x30], 20.0, danger);
        assert_eq!(render.at(p(20.5, 36.0)), T.danger, "the outline");
        assert_eq!(render.at(p(24.0, 24.0)), [0x20, 0x20, 0x30], "no fill: the ground shows");
        assert!(!render.contains(area(0.0, 0.0, 300.0, 100.0), T.pop_yellow));
        assert!(!render.contains(area(0.0, 52.0, 300.0, 6.0), T.pop_shadow_sm.color), "and no shadow");
    }

    #[test]
    fn a_kbd_chip_has_a_two_pixel_bottom_border() {
        let chip = components::kbd::<()>("ctrl+b");
        let render = snapshot::render_widget("kbd-chip", [0x20, 0x20, 0x30], 20.0, chip);
        let x = 28.0;
        // 1 + 1 + 14 + 2: eighteen tall.
        assert_eq!(render.at(p(x, 20.25)), T.line, "top border");
        assert_eq!(render.at(p(x, 21.25)), T.raised, "then the face");
        assert_eq!(render.at(p(x, 36.25)), T.line, "bottom border, the pixel above");
        assert_eq!(render.at(p(x, 37.25)), T.line, "and the last pixel");
        assert_eq!(render.at(p(x, 35.25)), T.raised, "two of them, no more");
        assert_eq!(render.at(p(x, 38.75)), [0x20, 0x20, 0x30], "and it stops");
        // One pixel at the sides.
        assert_eq!(render.at(p(20.25, 29.0)), T.line);
        assert_eq!(render.at(p(21.25, 29.0)), T.raised);
    }

    #[test]
    fn a_sequence_is_one_chip_per_key_and_a_chord_is_one_chip() {
        let two = snapshot::render_widget(
            "kbd-sequence",
            [0x20, 0x20, 0x30],
            20.0,
            components::kbd_keys::<()>(&["ctrl+b".to_owned(), "%".to_owned()]),
        );
        let one = snapshot::render_widget(
            "kbd-chord",
            [0x20, 0x20, 0x30],
            20.0,
            components::kbd_keys::<()>(&["ctrl+shift+c".to_owned()]),
        );
        let ground = [0x20, 0x20, 0x30];
        // Count the chips along the row by the number of times a line-coloured
        // left edge follows ground.
        let chips = |render: &snapshot::Render| {
            let (mut count, mut was_ground) = (0, true);
            let mut x = 20.0;
            while x < 400.0 {
                let here = render.at(p(x, 29.0));
                if here == T.line && was_ground {
                    count += 1;
                }
                was_ground = here == ground;
                x += 0.5;
            }
            count
        };
        assert_eq!(chips(&two), 2, "ctrl+b then %: one chip per key");
        assert_eq!(chips(&one), 1, "a chord is one chip");
    }

    #[test]
    fn the_prompts_arrow_sits_in_a_fixed_slot_on_the_selected_row_only() {
        let mut wired = pick_prompt();
        let first = wired.render("pick-arrow-on-first");
        // The slot: 15 wide, inside the list's 4 and the row's 8 of padding.
        let slot = |row: f32| area(DIALOG_LEFT + 12.0, FIRST_ROW + 32.0 * row, 15.0, 32.0);
        assert!(first.contains(slot(0.0), T.accent), "the arrow is on the selected row");
        assert!(!first.contains(slot(1.0), T.accent), "and not on the other");
        // No box and no ring on a prompt's selected row.
        assert_eq!(first.at(p(DIALOG_LEFT + 4.25, FIRST_ROW + 16.0)), T.bg);
        assert_eq!(first.at(p(DIALOG_LEFT + 20.0, FIRST_ROW + 0.25)), T.bg);
        let title_x = |render: &snapshot::Render, row: f32| {
            render
                .ink_bounds(area(DIALOG_LEFT + 30.0, FIRST_ROW + 32.0 * row + 2.0, 200.0, 28.0), T.bg)
                .map(|ink| ink.x)
                .expect("a title")
        };
        let (a1, b1) = (title_x(&first, 0.0), title_x(&first, 1.0));

        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        let second = wired.render("pick-arrow-on-second");
        assert!(second.contains(slot(1.0), T.accent), "the arrow follows the selection");
        assert!(!second.contains(slot(0.0), T.accent));
        let (a2, b2) = (title_x(&second, 0.0), title_x(&second, 1.0));
        assert!((a1 - a2).abs() <= 1.0 && (b1 - b2).abs() <= 1.0, "nothing shifts: {a1} {a2} {b1} {b2}");
        // Both rows start at the same place, arrow or not.
        assert!((a1 - b1).abs() <= 1.0, "{a1} {b1}");
    }

    #[test]
    fn enter_in_a_pick_answers_the_highlighted_row_and_filtering_narrows_it() {
        use chicxulub::backend::Command;
        let mut wired = pick_prompt();
        wired.scene.send_message(Message::PromptTyped("server".to_owned()));
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        assert_eq!(
            wired.drain(),
            vec![Command::Reply {
                call_id: "9".to_owned(),
                result: serde_json::json!({"ids": ["/src/server"]}),
            }]
        );
    }

    /// Return reaches a prompt twice: once as the key the listener heard, and
    /// once as whatever the focused field did with it. One keystroke is one
    /// reply, whichever half arrives second.
    #[test]
    fn returning_in_a_prompt_answers_it_once() {
        use chicxulub::backend::Command;
        use chicxulub::prompt::Answer;
        let scene = Scene::new()
            .resized(WINDOW)
            .view(stacked("block:top"))
            .block("block:top", Grid::sized(20, 5).background(DARK))
            .block("block:bottom", Grid::sized(20, 5).background(DARK))
            .prompt(snapshot::prompt_from(serde_json::json!({
                "call_id": "4",
                "prompt": {"kind": "input", "title": "Name", "value": "x"},
                "timeout_ms": 1,
            })));
        let mut wired = snapshot::Wired::new(scene);

        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        // What a field's `on_submit` would have sent for the same press.
        wired.scene.send_message(Message::PromptAnswered(Answer::Text("x".to_owned())));

        assert_eq!(
            wired.drain(),
            vec![Command::Reply { call_id: "4".to_owned(), result: serde_json::json!({"text": "x"}) }],
            "one Return should answer one question, once"
        );

        // The same for a click that lands as the key is pressed.
        let mut wired = pick_prompt();
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        wired.scene.send_message(Message::PromptPicked("/src/rex".to_owned()));
        assert_eq!(wired.drain().len(), 1);
    }

    #[test]
    fn the_rename_and_settings_panels_use_the_same_dialog_and_panel_shadow() {
        let edge = DIALOG_LEFT + 560.0;
        let mut wired = panelled();
        wired.press(Code::Comma, ",", Modifiers::LOGO);
        let settings = wired.render("settings-in-shell");
        assert_eq!(settings.at(p(edge + 2.0, 200.0)), T.panel_shadow.color);
        assert_eq!(settings.at(p(DIALOG_LEFT + 0.25, 200.0)), T.line);

        wired.scene.send_message(Message::PanelClosed);
        wired.scene.send_message(Message::PaletteRan("session.rename".to_owned()));
        let _ = wired.scene.act("rename-in-shell-opened", |ui| ui.find("Rename Session").is_ok());
    }
}

/// Notices in the corner, and the tray behind the bell.
mod notices {
    use super::*;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};
    use std::time::Duration;

    const T: theme::Theme = theme::Theme::dark();

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn area(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle { x, y, width, height }
    }

    /// The corner: 16 from the right and bottom of the 1024x768 window, and
    /// 360 wide.
    const LEFT: f32 = 1024.0 - 16.0 - 360.0;
    const RIGHT: f32 = 1024.0 - 16.0;
    const BOTTOM: f32 = 768.0 - 16.0;
    /// A collapsed notice: 8 + 24 + 8.
    const COLLAPSED: f32 = 40.0;
    /// The tray: 8 from the right, 28 down (the strip is 32, and it drops
    /// from the bell, 4 of it tucked under).
    const TRAY_LEFT: f32 = 1024.0 - 8.0 - 360.0;
    const TRAY_TOP: f32 = 28.0;

    /// A connected window with two panes, nothing wrong yet.
    fn calm() -> snapshot::Wired {
        let scene = Scene::new()
            .resized(WINDOW)
            .view(stacked("block:top"))
            .block("block:top", Grid::sized(20, 5).background(DARK))
            .block("block:bottom", Grid::sized(20, 5).background(DARK));
        let mut wired = snapshot::Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        wired.keymap(serde_json::json!([]));
        wired
    }

    fn host() -> String {
        std::fs::read_to_string("/proc/sys/kernel/hostname")
            .map(|name| name.trim().to_owned())
            .unwrap_or_else(|_| "localhost".to_owned())
    }

    fn lost_title() -> String {
        format!("Connection lost. Reconnecting to {}\u{2026}", host())
    }

    fn lost(wired: &mut snapshot::Wired, attempt: u32) {
        wired.scene.send(backend::Event::Status(backend::Status::Reconnecting {
            attempt,
            reason: "the control connection closed".to_owned(),
            retry_in: Duration::from_secs(2),
        }));
    }

    fn detail(attempt: u32) -> String {
        format!(
            "Attempt {attempt}; next try in 2s (the control connection closed). Panes stay \
             readable but don't take input until the connection is back."
        )
    }

    fn online(wired: &mut snapshot::Wired) {
        wired.scene.send(backend::Event::Status(backend::Status::Online));
    }

    /// The server announcing itself, as it does at every attach.
    fn server(wired: &mut snapshot::Wired, instance_id: &str) {
        let keymap = serde_json::from_value(serde_json::json!({
            "bindings": [], "diagnostics": [],
            "config": {"path": "init.lua", "exists": true, "instance_id": instance_id, "hash": "h"},
        }))
        .expect("a keymap");
        wired.scene.send(backend::Event::Keymap(std::sync::Arc::new(keymap)));
    }

    /// Clicks the control a person would, draws the result under `name`, and
    /// lets the UI see the messages the click produced.
    fn click(wired: &mut snapshot::Wired, name: &str, label: &str) -> snapshot::Render {
        let (render, messages, ()) = wired.scene.act(name, |ui| {
            ui.click(label).unwrap_or_else(|error| panic!("clicking {label:?}: {error:?}"));
        });
        for message in messages {
            wired.scene.send_message(message);
        }
        render
    }

    fn has(wired: &snapshot::Wired, text: &str) -> bool {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), WINDOW, wired.scene.app().view());
        ui.find(text).is_ok()
    }

    /// The bell is found by its name; the tray's own heading shares it, so
    /// this is only asked while the tray is shut.
    fn bell(wired: &snapshot::Wired) -> bool {
        has(wired, "Notifications")
    }

    fn open_tray(wired: &mut snapshot::Wired, name: &str) -> snapshot::Render {
        click(wired, name, "Notifications")
    }

    // --- the notice ---------------------------------------------------------

    #[test]
    fn a_default_notice_is_360_wide_collapsed_with_the_panel_shadow() {
        let mut wired = calm();
        server(&mut wired, "two");
        let render = wired.render("notice-default-collapsed");
        let top = BOTTOM - COLLAPSED;
        // 1px `line` border on the left and right edges, nothing past them.
        assert!(near(render.at(p(LEFT + 0.25, top + 20.0)), T.line), "left edge");
        assert!(near(render.at(p(RIGHT - 0.5, top + 20.0)), T.line), "right edge");
        assert!(!near(render.at(p(LEFT - 1.0, top + 20.0)), T.line), "outside the left edge");
        assert!(near(render.at(p(LEFT + 5.0, top + 20.0)), T.raised), "raised inside");
        // The hard panel shadow, 4px down and right.
        assert!(near(render.at(p(RIGHT + 2.0, top + 20.0)), T.panel_shadow.color), "right shadow");
        assert!(near(render.at(p(LEFT + 100.0, BOTTOM + 2.0)), T.panel_shadow.color), "bottom shadow");
        // 40 high, its bottom 16 up from the window's.
        assert!(near(render.at(p(LEFT + 100.0, top + 0.25)), T.line), "top border");
        assert!(near(render.at(p(LEFT + 100.0, BOTTOM - 0.5)), T.line), "bottom border");
        assert!(!near(render.at(p(LEFT + 5.0, top - 3.0)), T.raised), "nothing taller");
        // Collapsed: the title, a chevron and ×; no detail, no button.
        assert!(has(&wired, "Server restarted."));
        assert!(has(&wired, "Show more"));
        assert!(has(&wired, "Dismiss"));
        assert!(!has(&wired, "Got it"));
    }

    #[test]
    fn a_danger_notice_has_the_danger_shadow_and_opens_expanded() {
        let mut wired = calm();
        lost(&mut wired, 3);
        let render = wired.render("notice-danger-opening");
        // Expanded: the detail and the one action are showing.
        assert!(has(&wired, &lost_title()));
        assert!(has(&wired, &detail(3)));
        assert!(has(&wired, "Retry now"));
        assert!(has(&wired, "Show less"));
        // The shadow is `danger`, 3px, on the right and the bottom.
        assert!(near(render.at(p(RIGHT + 1.5, BOTTOM - 30.0)), T.danger), "right band");
        assert!(near(render.at(p(LEFT + 100.0, BOTTOM + 1.5)), T.danger), "bottom band");
        assert!(!near(render.at(p(RIGHT + 3.5, BOTTOM - 30.0)), T.danger), "3px, not 4");
        assert!(!render.contains(area(LEFT - 4.0, BOTTOM - 100.0, 3.0, 60.0), T.panel_shadow.color));
        // The lead is `danger`: red ink in the title's first words.
        let lead = area(LEFT + 12.0, BOTTOM - 130.0, 100.0, 40.0);
        assert!(render.colors(lead).iter().any(|(rgb, _)| near(*rgb, T.danger)), "lead in danger");
    }

    #[test]
    fn the_chevron_flips_and_reveals_the_detail_and_its_single_action() {
        let mut wired = calm();
        server(&mut wired, "two");
        let down = wired.render("notice-chevron-down");
        assert!(!has(&wired, "Got it"));

        let _ = click(&mut wired, "notice-chevron-opening", "Show more");
        let open = wired.render("notice-chevron-up");
        assert!(has(&wired, "Show less"));
        assert!(has(&wired, "Got it"));
        assert!(has(
            &wired,
            "The server is a new process (instance two). Terminals are shown from its current \
             state; programs that were running under the old one may not have survived."
        ));

        // The glyph itself turned over: the point of the V is low in its box
        // when closed, and the point of the Λ high when open. The chevron's
        // button is the first of two 24px controls, 4 apart, in the head.
        let button_x = RIGHT - 4.0 - 24.0 - 4.0 - 24.0;
        let notice_top = |render: &snapshot::Render| {
            // Walk up the padding on the notice's left until the border.
            let mut y = BOTTOM - 4.0;
            while near(render.at(p(LEFT + 4.0, y)), T.raised) {
                y -= 0.5;
            }
            y
        };
        let point = |render: &snapshot::Render| {
            let top = notice_top(render);
            let column = area(button_x + 11.5, top + 8.0, 1.0, 24.0);
            let ink = render.ink_bounds(column, T.raised).expect("a chevron");
            ink.y + ink.height / 2.0 - top
        };
        let (closed_mid, open_mid) = (point(&down), point(&open));
        assert!(
            open_mid < closed_mid - 1.0,
            "an open chevron points up: its point is higher than a closed one's ({open_mid} vs {closed_mid})"
        );
    }

    // --- cause and dismissal ------------------------------------------------

    #[test]
    fn dismissing_removes_it_from_the_corner_but_keeps_it_in_the_tray() {
        let mut wired = calm();
        lost(&mut wired, 1);
        assert!(bell(&wired));
        let gone = click(&mut wired, "notice-dismiss-clicking", "Dismiss");
        let _ = gone;
        let render = wired.render("notice-dismiss-after");
        assert!(!has(&wired, &lost_title()), "not in the corner");
        assert!(!render.contains(area(LEFT, 400.0, 360.0, 352.0), T.raised), "the corner is bare");
        assert!(bell(&wired), "the bell remains: the tray still holds it");
        let tray = open_tray(&mut wired, "notice-dismiss-opening-tray");
        let _ = tray;
        assert!(has(&wired, &lost_title()), "and the tray lists it");
    }

    #[test]
    fn a_second_update_to_one_cause_edits_in_place_and_never_stacks() {
        let mut wired = calm();
        lost(&mut wired, 1);
        lost(&mut wired, 2);
        lost(&mut wired, 3);
        let _ = wired.render("notice-update-three");
        assert!(has(&wired, &detail(3)), "the newest words");
        assert!(!has(&wired, &detail(1)), "not the first");
        assert!(!has(&wired, &detail(2)), "nor the second");

        // One row in the tray, not three: the panel is one row tall.
        let _ = open_tray(&mut wired, "notice-update-opening");
        let render = wired.render("notice-update-tray");
        // 36 header + 4 + 32 + 4 under the top.
        let bottom = TRAY_TOP + 36.0 + 4.0 + 32.0 + 4.0;
        assert!(near(render.at(p(TRAY_LEFT + 150.0, bottom - 0.5)), T.line), "its bottom border");
        assert!(near(render.at(p(TRAY_LEFT + 150.0, bottom + 2.0)), T.panel_shadow.color), "one row high");
    }

    #[test]
    fn an_update_does_not_reopen_a_dismissed_notice() {
        let mut wired = calm();
        lost(&mut wired, 1);
        let _ = click(&mut wired, "notice-stays-dismissing", "Dismiss");
        lost(&mut wired, 2);
        lost(&mut wired, 3);
        let render = wired.render("notice-stays-dismissed");
        assert!(!has(&wired, &lost_title()), "still out of the corner");
        assert!(!render.contains(area(LEFT, 400.0, 360.0, 352.0), T.raised));
        // But the tray's row has the newest attempt: its text is current.
        let _ = open_tray(&mut wired, "notice-stays-opening");
        assert!(has(&wired, &lost_title()));
    }

    #[test]
    fn a_dismissed_notice_returns_for_a_new_disconnect_and_a_new_restart() {
        let mut wired = calm();
        lost(&mut wired, 1);
        let _ = click(&mut wired, "notice-return-dismiss-lost", "Dismiss");
        // Reconnected, then dropped again: a new disconnect.
        online(&mut wired);
        lost(&mut wired, 1);
        assert!(has(&wired, &lost_title()), "a new disconnect shows");

        let mut wired = calm();
        server(&mut wired, "two");
        let _ = click(&mut wired, "notice-return-dismiss-restart", "Dismiss");
        assert!(!has(&wired, "Server restarted."));
        // The same server again is only a reconnect.
        server(&mut wired, "two");
        assert!(!has(&wired, "Server restarted."));
        server(&mut wired, "three");
        assert!(has(&wired, "Server restarted."), "a new restart shows");
    }

    #[test]
    fn clearing_the_cause_removes_it_from_the_corner_and_the_tray_together() {
        let mut wired = calm();
        lost(&mut wired, 1);
        server(&mut wired, "two");
        assert!(bell(&wired));
        online(&mut wired);
        // The restart is a cause of its own, and still active.
        assert!(has(&wired, "Server restarted."));
        assert!(!has(&wired, &lost_title()));
        let _ = open_tray(&mut wired, "notice-clear-opening");
        assert!(!has(&wired, &lost_title()), "gone from the tray too");
        assert!(has(&wired, "Server restarted."));

        // Acknowledging the restart (the tray row's own button) ends that
        // cause: nothing is left. The bell stays but goes quiet, and the tray
        // stays open and empty, since the person opened it on purpose and
        // closing it under them would be more jarring than an empty panel.
        let _ = click(&mut wired, "notice-clear-acknowledging", "Got it");
        let render = wired.render("notice-clear-all");
        assert!(bell(&wired), "the bell stays, quiet");
        assert!(
            !render.contains(area(640.0, 0.0, 380.0, 32.0), T.pop_yellow),
            "but it is no longer yellow"
        );
        assert!(!has(&wired, "Server restarted."), "gone from the corner and the tray's rows");
        assert!(!has(&wired, &lost_title()));
        assert!(near(render.at(p(TRAY_LEFT + 0.25, TRAY_TOP + 20.0)), T.line), "the tray is still drawn");
    }

    #[test]
    fn notices_do_not_move_the_pane_rectangles() {
        let calm = calm().render("notice-layout-calm");
        let mut wired = self::calm();
        lost(&mut wired, 1);
        server(&mut wired, "two");
        let noisy = wired.render("notice-layout-noisy");
        // Every pane edge and header the corner does not cover, and the strip
        // above the panes is the bell's alone.
        let mut compared = 0;
        let mut y = 40.0;
        while y < 760.0 {
            let mut x = 212.0;
            while x < 1020.0 {
                let covered = x >= LEFT - 6.0 && y >= BOTTOM - 340.0;
                if !covered {
                    assert_eq!(calm.at(p(x, y)), noisy.at(p(x, y)), "({x}, {y}) moved");
                    compared += 1;
                }
                x += 3.5;
            }
            y += 3.5;
        }
        assert!(compared > 20_000);
    }

    // --- the bell and the tray ----------------------------------------------

    #[test]
    fn the_bell_is_always_there_and_yellow_only_while_the_tray_holds_a_notice() {
        let mut wired = calm();
        let none = wired.render("notice-bell-none");
        assert!(bell(&wired), "drawn even when the tray is empty");
        let strip = area(640.0, 0.0, 380.0, 32.0);
        let bell_box = area(858.0, 2.0, 34.0, 28.0);
        assert!(!none.contains(strip, T.pop_yellow), "no yellow without a notice");
        assert!(none.contains(bell_box, T.chrome_muted), "a quiet bell instead");

        lost(&mut wired, 1);
        let some = wired.render("notice-bell-one");
        assert!(bell(&wired));
        assert!(some.contains(bell_box, T.pop_yellow), "a yellow bell");
        assert!(!some.contains(bell_box, T.chrome_muted), "and no longer the quiet one");
        // No count: a second notice changes nothing about the bell's 28px.
        server(&mut wired, "b");
        let two = wired.render("notice-bell-two");
        let mut y = bell_box.y;
        while y < bell_box.y + bell_box.height {
            let mut x = bell_box.x;
            while x < bell_box.x + bell_box.width {
                assert_eq!(some.at(p(x, y)), two.at(p(x, y)), "the bell changed at ({x}, {y})");
                x += 0.5;
            }
            y += 0.5;
        }

        // Online clears the connection, but the restart is another cause and
        // still stands, so the bell does too.
        online(&mut wired);
        assert!(bell(&wired));
    }

    #[test]
    fn a_done_pane_is_a_done_row_with_a_clear_button_and_the_bell_stays_quiet() {
        let mut wired = calm();
        wired.scene.send(backend::Event::Info {
            block_id: "block:bottom".to_owned(),
            info: std::sync::Arc::new(reporting("done", serde_json::json!({}))),
        });
        let render = wired.render("notice-done-bell");
        let bell_box = area(858.0, 2.0, 34.0, 28.0);
        assert!(!render.contains(bell_box, T.pop_yellow), "done never lights the bell");
        assert!(!has(&wired, "Clear"), "and never toasts");
        let _ = open_tray(&mut wired, "notice-done-tray-opening");
        let _ = wired.render("notice-done-tray");
        assert!(has(&wired, chicxulub::notices::EMPTY), "nothing needs you");
        assert!(has(&wired, "Done"), "but the row is under Done");
        let _ = click(&mut wired, "notice-done-clearing", "Clear");
        assert!(!has(&wired, "Done"), "cleared");
    }

    #[test]
    fn the_tray_panel_is_360_wide_under_a_36px_header() {
        let mut wired = calm();
        lost(&mut wired, 1);
        server(&mut wired, "two");
        let render = open_tray(&mut wired, "notice-tray-click-bell");
        let _ = render;
        let render = wired.render("notice-tray-geometry");
        let left = TRAY_LEFT;
        let right = left + 360.0;
        // A 1px `line` border all round, 360 across.
        assert!(near(render.at(p(left + 0.25, 80.0)), T.line), "left edge");
        assert!(near(render.at(p(right - 0.5, 80.0)), T.line), "right edge");
        assert!(!near(render.at(p(left - 1.0, 80.0)), T.line));
        assert!(near(render.at(p(left + 150.0, TRAY_TOP + 0.25)), T.line), "top edge");
        // On `bg`, with the 1px rule under a 36px header.
        assert!(near(render.at(p(left + 150.0, TRAY_TOP + 10.0)), T.bg), "header ground");
        assert!(near(render.at(p(left + 150.0, TRAY_TOP + 35.5)), T.line), "the header's bottom border");
        assert!(near(render.at(p(left + 150.0, TRAY_TOP + 34.0)), T.bg));
        assert!(near(render.at(p(left + 150.0, TRAY_TOP + 38.0)), T.bg), "the list's padding");
        // The panel shadow, 4 down and right of the panel.
        assert!(near(render.at(p(right + 2.0, 80.0)), T.panel_shadow.color), "shadow");
        // "Notifications" is in the header at weight 600, with no count.
        assert!(has(&wired, "Notifications"));
        assert!(!has(&wired, "Notifications (2)"));
        // Newest first: the restart (raised second) is the top row.
        let rows = area(left + 4.0, TRAY_TOP + 36.0 + 4.0, 200.0, 32.0);
        assert!(render.ink(rows, T.bg) > 0.02, "a title on the first row");
        let first = render.ink_bounds(area(left + 8.0, TRAY_TOP + 40.0, 220.0, 32.0), T.bg).expect("a row");
        // The first row's title is the restart's, which is short: the lost
        // notice's long title is the second row and reaches further right.
        let second = render
            .ink_bounds(area(left + 8.0, TRAY_TOP + 72.0, 220.0, 32.0), T.bg)
            .expect("a second row");
        assert!(second.width > first.width, "newest first: {first:?} then {second:?}");
    }

    #[test]
    fn clicking_a_tray_row_brings_that_notice_back_expanded() {
        let mut wired = calm();
        server(&mut wired, "two");
        let _ = click(&mut wired, "notice-restore-dismissing", "Dismiss");
        assert!(!has(&wired, "Show more"), "out of the corner");
        let _ = open_tray(&mut wired, "notice-restore-opening");
        let _ = click(&mut wired, "notice-restore-clicking-row", "Server restarted.");
        let render = wired.render("notice-restore-back");
        assert!(has(&wired, "Show less"), "it came back expanded");
        assert!(has(&wired, "Got it"));
        assert!(render.contains(area(LEFT, 500.0, 360.0, 250.0), T.raised), "in the corner");
    }

    #[test]
    fn escape_closes_the_tray_and_goes_no_further() {
        use chicxulub::backend::Command;
        let mut wired = calm();
        lost(&mut wired, 1);
        let _ = wired.drain();
        let _ = open_tray(&mut wired, "notice-escape-click-bell");
        let open = wired.render("notice-escape-tray-shown");
        assert!(near(open.at(p(TRAY_LEFT + 0.25, 80.0)), T.line));

        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        wired.scene.send_message(Message::KeyReleased {
            physical: iced::keyboard::key::Physical::Code(Code::Escape),
            key: iced::keyboard::Key::Named(Named::Escape),
            modifiers: Modifiers::empty(),
        });
        let closed = wired.render("notice-escape-closed");
        assert!(!near(closed.at(p(TRAY_LEFT + 0.25, 80.0)), T.line), "the tray is shut");
        assert!(wired.drain().is_empty(), "neither the press nor its release reached the terminal");

        // With no tray, Escape is the terminal's again.
        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        assert!(
            wired.drain().iter().any(|command| matches!(command, Command::Key { .. })),
            "a later Escape goes to the program"
        );
    }

    #[test]
    fn a_click_outside_closes_the_tray_and_one_inside_does_not() {
        let mut wired = calm();
        lost(&mut wired, 1);
        let _ = open_tray(&mut wired, "notice-outside-opening");
        // Inside, on blank panel (the header): the panel stays.
        let (_, messages, ()) = wired.scene.act("notice-outside-inside", |ui| {
            ui.point_at(p(TRAY_LEFT + 250.0, TRAY_TOP + 15.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        for message in messages {
            wired.scene.send_message(message);
        }
        let still = wired.render("notice-outside-still-open");
        assert!(near(still.at(p(TRAY_LEFT + 0.25, 80.0)), T.line), "still open");

        let (_, messages, ()) = wired.scene.act("notice-outside-clicking", |ui| {
            ui.point_at(p(400.0, 400.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        for message in messages {
            wired.scene.send_message(message);
        }
        let shut = wired.render("notice-outside-shut");
        assert!(!near(shut.at(p(TRAY_LEFT + 0.25, 80.0)), T.line), "closed");
    }

    #[test]
    fn the_newest_notice_is_at_the_bottom() {
        // The connection first, then a restart: the restart is the newest, so
        // it is the one at the bottom, and the danger notice sits above it.
        let mut wired = calm();
        lost(&mut wired, 1);
        server(&mut wired, "next");
        let render = wired.render("notice-order-restart-last");
        assert!(near(render.at(p(RIGHT + 2.0, BOTTOM - 20.0)), T.panel_shadow.color), "the default one is lowest");
        assert!(!render.contains(area(RIGHT, BOTTOM - 40.0, 4.0, 40.0), T.danger));
        assert!(render.contains(area(RIGHT, 300.0, 4.0, BOTTOM - 340.0), T.danger), "the danger one is above it");

        let mut wired = calm();
        server(&mut wired, "next");
        lost(&mut wired, 1);
        let render = wired.render("notice-order-lost-last");
        assert!(near(render.at(p(LEFT + 100.0, BOTTOM + 1.5)), T.danger), "now the danger one is lowest");
    }

    #[test]
    fn retry_now_asks_the_backend_to_stop_waiting() {
        use chicxulub::backend::Command;
        let mut wired = calm();
        lost(&mut wired, 3);
        let _ = wired.drain();
        let _ = click(&mut wired, "notice-retry-clicking", "Retry now");
        assert_eq!(wired.drain(), vec![Command::RetryNow]);
    }

    #[test]
    fn a_connection_that_was_never_made_does_not_say_it_was_lost() {
        let scene = Scene::new().resized(WINDOW).view(stacked("block:top"));
        let mut wired = snapshot::Wired::new(scene);
        lost(&mut wired, 1);
        let _ = wired.render("notice-never-reached");
        assert!(has(&wired, &format!("Can't reach the server. Trying {}\u{2026}", host())));
        assert!(!has(&wired, &lost_title()));
    }
}

/// The right-click menu.
mod context_menu {
    use super::*;
    use chicxulub::backend::Command;
    use chicxulub::actions::{Action, Direction};
    use chicxulub::menu::{self, Item, Menu, Row, Target};
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named, Physical};
    use snapshot::Render;

    const T: theme::Theme = theme::Theme::dark();

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn area(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
        Rectangle { x, y, width, height }
    }

    /// A connected window with two panes, the top one focused, and the keys
    /// the menu should show.
    fn window() -> snapshot::Wired {
        let view = stacked("block:top");
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view.clone())
            .block("block:top", Grid::filling(bounds_of(&view, "block:top")).background(DARK))
            .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
        let mut wired = snapshot::Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        wired.keymap(serde_json::json!([
            {"keys": ["ctrl+shift+v"], "action": "pane.paste"},
            {"keys": ["ctrl+b", "%"], "action": "pane.split.right"},
            {"keys": ["ctrl+b", "\""], "action": "pane.split.down"},
            {"keys": ["ctrl+b", "z"], "action": "pane.zoom"},
            {"keys": ["ctrl+b", "x"], "action": "pane.close"},
            {"keys": ["ctrl+b", "c"], "action": "client.tab.new"},
        ]));
        let _ = wired.drain();
        wired
    }

    fn open(wired: &mut snapshot::Wired, target: Target, at: Point) {
        wired.scene.send_message(Message::Menu(menu::Msg::Open { target, at }));
    }

    fn pane_menu(wired: &mut snapshot::Wired, at: Point) {
        open(wired, Target::Pane("block:top".to_owned()), at);
    }

    /// A right-click, as the simulator sends one, with its messages handed
    /// back to the UI.
    fn right_click(wired: &mut snapshot::Wired, name: &str, at: Point) -> Render {
        let (render, messages, ()) = wired.scene.act(name, |ui| {
            ui.point_at(at);
            let _ = ui.simulate([
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right)),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Right)),
            ]);
        });
        for message in messages {
            wired.scene.send_message(message);
        }
        render
    }

    fn hover(wired: &snapshot::Wired, name: &str, at: Point) -> Render {
        wired.scene.act(name, |ui| ui.point_at(at)).0
    }

    fn labels(wired: &snapshot::Wired) -> Vec<String> {
        wired
            .scene
            .app()
            .menu()
            .map(|menu| {
                menu.rows
                    .iter()
                    .filter_map(|row| match row {
                        Row::Item(item) => Some(item.label.clone()),
                        Row::Separator => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn selected(wired: &snapshot::Wired) -> Option<String> {
        wired.scene.app().menu()?.selected_item().map(|item| item.label.clone())
    }

    /// Where each row of the open menu is, given its top-left corner.
    fn rows_at(menu: &Menu, corner: Point) -> Vec<(Rectangle, bool)> {
        let mut y = corner.y + 4.0;
        menu.rows
            .iter()
            .map(|row| {
                let (height, is_item) = match row {
                    Row::Item(_) => (28.0, true),
                    Row::Separator => (9.0, false),
                };
                let found = area(corner.x + 4.0, y, 212.0, height);
                y += height;
                (found, is_item)
            })
            .collect()
    }

    fn key_release(wired: &mut snapshot::Wired, code: Code, named: Named) {
        wired.scene.send_message(Message::KeyReleased {
            physical: Physical::Code(code),
            key: iced::keyboard::Key::Named(named),
            modifiers: Modifiers::empty(),
        });
    }

    fn has(wired: &snapshot::Wired, text: &str) -> bool {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), WINDOW, wired.scene.app().view());
        ui.find(text).is_ok()
    }

    /// Where the card's right and bottom edges are: the first pixel of the
    /// hard shadow that shows past them.
    fn extent(render: &Render, corner: Point) -> (f32, f32) {
        let mut right = corner.x + 100.0;
        while !snapshot::near(render.at(p(right, corner.y + 20.0)), T.accent, 2) && right < 1020.0 {
            right += 0.5;
        }
        let mut bottom = corner.y + 20.0;
        while !snapshot::near(render.at(p(corner.x + 40.0, bottom)), T.accent, 2) && bottom < 760.0 {
            bottom += 0.5;
        }
        (right - corner.x, bottom - corner.y)
    }

    /// A letter typed, which the menu reads by what it says, not by where the key is.
    fn typed(wired: &mut snapshot::Wired, key: &str, mods: Modifiers) {
        wired.press(Code::KeyA, key, mods);
    }

    const AT: (f32, f32) = (300.0, 200.0);

    #[test]
    fn the_menu_is_at_least_220_wide_with_the_accent_shadow_and_no_border() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        let render = wired.render("context-menu-geometry");
        let corner = p(AT.0, AT.1);
        let (width, height) = extent(&render, corner);
        assert!(width >= 219.5, "at least 220 wide, not {width}");
        // 4 + nine items of 28 + three separators of 9 + 4.
        assert_eq!(height, 287.0);
        // On `bg` right up to the edge: no border, and the pane's own ground
        // outside it.
        assert!(near(render.at(p(AT.0 + 0.25, AT.1 + 80.0)), T.bg), "the left edge is bg, not a line");
        assert!(!snapshot::near(render.at(p(AT.0 + 0.25, AT.1 + 80.0)), T.line, 2));
        assert_eq!(render.at(p(AT.0 - 1.0, AT.1 + 80.0)), DARK, "and nothing outside it");
        assert!(near(render.at(p(AT.0 + width - 0.5, AT.1 + 80.0)), T.bg), "the right edge");
        // The hard shadow, 4 down and right.
        assert!(near(render.at(p(AT.0 + width + 2.0, AT.1 + 80.0)), T.accent), "shadow right");
        assert!(near(render.at(p(AT.0 + 80.0, AT.1 + height + 2.0)), T.accent), "shadow below");
        // And its corner is rounded by 4.
        assert!(!near(render.at(p(AT.0 + 0.3, AT.1 + 0.3)), T.bg), "the corner is cut");
    }

    fn near(a: Rgb, b: Rgb) -> bool {
        snapshot::near(a, b, 2)
    }

    #[test]
    fn an_item_is_28_tall_and_hover_gives_it_raised_without_a_ring() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        let menu = wired.scene.app().menu().expect("open").clone();
        let rows = rows_at(&menu, p(AT.0, AT.1));
        let (second, _) = rows[2];
        let render = hover(&wired, "context-menu-hover", p(AT.0 + 100.0, second.y + 14.0));
        // Raised from the item's top edge to its bottom, 28px, at a column
        // clear of the text.
        let x = second.x + 3.0;
        let mut top = second.y + 14.0;
        while near(render.at(p(x, top - 0.5)), T.raised) {
            top -= 0.5;
        }
        let mut bottom = second.y + 14.0;
        while near(render.at(p(x, bottom + 0.5)), T.raised) {
            bottom += 0.5;
        }
        assert_eq!(bottom - top + 0.5, 28.0, "an item is 28 tall");
        assert!(near(render.at(p(second.x + 0.5, second.y + 14.0)), T.raised), "raised to its left edge");
        assert!(!near(render.at(p(second.x + 0.5, second.y + 14.0)), T.fg), "hover has no ring");
        // The item above is untouched.
        let (first, _) = rows[0];
        assert!(near(render.at(p(first.x + 3.0, first.y + 14.0)), T.bg));
    }

    #[test]
    fn keyboard_selection_is_raised_with_a_one_pixel_fg_ring() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        assert_eq!(selected(&wired), None, "a pointer opens it with nothing selected");
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Paste"));
        let render = wired.render("context-menu-selected");
        let menu = wired.scene.app().menu().expect("open").clone();
        let (item, _) = rows_at(&menu, p(AT.0, AT.1))[0];
        assert!(near(render.at(p(item.x + 3.0, item.y + 14.0)), T.raised), "raised");
        // The ring is inside the box, one pixel thick, on all four sides.
        assert!(near(render.at(p(item.x + 0.25, item.y + 14.0)), T.fg), "left");
        assert!(near(render.at(p(item.x + 100.0, item.y + 0.25)), T.fg), "top");
        assert!(near(render.at(p(item.x + 100.0, item.y + 27.5)), T.fg), "bottom");
        assert!(near(render.at(p(item.x + 1.5, item.y + 14.0)), T.raised), "one pixel and no more");
        // Inside the box: the box is still 28 tall.
        assert!(near(render.at(p(item.x + 100.0, item.y - 1.0)), T.bg));
    }

    #[test]
    fn the_destructive_item_is_danger_and_last_after_a_separator() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        let render = wired.render("context-menu-destructive");
        let menu = wired.scene.app().menu().expect("open").clone();
        let rows = rows_at(&menu, p(AT.0, AT.1));
        let last = menu.rows.len() - 1;
        assert!(matches!(&menu.rows[last], Row::Item(item) if item.label == "Close pane" && item.danger));
        assert!(matches!(menu.rows[last - 1], Row::Separator), "after a separator");
        assert!(render.contains(rows[last].0, T.danger), "the label is danger");
        // Only the last item is.
        for (index, (bounds, is_item)) in rows.iter().enumerate() {
            if *is_item && index != last {
                assert!(!render.contains(*bounds, T.danger), "row {index} is not danger");
            }
        }
        assert!(render.contains(rows[0].0, T.fg), "the others are fg");
    }

    #[test]
    fn a_disabled_item_is_faded_to_opacity_disabled() {
        let menu = Menu::new(
            Target::Session("s".to_owned()),
            p(100.0, 100.0),
            vec![vec![
                Item::new("Move up", Message::Menu(menu::Msg::Close)).keys(vec!["ctrl+up".into()]),
                Item::new("Move down", Message::Menu(menu::Msg::Close))
                    .keys(vec!["ctrl+down".into()])
                    .disabled(),
            ]],
        );
        let render = snapshot::render_element(menu::view(&menu, false), "context-menu-disabled");
        let rows = rows_at(&menu, p(100.0, 100.0));
        assert!(render.contains(rows[0].0, T.fg), "an enabled label is fg");
        assert!(!render.contains(rows[1].0, T.fg), "a disabled one is not");
        // Faded by 0.3 over `bg`: every channel is a third of the way there.
        let faded: Rgb = std::array::from_fn(|channel| {
            (T.bg[channel] as f32 * 0.7 + T.fg[channel] as f32 * 0.3).round() as u8
        });
        let ink = render
            .colors(rows[1].0)
            .into_iter()
            .map(|(color, _)| color)
            .filter(|color| !near(*color, T.bg))
            .max_by_key(|color| color[0] as u32 + color[1] as u32 + color[2] as u32)
            .expect("ink");
        assert!(snapshot::near(ink, faded, 12), "the brightest ink is {ink:?}, not {faded:?}");
        // Its chip is faded too: the chip's own text is no longer fg.
        assert!(!render.contains(area(100.0 + 120.0, rows[1].0.y, 100.0, 28.0), T.fg));
    }

    #[test]
    fn the_separator_is_a_line_with_4px_above_and_below_and_8px_at_the_sides() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        let render = wired.render("context-menu-separator");
        let menu = wired.scene.app().menu().expect("open").clone();
        let rows = rows_at(&menu, p(AT.0, AT.1));
        let (sep, is_item) = rows[2];
        assert!(!is_item);
        // 1px of `line` at 4 down, from 8 in beyond the card's own 4.
        let line = sep.y + 4.5;
        assert!(near(render.at(p(AT.0 + 13.0, line)), T.line), "the line");
        assert!(near(render.at(p(AT.0 + 100.0, line)), T.line));
        assert!(near(render.at(p(AT.0 + 100.0, sep.y + 3.5)), T.bg), "4px above");
        assert!(near(render.at(p(AT.0 + 100.0, sep.y + 5.5)), T.bg), "and below");
        assert!(near(render.at(p(AT.0 + 11.0, line)), T.bg), "8px in from the left");
        let (width, _) = extent(&render, p(AT.0, AT.1));
        assert!(near(render.at(p(AT.0 + width - 13.0, line)), T.line));
        assert!(near(render.at(p(AT.0 + width - 11.0, line)), T.bg), "and from the right");
    }

    #[test]
    fn items_show_the_keys_the_keymap_has_for_them() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        let _ = wired.render("context-menu-keys");
        assert!(has(&wired, "ctrl+shift+v"), "Paste");
        assert!(has(&wired, "ctrl+b"), "the first key of a sequence is a chip of its own");
        assert!(has(&wired, "%"), "and so is the second");
        // The same chips the palette shows for the same action.
        let palette = chicxulub::palette::entries(wired.scene.app().keymap(), None);
        let split = palette.iter().find(|entry| entry.name == "pane.split.right").expect("in the palette");
        assert_eq!(split.chips.first().cloned(), Some(vec!["ctrl+b".to_owned(), "%".to_owned()]));
    }

    #[test]
    fn arrow_keys_move_and_enter_runs_the_selected_action() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Select all"), "Paste is the first");
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Split right"), "past the separator");
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        wired.press_named(Code::ArrowUp, Named::ArrowUp, Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Split right"));
        assert!(wired.drain().is_empty(), "moving asks for nothing");

        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        assert!(wired.scene.app().menu().is_none(), "running it closes the menu");
        assert_eq!(
            wired.drain(),
            vec![Command::ActOn {
                block_id: "block:top".to_owned(),
                action: Action::Split(Direction::Right),
            }]
        );
        // Its release is not the terminal's, nor is a repeat of the press.
        key_release(&mut wired, Code::Enter, Named::Enter);
        assert!(wired.drain().is_empty(), "the release stays out of the terminal");
    }

    #[test]
    fn a_held_return_that_ran_an_item_does_not_go_on_to_answer_what_it_opened() {
        let mut wired = window();
        open(&mut wired, Target::Session("session:snap".to_owned()), p(AT.0, AT.1));
        typed(&mut wired, "r", Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Rename\u{2026}"));
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        assert!(wired.scene.app().menu().is_none());
        // The rename field is open now; a repeat of the Return that opened it
        // must not submit it.
        wired.scene.send_message(Message::KeyPressed {
            physical: Physical::Code(Code::Enter),
            key: iced::keyboard::Key::Named(Named::Enter),
            modifiers: Modifiers::empty(),
            text: None,
            repeat: true,
        });
        assert!(
            !wired.drain().iter().any(|command| matches!(command, Command::RenameSession(_))),
            "still asking for the name"
        );
        assert!(has(&wired, "Rename Session"));
    }

    #[test]
    fn escape_closes_the_menu_and_reaches_neither_the_keymap_nor_the_terminal() {
        let mut wired = window();
        // A binding on Escape, so that reaching the keymap would be seen.
        wired.keymap(serde_json::json!([{"keys": ["esc"], "action": "pane.zoom"}]));
        pane_menu(&mut wired, p(AT.0, AT.1));
        let open = wired.render("context-menu-escape-open");
        assert!(near(open.at(p(AT.0 + 0.25, AT.1 + 80.0)), T.bg));

        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        key_release(&mut wired, Code::Escape, Named::Escape);
        let shut = wired.render("context-menu-escape-shut");
        assert!(wired.scene.app().menu().is_none());
        assert_eq!(shut.at(p(AT.0 + 0.25, AT.1 + 80.0)), DARK, "gone");
        assert!(wired.drain().is_empty(), "neither the press, its release, nor the key it is bound to");

        // With no menu, it is the keymap's again.
        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        assert_eq!(wired.drain(), vec![Command::Act(Action::ZoomPane)]);
    }

    #[test]
    fn a_held_escape_goes_nowhere_after_the_menu_has_gone() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        for _ in 0..3 {
            wired.scene.send_message(Message::KeyPressed {
                physical: Physical::Code(Code::Escape),
                key: iced::keyboard::Key::Named(Named::Escape),
                modifiers: Modifiers::empty(),
                text: None,
                repeat: true,
            });
        }
        assert!(wired.drain().is_empty());
    }

    #[test]
    fn keys_do_not_reach_the_terminal_while_the_menu_is_open() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        typed(&mut wired, "q", Modifiers::empty());
        wired.press_named(Code::Tab, Named::Tab, Modifiers::empty());
        typed(&mut wired, "v", Modifiers::CTRL | Modifiers::SHIFT);
        assert!(wired.drain().is_empty());
        assert!(wired.scene.app().menu().is_some(), "and the menu stays");
    }

    #[test]
    fn typing_a_letter_jumps_to_the_first_item_starting_with_it() {
        let mut wired = window();
        pane_menu(&mut wired, p(AT.0, AT.1));
        typed(&mut wired, "s", Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Select all"), "the first of three");
        typed(&mut wired, "z", Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Zoom pane"));
        typed(&mut wired, "C", Modifiers::SHIFT);
        assert_eq!(selected(&wired).as_deref(), Some("Close pane"), "case does not matter");
        typed(&mut wired, "p", Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Paste"));
        typed(&mut wired, "x", Modifiers::empty());
        assert_eq!(selected(&wired).as_deref(), Some("Paste"), "no match leaves it");
        let render = wired.render("context-menu-typed");
        let menu = wired.scene.app().menu().expect("open").clone();
        assert!(near(render.at(p(AT.0 + 4.25, rows_at(&menu, p(AT.0, AT.1))[0].0.y + 14.0)), T.fg), "ring on it");
    }

    #[test]
    fn the_menu_flips_rather_than_overflow_at_the_right_and_bottom_edges() {
        let mut wired = window();
        // Near the right edge: the pointer is the card's right edge.
        let at = p(1004.0, 200.0);
        pane_menu(&mut wired, at);
        let render = wired.render("context-menu-flip-right");
        assert!(near(render.at(p(at.x - 2.0, at.y + 80.0)), T.bg), "the card is to the left of the pointer");
        assert!(near(render.at(p(at.x + 2.0, at.y + 80.0)), T.accent), "its shadow starts there");
        assert!(near(render.at(p(at.x - 200.0, at.y + 2.0)), T.bg), "at least 220 of it");
        assert!(near(render.at(p(at.x - 100.0, at.y + 2.0)), T.bg));
        assert_eq!(render.at(p(at.x - 230.0, at.y + 80.0)), DARK, "and it is no wider");

        // Near the bottom: the pointer is its bottom edge.
        let at = p(300.0, 740.0);
        pane_menu(&mut wired, at);
        let render = wired.render("context-menu-flip-bottom");
        assert!(near(render.at(p(at.x + 2.0, at.y - 2.0)), T.bg), "the card is above the pointer");
        assert!(near(render.at(p(at.x + 60.0, at.y + 2.0)), T.accent), "its shadow starts there");
        assert!(near(render.at(p(at.x + 2.0, at.y - 281.0)), T.bg), "all 287 of it");
        assert_eq!(render.at(p(at.x + 2.0, at.y - 296.0)), DARK);

        // And in the corner, both at once, with all of it in the window.
        let at = p(1020.0, 760.0);
        pane_menu(&mut wired, at);
        let render = wired.render("context-menu-flip-corner");
        assert!(near(render.at(p(at.x - 2.0, at.y - 2.0)), T.bg));
        assert!(near(render.at(p(at.x - 100.0, at.y + 2.0)), T.accent));
        assert!(near(render.at(p(at.x + 2.0, at.y - 80.0)), T.accent));
    }

    #[test]
    fn right_clicking_a_pane_a_pane_header_and_a_session_row_give_their_own_lists() {
        let mut wired = window();
        let view = stacked("block:top");
        let frame = frame_of(&view, "block:top");
        let grid = bounds_of(&view, "block:top");

        let _ = right_click(&mut wired, "context-menu-rc-pane-click", p(grid.x + 200.0, grid.y + 40.0));
        let _ = wired.render("context-menu-rc-pane");
        assert_eq!(
            labels(&wired),
            ["Paste", "Select all", "Split right", "Split down", "Zoom pane", "Float pane", "New floating pane", "Find\u{2026}", "Close pane"]
        );
        assert_eq!(wired.scene.app().menu().expect("open").target, Target::Pane("block:top".to_owned()));

        // Clicking away closes it; the pane under the click does not act.
        let _ = wired.drain();
        let (_, messages, ()) = wired.scene.act("context-menu-rc-away", |ui| {
            ui.point_at(p(grid.x + 60.0, grid.y + 100.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        for message in messages {
            wired.scene.send_message(message);
        }
        assert!(wired.scene.app().menu().is_none(), "a click outside closes it");

        let _ = right_click(&mut wired, "context-menu-rc-header-click", p(frame.x + 60.0, frame.y + 18.0));
        let _ = wired.render("context-menu-rc-header");
        assert_eq!(labels(&wired), ["Split right", "Split down", "Zoom pane", "Float pane", "New floating pane", "Find\u{2026}", "Close pane"]);
        assert_eq!(
            wired.scene.app().menu().expect("open").target,
            Target::PaneHeader("block:top".to_owned())
        );

        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        let _ = right_click(&mut wired, "context-menu-rc-session-click", p(60.0, 68.0));
        let _ = wired.render("context-menu-rc-session");
        assert_eq!(labels(&wired), ["New tab", "Rename\u{2026}"]);
        assert_eq!(
            wired.scene.app().menu().expect("open").target,
            Target::Session("session:snap".to_owned())
        );
    }

    #[test]
    fn right_clicking_a_window_row_offers_close_only_for_the_one_shown() {
        let mut wired = window();
        let _ = right_click(&mut wired, "context-menu-rc-window-click", p(100.0, 98.0));
        let _ = wired.render("context-menu-rc-window");
        assert_eq!(labels(&wired), ["Close"], "it is the shown one, so there is nothing to focus");
    }

    #[test]
    fn right_clicking_the_title_bar_still_asks_the_compositor() {
        let mut wired = window();
        let (_, messages, ()) = wired.scene.act("context-menu-rc-title", |ui| {
            ui.point_at(p(600.0, 16.0));
            let _ = ui.simulate([
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right)),
            ]);
        });
        assert!(messages.iter().any(|message| matches!(message, Message::WindowMenu)));
        assert!(!messages.iter().any(|message| matches!(message, Message::Menu(_))));
    }

    #[test]
    fn a_pane_menu_on_another_pane_focuses_it_and_acts_on_it() {
        let mut wired = window();
        open(&mut wired, Target::Pane("block:bottom".to_owned()), p(AT.0, AT.1));
        assert_eq!(wired.drain(), vec![Command::FocusBlock("block:bottom".to_owned())]);
        typed(&mut wired, "c", Modifiers::empty());
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        assert_eq!(
            wired.drain(),
            vec![Command::ActOn { block_id: "block:bottom".to_owned(), action: Action::ClosePane }]
        );
    }

    #[test]
    fn the_menu_key_and_shift_f10_open_the_focused_panes_menu() {
        let mut wired = window();
        wired.press_named(Code::ContextMenu, Named::ContextMenu, Modifiers::empty());
        assert_eq!(labels(&wired).first().map(String::as_str), Some("Paste"));
        assert_eq!(selected(&wired).as_deref(), Some("Paste"), "the keyboard is on the first item");
        assert!(wired.drain().is_empty(), "the key is not the terminal's");
        let render = wired.render("context-menu-key");
        let menu = wired.scene.app().menu().expect("open");
        // Inside the pane it was opened for, not at the window's corner.
        assert!(menu.at.x > chicxulub::ui::SIDEBAR_WIDTH && menu.at.y > chicxulub::ui::PANES_TOP);
        let _ = render;

        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        assert!(wired.scene.app().menu().is_none());
        wired.press_named(Code::F10, Named::F10, Modifiers::SHIFT);
        assert!(wired.scene.app().menu().is_some(), "Shift+F10");
        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        wired.press_named(Code::F10, Named::F10, Modifiers::empty());
        assert!(wired.scene.app().menu().is_none(), "F10 alone is the program's");
    }

    #[test]
    fn the_menu_is_over_the_notices() {
        let mut wired = window();
        wired.scene.send(backend::Event::Status(backend::Status::Reconnecting {
            attempt: 1,
            reason: "closed".to_owned(),
            retry_in: std::time::Duration::from_secs(2),
        }));
        // Over the notice in the corner.
        let at = p(1024.0 - 300.0, 768.0 - 100.0);
        // High enough that the whole card fits below the pointer, so it does
        // not flip, and still reaches down over the notice.
        pane_menu(&mut wired, p(at.x - 100.0, at.y - 220.0));
        let render = wired.render("context-menu-over-notice");
        // The card's own rows, where the notice would have been `raised`.
        let corner = p(at.x - 100.0, at.y - 220.0);
        assert!(near(render.at(p(corner.x + 2.0, corner.y + 80.0)), T.bg));
        // Low in the card, where the notice is behind it.
        assert!(near(render.at(p(corner.x + 30.0, corner.y + 232.0)), T.bg), "not the notice");
    }

    #[test]
    fn a_notice_offers_its_action_dismiss_and_copy() {
        let mut wired = window();
        wired.scene.send(backend::Event::Status(backend::Status::Reconnecting {
            attempt: 1,
            reason: "closed".to_owned(),
            retry_in: std::time::Duration::from_secs(2),
        }));
        let _ = right_click(&mut wired, "context-menu-rc-notice-click", p(1024.0 - 200.0, 768.0 - 100.0));
        let _ = wired.render("context-menu-rc-notice");
        assert_eq!(labels(&wired), ["Retry now", "Dismiss", "Copy message"]);

        typed(&mut wired, "d", Modifiers::empty());
        wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
        let after = wired.render("context-menu-notice-dismissed");
        assert!(wired.scene.app().menu().is_none());
        assert!(!after.contains(area(1024.0 - 380.0, 768.0 - 200.0, 360.0, 180.0), T.danger), "out of the corner");
    }
}


#[cfg(test)]
mod context_menu_width {
    use super::*;
    use chicxulub::menu::{self, Item, Menu, Target};

    const T: theme::Theme = theme::Theme::dark();

    fn item(label: &str, keys: &[&str]) -> Item {
        Item::new(label, Message::Menu(menu::Msg::Close)).keys(keys.iter().map(|key| (*key).to_owned()).collect())
    }

    fn width_of(menu: &Menu, name: &str) -> (snapshot::Render, f32) {
        let render = snapshot::render_element(menu::view(menu, false), name);
        let mut x = menu.at.x + 100.0;
        while !snapshot::near(render.at(Point::new(x, menu.at.y + 12.0)), T.accent, 2) && x < 1020.0 {
            x += 0.5;
        }
        (render, x - menu.at.x)
    }

    #[test]
    fn a_wide_item_widens_the_menu_and_its_label_keeps_a_16px_margin_before_the_chips() {
        let at = Point::new(100.0, 100.0);
        let short = Menu::new(Target::Session("s".into()), at, vec![vec![item("Zoom pane", &["z"])]]);
        let (_, narrow) = width_of(&short, "context-menu-width-short");
        assert_eq!(narrow, 220.0, "the minimum");

        let wide = Menu::new(
            Target::Session("s".into()),
            at,
            vec![vec![item("Zoom pane", &["ctrl+shift+alt+super+backspace"]), item("Close", &[])]],
        );
        let (render, width) = width_of(&wide, "context-menu-width-long");
        assert!(width > 260.0, "as wide as its widest item, not {width}");
        // Walk in from the right edge of the first row to the left edge of
        // its chip: past the padding, then the chip's own box.
        let y = at.y + 4.0 + 14.0;
        let mut x = at.x + width - 12.0;
        while !snapshot::near(render.at(Point::new(x, y)), T.raised, 2) && x > at.x {
            x -= 0.5;
        }
        while snapshot::near(render.at(Point::new(x, y)), T.raised, 2) || !snapshot::near(render.at(Point::new(x, y)), T.bg, 2) {
            x -= 0.5;
            if x < at.x + 20.0 {
                break;
            }
        }
        let chip_left = x;
        // 16 of margin and 4 of gap between the label and the chip.
        let gap = Rectangle { x: chip_left - 19.0, y: y - 6.0, width: 18.0, height: 12.0 };
        assert!(render.uniform(gap).is_some_and(|rgb| snapshot::near(rgb, T.bg, 2)), "nothing of the label in the margin");
        // And the label is there, to the left of it.
        assert!(render.ink(Rectangle { x: at.x + 12.0, y: y - 8.0, width: 70.0, height: 16.0 }, T.bg) > 0.05, "the label");
    }
}

/// Selecting text: what it looks like, how the pointer makes it, and what it
/// does to the pane menu.
mod selection {
    use super::*;
    use chicxulub::actions::{Action, Scroll};
    use chicxulub::backend::Command;
    use chicxulub::grid::SelectOp;
    use chicxulub::menu::{Row, Target};
    use chicxulub::terminal::SelectKind;
    use iced::keyboard::Modifiers;
    use snapshot::Wired;

    const T: theme::Theme = theme::Theme::dark();
    const TOP: &str = "block:top";

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    /// Two stacked panes, the top one's grid fed with `feed`, with the keys a
    /// menu shows.
    fn window(feed: &[u8]) -> Wired {
        let view = stacked(TOP);
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view.clone())
            .block(TOP, Grid::filling(bounds_of(&view, TOP)).background(DARK).feed(feed.to_vec()))
            .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK).feed(b"below".to_vec()));
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        wired.keymap(serde_json::json!([
            {"keys": ["ctrl+shift+c"], "action": "pane.copy"},
            {"keys": ["ctrl+shift+a"], "action": "pane.select_all"},
        ]));
        let _ = wired.drain();
        wired
    }

    fn grid() -> Rectangle {
        bounds_of(&stacked(TOP), TOP)
    }

    fn cell(col: usize, row: usize) -> Rectangle {
        cell_bounds(grid(), col, row)
    }

    /// The middle of a cell, where a click on it lands.
    fn centre(col: usize, row: usize) -> Point {
        let cell = cell(col, row);
        p(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
    }

    fn select(wired: &mut Wired, op: SelectOp) {
        wired.scene.send_message(Message::Select { block_id: TOP.to_owned(), op });
    }

    fn drag(wired: &mut Wired, from: (usize, i32), to: (usize, i32)) {
        select(wired, SelectOp::Start { kind: SelectKind::Simple, col: from.0, row: from.1, right: false });
        select(wired, SelectOp::Drag { col: to.0, row: to.1, right: true, overshoot: 0 });
        select(wired, SelectOp::End);
    }

    /// Whether a cell is drawn as selected: a pixel in its corner is
    /// `selection_bg`, which nothing else in these scenes is.
    fn selected(render: &snapshot::Render, col: usize, row: usize) -> bool {
        let cell = cell(col, row);
        snapshot::near(render.at(p(cell.x + 1.0, cell.y + 1.0)), T.selection_bg, 2)
    }

    /// The cells of the top pane that draw as selected, as `(col, row)`.
    fn cells_selected(render: &snapshot::Render, cols: usize, rows: usize) -> Vec<(usize, usize)> {
        (0..rows)
            .flat_map(|row| (0..cols).map(move |col| (col, row)))
            .filter(|&(col, row)| selected(render, col, row))
            .collect()
    }

    /// What the pointer sends for one drag, when it is `act`ed in one go so
    /// the widget keeps its state between the events.
    fn pointer_drag(wired: &mut Wired, name: &str, shift: bool, from: Point, to: Point) -> Vec<Message> {
        let (_, messages, ()) = wired.scene.act(name, |ui| {
            if shift {
                let _ = ui.simulate([iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(Modifiers::SHIFT))]);
            }
            ui.point_at(from);
            let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))]);
            ui.point_at(to);
            let _ = ui.simulate([
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: to }),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)),
            ]);
        });
        messages
    }

    fn selects(messages: &[Message]) -> Vec<SelectOp> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::Select { op, .. } => Some(*op),
                _ => None,
            })
            .collect()
    }

    fn pane_labels(wired: &mut Wired, name: &str) -> Vec<String> {
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open {
            target: Target::Pane(TOP.to_owned()),
            at: p(300.0, 200.0),
        }));
        let _ = wired.render(name);
        wired
            .scene
            .app()
            .menu()
            .map(|menu| {
                menu.rows
                    .iter()
                    .filter_map(|row| match row {
                        Row::Item(item) => Some(item.label.clone()),
                        Row::Separator => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn selected_cells_are_selection_bg_with_fg_text_whatever_colours_they_had() {
        // Yellow on red, then plain, then bold green on blue.
        let mut wired = window(b"\x1b[33;41mAAAA\x1b[0m BBBB \x1b[1;32;44mCCCC\x1b[0m");
        let before = wired.render("selection-colours-before");
        assert!(before.contains(cell(1, 0), [0xcd, 0x00, 0x00]) || !selected(&before, 1, 0), "the red is there to override");

        // Over the A's, the gap and the C's: columns 1 to 14.
        drag(&mut wired, (1, 0), (13, 0));
        let render = wired.render("selection-colours");
        assert!(!selected(&render, 14, 0), "past the drag");
        let fg = chicxulub::terminal::Palette::default().foreground;
        for col in [1, 2, 3, 5, 6, 12, 13] {
            let cell = cell(col, 0);
            assert!(selected(&render, col, 0), "column {col} is selection-bg");
            assert!(render.contains(cell, T.selection_bg));
        }
        // The text in them is `fg`, and neither the cell's own colours.
        for col in [1, 2, 3, 10, 11, 12] {
            let cell = cell(col, 0);
            assert!(render.ink(cell, T.selection_bg) > 0.0, "column {col} has glyph pixels");
            assert!(render.contains(cell, fg), "column {col} draws fg");
            let own_bg = snapshot::near(render.at(p(cell.x + 1.0, cell.y + 1.0)), [0xcd, 0x00, 0x00], 40)
                || snapshot::near(render.at(p(cell.x + 1.0, cell.y + 1.0)), [0x00, 0x00, 0xee], 40);
            assert!(!own_bg, "column {col} keeps none of its own background");
        }
        let yellow = chicxulub::terminal::Palette::default().ansi[3];
        assert!(!render.contains(cell(1, 0), yellow), "nor its own foreground");
        // Outside the drag the colours are the cell's own again.
        assert!(!selected(&render, 0, 0));
        assert!(!render.contains(cell(0, 0), T.selection_bg));
    }

    #[test]
    fn a_drag_selects_a_run_of_cells_not_a_rectangle() {
        let mut wired = window(b"0123456789\r\nabcdefghij\r\nklmnopqrst\r\nuvwxyz");
        drag(&mut wired, (4, 0), (6, 2));
        let render = wired.render("selection-drag-run");
        let got = cells_selected(&render, 12, 5);
        let mut want: Vec<(usize, usize)> = (4..80usize).map(|col| (col, 0)).filter(|&(col, _)| col < 12).collect();
        want.extend((0..12).map(|col| (col, 1)));
        want.extend((0..=6).map(|col| (col, 2)));
        assert_eq!(got, want, "from the first cell on its row to the last on its");
        // And the text it carries.
        let screen = wired.scene.app().screen(TOP).unwrap();
        assert_eq!(screen.selection.map(|span| (span.start, span.end)).map(|(a, b)| (a.0, b.0)), Some((0, 2)));
    }

    #[test]
    fn dragging_with_the_pointer_makes_the_same_selection_as_the_messages_it_sends() {
        let mut wired = window(b"0123456789\r\nabcdefghij");
        let left = |col, row| { let c = cell(col, row); p(c.x + 1.0, c.y + c.height / 2.0) };
        let messages = pointer_drag(&mut wired, "selection-pointer", false, left(2, 0), centre(5, 1));
        let ops = selects(&messages);
        assert!(matches!(
            ops.first(),
            Some(SelectOp::Start { kind: SelectKind::Simple, col: 2, row: 0, .. })
        ), "{ops:?}");
        assert!(ops.iter().any(|op| matches!(op, SelectOp::Drag { col: 5, row: 1, overshoot: 0, .. })), "{ops:?}");
        assert!(matches!(ops.last(), Some(SelectOp::End)));
        for message in messages {
            wired.scene.send_message(message);
        }
        let render = wired.render("selection-pointer-after");
        // Pressed on the left half of cell 2, so the cell is in; released on
        // the middle of cell 5, which takes that one too.
        assert!(selected(&render, 2, 0) && selected(&render, 9, 0));
        assert!(selected(&render, 0, 1) && selected(&render, 5, 1));
        assert!(!selected(&render, 1, 0) && !selected(&render, 7, 1));
    }

    #[test]
    fn two_quick_presses_select_a_word_and_three_a_line() {
        let mut wired = window(b"cargo build --release\r\nnext");
        let at = centre(7, 0);
        let (_, messages, ()) = wired.scene.act("selection-clicks", |ui| {
            ui.point_at(at);
            for _ in 0..3 {
                let _ = ui.simulate([
                    iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left)),
                    iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)),
                ]);
            }
        });
        let kinds: Vec<SelectKind> = selects(&messages)
            .into_iter()
            .filter_map(|op| match op {
                SelectOp::Start { kind, .. } => Some(kind),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, [SelectKind::Simple, SelectKind::Word, SelectKind::Line]);

        // Applied: the word, then the whole line.
        let mut ops = selects(&messages).into_iter().filter(|op| matches!(op, SelectOp::Start { .. }));
        select(&mut wired, ops.nth(1).unwrap());
        let render = wired.render("selection-word");
        assert_eq!(cells_selected(&render, 21, 1), (6..11).map(|col| (col, 0)).collect::<Vec<_>>(), "build");
        select(&mut wired, ops.next().unwrap());
        let render = wired.render("selection-line");
        assert_eq!(cells_selected(&render, 21, 2), (0..21).map(|col| (col, 0)).collect::<Vec<_>>());
    }

    #[test]
    fn shift_extends_what_is_selected_instead_of_starting_over() {
        let mut wired = window(b"0123456789");
        drag(&mut wired, (1, 0), (3, 0));
        let messages = pointer_drag(&mut wired, "selection-shift", true, centre(7, 0), centre(7, 0));
        let ops = selects(&messages);
        assert!(matches!(ops.first(), Some(SelectOp::Extend { col: 7, row: 0, .. })), "{ops:?}");
        for message in messages {
            wired.scene.send_message(message);
        }
        let render = wired.render("selection-shift-after");
        assert_eq!(cells_selected(&render, 10, 1), (1..=7).map(|col| (col, 0)).collect::<Vec<_>>());
    }

    #[test]
    fn select_all_covers_the_grid() {
        let mut wired = window(b"some text\r\nand more");
        wired.scene.send_message(Message::SelectAllIn(TOP.to_owned()));
        let render = wired.render("selection-all");
        let screen = wired.scene.app().screen(TOP).unwrap();
        let (cols, rows) = (screen.cols, screen.rows);
        // All but the cursor's cell, which is the cursor's colour.
        assert_eq!(cells_selected(&render, cols, rows).len(), cols * rows - 1, "every cell of {cols}x{rows}");
        let (cursor_col, cursor_row) = screen.cursor.expect("a cursor");
        assert!(!selected(&render, cursor_col, cursor_row));
        assert!(render.contains(cell(0, 0), chicxulub::terminal::Palette::default().foreground), "text stays");
        // Only that pane: the one below is not the one that was asked.
        let below = bounds_of(&stacked(TOP), "block:bottom");
        assert!(!render.contains(below, T.selection_bg));
    }

    #[test]
    fn the_pane_menu_offers_copy_only_while_something_is_selected() {
        let mut wired = window(b"hello world");
        assert_eq!(
            pane_labels(&mut wired, "selection-menu-none"),
            ["Paste", "Select all", "Split right", "Split down", "Zoom pane", "Float pane", "New floating pane", "Find\u{2026}", "Close pane"]
        );
        drag(&mut wired, (0, 0), (4, 0));
        assert_eq!(
            pane_labels(&mut wired, "selection-menu-some"),
            ["Copy", "Paste", "Select all", "Split right", "Split down", "Zoom pane", "Float pane", "New floating pane", "Find\u{2026}", "Close pane"]
        );
        // A press with no drag selects nothing, so there is nothing to copy.
        select(&mut wired, SelectOp::Start { kind: SelectKind::Simple, col: 2, row: 0, right: false });
        select(&mut wired, SelectOp::End);
        assert_eq!(pane_labels(&mut wired, "selection-menu-empty").first().map(String::as_str), Some("Paste"));
    }

    #[test]
    fn escape_clears_a_selection_and_is_the_programs_when_there_is_none() {
        use iced::keyboard::key::{Code, Named, Physical};
        let mut wired = window(b"hello world");
        let escape = |wired: &mut Wired| {
            wired.scene.send_message(Message::KeyPressed {
                physical: Physical::Code(Code::Escape),
                key: iced::keyboard::Key::Named(Named::Escape),
                modifiers: Modifiers::empty(),
                text: None,
                repeat: false,
            });
        };
        drag(&mut wired, (0, 0), (4, 0));
        assert!(wired.render("selection-escape-before").contains(cell(0, 0), T.selection_bg));
        escape(&mut wired);
        assert!(wired.drain().is_empty(), "the program is not told");
        assert!(!wired.render("selection-escape-after").contains(cell(0, 0), T.selection_bg));
        // The release of the press that cleared it is not the program's either.
        wired.scene.send_message(Message::KeyReleased {
            physical: Physical::Code(Code::Escape),
            key: iced::keyboard::Key::Named(Named::Escape),
            modifiers: Modifiers::empty(),
        });
        assert!(wired.drain().is_empty());
        // With nothing selected it goes where it always did.
        escape(&mut wired);
        assert!(matches!(wired.drain().as_slice(), [Command::Key { .. }]));
    }

    #[test]
    fn a_click_on_another_pane_clears_the_selection() {
        let mut wired = window(b"hello world");
        drag(&mut wired, (0, 0), (4, 0));
        wired.scene.send_message(Message::FocusBlock("block:bottom".to_owned()));
        assert!(!wired.render("selection-other-pane").contains(cell(0, 0), T.selection_bg));
    }

    #[test]
    fn a_program_writing_over_the_selection_clears_it() {
        let view = stacked(TOP);
        let shared = {
            let mut terminal = chicxulub::terminal::Terminal::new(40, 5);
            terminal.feed(b"hello world");
            std::sync::Arc::new(chicxulub::backend::Shared::new(terminal))
        };
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view);
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Block { block_id: TOP.to_owned(), shared: shared.clone() });
        drag(&mut wired, (0, 0), (4, 0));
        assert!(wired.scene.app().screen(TOP).unwrap().selection.is_some());
        shared.terminal.lock().unwrap().feed(b"\x1b[1;1HJELLO");
        wired.scene.send(backend::Event::Redraw { block_id: TOP.to_owned() });
        assert!(wired.scene.app().screen(TOP).unwrap().selection.is_none());
    }

    #[test]
    fn a_program_with_the_mouse_keeps_it_unless_shift_is_held() {
        let mut wired = window(b"\x1b[?1000hhello world");
        let from = centre(1, 0);
        let to = centre(6, 0);
        let messages = pointer_drag(&mut wired, "selection-mouse-program", false, from, to);
        assert!(selects(&messages).is_empty(), "no selection of ours: {messages:?}");

        let messages = pointer_drag(&mut wired, "selection-mouse-shift", true, from, to);
        let ops = selects(&messages);
        assert!(
            matches!(ops.first(), Some(SelectOp::Start { .. } | SelectOp::Extend { .. })),
            "Shift takes it back: {ops:?}"
        );
    }

    #[test]
    fn dragging_past_the_bottom_scrolls_the_view_on_a_tick() {
        let mut feed = Vec::new();
        for line in 0..60 {
            feed.extend(format!("line {line}\r\n").bytes());
        }
        let mut wired = window(&feed);
        wired.scene.send_message(Message::Perform(Action::Scroll(Scroll::Top)));
        let top = wired.scene.app().screen(TOP).unwrap().display_offset;
        assert!(top > 0);

        select(&mut wired, SelectOp::Start { kind: SelectKind::Simple, col: 2, row: 1, right: false });
        select(&mut wired, SelectOp::Drag { col: 3, row: 5, right: true, overshoot: -2 });
        wired.scene.send_message(Message::DragTick);
        let after = wired.scene.app().screen(TOP).unwrap();
        assert_eq!(after.display_offset, top - 2, "two rows toward the live screen");
        assert!(after.selection.is_some(), "and the selection went with it");
        // Let go and it stops.
        select(&mut wired, SelectOp::End);
        wired.scene.send_message(Message::DragTick);
        assert_eq!(wired.scene.app().screen(TOP).unwrap().display_offset, top - 2);
    }
}

/// Dragging: the gap between panes, and a floating layer's header.
mod dragging {
    use super::*;
    use chicxulub::backend::Command;
    use chicxulub::session::Direction;
    use iced::mouse::Interaction;
    use snapshot::{Pointer, Wired};

    const T: theme::Theme = theme::Theme::dark();

    /// Left, and right split top over bottom; a floating layer over the middle
    /// of the left half.
    fn view() -> SessionView {
        serde_json::from_str(
            r#"{"revision":3,"session_id":"session:drag","label":"drag","active_window_id":"window:w",
             "windows":[{"window_id":"window:w","label":"one","focused_block_id":"block:left",
               "layers":[
                {"layer_id":"layer:tiled","kind":"tiled","bounds":[0,0,1,1],
                 "layout":{"rect":[0,0,1,1],"split":{"split_id":"split:1","direction":"horizontal","ratio":0.5,
                   "before":{"rect":[0,0,0.5,1],"block_id":"block:left"},
                   "after":{"rect":[0.5,0,0.5,1],"split":{"split_id":"split:2","direction":"vertical","ratio":0.5,
                     "before":{"rect":[0.5,0,0.5,0.5],"block_id":"block:top"},
                     "after":{"rect":[0.5,0.5,0.5,0.5],"block_id":"block:bottom"}}}}},
                 "blocks":[{"block_id":"block:left"},{"block_id":"block:top"},{"block_id":"block:bottom"}]},
                {"layer_id":"layer:float","kind":"floating","bounds":[0.1,0.3,0.3,0.3],
                 "layout":{"rect":[0.1,0.3,0.3,0.3],"block_id":"block:float"},
                 "blocks":[{"block_id":"block:float"}]}]}]}"#,
        )
        .expect("a view to drag in")
    }

    fn wired() -> Wired {
        let view = view();
        let mut scene = Scene::new()
            .sessions(&[("session:drag", "drag")], "session:drag")
            .resized(WINDOW)
            .view(view.clone());
        for id in ["block:left", "block:top", "block:bottom", "block:float"] {
            scene = scene.block(id, Grid::filling(bounds_of(&view, id)).background(DARK));
        }
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        let _ = wired.drain();
        wired
    }

    /// The pane area, and a point in it as the window sees it.
    fn area() -> Rectangle {
        snapshot::canvas_bounds(WINDOW)
    }

    fn at(x: f32, y: f32) -> Point {
        let area = area();
        Point::new(area.x + x, area.y + y)
    }

    /// The vertical line between left and right, as a window point `y` down.
    fn between_left_and_right(y: f32) -> Point {
        at(area().width / 2.0, y)
    }

    /// The horizontal line between top and bottom, `x` in from the right half.
    fn between_top_and_bottom(x: f32) -> Point {
        at(area().width * 0.75 + x, area().height / 2.0)
    }

    /// What a pointer does in the UI as it stands, played into the app: what
    /// the pointer reported, and the commands the app sent on.
    fn drive(wired: &mut Wired, act: impl FnOnce(&mut Pointer<'_>)) -> (Vec<Message>, Vec<Command>) {
        let messages = {
            let mut pointer = Pointer::new(&wired.scene);
            act(&mut pointer);
            pointer.take()
        };
        for message in messages.clone() {
            wired.scene.send_message(message);
        }
        (messages, wired.drain())
    }

    /// The cursor shape at a point, in the UI as it stands.
    fn cursor_at(wired: &Wired, points: &[Point]) -> Vec<Interaction> {
        let mut pointer = Pointer::new(&wired.scene);
        points.iter().map(|point| pointer.move_to(*point)).collect()
    }

    #[test]
    fn the_pointer_over_a_gap_is_a_resize_and_over_a_pane_is_not() {
        let wired = wired();
        let [across, down, pane] = cursor_at(
            &wired,
            &[between_left_and_right(30.0), between_top_and_bottom(10.0), at(area().width * 0.25, 40.0)],
        )[..] else {
            unreachable!()
        };
        assert_eq!(across, Interaction::ResizingHorizontally, "a vertical gap resizes left-right");
        assert_eq!(down, Interaction::ResizingVertically, "a horizontal gap resizes up-down");
        assert_ne!(across, down);
        assert!(pane != across && pane != down, "a pane is neither: {pane:?}");
    }

    #[test]
    fn a_gap_is_a_gap_the_whole_way_along_and_no_wider() {
        let wired = wired();
        let height = area().height;
        let along = [2.0, height / 4.0, height - 2.0].map(between_left_and_right);
        for shape in cursor_at(&wired, &along) {
            assert_eq!(shape, Interaction::ResizingHorizontally);
        }
        // Just inside either pane is the pane's again.
        let mid = area().width / 2.0;
        for shape in cursor_at(&wired, &[at(mid - 5.0, 30.0), at(mid + 5.0, 30.0)]) {
            assert_ne!(shape, Interaction::ResizingHorizontally);
        }
    }

    #[test]
    fn dragging_a_gap_asks_for_the_ratio_under_the_pointer() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(between_left_and_right(30.0));
            pointer.press();
            pointer.move_to(at(area().width * 0.3, 30.0));
            pointer.move_to(at(area().width * 0.3, 31.0));
            pointer.release();
        });

        assert_eq!(sent.len(), 1, "one call for the move, and none for a release at the same place: {sent:?}");
        let Command::ResizePane { direction, before, after, ratio } = &sent[0] else {
            panic!("not a resize_pane: {:?}", sent[0]);
        };
        assert_eq!(*direction, Direction::Horizontal);
        // The blocks either side of the border: the left pane, and the first
        // of the right half.
        assert_eq!((before.as_str(), after.as_str()), ("block:left", "block:top"));
        // The gap was grabbed dead centre, so the border goes where the pointer is.
        assert!((ratio - 0.3).abs() < 0.002, "{ratio}");
    }

    #[test]
    fn a_nested_gap_names_its_own_pair_and_ratio_in_its_own_split() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(between_top_and_bottom(10.0));
            pointer.press();
            // 70% down the right half, which is as tall as the area.
            pointer.move_to(at(area().width * 0.75 + 10.0, area().height * 0.7));
            pointer.release();
        });
        let Some(Command::ResizePane { direction, before, after, ratio }) = sent.last() else {
            panic!("nothing asked for: {sent:?}");
        };
        assert_eq!(*direction, Direction::Vertical);
        assert_eq!((before.as_str(), after.as_str()), ("block:top", "block:bottom"));
        assert!((ratio - 0.7).abs() < 0.002, "{ratio}");
    }

    #[test]
    fn a_drag_past_the_edge_is_held_off_the_edge() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(between_left_and_right(30.0));
            pointer.press();
            pointer.move_to(at(-300.0, 30.0));
            pointer.release();
        });
        let Some(Command::ResizePane { ratio, .. }) = sent.last() else { panic!("{sent:?}") };
        assert!(*ratio > 0.0 && *ratio < 0.2, "{ratio}");
    }

    #[test]
    fn a_long_drag_does_not_send_a_call_for_every_pixel_it_does_not_move() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(between_left_and_right(30.0));
            pointer.press();
            // Sub-pixel jitter in one place, then one real move.
            for _ in 0..20 {
                pointer.move_to(at(area().width / 2.0 + 0.2, 30.0));
            }
            pointer.move_to(at(area().width / 2.0 + 40.0, 30.0));
            pointer.release();
        });
        assert_eq!(sent.len(), 1, "{sent:?}");
    }

    #[test]
    fn a_click_on_a_gap_that_goes_nowhere_asks_for_nothing() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(between_left_and_right(30.0));
            pointer.press();
            pointer.release();
        });
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[test]
    fn the_cursor_stays_a_resize_for_the_whole_drag() {
        let wired = wired();
        let mut pointer = Pointer::new(&wired.scene);
        pointer.move_to(between_left_and_right(30.0));
        pointer.press();
        // Off over a pane's grid, still held.
        assert_eq!(pointer.move_to(at(area().width * 0.2, 200.0)), Interaction::ResizingHorizontally);
        pointer.release();
    }

    #[test]
    fn nothing_is_drawn_in_the_gap_before_during_or_after_a_drag() {
        let wired = wired();
        let ground = snapshot::window_ground();
        let gap = Rectangle {
            x: area().x + area().width / 2.0 - 3.0,
            y: area().y + 4.0,
            width: 6.0,
            height: 150.0,
        };
        let before = wired.scene.render("drag-gap-before");
        let (during, messages, ()) = wired.scene.act("drag-gap-during", |ui| {
            ui.point_at(between_left_and_right(30.0));
            let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))]);
            let to = at(area().width * 0.4, 30.0);
            ui.point_at(to);
            let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: to })]);
        });
        assert!(
            messages.iter().any(|message| matches!(message, Message::ResizePane { .. })),
            "the drag did something"
        );
        for (render, when) in [(&before, "at rest"), (&during, "mid-drag")] {
            assert!(
                render.colors(gap).iter().all(|(rgb, _)| snapshot::near(*rgb, ground, 3)),
                "something is drawn in the gap {when}: {:?}",
                render.colors(gap)
            );
        }
    }

    // --- a floating layer --------------------------------------------------

    /// A point on the floating layer's header, `x` from its left.
    fn header(x: f32) -> Point {
        let float = snapshot::pane_bounds(&pane_of(&view(), "block:float"), WINDOW);
        Point::new(float.x + x, float.y + 2.0 + theme::metrics::PANE_HEADER_HEIGHT / 2.0)
    }

    #[test]
    fn a_floating_header_has_a_move_cursor_and_its_controls_do_not() {
        let wired = wired();
        let float = snapshot::pane_bounds(&pane_of(&view(), "block:float"), WINDOW);
        let left = snapshot::pane_bounds(&pane_of(&view(), "block:left"), WINDOW);
        let shapes = cursor_at(
            &wired,
            &[
                header(40.0),
                Point::new(float.x + float.width - 20.0, header(0.0).y),
                Point::new(left.x + 40.0, left.y + 18.0),
            ],
        );
        assert_eq!(shapes[0], Interaction::Move);
        assert_ne!(shapes[1], Interaction::Move, "a control is a button");
        assert_eq!(shapes[2], Interaction::Grab, "a tiled pane is picked up, not slid");
    }

    #[test]
    fn a_floating_layer_is_asked_for_once_on_release_and_inside_the_window() {
        let mut wired = wired();
        let start = header(40.0);
        let (messages, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(start);
            pointer.press();
            for step in 1..=8 {
                pointer.move_to(Point::new(start.x + 20.0 * step as f32, start.y + 10.0 * step as f32));
            }
            // Still held: nothing has been asked of the server.
            assert!(
                !pointer.messages.iter().any(|m| matches!(m, Message::ResizeLayer { .. })),
                "asked mid-drag: {:?}",
                pointer.messages
            );
            pointer.release();
        });
        let layers: Vec<_> = sent.iter().filter(|c| matches!(c, Command::ResizeLayer { .. })).collect();
        assert_eq!(layers.len(), 1, "once, on release: {sent:?} from {messages:?}");
        let Command::ResizeLayer { layer_id, bounds } = layers[0] else { unreachable!() };
        assert_eq!(layer_id, "layer:float");
        let [x, y, w, h] = *bounds;
        assert!((x - (0.1 + 160.0 / f64::from(area().width))).abs() < 0.002, "160px right: {x}");
        assert!((y - (0.3 + 80.0 / f64::from(area().height))).abs() < 0.002, "and 80 down: {y}");
        assert_eq!((w, h), (0.3, 0.3), "its size is untouched");
        assert!(x >= 0.0 && y >= 0.0 && x + w <= 1.0 + 1e-9 && y + h <= 1.0 + 1e-9);
    }

    #[test]
    fn a_layer_dragged_off_the_window_is_pinned_inside_it() {
        let mut wired = wired();
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(header(40.0));
            pointer.press();
            pointer.move_to(Point::new(5000.0, 5000.0));
            pointer.release();
        });
        let Some(Command::ResizeLayer { bounds: [x, y, w, h], .. }) = sent.last() else { panic!("{sent:?}") };
        assert_eq!((*x + *w, *y + *h), (1.0, 1.0));
    }

    #[test]
    fn a_layer_follows_the_pointer_until_the_view_moves_it() {
        let wired = wired();
        let float = snapshot::pane_bounds(&pane_of(&view(), "block:float"), WINDOW);
        let still = wired.scene.render("drag-layer-still");
        let (dragged, messages, ()) = wired.scene.act("drag-layer-moved", |ui| {
            ui.point_at(header(40.0));
            let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))]);
            let to = Point::new(header(40.0).x + 100.0, header(40.0).y + 50.0);
            ui.point_at(to);
            let _ = ui.simulate([iced::Event::Mouse(iced::mouse::Event::CursorMoved { position: to })]);
        });
        // The layer's frame was here; dragged, its top-left corner is 100px
        // right and 50 down, so the old corner is the ground or a pane's.
        let corner = |render: &snapshot::Render, dx: f32, dy: f32| render.at(Point::new(float.x + dx + 30.0, float.y + dy + 1.0));
        assert_ne!(corner(&still, 0.0, 0.0), corner(&dragged, 0.0, 0.0), "it is not where it was");
        assert!(
            messages.iter().all(|message| !matches!(message, Message::ResizeLayer { .. })),
            "and nothing is asked yet"
        );
    }
}

/// Moving a tiled pane by its header.
mod moving_panes {
    use super::*;
    use chicxulub::backend::Command;
    use chicxulub::session::{Direction, Side};
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};
    use iced::mouse::Interaction;
    use snapshot::{Pointer, Wired};

    const T: theme::Theme = theme::Theme::dark();

    /// Left, and right split top over bottom.
    fn view() -> SessionView {
        serde_json::from_str(
            r#"{"revision":3,"session_id":"session:move","label":"move","active_window_id":"window:w",
             "windows":[{"window_id":"window:w","label":"one","focused_block_id":"block:left",
               "layers":[
                {"layer_id":"layer:tiled","kind":"tiled","bounds":[0,0,1,1],
                 "layout":{"rect":[0,0,1,1],"split":{"split_id":"split:1","direction":"horizontal","ratio":0.5,
                   "before":{"rect":[0,0,0.5,1],"block_id":"block:left"},
                   "after":{"rect":[0.5,0,0.5,1],"split":{"split_id":"split:2","direction":"vertical","ratio":0.5,
                     "before":{"rect":[0.5,0,0.5,0.5],"block_id":"block:top"},
                     "after":{"rect":[0.5,0.5,0.5,0.5],"block_id":"block:bottom"}}}}},
                 "blocks":[{"block_id":"block:left"},{"block_id":"block:top"},{"block_id":"block:bottom"}]}]}]}"#,
        )
        .expect("a view to move panes in")
    }

    fn wired() -> Wired {
        let view = view();
        let mut scene = Scene::new()
            .sessions(&[("session:move", "move")], "session:move")
            .resized(WINDOW)
            .view(view.clone());
        for id in ["block:left", "block:top", "block:bottom"] {
            let text = format!("{id}$ cargo test\r\nrunning 42 tests\r\n").repeat(12);
            scene = scene.block(id, Grid::filling(bounds_of(&view, id)).background(DARK).feed(text));
        }
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        let _ = wired.drain();
        wired
    }

    fn pane(id: &str) -> Rectangle {
        snapshot::pane_bounds(&pane_of(&view(), id), WINDOW)
    }

    /// A point on a pane's header, clear of its controls.
    fn header(id: &str) -> Point {
        let at = pane(id);
        Point::new(at.x + 40.0, at.y + 2.0 + theme::metrics::PANE_HEADER_HEIGHT / 2.0)
    }

    /// A point `x`, `y` of the way across and down a pane.
    fn within(id: &str, x: f32, y: f32) -> Point {
        let at = pane(id);
        Point::new(at.x + at.width * x, at.y + at.height * y)
    }

    fn drive(wired: &mut Wired, act: impl FnOnce(&mut Pointer<'_>)) -> Vec<Command> {
        let messages = {
            let mut pointer = Pointer::new(&wired.scene);
            act(&mut pointer);
            pointer.take()
        };
        for message in messages {
            wired.scene.send_message(message);
        }
        wired.drain()
    }

    fn moves(sent: &[Command]) -> Vec<&Command> {
        sent.iter().filter(|command| matches!(command, Command::MovePane { .. })).collect()
    }

    #[test]
    fn a_pane_dropped_on_another_splits_it_once_on_release() {
        let mut wired = wired();
        let sent = drive(&mut wired, |pointer| {
            assert_eq!(pointer.move_to(header("block:left")), Interaction::Grab);
            pointer.press();
            assert_eq!(pointer.move_to(within("block:top", 0.5, 0.5)), Interaction::Grabbing);
            pointer.move_to(within("block:bottom", 0.5, 0.9));
            assert!(!pointer.messages.iter().any(|m| matches!(m, Message::MovePane { .. })), "asked mid-drag");
            pointer.release();
        });
        assert_eq!(
            moves(&sent),
            [&Command::MovePane {
                block_id: "block:left".into(),
                anchor: "block:bottom".into(),
                direction: Direction::Vertical,
                side: Side::After,
            }]
        );
    }

    #[test]
    fn a_click_on_a_header_still_only_focuses_it() {
        let mut wired = wired();
        let sent = drive(&mut wired, |pointer| {
            let at = header("block:top");
            pointer.move_to(at);
            pointer.press();
            // A hand is never quite still.
            pointer.move_to(Point::new(at.x + 2.0, at.y + 1.0));
            pointer.release();
        });
        assert_eq!(sent, [Command::FocusBlock("block:top".into())]);
    }

    #[test]
    fn a_drop_that_changes_nothing_asks_for_nothing() {
        for to in [
            // Itself, the side of its sibling it is already on, and nowhere.
            within("block:top", 0.5, 0.8),
            within("block:bottom", 0.5, 0.1),
            Point::new(300.0, -20.0),
        ] {
            let mut wired = wired();
            let sent = drive(&mut wired, |pointer| {
                pointer.move_to(header("block:top"));
                pointer.press();
                pointer.move_to(to);
                pointer.release();
            });
            assert!(moves(&sent).is_empty(), "{to:?}: {sent:?}");
        }
    }

    #[test]
    fn escape_calls_the_drag_off_and_never_reaches_the_program() {
        let mut wired = wired();
        let sent = drive(&mut wired, |pointer| {
            pointer.move_to(header("block:left"));
            pointer.press();
            pointer.move_to(within("block:bottom", 0.5, 0.9));
            pointer.escape();
            pointer.move_to(within("block:bottom", 0.5, 0.8));
            pointer.release();
        });
        assert!(moves(&sent).is_empty(), "{sent:?}");

        // The app hears the same key apart from the widgets, mid-drag.
        wired.scene.send_message(Message::DraggingPane(true));
        let escape = |wired: &mut Wired| {
            wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
            wired.drain()
        };
        assert!(escape(&mut wired).is_empty(), "this one ended the drag");
        assert!(!escape(&mut wired).is_empty(), "the next is the program's");
    }

    /// Draws the UI `wait` after `left` was dragged to `to`, and dropped there
    /// or not.
    fn dragged(wired: &Wired, name: &str, to: Point, wait: u64, drop: bool) -> snapshot::Render {
        use iced::mouse::{Button, Event};
        wired
            .scene
            .act(name, |ui| {
                ui.point_at(header("block:left"));
                let _ = ui.simulate([iced::Event::Mouse(Event::ButtonPressed(Button::Left))]);
                ui.point_at(to);
                let _ = ui.simulate([iced::Event::Mouse(Event::CursorMoved { position: to })]);
                if drop {
                    let _ = ui.simulate([iced::Event::Mouse(Event::ButtonReleased(Button::Left))]);
                }
                std::thread::sleep(std::time::Duration::from_millis(wait));
                let _ = ui.simulate([iced::Event::Window(iced::window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                ))]);
            })
            .0
    }

    /// The same panes after the server has put `left` on the right of `bottom`.
    fn moved_view() -> SessionView {
        serde_json::from_str(
            r#"{"revision":4,"session_id":"session:move","label":"move","active_window_id":"window:w",
             "windows":[{"window_id":"window:w","label":"one","focused_block_id":"block:left",
               "layers":[
                {"layer_id":"layer:tiled","kind":"tiled","bounds":[0,0,1,1],
                 "layout":{"rect":[0,0,1,1],"split":{"split_id":"split:2","direction":"vertical","ratio":0.5,
                   "before":{"rect":[0,0,1,0.5],"block_id":"block:top"},
                   "after":{"rect":[0,0.5,1,0.5],"split":{"split_id":"split:3","direction":"horizontal","ratio":0.5,
                     "before":{"rect":[0,0.5,0.5,0.5],"block_id":"block:bottom"},
                     "after":{"rect":[0.5,0.5,0.5,0.5],"block_id":"block:left"}}}}},
                 "blocks":[{"block_id":"block:left"},{"block_id":"block:top"},{"block_id":"block:bottom"}]}]}]}"#,
        )
        .expect("the view after the move")
    }

    #[test]
    fn every_pane_slides_to_where_the_drop_will_put_it_and_stays_until_it_does() {
        let mut wired = wired();
        let to = within("block:bottom", 0.9, 0.5);
        let during = dragged(&wired, "move-pane-preview", to, 300, false);
        let dropped = dragged(&wired, "move-pane-dropped", to, 300, true);
        let halfway = dragged(&wired, "move-pane-sliding", to, 25, false);

        wired.scene.send(backend::Event::View(std::sync::Arc::new(moved_view())));
        let after = wired.scene.render("move-pane-after");
        for id in ["block:left", "block:top", "block:bottom"] {
            // Inside the corners, which the drag's shadow shows around.
            let at = snapshot::inset(snapshot::pane_bounds(&pane_of(&moved_view(), id), WINDOW), 4.0);
            assert_eq!(during.colors(at), after.colors(at), "{id} is previewed where it goes");
            assert_eq!(dropped.colors(at), after.colors(at), "{id} waits there for the server");
        }
        // The dragged pane alone has the drag's shadow, and only while held.
        let left = snapshot::pane_bounds(&pane_of(&moved_view(), "block:left"), WINDOW);
        let shadow = Rectangle { x: left.x + 20.0, y: left.y + left.height + 1.0, width: 60.0, height: 2.0 };
        snapshot::assert_filled(&during, shadow, T.pop_shadow_lg.color, "the shadow");
        assert!(!dropped.contains(shadow, T.pop_shadow_lg.color));

        // Part way there it is in neither place.
        let whole = snapshot::canvas_bounds(WINDOW);
        assert_ne!(halfway.colors(whole), during.colors(whole));
    }

    #[test]
    fn a_drag_off_the_panes_slides_them_back() {
        let wired = wired();
        let still = wired.scene.render("move-pane-still");
        let off = dragged(&wired, "move-pane-off", Point::new(300.0, -20.0), 300, false);
        for id in ["block:top", "block:bottom"] {
            assert_eq!(off.colors(pane(id)), still.colors(pane(id)));
        }
    }

    #[test]
    fn a_drop_the_server_refuses_is_undone() {
        let wired = wired();
        let still = wired.scene.render("move-pane-refused-still");
        // Past the wait for an answer, then the slide back.
        use iced::mouse::{Button, Event};
        let to = within("block:bottom", 0.9, 0.5);
        let (back, _, ()) = wired.scene.act("move-pane-refused", |ui| {
            ui.point_at(header("block:left"));
            let _ = ui.simulate([iced::Event::Mouse(Event::ButtonPressed(Button::Left))]);
            ui.point_at(to);
            let _ = ui.simulate([iced::Event::Mouse(Event::CursorMoved { position: to })]);
            let _ = ui.simulate([iced::Event::Mouse(Event::ButtonReleased(Button::Left))]);
            for wait in [2100, 200, 10] {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                let _ = ui.simulate([iced::Event::Window(iced::window::Event::RedrawRequested(
                    iced::time::Instant::now(),
                ))]);
            }
        });
        for id in ["block:top", "block:bottom"] {
            assert_eq!(back.colors(pane(id)), still.colors(pane(id)), "{id}");
        }
    }
}

/// Searching a pane: what the matches look like, the bar that runs the search,
/// and what the keys do while it is open.
mod search {
    use super::*;
    use chicxulub::actions::Action;
    use chicxulub::backend::Command;
    use chicxulub::menu::{Row, Target};
    use iced::keyboard::key::{Code, Named, Physical};
    use iced::keyboard::{Key, Modifiers};
    use snapshot::Wired;

    const T: theme::Theme = theme::Theme::dark();
    const TOP: &str = "block:top";

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn window(feed: &[u8]) -> Wired {
        let view = stacked(TOP);
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view.clone())
            .block(TOP, Grid::filling(bounds_of(&view, TOP)).background(DARK).feed(feed.to_vec()))
            .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK).feed(b"find below".to_vec()));
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        wired.keymap(serde_json::json!([
            {"keys": ["ctrl+shift+f"], "action": "pane.find"},
            {"keys": ["ctrl+g"], "action": "pane.find_next"},
        ]));
        let _ = wired.drain();
        wired
    }

    fn grid() -> Rectangle {
        bounds_of(&stacked(TOP), TOP)
    }

    fn cell(col: usize, row: usize) -> Rectangle {
        cell_bounds(grid(), col, row)
    }

    fn fg() -> Rgb {
        chicxulub::terminal::Palette::default().foreground
    }

    /// Opens the bar on the top pane and types a query into it.
    fn search(wired: &mut Wired, query: &str) {
        wired.scene.send_message(Message::FindIn(TOP.to_owned()));
        wired.scene.send_message(Message::FindTyped(query.to_owned()));
    }

    fn press(wired: &mut Wired, named: Named, mods: Modifiers) {
        let code = match named {
            Named::Escape => Code::Escape,
            _ => Code::Enter,
        };
        wired.press_named(code, named, mods);
    }

    fn says(wired: &Wired, name: &str, text: &str) -> bool {
        wired.scene.act(name, |ui| ui.find(text).is_ok()).2
    }

    /// The pixel just inside a cell's top-left corner, below the ring.
    fn inside(col: usize, row: usize) -> Point {
        let cell = cell(col, row);
        p(cell.x + 1.5, cell.y + 1.5)
    }

    fn screen(wired: &Wired) -> &chicxulub::terminal::Screen {
        wired.scene.app().screen(TOP).unwrap()
    }

    #[test]
    fn a_match_is_search_match_with_fg_text() {
        let mut wired = window(b"find me, and find me again");
        search(&mut wired, "find");
        // The first "find" is not the current one: the one nearest the bottom
        // of the view is, and they are on one row, so the last.
        let render = wired.render("search-match");
        for col in 0..4 {
            assert!(snapshot::near(render.at(inside(col, 0)), T.search_match, 2), "column {col}: {:?} vs {:?}", render.at(inside(col, 0)), T.search_match);
        }
        assert!(render.contains(cell(1, 0), fg()), "fg text on it");
        assert!(render.ink(cell(1, 0), T.search_match) > 0.0);
        // Cells that are not part of one are the ground.
        assert!(snapshot::near(render.at(inside(4, 0)), DARK, 2));
        assert!(snapshot::near(render.at(inside(8, 0)), DARK, 2));
        // And there is no ring on a match that is not the current one.
        assert!(snapshot::near(render.at(p(cell(0, 0).x + 0.5, cell(0, 0).y + 8.0)), T.search_match, 2));
    }

    #[test]
    fn the_current_match_is_search_current_with_pop_ink_text_and_an_inset_fg_ring() {
        let mut wired = window(b"find me, and find me again");
        search(&mut wired, "find");
        let render = wired.render("search-current");
        // The second one: columns 13 to 16.
        for col in 13..17 {
            assert!(snapshot::near(render.at(inside(col, 0)), T.search_current, 2), "column {col}");
        }
        assert!(render.contains(cell(14, 0), T.pop_ink), "pop-ink text on it");
        assert!(!render.contains(cell(14, 0), fg()) || render.ink(cell(14, 0), T.search_current) > 0.0);

        // The ring is 1px of fg, inside the cells and round the match as a
        // whole: its four edges are there...
        let first = cell(13, 0);
        let last = cell(16, 0);
        let on = |point: Point| snapshot::near(render.at(point), T.fg, 2);
        assert!(on(p(first.x + 4.0, first.y + 0.5)), "top edge");
        assert!(on(p(first.x + 4.0, first.y + first.height - 0.5)), "bottom edge");
        assert!(on(p(first.x + 0.5, first.y + 8.0)), "left edge");
        assert!(on(p(last.x + last.width - 0.5, last.y + 8.0)), "right edge");
        // ...and it is drawn inside: just outside the match is the ground, and
        // just inside it the fill again.
        assert!(snapshot::near(render.at(p(first.x - 0.5, first.y + 8.0)), T.search_match, 2) == false);
        assert!(snapshot::near(render.at(p(first.x + 1.5, first.y + 8.0)), T.search_current, 2) || render.ink(first, T.search_current) > 0.0);
        assert!(snapshot::near(render.at(inside(13, 0)), T.search_current, 2), "fill inside the ring");
        // One ring, not one per cell: nothing between two cells of the match.
        let join = cell(14, 0);
        assert!(snapshot::near(render.at(p(join.x + 0.5, join.y + 2.5)), T.search_current, 2), "no wall between cells");
    }

    #[test]
    fn a_selection_wins_over_a_match_but_the_ring_stays() {
        use chicxulub::grid::SelectOp;
        use chicxulub::terminal::SelectKind;
        let mut wired = window(b"find me, and find me again");
        search(&mut wired, "find");
        wired.scene.send_message(Message::Select {
            block_id: TOP.to_owned(),
            op: SelectOp::Start { kind: SelectKind::Simple, col: 13, row: 0, right: false },
        });
        wired.scene.send_message(Message::Select {
            block_id: TOP.to_owned(),
            op: SelectOp::Drag { col: 16, row: 0, right: true, overshoot: 0 },
        });
        wired.scene.send_message(Message::Select { block_id: TOP.to_owned(), op: SelectOp::End });
        let render = wired.render("search-under-selection");
        assert!(snapshot::near(render.at(inside(13, 0)), T.selection_bg, 2), "selected, not yellow");
        assert!(snapshot::near(render.at(inside(14, 0)), T.selection_bg, 2));
        assert!(!render.contains(cell(14, 0), T.search_current));
        let first = cell(13, 0);
        assert!(snapshot::near(render.at(p(first.x + 4.0, first.y + 0.5)), T.fg, 2), "the ring is still there");
        // An unselected match beside it is still a match.
        assert!(snapshot::near(render.at(inside(0, 0)), T.search_match, 2));
    }

    /// Seventeen lines with "hit" on each, the first of them the first line.
    fn hits() -> Vec<u8> {
        (1..=17).map(|n| format!("hit number {n}\r\n")).collect::<String>().into_bytes()
    }

    #[test]
    fn the_count_reads_the_current_match_and_the_total() {
        let mut wired = window(&hits());
        search(&mut wired, "hit");
        let _ = wired.render("search-count-start");
        let marks = screen(&wired).search.as_ref().unwrap();
        assert_eq!((marks.current, marks.total), (17, 17), "the last, nearest the bottom");
        assert!(says(&wired, "search-count-17", "17 of 17"));
        // Back fourteen to the third.
        for _ in 0..14 {
            press(&mut wired, Named::Enter, Modifiers::SHIFT);
        }
        assert!(says(&wired, "search-count-3", "3 of 17"));
        assert!(!says(&wired, "search-count-not-17", "17 of 17"));

        wired.scene.send_message(Message::FindTyped("nothing like it".to_owned()));
        assert!(says(&wired, "search-count-none", "no matches"));
        wired.scene.send_message(Message::FindTyped(String::new()));
        assert!(!says(&wired, "search-count-empty", "no matches"), "nothing typed is not a failed search");
    }

    #[test]
    fn next_and_previous_move_the_current_match_and_scroll_it_into_view() {
        // Far more lines than the pane has rows, and a needle near each end.
        let mut feed = String::new();
        for n in 0..120 {
            match n {
                3 | 60 | 115 => feed.push_str("needle\r\n"),
                _ => feed.push_str(&format!("row {n}\r\n")),
            }
        }
        let mut wired = window(feed.as_bytes());
        search(&mut wired, "needle");
        assert!(says(&wired, "search-scroll-start", "3 of 3"));
        assert_eq!(screen(&wired).display_offset, 0, "the last needle is on screen already");
        let _ = wired.render("search-scroll-last");

        // Next wraps to the first, which is far above the view.
        press(&mut wired, Named::Enter, Modifiers::empty());
        let render = wired.render("search-scroll-wrapped");
        assert!(says(&wired, "search-scroll-wrapped-count", "1 of 3"));
        assert!(screen(&wired).display_offset > 0, "scrolled back to it");
        let marks = screen(&wired).search.as_ref().unwrap().clone();
        let row = (0..screen(&wired).rows).find(|row| marks.cells[(row + 1) * marks.cols] == chicxulub::terminal::MARK_CURRENT);
        let row = row.expect("the current match is on screen");
        assert!(snapshot::near(render.at(inside(0, row)), T.search_current, 2), "and drawn as the current one");

        // Previous goes back the way it came, and the view with it.
        press(&mut wired, Named::Enter, Modifiers::SHIFT);
        let _ = wired.render("search-scroll-back");
        assert!(says(&wired, "search-scroll-back-count", "3 of 3"));
        assert_eq!(screen(&wired).display_offset, 0);

        // Up the list one at a time.
        press(&mut wired, Named::Enter, Modifiers::SHIFT);
        assert!(says(&wired, "search-scroll-middle", "2 of 3"));
        assert!(screen(&wired).display_offset > 0, "the middle needle is above the view");
    }

    #[test]
    fn escape_closes_and_clears_and_never_reaches_the_terminal() {
        let mut wired = window(b"find me, and find me again");
        search(&mut wired, "find");
        assert!(wired.render("search-escape-before").contains(cell(0, 0), T.search_match));
        assert!(says(&wired, "search-escape-bar", "Find in pane"));

        press(&mut wired, Named::Escape, Modifiers::empty());
        let render = wired.render("search-escape-after");
        assert!(wired.drain().is_empty(), "the program was told nothing");
        assert!(!render.contains(cell(0, 0), T.search_match) && !render.contains(cell(13, 0), T.search_current), "cleared");
        assert!(!says(&wired, "search-escape-gone", "Find in pane"), "closed");
        assert!(screen(&wired).search.is_none());

        // The release of that Escape, and a repeat of it, are not the program's.
        wired.scene.send_message(Message::KeyReleased {
            physical: Physical::Code(Code::Escape),
            key: Key::Named(Named::Escape),
            modifiers: Modifiers::empty(),
        });
        assert!(wired.drain().is_empty());
        // With it closed, Escape is the program's again.
        press(&mut wired, Named::Escape, Modifiers::empty());
        assert!(matches!(wired.drain().as_slice(), [Command::Key { .. }]));
    }

    #[test]
    fn while_the_bar_is_open_no_key_reaches_the_terminal() {
        let mut wired = window(b"find me");
        search(&mut wired, "find");
        let _ = wired.drain();
        wired.press(Code::KeyX, "x", Modifiers::empty());
        press(&mut wired, Named::Enter, Modifiers::empty());
        press(&mut wired, Named::Enter, Modifiers::SHIFT);
        wired.press_named(Code::ArrowDown, Named::ArrowDown, Modifiers::empty());
        wired.scene.send_message(Message::KeyReleased {
            physical: Physical::Code(Code::KeyX),
            key: Key::Character("x".into()),
            modifiers: Modifiers::empty(),
        });
        assert!(wired.drain().is_empty(), "typing and stepping are the bar's");
    }

    #[test]
    fn case_is_ignored_until_the_bar_is_told_otherwise() {
        let mut wired = window(b"Foo foo FOO");
        search(&mut wired, "foo");
        assert!(says(&wired, "search-case-off", "3 of 3"));
        assert!(says(&wired, "search-case-hint", "case"));
        wired.press(Code::KeyC, "c", Modifiers::ALT);
        assert!(says(&wired, "search-case-on", "1 of 1"));
        assert!(says(&wired, "search-case-hint-on", "case on"));
        wired.press(Code::KeyC, "c", Modifiers::ALT);
        // Back to every case, from where it was: the one it stood on.
        assert!(says(&wired, "search-case-off-again", "2 of 3"));
    }

    #[test]
    fn the_pane_and_its_header_menus_offer_find_and_it_opens_the_bar_on_that_pane() {
        let mut wired = window(b"find me");
        for (n, target) in [Target::Pane(TOP.to_owned()), Target::PaneHeader(TOP.to_owned())].into_iter().enumerate() {
            wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
            wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open { target: target.clone(), at: p(300.0, 200.0) }));
            let _ = wired.render(&format!("search-menu-{n}"));
            let menu = wired.scene.app().menu().expect("open");
            let labels: Vec<_> = menu
                .rows
                .iter()
                .filter_map(|row| match row {
                    Row::Item(item) => Some(item.label.as_str()),
                    Row::Separator => None,
                })
                .collect();
            assert!(labels.contains(&"Find\u{2026}"), "{target:?}: {labels:?}");
            let index = menu
                .rows
                .iter()
                .position(|row| matches!(row, Row::Item(item) if item.label == "Find\u{2026}"))
                .unwrap();
            let _ = wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Run(index)));
            assert!(wired.scene.app().menu().is_none(), "the menu closed");
            assert!(says(&wired, &format!("search-menu-bar-{n}"), "Find in pane"), "{target:?}");
            press(&mut wired, Named::Escape, Modifiers::empty());
        }
    }

    #[test]
    fn find_is_a_declared_action_that_a_key_and_the_palette_reach() {
        // The key: ctrl+shift+f, from the keymap, not hard-coded.
        let mut wired = window(b"find me");
        wired.press(Code::KeyF, "f", Modifiers::CTRL | Modifiers::SHIFT);
        assert!(says(&wired, "search-key-bar", "Find in pane"));
        assert!(wired.drain().is_empty(), "the chord is the client's");
        press(&mut wired, Named::Escape, Modifiers::empty());

        // The palette lists it by name.
        let mut wired = window(b"find me");
        wired.scene.send_message(Message::Perform(Action::TogglePalette));
        wired.scene.send_message(Message::PaletteTyped("find".to_owned()));
        assert!(says(&wired, "search-palette-find", "Find in Pane"));
        assert!(says(&wired, "search-palette-next", "Find Next"));
        assert!(says(&wired, "search-palette-previous", "Find Previous"));
    }

    #[test]
    fn a_search_is_of_one_pane_and_stays_there_when_focus_moves() {
        let mut wired = window(b"find me");
        search(&mut wired, "find");
        wired.scene.send_message(Message::FocusBlock("block:bottom".to_owned()));
        let render = wired.render("search-one-pane");
        let below = bounds_of(&stacked(TOP), "block:bottom");
        assert!(!render.contains(below, T.search_match) && !render.contains(below, T.search_current), "nothing lit below");
        assert!(render.contains(cell(0, 0), T.search_current) || render.contains(cell(0, 0), T.search_match), "still lit above");
        assert!(wired.scene.app().screen("block:bottom").unwrap().search.is_none());
    }

    #[test]
    fn the_bar_sits_over_the_top_right_of_its_pane_in_the_prompts_shape_with_the_panels_shadow() {
        let mut wired = window(b"find me");
        search(&mut wired, "find");
        let render = wired.render("search-bar");
        let pane = grid();
        // Inside the pane's right edge, a margin down, 44 and 28 tall: the
        // dialog's own ground there, and `line` for its edge.
        let right = pane.x + pane.width - 8.0;
        let top = pane.y + 8.0;
        assert!(snapshot::near(render.at(p(right - 40.0, top + 22.0)), T.bg, 2), "the dialog");
        let edge = (0..12).any(|dx| snapshot::near(render.at(p(right + dx as f32 - 2.0, top + 22.0)), T.line, 2));
        assert!(edge, "its 1px edge near the pane's right");
        // The pane's own left is clear of it, so its matches can be read.
        assert!(snapshot::near(render.at(inside(0, 0)), T.search_match, 2) || snapshot::near(render.at(inside(0, 0)), T.search_current, 2));
        // The shadow is the panel's hard offset, not the prompt's blue.
        // Under its bottom edge (the pane's own `grid` starts a little above the
        // bar's top, so look for the shadow rather than at one pixel of it).
        let shadow = (50..80).map(|dy| render.at(p(right - 40.0, top + dy as f32)));
        assert!(shadow.clone().any(|rgb| snapshot::near(rgb, T.panel_shadow.color, 2)), "the panel's shadow");
        assert!(!shadow.into_iter().any(|rgb| snapshot::near(rgb, T.accent, 12)), "not the prompt's accent one");
    }
}

/// OSC 8 hyperlinks: dotted at rest, `accent` and solid on hover, where the
/// overrides win, and what the pane's menu offers on one.
mod hyperlinks {
    use super::*;
    use chicxulub::grid::SelectOp;
    use chicxulub::menu::{Row, Target};
    use chicxulub::terminal::SelectKind;
    use iced::mouse::Interaction;
    use snapshot::{Pointer, Wired};

    const T: theme::Theme = theme::Theme::dark();
    const TOP: &str = "block:top";
    const A: &str = "https://example.com/a";
    const B: &str = "https://example.com/b";

    fn p(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn open(url: &str) -> String {
        format!("\x1b]8;;{url}\x1b\\")
    }

    const CLOSE: &str = "\x1b]8;;\x1b\\";

    /// Row 0: `xx ` then a red link `mmmm` (columns 3 to 6) straight into a
    /// second link `nnnn` (7 to 10), a space and plain `zzzz` (12 to 15).
    fn window() -> Wired {
        let feed = format!(
            "xx \x1b[38;2;255;0;0m{}mmmm{}nnnn{}\x1b[0m zzzz",
            open(A),
            open(B),
            CLOSE
        );
        window_with(feed.as_bytes())
    }

    fn window_with(feed: &[u8]) -> Wired {
        let view = stacked(TOP);
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view.clone())
            .block(TOP, Grid::filling(bounds_of(&view, TOP)).background(DARK).feed(feed.to_vec()))
            .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        let _ = wired.drain();
        wired
    }

    fn grid() -> Rectangle {
        bounds_of(&stacked(TOP), TOP)
    }

    fn cell(col: usize, row: usize) -> Rectangle {
        cell_bounds(grid(), col, row)
    }

    fn centre(col: usize, row: usize) -> Point {
        let cell = cell(col, row);
        p(cell.x + cell.width / 2.0, cell.y + cell.height / 2.0)
    }

    /// The underline's pixel row, at a column of a cell: `x` pixels in.
    fn under(col: usize, x: f32) -> Point {
        let cell = cell(col, 0);
        p(cell.x + x + 0.5, cell.y + 14.5)
    }

    fn render_at(wired: &Wired, name: &str, at: Point) -> snapshot::Render {
        wired.scene.act(name, |ui| ui.point_at(at)).0
    }

    fn labels(wired: &Wired) -> Vec<String> {
        wired
            .scene
            .app()
            .menu()
            .map(|menu| {
                menu.rows
                    .iter()
                    .filter_map(|row| match row {
                        Row::Item(item) => Some(item.label.clone()),
                        Row::Separator => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn near(a: Rgb, b: Rgb) -> bool {
        snapshot::near(a, b, 2)
    }

    #[test]
    fn a_link_at_rest_has_a_dotted_underline_in_the_texts_own_colour() {
        let wired = window();
        let render = wired.render("link-rest");
        // One pixel on, one off, along the whole link, in the red the text is.
        for col in 3..7 {
            for x in [0.0, 2.0, 4.0, 6.0] {
                assert!(near(render.at(under(col, x)), RED), "col {col} dot at {x}: {:?}", render.at(under(col, x)));
            }
            for x in [1.0, 3.0, 5.0, 7.0] {
                assert!(near(render.at(under(col, x)), DARK), "col {col} gap at {x}");
            }
        }
        // The second link is red as well (the colour runs on), dotted too.
        assert!(near(render.at(under(8, 0.0)), RED), "{:?}", render.at(under(8, 0.0)));
        assert!(near(render.at(under(8, 1.0)), DARK));
        // Text that is not a link has none.
        for col in [0, 1, 12, 13] {
            assert!(near(render.at(under(col, 0.0)), DARK), "col {col}");
        }
        assert!(!render.contains(cell(5, 0), T.accent), "not accent at rest");
    }

    #[test]
    fn hovering_turns_the_whole_link_accent_with_a_solid_underline_and_only_that_link() {
        let wired = window();
        // The pointer is on the second of the link's four cells.
        let render = render_at(&wired, "link-hover", centre(4, 0));
        for col in 3..7 {
            assert!(render.contains(cell(col, 0), T.accent), "col {col} is accent");
            for x in 0..8 {
                assert!(near(render.at(under(col, x as f32)), T.accent), "col {col} solid at {x}");
            }
        }
        // The next link, touching it, is left alone, and so is the text.
        for col in 7..11 {
            assert!(!render.contains(cell(col, 0), T.accent), "col {col}");
            assert!(near(render.at(under(col, 1.0)), DARK), "still dotted at {col}");
        }
        for col in [0, 1, 12, 13] {
            assert!(!render.contains(cell(col, 0), T.accent), "col {col}");
        }
        // Off the link, nothing is lit.
        let off = render_at(&wired, "link-hover-off", centre(13, 0));
        assert!(!off.contains(cell(4, 0), T.accent));
        assert!(near(off.at(under(4, 1.0)), DARK));
    }

    #[test]
    fn the_pointer_is_a_hand_over_a_link_only_and_a_click_on_it_opens_nothing() {
        let wired = window();
        let mut pointer = Pointer::new(&wired.scene);
        assert_eq!(pointer.move_to(centre(5, 0)), Interaction::Pointer);
        assert_eq!(pointer.move_to(centre(13, 0)), Interaction::Text);
        let _ = pointer.take();
        pointer.move_to(centre(5, 0));
        pointer.press();
        pointer.release();
        assert!(
            pointer.take().iter().all(|message| !matches!(message, Message::OpenLink(_))),
            "opening is the menu's"
        );
    }

    #[test]
    fn a_right_click_on_a_link_says_which_and_one_off_it_says_none() {
        let wired = window();
        let mut pointer = Pointer::new(&wired.scene);
        pointer.move_to(centre(8, 0));
        let _ = pointer.take();
        pointer.press_right();
        let said = pointer.take();
        assert!(
            said.iter().any(|m| matches!(m, Message::LinkUnder { uri: Some(uri), .. } if uri == B)),
            "{said:?}"
        );
        pointer.move_to(centre(13, 0));
        let _ = pointer.take();
        pointer.press_right();
        assert!(pointer.take().iter().any(|m| matches!(m, Message::LinkUnder { uri: None, .. })));
    }

    fn menu_on(wired: &mut Wired, uri: Option<&str>) {
        wired.scene.send_message(Message::LinkUnder { block_id: TOP.to_owned(), uri: uri.map(str::to_owned), text: Vec::new() });
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open {
            target: Target::Pane(TOP.to_owned()),
            at: p(300.0, 200.0),
        }));
    }

    #[test]
    fn the_pane_menu_has_the_link_group_above_the_panes_own_only_on_a_link() {
        let mut wired = window();
        menu_on(&mut wired, Some(A));
        let render = wired.render("link-menu");
        let with = labels(&wired);
        assert_eq!(&with[..3], ["Open link", "Copy link", "Paste"], "{with:?}");
        let menu = wired.scene.app().menu().unwrap();
        assert!(matches!(menu.rows[2], Row::Separator), "its own group");
        assert_eq!(menu.caption.as_deref(), Some(A), "the real target is shown");
        assert!(render.ink(Rectangle { x: 300.0, y: 200.0, width: 220.0, height: 40.0 }, T.bg) > 0.0);

        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
        menu_on(&mut wired, None);
        let _ = wired.render("link-menu-none");
        let without = labels(&wired);
        assert!(!without.iter().any(|label| label.ends_with("link")), "{without:?}");
        assert!(wired.scene.app().menu().unwrap().caption.is_none());

        // And it is not remembered for the next menu.
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
        menu_on(&mut wired, Some(A));
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open {
            target: Target::Pane(TOP.to_owned()),
            at: p(300.0, 200.0),
        }));
        assert!(!labels(&wired).iter().any(|label| label.ends_with("link")));
    }

    /// A path that was clicked on opens in a pane, and what else can open it is
    /// offered when there is more than one kind of block that can.
    #[test]
    fn a_path_under_the_pointer_can_be_opened() {
        let folder = std::env::temp_dir().join(format!("chicxulub-menu-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.csv");
        std::fs::write(&file, "1,2").unwrap();
        let line = format!("see {}:3", file.display());
        let mut wired = window_with(line.as_bytes());
        let creators = |flavors: serde_json::Value| {
            let list = serde_json::json!({ "creators": [{ "name": "com.example", "flavors": flavors }] });
            backend::Event::Creators(std::sync::Arc::new(serde_json::from_value(list).unwrap()))
        };
        let viewer = serde_json::json!({
            "flavor": "com.example.any", "title": "Viewer", "ui": ["terminal"], "open": [{ "types": ["*/*"] }],
        });
        let table = serde_json::json!({
            "flavor": "com.example.csv", "title": "Table", "ui": ["terminal"], "open": [{ "types": ["text/csv"] }],
        });
        let right_click = |wired: &mut Wired| {
            wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Close));
            let mut pointer = Pointer::new(&wired.scene);
            pointer.move_to(centre(6, 0));
            pointer.press_right();
            let said = pointer.take();
            drop(pointer);
            for message in said {
                wired.scene.send_message(message);
            }
        };

        wired.scene.send(creators(serde_json::json!([viewer])));
        right_click(&mut wired);
        assert_eq!(labels(&wired)[..3], ["Open in new pane", "Copy path", "Paste"]);
        let caption = wired.scene.app().menu().unwrap().caption.clone();
        assert_eq!(caption.as_deref(), file.to_str(), "the path without its line");

        wired.scene.send(creators(serde_json::json!([viewer, table])));
        right_click(&mut wired);
        assert_eq!(labels(&wired)[..3], ["Open in new pane", "Open with\u{2026}", "Copy path"]);
        let _ = wired.render("path-menu");
        let _ = wired.drain();
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Run(1)));
        let _ = wired.render("open-with-menu");
        assert_eq!(labels(&wired), ["Table", "Viewer"]);
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Run(0)));
        let item = chicxulub::paths::Item { path: file.clone(), directory: false };
        let opened = backend::Command::OpenItem {
            item,
            beside: Some(TOP.to_owned()),
            with: Some("com.example.csv".to_owned()),
        };
        assert!(wired.drain().contains(&opened));

        std::fs::remove_dir_all(&folder).unwrap();
        right_click(&mut wired);
        assert_eq!(labels(&wired)[0], "Paste", "a file that has gone is only text");
    }

    #[test]
    fn a_typed_path_is_opened_beside_the_focused_pane() {
        use chicxulub::actions::Action;
        use iced::keyboard::Modifiers;
        use iced::keyboard::key::{Code, Named};
        let mut wired = window();
        wired.scene.send(backend::Event::Info {
            block_id: TOP.to_owned(),
            info: std::sync::Arc::new(chicxulub::blockinfo::BlockInfo { pwd: "/usr".to_owned(), ..Default::default() }),
        });
        let _ = wired.drain();
        let mut opened = |name: &str, typed: &str| {
            wired.scene.send_message(Message::Perform(Action::OpenFile));
            let _ = wired.render(name);
            wired.scene.send_message(Message::OpenFileTyped(typed.to_owned()));
            wired.press_named(Code::Enter, Named::Enter, Modifiers::empty());
            let sent = wired.drain();
            assert!(!wired.scene.act(&format!("{name}-done"), |ui| ui.find("Open File").is_ok()).2, "the field closes");
            sent
        };
        let open = |path: &str, directory: bool| {
            vec![backend::Command::OpenItem {
                item: chicxulub::paths::Item { path: path.into(), directory },
                beside: Some(TOP.to_owned()),
                with: None,
            }]
        };
        assert_eq!(opened("open-file", " bin "), open("/usr/bin", true), "from the pane's directory");
        assert_eq!(opened("open-file-missing", "/no/such/file"), open("/no/such/file", false), "the server says it isn't there");
        assert_eq!(opened("open-file-empty", ""), []);
    }

    #[test]
    fn a_link_for_another_pane_is_not_offered_here() {
        let mut wired = window();
        wired.scene.send_message(Message::LinkUnder { block_id: "block:bottom".into(), uri: Some(A.into()), text: Vec::new() });
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open {
            target: Target::Pane(TOP.to_owned()),
            at: p(300.0, 200.0),
        }));
        assert!(!labels(&wired).iter().any(|label| label.ends_with("link")));
    }

    #[test]
    fn the_header_menu_never_has_the_link_group() {
        let mut wired = window();
        wired.scene.send_message(Message::LinkUnder { block_id: TOP.into(), uri: Some(A.into()), text: Vec::new() });
        wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Open {
            target: Target::PaneHeader(TOP.to_owned()),
            at: p(300.0, 200.0),
        }));
        assert!(!labels(&wired).iter().any(|label| label.ends_with("link")));
    }

    #[test]
    fn a_target_that_is_not_safe_is_shown_but_cannot_be_opened_from_the_menu() {
        let mut wired = window();
        menu_on(&mut wired, Some("javascript:alert(1)"));
        let _ = wired.render("link-menu-refused");
        let menu = wired.scene.app().menu().unwrap();
        let open = menu.item(0).unwrap();
        assert_eq!(open.label, "Open link");
        assert!(!open.enabled, "refused");
        assert!(menu.item(1).unwrap().enabled, "Copy link still works");
        let caption = menu.caption.as_deref().unwrap();
        assert!(caption.starts_with("javascript:alert(1)"), "{caption}");
        assert!(caption.contains("not opened"), "{caption}");
        // Running the dead row does nothing and leaves the menu as it was.
        let _ = wired.scene.send_message(Message::Menu(chicxulub::menu::Msg::Run(0)));
        assert!(wired.scene.app().menu().is_some());
    }

    #[test]
    fn selection_wins_the_fill_and_text_of_a_hovered_link_and_the_underline_stays() {
        let mut wired = window();
        wired.scene.send_message(Message::Select {
            block_id: TOP.to_owned(),
            op: SelectOp::Start { kind: SelectKind::Simple, col: 3, row: 0, right: false },
        });
        wired.scene.send_message(Message::Select {
            block_id: TOP.to_owned(),
            op: SelectOp::Drag { col: 6, row: 0, right: true, overshoot: 0 },
        });
        wired.scene.send_message(Message::Select { block_id: TOP.to_owned(), op: SelectOp::End });
        let fg = chicxulub::terminal::Palette::default().foreground;
        let render = render_at(&wired, "link-hover-selected", centre(4, 0));
        let top = cell(4, 0);
        assert!(near(render.at(p(top.x + 1.5, top.y + 1.5)), T.selection_bg), "selection fill");
        assert!(render.contains(cell(4, 0), fg), "fg text");
        assert!(!render.contains(cell(4, 0), T.accent), "never accent on the selection");
        // Hovered, so solid, in the text's colour.
        for x in 0..8 {
            assert!(near(render.at(under(4, x as f32)), fg), "solid fg at {x}");
        }
        // At rest, selected: dotted, in fg.
        let rest = wired.render("link-rest-selected");
        assert!(near(rest.at(under(4, 0.0)), fg));
        assert!(near(rest.at(under(4, 1.0)), T.selection_bg));
    }

    #[test]
    fn a_search_match_on_a_link_wins_over_hover_and_the_ring_still_shows() {
        let mut wired = window();
        wired.scene.send_message(Message::FindIn(TOP.to_owned()));
        wired.scene.send_message(Message::FindTyped("mmmm".to_owned()));
        let render = render_at(&wired, "link-hover-current-match", centre(4, 0));
        let top = cell(3, 0);
        assert!(near(render.at(p(top.x + 3.5, top.y + 3.5)), T.search_current), "current fill");
        assert!(render.contains(cell(4, 0), T.pop_ink), "pop-ink text");
        assert!(!render.contains(cell(4, 0), T.accent));
        assert!(near(render.at(p(top.x + 4.0, top.y + 0.5)), T.fg), "the ring");
        // The rest of the link, the neighbour, is not a match.
        assert!(!render.contains(cell(8, 0), T.pop_ink));
    }

    #[test]
    fn a_link_that_the_program_underlined_is_solid_at_rest() {
        let feed = format!("\x1b[4m{}mm{}", open(A), CLOSE);
        let wired = window_with(feed.as_bytes());
        let render = wired.render("link-underlined");
        let fg = chicxulub::terminal::Palette::default().foreground;
        assert!(near(render.at(under(0, 0.0)), fg));
        assert!(near(render.at(under(0, 1.0)), fg), "solid, not dotted");
    }
}

// ---------------------------------------------------------------------------
// The PanelIcon's popup
// ---------------------------------------------------------------------------

mod popup {
    use super::*;
    use chicxulub::actions::Action;

    const T: theme::Theme = theme::Theme::dark();


    /// The popup on its own window, 880 x 520.
    fn draw(scene: &Scene, name: &str) -> snapshot::Render {
        let window = scene.app().popup_window().expect("the popup is open");
        let element = iced::widget::container(scene.app().view_window(window))
            .width(chicxulub::popup::WIDTH)
            .height(chicxulub::popup::HEIGHT);
        snapshot::render_element(element.into(), name)
    }

    fn has(scene: &Scene, text: &str) -> bool {
        let window = scene.app().popup_window().expect("the popup is open");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(chicxulub::popup::WIDTH, chicxulub::popup::HEIGHT),
            scene.app().view_window(window),
        );
        ui.find(text).is_ok()
    }

    fn scene() -> Scene {
        let mut scene = Scene::new()
            .resized(WINDOW)
            .sessions(&[("session:snap", "snap"), ("session:other", "other")], "session:snap")
            .view(stacked("block:top"))
            .block("block:top", Grid::sized(20, 5).background(DARK).feed("top pane"))
            .block("block:bottom", Grid::sized(20, 5).background(DARK).feed("bottom pane"));
        scene.send(backend::Event::Status(backend::Status::Online));
        scene
    }

    #[test]
    fn the_inbox_lists_what_needs_you_beside_a_live_preview() {
        let mut scene = scene();
        scene.send(backend::Event::Info {
            block_id: "block:bottom".to_owned(),
            info: std::sync::Arc::new(reporting("blocked", serde_json::json!({"kind": "question"}))),
        });
        scene.send_message(Message::Perform(Action::ShowInbox));
        let render = draw(&scene, "popup-inbox");
        assert!(has(&scene, "Inbox") && has(&scene, "Sessions"), "the two tabs");
        assert!(has(&scene, "Needs you"));
        assert!(has(&scene, "Working panes are listed under Sessions."));
        // The list on `bg`, the preview pane on `term-bg`, the selected row
        // `raised`.
        assert!(render.contains(Rectangle { x: 20.0, y: 200.0, width: 200.0, height: 100.0 }, T.bg));
        assert!(render.contains(Rectangle { x: 20.0, y: 60.0, width: 200.0, height: 60.0 }, T.raised));
        // The block's own background fills the preview's grid.
        assert!(render.contains(Rectangle { x: 400.0, y: 120.0, width: 200.0, height: 40.0 }, DARK));
    }

    #[test]
    fn an_empty_inbox_says_nothing_needs_you() {
        let mut scene = scene();
        scene.send_message(Message::Perform(Action::ShowInbox));
        let _ = draw(&scene, "popup-inbox-empty");
        assert!(has(&scene, chicxulub::notices::EMPTY));
        assert!(has(&scene, "Nothing to preview."));
    }

    #[test]
    fn sessions_list_each_session_and_new_session_last() {
        let mut scene = scene();
        scene.send_message(Message::Perform(Action::ShowSessions));
        let _ = draw(&scene, "popup-sessions");
        assert!(has(&scene, "shown"));
        assert!(has(&scene, "New session"));
    }
}

/// A minimized floating layer is not drawn and waits on the shelf under the
/// panes, which takes its 26px and a `pane-gap` from the bottom of the pane
/// area: the panes end that much higher, and the entry's `line` border is in
/// the room they gave up.
#[test]
fn a_minimized_layer_waits_on_the_shelf_under_the_panes() {
    let mut view = captured();
    view.windows[0].zoomed_block_id = None;
    view.windows[0].tiled_zoomed_block_id = None;
    let floating = frame_of(&view, FLOATING);
    view.windows[0].layers[1].state = Some(chicxulub::session::LayerState::Minimized);

    let render = painted(view.clone(), &[(LEFT, RED), (RIGHT_TOP, GREEN), (RIGHT_BOTTOM, BLUE)])
        .render("minimized-shelf");

    let canvas = snapshot::canvas_bounds(WINDOW);
    let bottom = canvas.y + canvas.height;
    let shelf_top = bottom - chicxulub::shelf::HEIGHT;

    // Nothing of the floating layer is left where it was.
    let (found, _) = render.dominant(middle(floating));
    assert!(!snapshot::near(found, YELLOW, 8), "the minimized layer is not drawn{}", render.sketch());

    // The left pane still fills its share, and stops short of the shelf.
    let left = frame_of(&view, LEFT);
    let mid = left.x + left.width / 2.0;
    assert_filled(&render, Rectangle { x: mid - 20.0, y: left.y + 80.0, width: 40.0, height: 40.0 }, RED, "the left pane");
    let freed = Rectangle { x: mid - 20.0, y: bottom - chicxulub::shelf::TAKES + 2.0, width: 40.0, height: 4.0 };
    let (found, _) = render.dominant(freed);
    assert!(!snapshot::near(found, RED, 8), "the panes gave the shelf its room{}", render.sketch());

    // The entry's top border, a little in from its rounded corner.
    let edge = render.at(Point::new(canvas.x + 40.0, shelf_top + 0.25));
    assert_eq!(edge, tokens().line, "the entry's border{}", render.sketch());
}

// ---------------------------------------------------------------------------
// What this client can't draw
// ---------------------------------------------------------------------------

/// A picture's cells hold a character no font has. One flat panel stands where
/// the picture would be, and the text round it is untouched.
#[test]
fn a_picture_is_one_panel_not_a_field_of_missing_glyphs() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let row = "\u{10EEEE}\u{305}\u{305}".repeat(40);
    let feed = format!("\x1b[?25l\x1b[2;3H{row}\x1b[3;3H{row}\x1b[4;3H{row}\x1b[5;3H{row}\x1b[7;3Hafter");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::filling(bounds).background(DARK).foreground(INK).feed(feed))
        .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
    let render = scene.render("picture-placeholder");

    let tokens = theme::Theme::dark();
    let cells = |col: usize, row: usize, cols: usize, rows: usize| {
        let first = cell_bounds(bounds, col, row);
        let last = cell_bounds(bounds, col + cols - 1, row + rows - 1);
        first.union(&last)
    };
    // The first and last rows have no words in them.
    assert_filled(&render, inset(cells(2, 1, 40, 1), 1.0), tokens.raised, "the picture's first row");
    assert_filled(&render, inset(cells(2, 4, 40, 1), 1.0), tokens.raised, "the picture's last row");
    // The words are in the middle, and only there.
    let words = cells(2, 2, 40, 2);
    assert!(render.ink(words, tokens.raised) > 0.01, "it says what is missing");
    assert_filled(&render, inset(cells(44, 1, 10, 4), 1.0), DARK, "the cells beside it");
    assert!(render.contains(cells(2, 6, 5, 1), INK), "the text after it");
}

/// A block of a kind this client doesn't know keeps its pane, and the pane
/// says so. So does one whose plugin is down.
#[test]
fn a_pane_that_cannot_draw_its_block_says_so() {
    let mut view = stacked("block:top");
    let blocks = &mut view.windows[0].layers[0].blocks;
    blocks[0].creator_name = Some("com.example".to_owned());
    blocks[0].label = "Weather".to_owned();
    blocks[0].ui = vec!["hologram".to_owned()];
    blocks[1].label = "Note".to_owned();
    blocks[1].availability = serde_json::from_value(serde_json::json!({
        "state": "unavailable", "reason": "creator_missing", "message": "the plugin was removed",
    }))
    .expect("an availability");
    let render = Scene::new().resized(WINDOW).view(view.clone()).render("cannot-draw");

    let tokens = theme::Theme::dark();
    for block_id in ["block:top", "block:bottom"] {
        let bounds = bounds_of(&view, block_id);
        let ground = render.at(Point::new(bounds.x + 4.0, bounds.y + 4.0));
        let ink = render.ink_bounds(bounds, ground).expect("a line of text");
        assert!(render.contains(ink, tokens.fg), "{block_id}: the line");
        // In the middle of the pane, whatever its size.
        assert!((ink.center_x() - bounds.center_x()).abs() < 12.0, "{block_id}: {ink:?}");
        assert!((ink.center_y() - bounds.center_y()).abs() < 12.0, "{block_id}: {ink:?}");
    }
}

const PICTURE: [Rgb; 4] = [[200, 30, 30], [30, 200, 30], [30, 30, 200], [200, 200, 30]];

/// The commands that send a picture 64 pixels square, of four squares of
/// colour: `PICTURE`, read across.
fn quarters(keys: &str) -> String {
    use base64::Engine as _;
    let pixels: Vec<u8> = (0..64 * 64)
        .flat_map(|at| {
            let [red, green, blue] = PICTURE[at % 64 / 32 + 2 * (at / 64 / 32)];
            [red, green, blue]
        })
        .collect();
    let data = base64::engine::general_purpose::STANDARD.encode(pixels);
    format!("\x1b_G{keys},f=24,s=64,v=64;{data}\x1b\\")
}

/// The squares of colour of a picture drawn over these cells.
fn assert_quarters(render: &snapshot::Render, picture: Rectangle, what: &str) {
    let (width, height) = (picture.width / 2.0, picture.height / 2.0);
    for (index, rgb) in PICTURE.into_iter().enumerate() {
        let square = Rectangle {
            x: picture.x + width * (index % 2) as f32,
            y: picture.y + height * (index / 2) as f32,
            width,
            height,
        };
        assert_filled(render, inset(square, 2.0), rgb, &format!("{what}: square {index}"));
    }
}

/// Both ways a program shows a picture: at the cursor, over whatever text is
/// there, and behind placeholder characters it prints.
#[test]
fn pictures_are_drawn_over_the_cells_they_were_given() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let mut feed = String::from("\x1b[?25l");
    feed.push_str(&"#".repeat(20));
    feed.push_str("\x1b[1;3H");
    feed.push_str(&quarters("a=T,i=1,c=8,r=4"));
    feed.push_str(&quarters("a=T,U=1,i=2,c=8,r=4"));
    for row in 0..4 {
        let mark = |index| rio_vt::ansi::kitty_virtual::index_to_diacritic(index).unwrap();
        let cells: String =
            (0..8).map(|col| format!("\u{10EEEE}{}{}", mark(row), mark(col))).collect();
        feed.push_str(&format!("\x1b[{};31H\x1b[38;5;2m{cells}\x1b[39m|", row + 2));
    }
    // Under the text, which is written over it afterwards.
    feed.push_str("\x1b[2;51H");
    feed.push_str(&quarters("a=T,i=3,c=8,r=4,z=-1"));
    feed.push_str("\x1b[2;51HWWWW");
    let scene = Scene::new()
        .resized(WINDOW)
        .view(view.clone())
        .block("block:top", Grid::filling(bounds).background(DARK).foreground(INK).feed(feed))
        .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK));
    let render = scene.render("pictures");

    let cells = |col: usize, row: usize, cols: usize, rows: usize| {
        cell_bounds(bounds, col, row).union(&cell_bounds(bounds, col + cols - 1, row + rows - 1))
    };
    assert_quarters(&render, cells(2, 0, 8, 4), "at the cursor, over the text");
    assert!(render.contains(cells(0, 0, 2, 1), INK), "the text beside it");
    assert_quarters(&render, cells(30, 1, 8, 4), "behind placeholders");
    assert!(render.contains(cells(38, 1, 1, 4), INK), "what follows the placeholders");
    let under = cells(50, 1, 8, 4);
    assert!(render.contains(cells(50, 1, 4, 1), INK), "text over a picture sent under it");
    assert!(render.contains(under, PICTURE[0]), "and the picture round it");
    assert_filled(&render, inset(cells(50, 3, 4, 2), 2.0), PICTURE[2], "and below it");
}

/// A picture bigger than its pane, or scrolled part of the way out of it,
/// stops at the pane's edge.
#[test]
fn a_picture_stops_at_its_panes_edge() {
    let view = stacked("block:top");
    let bounds = bounds_of(&view, "block:top");
    let rows = Grid::filling(bounds).rows;
    let huge = quarters("a=T,i=1,c=300,r=200,C=1");
    let small = quarters("a=T,i=1,c=8,r=4");
    let scene = |feed: String| {
        Scene::new()
            .resized(WINDOW)
            .view(view.clone())
            .block("block:top", Grid::filling(bounds).background(DARK).foreground(INK).feed(feed))
            .block("block:bottom", Grid::filling(bounds_of(&view, "block:bottom")).background(DARK))
    };

    let render = scene(format!("\x1b[?25l{huge}")).render("picture-huge");
    let below = bounds_of(&view, "block:bottom");
    assert_filled(&render, inset(bounds, 2.0), PICTURE[0], "the pane, all of it one square");
    assert_filled(&render, inset(below, 2.0), DARK, "the pane below");
    let whole = render.colors(Rectangle::with_size(WINDOW));
    let (_, drawn) = whole.iter().find(|(rgb, _)| *rgb == PICTURE[0]).expect("the picture");
    let inside = render.colors(bounds).iter().find(|(rgb, _)| *rgb == PICTURE[0]).expect("the picture").1;
    assert!(*drawn <= inside + inside / 50, "{drawn} pixels of it, {inside} in its pane");

    // Two of its four rows have gone off the top, and half of a row more is
    // back with a scroll that isn't a whole number of rows.
    let mut scene = scene(format!("\x1b[?25l{small}{}", "\r\n".repeat(rows - 2)));
    let render = scene.render("picture-scrolled");
    let left = cell_bounds(bounds, 0, 0).union(&cell_bounds(bounds, 7, 0));
    assert_filled(&render, inset(Rectangle { width: left.width / 2.0, ..left }, 2.0), PICTURE[2], "the third row");
    scene.send_message(Message::Wheel {
        block_id: "block:top".to_owned(),
        delta: iced::mouse::ScrollDelta::Pixels { x: 0.0, y: 24.0 },
        cell: (0, 0),
        shift: false,
    });
    let render = scene.render("picture-scrolled-part");
    let strip = |y: f32, height: f32| Rectangle { x: bounds.x, y: bounds.y + y, width: 32.0, height };
    assert_filled(&render, inset(strip(0.0, 24.0), 2.0), PICTURE[0], "what came back");
    assert_filled(&render, inset(strip(24.0, 32.0), 2.0), PICTURE[2], "and the rest, moved down");
}

/// Things dragged onto a pane, from the desktop or out of another pane.
mod carrying {
    use super::*;
    use chicxulub::backend::{self, Command};
    use chicxulub::carry::Thing;
    use chicxulub::desktop_drag;
    use chicxulub::paths::Item;
    use chicxulub::proto::MouseAction;
    use chicxulub::ui::Message;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Named};
    use iced::mouse::Interaction;
    use snapshot::{Hand, Pointer, Wired};

    const TOP: &str = "block:top";
    const BOTTOM: &str = "block:bottom";

    /// A browser over a pane that takes files, on another machine if asked.
    fn window(bottom_host: &str) -> Wired {
        let mut view = stacked(TOP);
        for block in &mut view.windows[0].layers[0].blocks {
            if block.block_id == TOP {
                block.drag = true;
                block.host_id = Some("here".to_owned());
            } else {
                block.drop = vec!["file".to_owned()];
                block.host_id = Some(bottom_host.to_owned());
            }
        }
        let grid = |id| Grid::filling(bounds_of(&view, id)).background(DARK);
        let scene = Scene::new()
            .sessions(&[("session:snap", "snap")], "session:snap")
            .resized(WINDOW)
            .view(view.clone())
            .block(TOP, grid(TOP).feed(b"\x1b[?1000h\x1b[?1006ha row".to_vec()))
            .block(BOTTOM, grid(BOTTOM));
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        let _ = wired.drain();
        wired
    }

    fn at(block: &str, col: usize, row: usize) -> Point {
        let cell = cell_bounds(bounds_of(&stacked(TOP), block), col, row);
        Point::new(cell.x + 2.0, cell.y + 2.0)
    }

    fn thing(kind: &str) -> Thing {
        serde_json::from_value(serde_json::json!({"kind": kind, "name": "a.txt", "path": "/a.txt"})).unwrap()
    }

    /// One thing done with the pointer, with the app told of what came of it
    /// before the next, as it is.
    fn with<T>(wired: &mut Wired, hand: &mut Hand, act: impl FnOnce(&mut Pointer<'_>) -> T) -> T {
        let mut pointer = Pointer::resume(&wired.scene, std::mem::take(hand));
        let value = act(&mut pointer);
        let (paused, messages) = pointer.pause();
        *hand = paused;
        for message in messages {
            wired.scene.send_message(message);
        }
        value
    }

    /// Presses on the browser's first row and pulls.
    fn pull(wired: &mut Wired) -> Hand {
        let mut hand = Hand::default();
        with(wired, &mut hand, |pointer| pointer.move_to(at(TOP, 3, 0)));
        with(wired, &mut hand, |pointer| pointer.press());
        assert!(mouse(&wired.drain()).is_empty(), "the press is held back");
        with(wired, &mut hand, |pointer| pointer.move_to(at(TOP, 5, 0)));
        assert!(wired.drain().contains(&Command::Lift { block_id: TOP.to_owned(), at: (3, 0) }));
        hand
    }

    fn lifted(wired: &mut Wired, things: Vec<Thing>) {
        wired.scene.send(backend::Event::Lifted { block_id: TOP.to_owned(), things });
    }

    /// The mouse events a program was sent.
    fn mouse(sent: &[Command]) -> Vec<MouseAction> {
        sent.iter()
            .filter_map(|command| match command {
                Command::Mouse { mouse, .. } => Some(mouse.action),
                _ => None,
            })
            .collect()
    }

    fn drops(sent: Vec<Command>) -> Vec<Command> {
        sent.into_iter().filter(|command| matches!(command, Command::Drop { .. })).collect()
    }

    #[test]
    fn a_file_pulled_out_of_a_pane_lands_on_another() {
        let mut wired = window("elsewhere");
        let mut hand = pull(&mut wired);
        lifted(&mut wired, vec![thing("file")]);
        let over = with(&mut wired, &mut hand, |pointer| pointer.move_to(at(TOP, 6, 2)));
        assert_ne!(over, Interaction::Copy);
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        let shape = with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        assert_eq!(shape, Interaction::Copy, "it can be let go of here");
        let render = wired.render("carried-over");
        let accent = theme::Theme::dark().accent;
        let edge = |block: &str| {
            let pane = snapshot::pane_bounds(&pane_of(&stacked(TOP), block), WINDOW);
            render.contains(Rectangle { width: 2.0, ..pane }, accent)
        };
        assert!(edge(BOTTOM) && !edge(TOP), "only the pane it would land on is marked");

        with(&mut wired, &mut hand, |pointer| pointer.release());
        let sent = wired.drain();
        assert!(mouse(&sent).is_empty(), "the program it came from sees no click: {sent:?}");
        assert!(sent.contains(&Command::FocusBlock(BOTTOM.to_owned())));
        let landed = Command::Drop {
            block_id: BOTTOM.to_owned(),
            host: Some("elsewhere".to_owned()),
            at: (4, 2),
            things: vec![thing("file")],
            from: Some("here".to_owned()),
        };
        assert_eq!(drops(sent), [landed]);
    }

    #[test]
    fn what_a_pane_does_not_take_does_not_land_and_escape_calls_it_off() {
        let mut wired = window("here");
        let mut hand = pull(&mut wired);
        lifted(&mut wired, vec![thing("directory")]);
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        let shape = with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        assert_eq!(shape, Interaction::NoDrop);
        with(&mut wired, &mut hand, |pointer| pointer.release());
        assert_eq!(drops(wired.drain()), []);

        let mut hand = pull(&mut wired);
        lifted(&mut wired, vec![thing("file")]);
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        wired.press_named(Code::Escape, Named::Escape, Modifiers::empty());
        with(&mut wired, &mut hand, |pointer| pointer.release());
        let sent = wired.drain();
        assert!(!sent.iter().any(|command| matches!(command, Command::Key { .. })), "{sent:?}");
        assert_eq!(drops(sent), []);
    }

    /// Let go before the pane has said what is there: it lands once it does.
    #[test]
    fn a_quick_drag_waits_for_its_answer() {
        let mut wired = window("here");
        let mut hand = pull(&mut wired);
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(BOTTOM, 4, 2)));
        with(&mut wired, &mut hand, |pointer| pointer.release());
        assert_eq!(drops(wired.drain()), []);
        lifted(&mut wired, vec![thing("file")]);
        assert_eq!(drops(wired.drain()).len(), 1);
    }

    #[test]
    fn a_press_that_drags_nothing_is_the_programs_after_all() {
        let mut wired = window("here");
        let mut hand = Hand::default();
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(TOP, 3, 0)));
        with(&mut wired, &mut hand, |pointer| pointer.press());
        with(&mut wired, &mut hand, |pointer| pointer.release());
        assert_eq!(mouse(&wired.drain()), [MouseAction::Press, MouseAction::Release], "a click");

        let mut hand = pull(&mut wired);
        lifted(&mut wired, Vec::new());
        with(&mut wired, &mut hand, |pointer| pointer.move_to(at(TOP, 7, 1)));
        with(&mut wired, &mut hand, |pointer| pointer.release());
        let sent = mouse(&wired.drain());
        assert_eq!(sent, [MouseAction::Press, MouseAction::Motion, MouseAction::Release]);
    }

    /// Holds a finger on the browser's first row and slides it.
    fn pick_up(wired: &mut Wired) -> Hand {
        let mut hand = Hand::default();
        with(wired, &mut hand, |pointer| pointer.hold(1, at(TOP, 3, 0)));
        with(wired, &mut hand, |pointer| pointer.slide(1, at(TOP, 6, 0)));
        assert!(wired.drain().contains(&Command::Lift { block_id: TOP.to_owned(), at: (3, 0) }));
        hand
    }

    #[test]
    fn a_held_finger_carries_a_file_to_another_pane() {
        let mut wired = window("here");
        let mut hand = pick_up(&mut wired);
        lifted(&mut wired, vec![thing("file")]);
        with(&mut wired, &mut hand, |pointer| pointer.slide(1, at(BOTTOM, 4, 2)));
        wired.render("carried-by-touch");
        with(&mut wired, &mut hand, |pointer| pointer.lift(1, at(BOTTOM, 4, 2)));
        assert!(wired.scene.app().menu().is_none(), "a drop is not a hold let go");
        let sent = wired.drain();
        assert!(mouse(&sent).is_empty(), "{sent:?}");
        let sent = drops(sent);
        assert!(matches!(&sent[..], [Command::Drop { block_id, at: (4, 2), .. }] if block_id == BOTTOM), "{sent:?}");
    }

    #[test]
    fn a_second_finger_calls_a_carried_file_off() {
        let mut wired = window("here");
        let mut hand = pick_up(&mut wired);
        lifted(&mut wired, vec![thing("file")]);
        with(&mut wired, &mut hand, |pointer| pointer.slide(1, at(BOTTOM, 4, 2)));
        with(&mut wired, &mut hand, |pointer| pointer.touch(2, at(BOTTOM, 9, 3)));
        with(&mut wired, &mut hand, |pointer| pointer.lift(1, at(BOTTOM, 4, 2)));
        assert_eq!(drops(wired.drain()), []);
    }

    #[test]
    fn a_held_slide_over_nothing_to_carry_selects_as_anywhere_else() {
        let mut wired = window("here");
        let mut hand = pick_up(&mut wired);
        lifted(&mut wired, Vec::new());
        let mut pointer = Pointer::resume(&wired.scene, std::mem::take(&mut hand));
        pointer.slide(1, at(TOP, 8, 0));
        pointer.lift(1, at(TOP, 8, 0));
        let messages = pointer.take();
        drop(pointer);
        let has = |what: fn(&Message) -> bool| messages.iter().any(what);
        assert!(has(|message| matches!(message, Message::Select { .. })), "{messages:?}");
        assert!(has(|message| matches!(message, Message::Menu(_))), "{messages:?}");
        assert!(!has(|message| matches!(message, Message::LiftDropped)), "{messages:?}");
    }

    #[test]
    fn files_from_the_desktop_land_where_they_are_let_go_of() {
        let mut wired = window("here");
        let item = Item { path: "/no/such/a.txt".into(), directory: false };
        let dropped = |at, items| Message::DesktopDrag(desktop_drag::Event::Dropped { at, items });
        wired.scene.send_message(dropped(at(BOTTOM, 1, 1), vec![item.clone()]));
        let sent = drops(wired.drain());
        assert!(
            matches!(&sent[..], [Command::Drop { block_id, from: None, at: (1, 1), .. }] if block_id == BOTTOM),
            "{sent:?}"
        );
        wired.scene.send_message(dropped(at(TOP, 1, 1), vec![item]));
        assert_eq!(drops(wired.drain()), [], "a pane that takes no files");

        wired.scene.send_message(dropped(at(BOTTOM, 1, 1), Vec::new()));
        let (_, _, told) = wired.scene.act("nothing-dropped", |ui| ui.find("Nothing was dropped").is_ok());
        assert!(told);
    }
}

/// Fingers: what a tap, a slide, a hold and a hold and slide each do.
mod touch {
    use super::*;
    use chicxulub::backend::Command;
    use chicxulub::grid::SelectOp;
    use chicxulub::menu::{self, Target};
    use chicxulub::proto::MouseAction;
    use chicxulub::session::{Direction, Side};
    use iced::mouse::ScrollDelta;
    use snapshot::{Pointer, Wired};

    const T: theme::Theme = theme::Theme::dark();
    const BLOCKS: [&str; 3] = ["block:left", "block:top", "block:bottom"];

    /// Left, and right split top over bottom, in the first of three tabs.
    fn view() -> SessionView {
        let other = |id: &str| {
            format!(
                r#"{{"window_id":"window:{id}","label":"{id}","focused_block_id":"block:{id}","layers":[
                    {{"layer_id":"layer:{id}","kind":"tiled","bounds":[0,0,1,1],
                      "layout":{{"rect":[0,0,1,1],"block_id":"block:{id}"}},"blocks":[{{"block_id":"block:{id}"}}]}}]}}"#
            )
        };
        serde_json::from_str(&format!(
            r#"{{"revision":3,"session_id":"session:touch","label":"touch","active_window_id":"window:one",
             "windows":[{{"window_id":"window:one","label":"one","focused_block_id":"block:left",
               "layers":[
                {{"layer_id":"layer:tiled","kind":"tiled","bounds":[0,0,1,1],
                 "layout":{{"rect":[0,0,1,1],"split":{{"split_id":"split:1","direction":"horizontal","ratio":0.5,
                   "before":{{"rect":[0,0,0.5,1],"block_id":"block:left"}},
                   "after":{{"rect":[0.5,0,0.5,1],"split":{{"split_id":"split:2","direction":"vertical","ratio":0.5,
                     "before":{{"rect":[0.5,0,0.5,0.5],"block_id":"block:top"}},
                     "after":{{"rect":[0.5,0.5,0.5,0.5],"block_id":"block:bottom"}}}}}}}}}},
                 "blocks":[{{"block_id":"block:left","creator_name":"com.superlogical.terminal"}},{{"block_id":"block:top","creator_name":"com.superlogical.terminal"}},{{"block_id":"block:bottom","creator_name":"com.superlogical.terminal"}}]}}]}},
               {},{}]}}"#,
            other("two"),
            other("three"),
        ))
        .expect("a view to touch")
    }

    /// `left` runs `feed`; the others hold plain text.
    fn wired(feed: &str) -> Wired {
        wired_in(Scene::new(), feed)
    }

    fn wired_in(scene: Scene, feed: &str) -> Wired {
        let view = view();
        let mut scene = scene
            .sessions(&[("session:touch", "touch")], "session:touch")
            .resized(WINDOW)
            .view(view.clone());
        for id in BLOCKS {
            let text = if id == "block:left" { feed.to_owned() } else { "plain\r\n".repeat(12) };
            scene = scene.block(id, Grid::filling(bounds_of(&view, id)).background(DARK).feed(text));
        }
        let mut wired = Wired::new(scene);
        wired.scene.send(backend::Event::Status(backend::Status::Online));
        let _ = wired.drain();
        wired
    }

    fn pane(id: &str) -> Rectangle {
        snapshot::pane_bounds(&pane_of(&view(), id), WINDOW)
    }

    fn header(id: &str) -> Point {
        let at = pane(id);
        Point::new(at.x + 40.0, at.y + 2.0 + theme::metrics::PANE_HEADER_HEIGHT / 2.0)
    }

    fn body(id: &str) -> Point {
        bounds_of(&view(), id).center()
    }

    fn by(at: Point, x: f32, y: f32) -> Point {
        Point::new(at.x + x, at.y + y)
    }

    /// The middle of the tab with this name.
    fn tab(wired: &Wired, test: &str, name: &str) -> Point {
        let (_, _, label) = wired.scene.act(&format!("{test}-find-{name}"), |ui| {
            ui.find(name).unwrap_or_else(|_| panic!("no tab {name}")).visible_bounds().expect("on screen")
        });
        label.center()
    }

    /// What the fingers did: what the widgets said, and what was sent on.
    fn drive(wired: &mut Wired, act: impl FnOnce(&mut Pointer<'_>)) -> (Vec<Message>, Vec<Command>) {
        let messages = {
            let mut pointer = Pointer::new(&wired.scene);
            act(&mut pointer);
            pointer.take()
        };
        for message in messages.clone() {
            wired.scene.send_message(message);
        }
        (messages, wired.drain())
    }

    fn opened(messages: &[Message]) -> Vec<Target> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::Menu(menu::Msg::Open { target, .. }) => Some(target.clone()),
                _ => None,
            })
            .collect()
    }

    fn scrolled(messages: &[Message]) -> Vec<f32> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::Wheel { block_id, delta: ScrollDelta::Pixels { y, .. }, .. } if block_id == "block:left" => {
                    Some(*y)
                }
                _ => None,
            })
            .collect()
    }

    fn selects(messages: &[Message]) -> Vec<SelectOp> {
        messages
            .iter()
            .filter_map(|message| match message {
                Message::Select { op, .. } => Some(*op),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_slide_on_a_terminal_scrolls_it_and_selects_nothing() {
        let mut wired = wired(&"line\r\n".repeat(200));
        let at = body("block:left");
        let (messages, sent) = drive(&mut wired, |finger| {
            finger.touch(1, at);
            finger.slide(1, by(at, 0.0, 10.0));
            finger.slide(1, by(at, 0.0, 40.0));
            finger.slide(1, by(at, 3.0, 25.0));
            finger.lift(1, by(at, 3.0, 25.0));
        });
        assert_eq!(scrolled(&messages), [30.0, -15.0], "with the finger, once it is a slide");
        assert!(selects(&messages).is_empty() && opened(&messages).is_empty(), "{messages:?}");
        assert!(sent.is_empty(), "the scrollback is this client's own: {sent:?}");
    }

    #[test]
    fn a_flick_goes_on_scrolling_and_a_touch_stops_it() {
        let wired = wired(&"line\r\n".repeat(200));
        let at = body("block:left");
        let wait = || std::thread::sleep(std::time::Duration::from_millis(16));
        let flick = |finger: &mut Pointer<'_>| {
            finger.touch(1, at);
            for step in 1..6 {
                wait();
                finger.slide(1, by(at, 0.0, 20.0 * step as f32));
            }
            finger.lift(1, by(at, 0.0, 100.0));
            finger.take();
            wait();
            finger.frame();
        };
        let mut finger = Pointer::new(&wired.scene);
        flick(&mut finger);
        let on = scrolled(&finger.take());
        assert!(on.len() == 1 && on[0] > 0.0, "{on:?}");
        finger.touch(1, at);
        finger.take();
        wait();
        finger.frame();
        assert!(scrolled(&finger.take()).is_empty(), "stopped");
    }

    #[test]
    fn a_program_with_the_wheel_gets_notches_and_nothing_after_the_finger_lifts() {
        let mut wired = wired("\x1b[?1049h\x1b[?1000h\x1b[?1006hfull screen");
        let at = body("block:left");
        let (messages, sent) = drive(&mut wired, |finger| {
            finger.touch(1, at);
            for step in 1..=6 {
                std::thread::sleep(std::time::Duration::from_millis(5));
                finger.slide(1, by(at, 0.0, -20.0 * step as f32));
            }
            finger.lift(1, by(at, 0.0, -120.0));
            std::thread::sleep(std::time::Duration::from_millis(16));
            finger.frame();
        });
        assert_eq!(scrolled(&messages).len(), 5, "none from a flick");
        let wheels = sent.iter().filter(|command| matches!(command, Command::Wheel { .. })).count();
        assert_eq!((wheels, sent.len()), (2, 2), "100px is two notches of 48, and no press: {sent:?}");
    }

    #[test]
    fn a_tap_is_a_click_for_focus_and_for_a_program_with_the_mouse() {
        let mut calm = wired("text");
        let (_, sent) = drive(&mut calm, |finger| finger.tap(body("block:top")));
        assert_eq!(sent, [Command::FocusBlock("block:top".into())]);

        let mut program = wired("\x1b[?1000h\x1b[?1006hbuttons");
        let (_, sent) = drive(&mut program, |finger| finger.tap(body("block:left")));
        let actions: Vec<MouseAction> = sent
            .iter()
            .filter_map(|command| match command {
                Command::Mouse { mouse, .. } => Some(mouse.action),
                _ => None,
            })
            .collect();
        assert_eq!(actions, [MouseAction::Press, MouseAction::Release], "{sent:?}");
    }

    #[test]
    fn a_held_terminal_shows_a_ring_and_opens_its_menu_only_when_let_go() {
        let mut wired = wired("text");
        let at = body("block:left");
        let (messages, _) = drive(&mut wired, |finger| {
            finger.hold(1, at);
            assert!(opened(&finger.messages).is_empty(), "not while it is down");
            finger.lift(1, at);
        });
        assert_eq!(opened(&messages), [Target::Pane("block:left".into())]);
        assert!(selects(&messages).is_empty());

        wired.scene.send_message(Message::Menu(menu::Msg::Close));
        let ring = |hold: bool| {
            let (render, ..) = wired.scene.act(if hold { "touch-ring-held" } else { "touch-ring-down" }, |ui| {
                ui.point_at(at);
                let _ = ui.simulate([snapshot::finger_down(1, at)]);
                if hold {
                    std::thread::sleep(chicxulub::touch::HOLD);
                }
                let _ = ui.simulate([snapshot::frame()]);
            });
            render.at(by(at, 0.0, -42.5))
        };
        assert_eq!(ring(true), T.fg);
        assert_ne!(ring(false), T.fg);
    }

    #[test]
    fn a_hold_and_slide_on_a_terminal_selects_then_offers_the_menu() {
        let mut wired = wired(&"some words here\r\n".repeat(10));
        let grid = bounds_of(&view(), "block:left");
        let at = by(grid.position(), 4.0, 8.0);
        let (messages, _) = drive(&mut wired, |finger| {
            finger.hold(1, at);
            finger.slide(1, by(at, 60.0, 16.0));
            assert!(opened(&finger.messages).is_empty(), "no menu while it slides");
            finger.lift(1, by(at, 60.0, 16.0));
        });
        let ops = selects(&messages);
        assert!(matches!(ops[0], SelectOp::Start { col: 0, row: 0, .. }), "{ops:?}");
        assert!(matches!(ops[1], SelectOp::Drag { row: 1, .. }), "{ops:?}");
        assert_eq!(ops.last(), Some(&SelectOp::End));
        assert_eq!(opened(&messages), [Target::Pane("block:left".into())]);
        assert!(scrolled(&messages).is_empty());
        let first = wired.scene.app().menu().expect("open").rows[0].clone();
        assert!(matches!(first, menu::Row::Item(item) if item.label == "Copy"));
    }

    #[test]
    fn a_header_moves_its_pane_only_after_a_hold() {
        let mut wired = wired("text");
        let to = by(body("block:bottom"), 0.0, 60.0);
        let (messages, sent) = drive(&mut wired, |finger| {
            finger.touch(1, header("block:left"));
            finger.slide(1, to);
            finger.lift(1, to);
        });
        assert!(opened(&messages).is_empty());
        assert!(!sent.iter().any(|command| matches!(command, Command::MovePane { .. })), "a swipe: {sent:?}");

        let (messages, sent) = drive(&mut wired, |finger| {
            finger.hold(1, header("block:left"));
            finger.slide(1, to);
            finger.slide(1, by(to, 0.0, 4.0));
            finger.lift(1, by(to, 0.0, 4.0));
        });
        assert!(opened(&messages).is_empty(), "a pane that moved has no menu to open");
        assert!(
            sent.contains(&Command::MovePane {
                block_id: "block:left".into(),
                anchor: "block:bottom".into(),
                direction: Direction::Vertical,
                side: Side::After,
            }),
            "{sent:?}"
        );
    }

    #[test]
    fn a_second_finger_calls_a_move_off() {
        let mut wired = wired("text");
        let to = by(body("block:bottom"), 0.0, 60.0);
        let (messages, sent) = drive(&mut wired, |finger| {
            finger.hold(1, header("block:left"));
            finger.slide(1, to);
            finger.touch(2, body("block:top"));
            finger.lift(1, to);
            finger.lift(2, body("block:top"));
        });
        assert!(!sent.iter().any(|command| matches!(command, Command::MovePane { .. })), "{sent:?}");
        let dragging: Vec<bool> = messages
            .iter()
            .filter_map(|message| match message {
                Message::DraggingPane(on) => Some(*on),
                _ => None,
            })
            .collect();
        assert_eq!(dragging, [true, false]);
    }

    #[test]
    fn a_held_header_lifts_and_opens_its_menu_when_let_go() {
        let mut wired = wired("text");
        let at = header("block:top");
        let (messages, _) = drive(&mut wired, |finger| {
            finger.hold(1, at);
            assert!(opened(&finger.messages).is_empty());
            finger.lift(1, at);
        });
        assert_eq!(opened(&messages), [Target::PaneHeader("block:top".into())]);

        wired.scene.send_message(Message::Menu(menu::Msg::Close));
        let (render, ..) = wired.scene.act("touch-header-held", |ui| {
            ui.point_at(at);
            let _ = ui.simulate([snapshot::finger_down(1, at)]);
            std::thread::sleep(chicxulub::touch::HOLD);
            let _ = ui.simulate([snapshot::frame()]);
        });
        let top = pane("block:top");
        let shadow = Rectangle { x: top.x + 20.0, y: top.y + top.height + 1.0, width: 60.0, height: 2.0 };
        assert_filled(&render, shadow, T.pop_shadow_lg.color, "the drag's shadow");
    }

    #[test]
    fn a_finger_near_a_gap_resizes_at_once_and_a_tap_there_does_nothing() {
        let mut wired = wired("text");
        let left = pane("block:left");
        // 6px short of the gap, over the pane's own edge.
        let at = Point::new(left.x + left.width - 6.0, left.y + 200.0);
        let (_, sent) = drive(&mut wired, |finger| {
            finger.touch(1, at);
            finger.slide(1, by(at, -100.0, 0.0));
            finger.lift(1, by(at, -100.0, 0.0));
        });
        assert!(sent.iter().any(|command| matches!(command, Command::ResizePane { .. })), "{sent:?}");
        let (_, sent) = drive(&mut wired, |finger| finger.tap(at));
        assert!(sent.is_empty(), "{sent:?}");
    }

    #[test]
    fn a_held_tab_opens_its_menu_and_is_not_switched_to() {
        // Its row in the sidebar does the same.
        for (test, scene) in [("held-tab", Scene::horizontal()), ("held-row", Scene::new())] {
            let mut wired = wired_in(scene, "text");
            let at = tab(&wired, test, "two");
            let (messages, sent) = drive(&mut wired, |finger| {
                finger.hold(1, at);
                assert!(opened(&finger.messages).is_empty());
                finger.lift(1, at);
            });
            let target = Target::Window { session_id: "session:touch".into(), window_id: "window:two".into() };
            assert_eq!(opened(&messages), [target]);
            assert!(sent.is_empty(), "{sent:?}");
            wired.scene.send_message(Message::Menu(menu::Msg::Close));
            let (messages, _) = drive(&mut wired, |finger| finger.tap(at));
            assert!(messages.iter().any(|message| matches!(message, Message::FocusWindowIn { .. })), "a tap does");
        }
    }

    #[test]
    fn a_tab_is_put_elsewhere_by_a_held_finger_or_by_the_pointer() {
        let mut wired = wired_in(Scene::horizontal(), "text");
        let (from, last) = (tab(&wired, "move-tab", "one"), tab(&wired, "move-tab", "three"));
        let past = by(last, 60.0, 0.0);
        let moved = |sent: &[Command]| -> Vec<Command> {
            sent.iter().filter(|command| matches!(command, Command::MoveWindow { .. })).cloned().collect()
        };
        let to_end = Command::MoveWindow { window_id: "window:one".into(), before: None };

        let (messages, sent) = drive(&mut wired, |finger| {
            finger.hold(1, from);
            finger.slide(1, past);
            finger.lift(1, past);
        });
        assert_eq!(moved(&sent), [to_end.clone()]);
        assert!(opened(&messages).is_empty());

        let (messages, sent) = drive(&mut wired, |finger| {
            finger.touch(1, from);
            finger.slide(1, past);
            finger.lift(1, past);
        });
        assert!(sent.is_empty(), "not without a hold: {sent:?} {messages:?}");

        let (messages, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(from);
            pointer.press();
            pointer.move_to(past);
            pointer.release();
        });
        assert_eq!(moved(&sent), [to_end]);
        assert!(!messages.iter().any(|message| matches!(message, Message::FocusWindowIn { .. })), "not also a click");

        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(last);
            pointer.press();
            pointer.move_to(from);
            pointer.escape();
            pointer.release();
        });
        assert!(moved(&sent).is_empty(), "Escape calls it off");
        let (_, sent) = drive(&mut wired, |pointer| {
            pointer.move_to(last);
            pointer.press();
            pointer.move_to(by(from, -20.0, 0.0));
            pointer.release();
        });
        assert_eq!(
            moved(&sent),
            [Command::MoveWindow { window_id: "window:three".into(), before: Some("window:one".into()) }]
        );
    }

    #[test]
    fn a_dragged_tab_carries_the_drags_shadow_and_a_mark_shows_where_it_lands() {
        let wired = wired_in(Scene::horizontal(), "text");
        let (from, last) = (tab(&wired, "drag-tab", "one"), tab(&wired, "drag-tab", "three"));
        let to = by(last, 60.0, 0.0);
        let (render, ..) = wired.scene.act("touch-tab-dragged", |ui| {
            ui.point_at(from);
            let _ = ui.simulate([snapshot::finger_down(1, from)]);
            std::thread::sleep(chicxulub::touch::HOLD);
            let _ = ui.simulate([snapshot::frame()]);
            ui.point_at(to);
            let _ = ui.simulate([snapshot::finger_moved(1, to)]);
        });
        let under = Rectangle { x: to.x - 10.0, y: 39.0, width: 20.0, height: 2.0 };
        assert_filled(&render, under, T.pop_shadow_lg.color, "the shadow under the tab");
    }

    #[test]
    fn after_a_touch_the_controls_fold_into_two_larger_ones_and_a_pointer_brings_them_back() {
        let mut wired = wired("text");
        let head = header_of(pane("block:left"));
        let bg = tokens().bg;
        let end = head.x + head.width - 4.0;
        let split = Rectangle { x: end - 128.0, width: 24.0, ..head };
        assert!(wired.scene.render("controls-pointer").ink(split, bg) > 0.0);

        let (messages, _) = drive(&mut wired, |finger| finger.tap(body("block:left")));
        assert!(messages.iter().any(|message| matches!(message, Message::Touching(true))));
        let folded = wired.scene.render("controls-touch");
        assert_eq!(folded.ink(split, bg), 0.0, "split and zoom are in the menu");
        let more = Rectangle { x: end - 74.0, width: 36.0, ..head };
        assert!(folded.ink(more, bg) > 0.0);

        // A tap at its very corner, and the menu has rows for a finger.
        let (messages, _) = drive(&mut wired, |finger| finger.tap(Point::new(more.x + 2.0, more.y + 3.0)));
        assert_eq!(opened(&messages), [Target::PaneHeader("block:left".into())]);
        let open = wired.scene.app().menu().expect("open").clone();
        assert_eq!(open.at, Point::new(more.x, more.y + more.height), "under the button");
        wired.scene.render("menu-touch");
        wired.scene.send_message(Message::Menu(menu::Msg::Close));

        let (messages, _) = drive(&mut wired, |pointer| {
            pointer.move_to(body("block:left"));
        });
        assert!(messages.iter().any(|message| matches!(message, Message::Touching(false))));
        assert!(wired.scene.render("controls-pointer-again").ink(split, bg) > 0.0);
    }

    /// A pane that says why it can't draw its block still has its menu.
    #[test]
    fn a_pane_with_no_grid_opens_its_menu_from_a_hold() {
        let mut view = view();
        let block = &mut view.windows[0].layers[0].blocks[0];
        block.creator_name = Some("com.example".to_owned());
        block.ui = vec!["hologram".to_owned()];
        let mut wired = Wired::new(
            Scene::new().sessions(&[("session:touch", "touch")], "session:touch").resized(WINDOW).view(view),
        );
        let at = body("block:left");
        let (messages, _) = drive(&mut wired, |finger| {
            finger.hold(1, at);
            finger.lift(1, at);
        });
        assert_eq!(opened(&messages), [Target::Pane("block:left".to_owned())]);
    }
}
