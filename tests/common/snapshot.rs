//! The headless snapshot layer: render the real UI without a window, then look
//! at the pixels.
//!
//! Every bug the renderer has had so far was invisible to the model-level
//! tests — each grid held exactly the right cells while the screen showed
//! nothing — so this layer builds the real [`App`], feeds it the real
//! [`backend::Event`]s, draws `App::view` through `iced_test`'s `Simulator`,
//! and hands back the pixels to assert on.
//!
//! Assertions are deliberately **structural** rather than golden-image: a
//! region's colour, a cursor's rectangle, a border's brightness. Those survive
//! a different font or a different renderer, which a committed PNG does not.
//! The PNG is written out all the same, so there is always something to look
//! at, and `CHICXULUB_SNAPSHOTS=compare` turns byte-exact baselines on for a
//! machine that wants them. None are committed: the first run writes them.
//!
//! ```sh
//! cargo test --features snapshots --test snapshots
//! ICED_TEST_BACKEND=tiny-skia cargo test --features snapshots --test snapshots
//! ```

#![allow(dead_code)]

use chicxulub::backend::{self, Shared};
use chicxulub::blockinfo::BlockInfo;
use chicxulub::panes;
use chicxulub::session::{Pane, SessionSummary, SessionView};
use chicxulub::theme;
use chicxulub::terminal::{Palette, Rgb, Terminal};
use chicxulub::ui::{self, App, Message};
use iced::{Point, Rectangle, Size, Theme};
use iced_test::Simulator;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The window every snapshot is rendered at. Fixed, so a pane's rectangle and
/// a cell's rectangle are the same in every test.
pub const WINDOW: Size = Size {
    width: 1024.0,
    height: 768.0,
};

/// How far a channel may differ and still count as the same colour. The
/// renderers round differently, and a glyph's edge is antialiased.
pub const TOLERANCE: u8 = 3;

/// The scale factor `iced_test` snapshots at. Not configurable there, so the
/// logical-to-physical conversion is hard-coded to match.
const SCALE: f32 = 2.0;

// ---------------------------------------------------------------------------
// Building a UI to draw
// ---------------------------------------------------------------------------

/// An [`App`] put into a known state through the same events the backend
/// sends, so what gets drawn is what the real client would draw.
pub struct Scene {
    app: App,
    /// The palette's matcher, driven by hand. The real one is a thread that
    /// answers a moment after it is asked; a test wants the answer by the
    /// time `send_message` returns, so it runs the very same [`Worker`] inline
    /// instead, after every message.
    ///
    /// [`Worker`]: chicxulub::matcher::Worker
    jobs: std::sync::mpsc::Receiver<chicxulub::matcher::Job>,
    worker: chicxulub::matcher::Worker,
}

impl Scene {
    /// A scene with sessions and tabs in the VerticalTabs sidebar. Most of the
    /// suite was written against that layout and measures from it (see
    /// [`canvas_bounds`]), so it is what a scene starts in; the title bar's
    /// own tests ask for [`Scene::horizontal`].
    pub fn new() -> Self {
        Self::with_layout(true)
    }

    /// A scene in the default layout: sessions and tabs in the title bar.
    pub fn horizontal() -> Self {
        Self::with_layout(false)
    }

    fn with_layout(vertical_tabs: bool) -> Self {
        // No backend ever connects, so nothing listens for the commands the UI
        // sends; the endpoint is only ever handed to the subscription.
        let (jobs_tx, jobs) = std::sync::mpsc::channel();
        let mut scene = Self {
            app: App::new("unix:///nonexistent/snapshot.sock".to_owned()).with_vertical_tabs(vertical_tabs),
            jobs,
            worker: chicxulub::matcher::Worker::default(),
        };
        scene.send_message(Message::Matcher(chicxulub::matcher::Event::Ready { jobs: jobs_tx }));
        scene
    }

    /// Turn on the development overlays (`--debug-overlays`).
    pub fn debug_overlays(mut self) -> Self {
        self.app = self.app.with_debug_overlays(true);
        self
    }

    /// The session strip's contents.
    pub fn sessions(mut self, sessions: &[(&str, &str)], current: &str) -> Self {
        let sessions = sessions
            .iter()
            .map(|(session_id, label)| SessionSummary {
                session_id: (*session_id).to_owned(),
                label: (*label).to_owned(),
            })
            .collect();
        self.send(backend::Event::Sessions {
            sessions,
            current: current.to_owned(),
        });
        self
    }

    /// The session's structure: windows, layers, splits and blocks.
    pub fn view(mut self, view: SessionView) -> Self {
        self.send(backend::Event::View(Arc::new(view)));
        self
    }

    /// Gives a block a grid of its own.
    ///
    /// `palette` decides the pane's own background, which is the cheapest thing
    /// to recognise in a render: `draw_screen` fills the whole pane with it, so
    /// giving each pane a different one shows at a glance whether each drew in
    /// its own rectangle.
    pub fn block(mut self, block_id: &str, grid: Grid) -> Self {
        let mut terminal = Terminal::new(grid.cols, grid.rows);
        terminal.set_palette(grid.palette);
        for bytes in &grid.feed {
            terminal.feed(bytes);
        }
        self.send(backend::Event::Block {
            block_id: block_id.to_owned(),
            shared: Arc::new(Shared::new(terminal)),
        });
        self
    }

    /// What the server knows about a block besides its screen: its title,
    /// directory, Program Status records and ports.
    pub fn info(mut self, block_id: &str, info: BlockInfo) -> Self {
        self.send(backend::Event::Info {
            block_id: block_id.to_owned(),
            info: Arc::new(info),
        });
        self
    }

    /// The structure of a session that is not shown, as the backend sends it
    /// once it has read it.
    pub fn outline(mut self, view: SessionView) -> Self {
        self.send(backend::Event::Outline(Arc::new(view)));
        self
    }

    /// The window size the UI thinks it has. Only the sizes it reports to the
    /// server depend on this; the drawing follows the simulator's own layout.
    pub fn resized(mut self, size: Size) -> Self {
        self.send_message(Message::WindowResized(size));
        self
    }

    pub fn send(&mut self, event: backend::Event) {
        self.send_message(Message::Backend(event));
    }

    pub fn send_message(&mut self, message: Message) {
        let _ = self.app.update(message);
        self.match_now();
    }

    /// Gives the matcher every job the UI has queued, and the UI every answer,
    /// until neither has anything more to say.
    fn match_now(&mut self) {
        loop {
            while let Ok(job) = self.jobs.try_recv() {
                self.worker.apply(job);
            }
            let Some(results) = self.worker.answer() else { break };
            let _ = self.app.update(Message::Matcher(chicxulub::matcher::Event::Matched(results)));
        }
    }

    pub fn app(&self) -> &App {
        &self.app
    }

    /// Draws the UI and reads the pixels back.
    pub fn render(&self, name: &str) -> Render {
        self.act(name, |_| {}).0
    }

    /// Lets `act` interact with the UI, then draws it. Returns the pixels and
    /// every message the interaction produced.
    pub fn act<T>(
        &self,
        name: &str,
        act: impl FnOnce(&mut Simulator<'_, Message>) -> T,
    ) -> (Render, Vec<Message>, T) {
        let mut ui = Simulator::with_size(iced::Settings::default(), WINDOW, self.app.view());
        let value = act(&mut ui);

        let snapshot = ui.snapshot(&Theme::Dark).expect("drawing the UI");
        let render = Render::capture(&snapshot, name);

        (render, ui.into_messages().collect(), value)
    }
}

/// Draws one element on its own, at the standard window size, and reads the
/// pixels back. For a widget that is tested apart from the app around it.
pub fn render_element(element: iced::Element<'_, Message>, name: &str) -> Render {
    let mut ui = Simulator::with_size(iced::Settings::default(), WINDOW, element);
    let snapshot = ui.snapshot(&Theme::Dark).expect("drawing the element");
    Render::capture(&snapshot, name)
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

/// One block's grid, before it is handed to the UI.
pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub palette: Palette,
    pub feed: Vec<Vec<u8>>,
}

impl Grid {
    /// A grid that fills `bounds`, at the renderer's own cell size.
    pub fn filling(bounds: Rectangle) -> Self {
        let (cell_w, cell_h) = ui::cell_size();
        Self {
            cols: (bounds.width / cell_w).floor().max(1.0) as usize,
            rows: (bounds.height / cell_h).floor().max(1.0) as usize,
            palette: Palette::default(),
            feed: Vec::new(),
        }
    }

    pub fn sized(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            palette: Palette::default(),
            feed: Vec::new(),
        }
    }

    /// The colours this block draws with. Its `background` fills the pane.
    pub fn background(mut self, rgb: Rgb) -> Self {
        self.palette.background = rgb;
        self
    }

    pub fn foreground(mut self, rgb: Rgb) -> Self {
        self.palette.foreground = rgb;
        self
    }

    pub fn palette(mut self, palette: Palette) -> Self {
        self.palette = palette;
        self
    }

    /// VT bytes to apply, as the stream task would.
    pub fn feed(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.feed.push(bytes.into());
        self
    }
}

// ---------------------------------------------------------------------------
// Where things land on screen
// ---------------------------------------------------------------------------

/// The pane area with the sidebar expanded: right of it and below the control
/// strip, and set back from the window by 8px on the right and the bottom.
pub fn canvas_bounds(window: Size) -> Rectangle {
    canvas_bounds_beside(window, ui::SIDEBAR_WIDTH)
}

/// The same, beside a sidebar (or rail) of `side` px.
pub fn canvas_bounds_beside(window: Size, side: f32) -> Rectangle {
    let pad = theme::space::S2;
    Rectangle {
        x: side,
        y: ui::PANES_TOP,
        width: (window.width - side - pad).max(0.0),
        height: (window.height - ui::PANES_TOP - pad).max(0.0),
    }
}

/// Where a pane is drawn, in the window's own coordinates.
pub fn pane_bounds(pane: &Pane, window: Size) -> Rectangle {
    let canvas = canvas_bounds(window);
    let at = panes::pane_rect(pane.rect, canvas.size(), 1.0);
    Rectangle { x: canvas.x + at.x, y: canvas.y + at.y, ..at }
}

/// What lies between a pane's edge and its grid: the frame, the header and
/// the inset.
pub fn grid_offset(pane: &Pane) -> (f32, f32) {
    let frame = if pane.zoomed { 3.0 } else { 2.0 };
    // The body's own padding is asked for rather than repeated here, so a
    // change to it cannot leave this origin behind.
    let body = panes::body_padding();
    (frame + body.left, frame + theme::metrics::PANE_HEADER_HEIGHT + body.top)
}

/// Where a pane's grid is drawn.
pub fn grid_bounds(pane: &Pane, window: Size) -> Rectangle {
    let outer = pane_bounds(pane, window);
    let (dx, dy) = grid_offset(pane);
    let size = panes::grid_area(outer, pane.zoomed);
    Rectangle { x: outer.x + dx, y: outer.y + dy, width: size.width, height: size.height }
}

/// Where one cell of a pane's grid is drawn.
pub fn cell_bounds(grid: Rectangle, col: usize, row: usize) -> Rectangle {
    let (cell_w, cell_h) = ui::cell_size();
    Rectangle {
        x: grid.x + col as f32 * cell_w,
        y: grid.y + row as f32 * cell_h,
        width: cell_w,
        height: cell_h,
    }
}

/// The middle half of a rectangle: clear of the pane's border and of the
/// cursor in its top-left cell, so it holds nothing but the background.
pub fn middle(bounds: Rectangle) -> Rectangle {
    Rectangle {
        x: bounds.x + bounds.width * 0.25,
        y: bounds.y + bounds.height * 0.25,
        width: bounds.width * 0.5,
        height: bounds.height * 0.5,
    }
}

/// A rectangle shrunk on every side, to keep a probe off a border or a
/// neighbour's antialiased edge.
pub fn inset(bounds: Rectangle, by: f32) -> Rectangle {
    Rectangle {
        x: bounds.x + by,
        y: bounds.y + by,
        width: (bounds.width - 2.0 * by).max(1.0),
        height: (bounds.height - 2.0 * by).max(1.0),
    }
}

// ---------------------------------------------------------------------------
// The pixels
// ---------------------------------------------------------------------------

/// A drawn frame, and the PNG it was written to.
pub struct Render {
    /// The PNG on disk. Open it to see what the renderer actually drew.
    pub path: PathBuf,
    /// Which renderer drew it: `wgpu` or `tiny-skia`.
    pub renderer: String,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Render {
    /// Writes the frame out and reads it back.
    ///
    /// `iced_test` only ever gives out its pixels by writing a PNG, and names
    /// the file after the renderer, so the file is written to a directory of
    /// its own and then found there.
    fn capture(snapshot: &iced_test::simulator::Snapshot, name: &str) -> Self {
        claim(name);
        let dir = output_dir().join(name);
        std::fs::create_dir_all(&dir).expect("making the snapshot directory");

        // Clear any earlier run's copy, so `matches_image` writes this one.
        for existing in existing(&dir) {
            std::fs::remove_file(existing).expect("clearing the last render");
        }
        let written = snapshot
            .matches_image(dir.join(RENDER))
            .expect("writing the render");
        assert!(written, "a render with nothing to compare against");

        let path = existing(&dir)
            .pop()
            .unwrap_or_else(|| panic!("no PNG written for {name} in {}", dir.display()));
        let renderer = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.strip_prefix(&format!("{RENDER}-")))
            .unwrap_or("unknown")
            .to_owned();

        let (width, height, rgba) = read_png(&path);
        let render = Self {
            path,
            renderer,
            width,
            height,
            rgba,
        };

        render.compare_with_baseline(snapshot, name);
        render
    }

    /// With `CHICXULUB_SNAPSHOTS=compare`, also hold the frame against the
    /// committed baseline; with `update`, rewrite it.
    ///
    /// Off by default: a baseline is only stable for one renderer with one
    /// font, and the glyphs here still come from whatever fontconfig picks.
    fn compare_with_baseline(&self, snapshot: &iced_test::simulator::Snapshot, name: &str) {
        let mode = std::env::var("CHICXULUB_SNAPSHOTS").unwrap_or_default();
        if mode != "compare" && mode != "update" {
            return;
        }
        let dir = baseline_dir().join(name);
        std::fs::create_dir_all(&dir).expect("making the baseline directory");
        if mode == "update" {
            for existing in existing(&dir) {
                std::fs::remove_file(existing).expect("clearing a baseline");
            }
        }
        let matched = snapshot
            .matches_image(dir.join(RENDER))
            .expect("reading the baseline");
        assert!(
            matched,
            "{name} does not match its baseline in {}\n\
             this render is at {}\n{}",
            dir.display(),
            self.path.display(),
            self.sketch(),
        );
    }

    /// The colour at a point, in the window's own coordinates.
    pub fn at(&self, point: Point) -> Rgb {
        let x = ((point.x * SCALE).round() as u32).min(self.width.saturating_sub(1));
        let y = ((point.y * SCALE).round() as u32).min(self.height.saturating_sub(1));
        let index = ((y * self.width + x) * 4) as usize;
        [
            self.rgba[index],
            self.rgba[index + 1],
            self.rgba[index + 2],
        ]
    }

    /// Every colour in a region, with how many pixels carry it, commonest
    /// first.
    pub fn colors(&self, bounds: Rectangle) -> Vec<(Rgb, usize)> {
        let mut counts: Vec<(Rgb, usize)> = Vec::new();
        for (_, _, rgb) in self.pixels(bounds) {
            match counts.iter_mut().find(|(seen, _)| near(*seen, rgb, TOLERANCE)) {
                Some((_, count)) => *count += 1,
                None => counts.push((rgb, 1)),
            }
        }
        counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        counts
    }

    /// The commonest colour in a region, and the share of the region it covers.
    pub fn dominant(&self, bounds: Rectangle) -> (Rgb, f32) {
        let colors = self.colors(bounds);
        let total: usize = colors.iter().map(|(_, count)| count).sum();
        colors
            .first()
            .map(|(rgb, count)| (*rgb, *count as f32 / total.max(1) as f32))
            .unwrap_or(([0, 0, 0], 0.0))
    }

    /// The single colour a region is filled with, if it has only one.
    pub fn uniform(&self, bounds: Rectangle) -> Option<Rgb> {
        match self.colors(bounds).as_slice() {
            [(rgb, _)] => Some(*rgb),
            _ => None,
        }
    }

    /// Whether any pixel in a region is this colour.
    pub fn contains(&self, bounds: Rectangle, rgb: Rgb) -> bool {
        self.pixels(bounds)
            .any(|(_, _, found)| near(found, rgb, TOLERANCE))
    }

    /// How much of a region is *not* one colour. The simplest way to ask
    /// whether anything was drawn there at all.
    pub fn ink(&self, bounds: Rectangle, background: Rgb) -> f32 {
        let mut total = 0usize;
        let mut ink = 0usize;
        for (_, _, rgb) in self.pixels(bounds) {
            total += 1;
            if !near(rgb, background, TOLERANCE) {
                ink += 1;
            }
        }
        ink as f32 / total.max(1) as f32
    }

    /// The smallest window-coordinate rectangle holding every pixel in
    /// `bounds` that is not `background`.
    pub fn ink_bounds(&self, bounds: Rectangle, background: Rgb) -> Option<Rectangle> {
        let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
        for (x, y, rgb) in self.pixels(bounds) {
            if near(rgb, background, TOLERANCE) {
                continue;
            }
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        if x0 == u32::MAX {
            return None;
        }
        Some(Rectangle {
            x: x0 as f32 / SCALE,
            y: y0 as f32 / SCALE,
            width: (x1 + 1 - x0) as f32 / SCALE,
            height: (y1 + 1 - y0) as f32 / SCALE,
        })
    }

    /// Physical pixels inside a window-coordinate rectangle.
    fn pixels(&self, bounds: Rectangle) -> impl Iterator<Item = (u32, u32, Rgb)> + '_ {
        let x0 = (bounds.x * SCALE).round().max(0.0) as u32;
        let y0 = (bounds.y * SCALE).round().max(0.0) as u32;
        let x1 = ((bounds.x + bounds.width) * SCALE).round().max(0.0) as u32;
        let y1 = ((bounds.y + bounds.height) * SCALE).round().max(0.0) as u32;
        let (width, height) = (self.width, self.height);

        (y0..y1.min(height)).flat_map(move |y| {
            (x0..x1.min(width)).map(move |x| {
                let index = ((y * width + x) * 4) as usize;
                (x, y, [
                    self.rgba[index],
                    self.rgba[index + 1],
                    self.rgba[index + 2],
                ])
            })
        })
    }

    /// A coarse picture of the frame, for a failure message: one character per
    /// sampled cell, with a legend of the colours they stand for.
    pub fn sketch(&self) -> String {
        const COLS: u32 = 72;
        const ROWS: u32 = 28;
        const CHARS: &[u8] = b"#*+=o%&$ABCDEFGHIJKLMNOPQRSTUVWXYZ";

        let mut samples = Vec::new();
        let mut legend: Vec<(Rgb, usize)> = Vec::new();
        for row in 0..ROWS {
            for col in 0..COLS {
                let x = (col * 2 + 1) * self.width / (COLS * 2);
                let y = (row * 2 + 1) * self.height / (ROWS * 2);
                let index = ((y * self.width + x) * 4) as usize;
                let rgb = [
                    self.rgba[index],
                    self.rgba[index + 1],
                    self.rgba[index + 2],
                ];
                let slot = match legend.iter().position(|(seen, _)| near(*seen, rgb, 8)) {
                    Some(slot) => slot,
                    None => {
                        legend.push((rgb, 0));
                        legend.len() - 1
                    }
                };
                legend[slot].1 += 1;
                samples.push(slot);
            }
        }

        // The commonest colour becomes '.', so the background reads as empty.
        let mut order: Vec<usize> = (0..legend.len()).collect();
        order.sort_by_key(|slot| std::cmp::Reverse(legend[*slot].1));
        let mut glyph = vec![b'?'; legend.len()];
        for (rank, slot) in order.iter().enumerate() {
            glyph[*slot] = if rank == 0 {
                b'.'
            } else {
                CHARS[(rank - 1).min(CHARS.len() - 1)]
            };
        }

        let mut out = format!(
            "\n{} {}x{} ({})\n",
            self.path.display(),
            self.width,
            self.height,
            self.renderer
        );
        for row in 0..ROWS as usize {
            let line: String = samples[row * COLS as usize..(row + 1) * COLS as usize]
                .iter()
                .map(|slot| glyph[*slot] as char)
                .collect();
            out.push_str(&line);
            out.push('\n');
        }
        for slot in order {
            let (rgb, count) = legend[slot];
            out.push_str(&format!(
                "  {} #{:02x}{:02x}{:02x} ({count})\n",
                glyph[slot] as char, rgb[0], rgb[1], rgb[2]
            ));
        }
        out
    }
}

/// Whether two colours are the same within `tolerance` on every channel.
pub fn near(a: Rgb, b: Rgb, tolerance: u8) -> bool {
    (0..3).all(|channel| a[channel].abs_diff(b[channel]) <= tolerance)
}

/// Asserts a region is one colour, showing the frame if it is not.
#[track_caller]
pub fn assert_filled(render: &Render, bounds: Rectangle, rgb: Rgb, what: &str) {
    let (found, share) = render.dominant(bounds);
    assert!(
        near(found, rgb, TOLERANCE) && share > 0.99,
        "{what}: expected #{:02x}{:02x}{:02x} over {bounds:?}, \
         found #{:02x}{:02x}{:02x} on {:.0}% of it{}",
        rgb[0],
        rgb[1],
        rgb[2],
        found[0],
        found[1],
        found[2],
        share * 100.0,
        render.sketch(),
    );
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

/// Takes a render's name, and refuses to let two tests share one.
///
/// A name is a file, and tests run at the same time: two renders with one name
/// clear and write the same file, and whichever reads first gets half a PNG.
/// That showed up as an unrelated test failing with `UnexpectedEof`, which
/// says nothing about the real mistake, so the mistake is caught here instead.
fn claim(name: &str) {
    use std::collections::HashSet;
    use std::sync::{Mutex, OnceLock};

    static TAKEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let taken = TAKEN.get_or_init(Mutex::default);
    let fresh = taken
        .lock()
        .expect("the snapshot names")
        .insert(name.to_owned());
    assert!(fresh, "two renders are both called {name:?}: give one another name");
}

/// Where every render of this process is written. Under `target`, so it is
/// never committed.
///
/// The directory belongs to this process alone, and that is the fix for a
/// flake that looked like a half-written PNG. Two test processes at once (two
/// `cargo test` runs, or the snapshot and icon binaries run by hand) used to
/// share `target/snapshots/<name>/`: one cleared and rewrote a render while
/// the other was reading it, and the reader failed with `UnexpectedEof` in
/// `read_png`. `claim` only stops duplicate names within one process, and
/// `iced_test` finishes its write before `matches_image` returns, so the
/// partial file was always another process's. Nothing is waited for here,
/// because nothing else can touch the directory.
fn output_dir() -> PathBuf {
    use std::sync::OnceLock;

    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("snapshots");
        sweep_dead(&root);
        root.join(format!("pid-{}", std::process::id()))
    })
    .clone()
}

/// Removes the output directories of processes that have exited, so a run's
/// renders stay around to be looked at until the next run, without the
/// directory growing for ever. A live process's directory is never touched.
fn sweep_dead(root: &Path) {
    // Without `/proc` there is no telling who is alive, so nothing is swept.
    if !Path::new("/proc/self").exists() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(pid) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("pid-"))
        else {
            // The flat layout of before: renders no process owns.
            let _ = std::fs::remove_dir_all(&path);
            continue;
        };
        if !Path::new("/proc").join(pid).exists() {
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Where the opt-in baselines live.
fn baseline_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("snapshots")
}

/// The PNGs in `dir` that `iced_test` would have written for `name`, whatever
/// renderer it named them after.
/// What every render is called inside its own directory. `iced_test` names
/// the file it writes after the renderer that drew it, so the name it is
/// given is only a stem.
const RENDER: &str = "render";

/// The PNGs of one render: at most one per renderer.
///
/// Each render has a directory of its own, which is not a nicety. These used
/// to sit side by side as `<name>-<renderer>.png` and be found by that
/// prefix, so a render called `palette` owned the files of one called
/// `palette-search` and deleted them — and the test that lost the race failed
/// with "no PNG written", which says nothing about the real mistake. A
/// directory name matches exactly, so one render's name can no longer be the
/// start of another's.
fn existing(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "png"))
        .collect()
}

fn read_png(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).expect("opening the render");
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().expect("reading the render's header");
    let mut bytes = vec![0; reader.output_buffer_size().expect("a render that fits")];
    let info = reader.next_frame(&mut bytes).expect("reading the render");
    assert_eq!(
        info.color_type,
        png::ColorType::Rgba,
        "iced_test writes RGBA"
    );
    bytes.truncate(info.buffer_size());
    (info.width, info.height, bytes)
}

// ---------------------------------------------------------------------------
// Prompts
// ---------------------------------------------------------------------------

impl Scene {
    /// Puts a question from a Lua action to the UI, as the backend would.
    pub fn prompt(mut self, prompt: chicxulub::prompt::Prompt) -> Self {
        self.send(backend::Event::Prompt(Arc::new(prompt)));
        self
    }
}

/// A `client_prompt_requested` event's payload, as a prompt.
pub fn prompt_from(payload: serde_json::Value) -> chicxulub::prompt::Prompt {
    chicxulub::prompt::Prompt::from_event(&chicxulub::proto::Event {
        name: "client_prompt_requested".to_owned(),
        payload: Some(payload),
    })
    .expect("a prompt")
}

// ---------------------------------------------------------------------------
// What the UI asks the server to do
// ---------------------------------------------------------------------------

/// A scene that keeps the commands the UI sends, so a test can check what a
/// key press asked the server for.
pub struct Wired {
    pub scene: Scene,
    commands: tokio::sync::mpsc::UnboundedReceiver<backend::Command>,
}

impl Wired {
    /// Hands the UI a command channel, as the backend's first event does.
    pub fn new(mut scene: Scene) -> Self {
        let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
        scene.send(backend::Event::Ready { commands: sender });
        Self { scene, commands }
    }

    /// What each key does, as the server would resolve it.
    pub fn keymap(&mut self, bindings: serde_json::Value) {
        let keymap = serde_json::from_value(serde_json::json!({
            "bindings": bindings,
            "diagnostics": [],
            "config": {"path": "init.lua", "exists": true, "generation": 1,
                       "instance_id": "i", "hash": "h"},
        }))
        .expect("a keymap");
        self.scene.send(backend::Event::Keymap(Arc::new(keymap)));
    }

    pub fn press(&mut self, physical: iced::keyboard::key::Code, key: &str, mods: iced::keyboard::Modifiers) {
        self.scene.send_message(Message::KeyPressed {
            physical: iced::keyboard::key::Physical::Code(physical),
            key: iced::keyboard::Key::Character(key.into()),
            modifiers: mods,
            text: Some(key.to_owned()),
            repeat: false,
        });
    }

    /// Every command the UI has sent since this was last called.
    pub fn drain(&mut self) -> Vec<backend::Command> {
        let mut sent = Vec::new();
        while let Ok(command) = self.commands.try_recv() {
            sent.push(command);
        }
        sent
    }
}

impl Wired {
    /// A key that types nothing, such as an arrow or Page Up.
    pub fn press_named(
        &mut self,
        physical: iced::keyboard::key::Code,
        named: iced::keyboard::key::Named,
        mods: iced::keyboard::Modifiers,
    ) {
        self.scene.send_message(Message::KeyPressed {
            physical: iced::keyboard::key::Physical::Code(physical),
            key: iced::keyboard::Key::Named(named),
            modifiers: mods,
            text: None,
            repeat: false,
        });
    }

    /// Draws what the UI shows now.
    pub fn render(&self, name: &str) -> Render {
        self.scene.render(name)
    }
}

// ---------------------------------------------------------------------------
// One widget on a flat ground
// ---------------------------------------------------------------------------

/// Draws one widget alone, top-left of a window filled with `ground`, padded
/// by `pad` — so the widget's own box is `(pad, pad, w, h)`.
#[allow(dead_code)]
pub fn render_widget(
    name: &str,
    ground: Rgb,
    pad: f32,
    widget: iced::Element<'_, ()>,
) -> Render {
    render_widget_with(name, ground, pad, widget, |_| {})
}

/// The same, after `act` has had its way with the widget: moved the pointer
/// to it, held a button down on it.
#[allow(dead_code)]
pub fn render_widget_with(
    name: &str,
    ground: Rgb,
    pad: f32,
    widget: iced::Element<'_, ()>,
    act: impl FnOnce(&mut Simulator<'_, ()>),
) -> Render {
    let ground = iced::Color::from_rgb8(ground[0], ground[1], ground[2]);
    let view: iced::Element<'_, ()> = iced::widget::container(widget)
        .padding(pad)
        .width(iced::Length::Fill)
        .height(iced::Length::Fill)
        .style(move |_| iced::widget::container::Style {
            background: Some(iced::Background::Color(ground)),
            ..Default::default()
        })
        .into();
    let mut ui = Simulator::with_size(iced::Settings::default(), WINDOW, view);
    act(&mut ui);
    let snapshot = ui.snapshot(&Theme::Dark).expect("drawing the widget");
    Render::capture(&snapshot, name)
}

// ---------------------------------------------------------------------------
// The translucent window ground
// ---------------------------------------------------------------------------

/// What `window_ground` looks like in a render.
///
/// The real window ground is translucent (RGB plus alpha 0.85), so in a
/// headless render it is composited over whatever the renderer clears to,
/// and no pixel is the token's plain RGB any more. This is that pixel: the
/// ground drawn alone over the same backdrop, read back once. A test of "the
/// ground shows here" compares against it. (In a real window the backdrop is
/// the compositor's blur, which a test cannot see.)
#[allow(dead_code)]
pub fn window_ground() -> Rgb {
    static GROUND: std::sync::OnceLock<Rgb> = std::sync::OnceLock::new();
    *GROUND.get_or_init(|| {
        let color = chicxulub::theme::Theme::dark().window_ground_color();
        let view: iced::Element<'_, ()> = iced::widget::container(iced::widget::Space::new())
            .width(iced::Length::Fill)
            .height(iced::Length::Fill)
            .style(move |_| iced::widget::container::Style {
                background: Some(iced::Background::Color(color)),
                ..Default::default()
            })
            .into();
        let mut ui = Simulator::with_size(iced::Settings::default(), WINDOW, view);
        let snapshot = ui.snapshot(&Theme::Dark).expect("drawing the ground");
        Render::capture(&snapshot, "window-ground").at(Point::new(WINDOW.width / 2.0, WINDOW.height / 2.0))
    })
}

// ---------------------------------------------------------------------------
// The pointer
// ---------------------------------------------------------------------------

pub fn finger_down(id: u64, point: Point) -> iced::Event {
    iced::Event::Touch(iced::touch::Event::FingerPressed { id: iced::touch::Finger(id), position: point })
}

pub fn finger_moved(id: u64, point: Point) -> iced::Event {
    iced::Event::Touch(iced::touch::Event::FingerMoved { id: iced::touch::Finger(id), position: point })
}

pub fn frame() -> iced::Event {
    iced::Event::Window(iced::window::Event::RedrawRequested(iced::time::Instant::now()))
}

/// A pointer between two views of the app, and what the widgets remember.
#[derive(Default)]
pub struct Hand {
    cache: iced_test::runtime::user_interface::Cache,
    cursor: iced::mouse::Cursor,
}

/// The UI held open with a pointer in it, to ask what the pointer looks like
/// and to feed it a drag, event by event.
///
/// `Simulator` hides the one thing a cursor test needs, which is the
/// interaction the widgets report, so this builds the same interface itself.
pub struct Pointer<'a> {
    ui: iced_test::runtime::UserInterface<'a, Message, Theme, iced::Renderer>,
    renderer: iced::Renderer,
    cursor: iced::mouse::Cursor,
    pub messages: Vec<Message>,
}

impl<'a> Pointer<'a> {
    pub fn new(scene: &'a Scene) -> Self {
        Self::resume(scene, Hand::default())
    }

    /// Goes on from where another left off: what the widgets remember is kept,
    /// as it is in the app when a message changes the view under the pointer.
    pub fn resume(scene: &'a Scene, hand: Hand) -> Self {
        use iced::advanced::renderer::Headless;
        let mut renderer = iced::futures::executor::block_on(<iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            iced::Pixels(16.0),
            std::env::var("ICED_TEST_BACKEND").ok().as_deref(),
        ))
        .expect("a headless renderer");
        let ui = iced_test::runtime::UserInterface::build(
            scene.app().view(),
            WINDOW,
            hand.cache,
            &mut renderer,
        );
        Self { ui, renderer, cursor: hand.cursor, messages: Vec::new() }
    }

    /// What it takes to go on later, and the messages so far.
    pub fn pause(self) -> (Hand, Vec<Message>) {
        (Hand { cache: self.ui.into_cache(), cursor: self.cursor }, self.messages)
    }

    /// Moves the pointer, as the windowing system does: the position and the
    /// event, together.
    pub fn move_to(&mut self, point: Point) -> iced::mouse::Interaction {
        self.cursor = iced::mouse::Cursor::Available(point);
        self.send(iced::mouse::Event::CursorMoved { position: point })
    }

    pub fn press(&mut self) -> iced::mouse::Interaction {
        self.send(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Left))
    }

    pub fn press_right(&mut self) -> iced::mouse::Interaction {
        self.send(iced::mouse::Event::ButtonPressed(iced::mouse::Button::Right))
    }

    pub fn release(&mut self) -> iced::mouse::Interaction {
        self.send(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left))
    }

    /// Puts a finger down.
    pub fn touch(&mut self, id: u64, point: Point) {
        self.cursor = iced::mouse::Cursor::Available(point);
        self.send_event(finger_down(id, point));
    }

    /// Slides a finger that is down.
    pub fn slide(&mut self, id: u64, point: Point) {
        self.cursor = iced::mouse::Cursor::Available(point);
        self.send_event(finger_moved(id, point));
    }

    pub fn lift(&mut self, id: u64, point: Point) {
        self.cursor = iced::mouse::Cursor::Available(point);
        self.send_event(iced::Event::Touch(iced::touch::Event::FingerLifted {
            id: iced::touch::Finger(id),
            position: point,
        }));
    }

    pub fn tap(&mut self, point: Point) {
        self.touch(1, point);
        self.lift(1, point);
    }

    /// Puts a finger down and leaves it until it is a hold.
    pub fn hold(&mut self, id: u64, point: Point) {
        self.touch(id, point);
        std::thread::sleep(chicxulub::touch::HOLD);
        self.frame();
    }

    /// Draws a frame, as far as the widgets can tell.
    pub fn frame(&mut self) {
        self.send_event(frame());
    }

    /// Presses Escape, as the widgets see it.
    pub fn escape(&mut self) {
        use iced::keyboard::{self, key};
        let key = keyboard::Key::Named(key::Named::Escape);
        self.send_event(iced::Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: key::Physical::Code(key::Code::Escape),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        }));
    }

    fn send(&mut self, event: iced::mouse::Event) -> iced::mouse::Interaction {
        self.send_event(iced::Event::Mouse(event))
    }

    fn send_event(&mut self, event: iced::Event) -> iced::mouse::Interaction {
        let (state, _) = self.ui.update(
            &[event],
            self.cursor,
            &mut self.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut self.messages,
        );
        match state {
            iced_test::runtime::user_interface::State::Updated { mouse_interaction, .. } => mouse_interaction,
            iced_test::runtime::user_interface::State::Outdated => iced::mouse::Interaction::None,
        }
    }

    /// What the messages so far are, taken.
    pub fn take(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.messages)
    }
}
