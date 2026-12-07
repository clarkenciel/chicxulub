//! Lets the running app screenshot its own window, so the real UI can be
//! looked at without a desktop capture picking up other windows.
//!
//! TODO: `test.snapshot_ui` should eventually be a declared client action
//! (see the design doc's Testability section) wrapping [`Capture::task`].

use std::path::PathBuf;
use std::time::Duration;

use iced::Task;

#[derive(Debug, Clone)]
pub struct Capture {
    pub path: PathBuf,
    /// How long to wait after start before capturing.
    pub after: Duration,
    /// A panel to open before the shot, so the palette or a prompt can be
    /// looked at in the real window with no key pressed (`--open`).
    pub open: Option<String>,
}

impl Capture {
    /// Waits, captures the window and writes the PNG.
    ///
    /// Yields `finished` once the PNG is on disk, and does not exit by
    /// itself: the app that handles it decides what to flush first. Exiting
    /// from here would skip the app's own shutdown, and with it any state it
    /// still owes the disk.
    pub fn task<M: Clone + Send + 'static>(self, finished: M) -> Task<M> {
        let Capture { path, after, .. } = self;
        Task::future(tokio::time::sleep(after))
            .then(|()| iced::window::latest())
            .and_then(iced::window::screenshot)
            .then(move |shot| {
                let (w, h) = (shot.size.width, shot.size.height);
                match write_png(&path, &shot.rgba, w, h) {
                    Ok(()) => {
                        eprintln!("chicxulub: wrote {} ({w}x{h})", path.display());
                        Task::done(finished.clone())
                    }
                    Err(error) => {
                        eprintln!("chicxulub: screenshot to {} failed: {error}", path.display());
                        std::process::exit(1)
                    }
                }
            })
    }
}

fn write_png(path: &std::path::Path, rgba: &[u8], width: u32, height: u32) -> anyhow::Result<()> {
    let file = std::fs::File::create(path)?;
    let synced = file.try_clone()?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    // Flush to disk before the app exits.
    writer.finish()?;
    synced.sync_all()?;
    Ok(())
}
