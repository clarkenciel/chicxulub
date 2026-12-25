//! Pictures in terminals, against a real server: ones a program sends while
//! this client watches, ones that were there before it, and the file viewer's.
//!
//! ```sh
//! cargo test --test pictures -- --ignored --nocapture
//! ```

#[path = "common/client.rs"]
mod client;
#[path = "common/mod.rs"]
mod server;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use chicxulub::backend::Command;
use chicxulub::pictures::Picture;
use chicxulub::terminal::Screen;
use client::{Harness, run};
use server::TestServer;
use std::path::PathBuf;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 32;

/// A picture of noise, which compresses to nothing much smaller, so its file
/// and its pixels both hold every pair of bytes there is.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut seed = 1u32;
    let pixels: Vec<u8> = (0..width * height * 3)
        .map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) as u8
        })
        .collect();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().expect("a PNG header");
    writer.write_image_data(&pixels).expect("its pixels");
    writer.finish().expect("its end");
    bytes
}

/// A file of this test's own, gone when the test is.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!("chicxulub-{}-{name}", std::process::id()));
        std::fs::write(&path, bytes).expect("writing a test's file");
        Self(path)
    }

    fn path(&self) -> &str {
        self.0.to_str().expect("a path in UTF-8")
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn server() -> TestServer {
    TestServer::start().expect("no rex binary: set $REX_BIN or put rex on PATH")
}

/// The only grid's screen.
fn screen(client: &Harness) -> Option<Screen> {
    let shared = client.grids.values().next()?;
    Some(shared.terminal.lock().expect("the grid").screen())
}

fn pictures(client: &Harness) -> Vec<Picture> {
    screen(client).map(|screen| screen.pictures).unwrap_or_default()
}

/// What can be compared between two clients, which each decode their own.
fn places(client: &Harness) -> Vec<(u32, u32, String)> {
    pictures(client)
        .iter()
        .map(|picture| {
            let place = format!("{:?} {:?} {}", picture.whole, picture.shown, picture.z);
            (picture.image.width, picture.image.height, place)
        })
        .collect()
}

/// The commands that send `data`, in the pieces the protocol asks for.
fn send(keys: &str, data: &[u8]) -> String {
    let data = STANDARD.encode(data);
    let mut pieces = data.as_bytes().chunks(4096).peekable();
    let mut out = String::new();
    let mut keys = format!("{keys},");
    while let Some(piece) = pieces.next() {
        let more = u8::from(pieces.peek().is_some());
        let piece = std::str::from_utf8(piece).expect("base64");
        out.push_str(&format!("\x1b_G{keys}m={more};{piece}\x1b\\"));
        keys.clear();
    }
    out
}

/// A session whose program prints `text` after a line is typed, then waits.
///
/// Two things would make these pictures come out differently from run to run.
/// The terminal answers each picture, and an echo of that answer can land in
/// the middle of the next one, so the program turns its echo off. And a line
/// printed while a client attaches can reach it twice (see the learnings log),
/// which puts everything below it a row out, so nothing attaches until the
/// program has gone quiet.
fn program(server: &TestServer, text: &Scratch) {
    let script = format!("stty -echo; echo ready; read line; cat {}; sleep 300", text.path());
    server.rex(&["new", "pictures", "--", "sh", "-c", &script]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !server.rex(&["capture"]).contains("ready") {
        assert!(std::time::Instant::now() < deadline, "the program never started");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

fn block(client: &Harness) -> String {
    client.grids.keys().next().expect("a block").clone()
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_programs_picture_is_the_same_live_and_for_a_client_that_comes_later() {
    let server = server();
    let mut text = send("a=T,i=7,f=100,c=10,r=3", &png(WIDTH, HEIGHT));
    text.push_str("\r\nunder it\r\n");
    // One at its own size, part of one, and one that ends up in the
    // scrollback with the others.
    text.push_str(&send("a=T,i=8,f=100,X=3,Y=5", &png(HEIGHT, WIDTH)));
    text.push_str("\r\n\x1b_Ga=p,i=7,x=16,y=8,w=32,h=16,c=4,r=1\x1b\\\r\nthe end\r\n");
    let text = Scratch::new("live", text.as_bytes());
    program(&server, &text);
    run(async {
        let mut live = Harness::start(&server.endpoint);
        live.wait_until("the program", |client| client.text().contains("ready")).await;
        let block_id = block(&live);
        live.answer("g", iced::keyboard::key::Code::KeyG);
        live.wait_until("the pictures", |client| client.text().contains("the end")).await;
        assert_eq!(pictures(&live).len(), 3, "{:?}", places(&live));
        let first = &pictures(&live)[0];
        assert_eq!((first.image.width, first.image.height), (WIDTH, HEIGHT));
        assert_eq!((first.shown.width, first.shown.height), (10.0, 3.0));

        // Rebuilding the screen from the server's text loses none of them.
        let before = places(&live);
        live.send(Command::Resync(block_id.clone()));
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(places(&live), before, "after a resync");

        let mut later = Harness::start(&server.endpoint);
        later.wait_until("the same pictures", |client| pictures(client).len() == 3).await;
        assert_eq!(places(&later), before, "for a client that came later");
        assert_eq!(later.text(), live.text());
        for client in [&live, &later] {
            let shared = &client.grids[&block_id];
            let bytes = shared.terminal.lock().expect("the grid").picture_bytes();
            assert_eq!(bytes, 2 * (WIDTH * HEIGHT * 4) as usize, "each picture is held once");
        }

        // A narrower pane moves nothing off its line.
        later.send(Command::Resize {
            block_id,
            cols: 60,
            rows: 20,
            cell_width_px: 8,
            cell_height_px: 16,
        });
        let narrow = |client: &Harness| screen(client).is_some_and(|screen| screen.cols == 60);
        later.wait_until("the new size", narrow).await;
        live.wait_until("the new size", narrow).await;
        assert_eq!(pictures(&later).len(), 3);
        assert_eq!(places(&later), places(&live), "at the new size");
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_picture_in_the_scrollback_is_there_for_a_client_that_comes_later() {
    let server = server();
    let mut text = String::from("\x1b[?25l");
    text.push_str(&send("a=T,i=7,f=100,c=10,r=3", &png(WIDTH, HEIGHT)));
    text.push_str(&"\r\n".repeat(200));
    text.push_str("the end");
    let text = Scratch::new("scrolled", text.as_bytes());
    program(&server, &text);
    run(async {
        let mut live = Harness::start(&server.endpoint);
        live.wait_until("the program", |client| client.text().contains("ready")).await;
        live.answer("g", iced::keyboard::key::Code::KeyG);
        live.wait_until("the end", |client| client.text().contains("the end")).await;
        let mut later = Harness::start(&server.endpoint);
        later.wait_until("the end", |client| client.text().contains("the end")).await;

        let held = |client: &Harness| {
            let shared = client.grids.values().next().expect("a grid");
            shared.terminal.lock().expect("the grid").picture_bytes() > 0
        };
        later.wait_until("the picture", |client| held(client)).await;
        for client in [&live, &later] {
            assert_eq!(pictures(client), [], "it is far above the screen");
            let shared = client.grids.values().next().expect("a grid");
            shared.terminal.lock().expect("the grid").scroll_to(usize::MAX);
            assert_eq!(pictures(client).len(), 1);
        }
        assert_eq!(places(&later), places(&live));
    });
}

/// The server reads a file a program names and sends its picture on, so the
/// name never matters here.
#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn a_picture_named_by_its_file_arrives_as_a_picture() {
    let server = server();
    let file = Scratch::new("named.png", &png(WIDTH, HEIGHT));
    let text = send("a=T,i=7,f=100,t=f", file.path().as_bytes()) + "the end";
    let text = Scratch::new("naming", text.as_bytes());
    program(&server, &text);
    run(async {
        let mut client = Harness::start(&server.endpoint);
        client.wait_until("the program", |client| client.text().contains("ready")).await;
        client.answer("g", iced::keyboard::key::Code::KeyG);
        client.wait_until("the picture", |client| pictures(client).len() == 1).await;
        assert_eq!(pictures(&client)[0].image.width, WIDTH);
    });
}

#[test]
#[ignore = "needs a rex binary; run with --ignored"]
fn the_file_viewer_shows_a_picture_and_fits_it_to_its_pane() {
    let server = server();
    let file = Scratch::new("viewed.png", &png(300, 200));
    server.rex(&["new", "viewer", "--", "cat"]);
    let args = serde_json::json!({ "path": file.path() }).to_string();
    let made = server.rex(&["block", "new", "com.superlogical.viewer.file", &args]);
    let viewer = made.trim().to_owned();
    run(async {
        let mut client = Harness::start(&server.endpoint);
        let shown = |client: &Harness| {
            let shared = client.grids.get(&viewer)?;
            let screen = shared.terminal.lock().expect("the grid").screen();
            let [picture] = &screen.pictures[..] else { return None };
            Some((screen.cols, picture.clone()))
        };
        client.wait_until("the picture", |client| shown(client).is_some()).await;
        let (_, picture) = shown(&client).expect("a picture");
        assert_eq!((picture.image.width, picture.image.height), (300, 200));
        assert_eq!(picture.whole, picture.shown, "all of it");

        for cols in [90, 30] {
            client.send(Command::Resize {
                block_id: viewer.clone(),
                cols,
                rows: 24,
                cell_width_px: 8,
                cell_height_px: 16,
            });
            client
                .wait_until("the picture at its new size", |client| {
                    shown(client).is_some_and(|(width, picture)| {
                        let right = picture.shown.x + picture.shown.width;
                        width == usize::from(cols) && right <= f32::from(cols) && picture.whole == picture.shown
                    })
                })
                .await;
            let (_, picture) = shown(&client).expect("a picture");
            let shape = picture.shown.width * 8.0 / (picture.shown.height * 16.0);
            assert!((shape - 1.5).abs() < 0.01, "{shape} at {cols} columns");
        }

        // Asked to, it takes the picture away and sends it again.
        let first = shown(&client).expect("a picture").1.image;
        server.rex(&["block", "call", "-b", &viewer, "reload"]);
        client
            .wait_until("the picture again", |client| {
                shown(client).is_some_and(|(_, picture)| picture.image != first)
            })
            .await;
        let shared = &client.grids[&viewer];
        let bytes = shared.terminal.lock().expect("the grid").picture_bytes();
        // The viewer sends no more of it than it has room to show.
        let image = shown(&client).expect("a picture").1.image;
        assert_eq!(bytes, (image.width * image.height * 4) as usize, "the one before it is gone");
    });
}
