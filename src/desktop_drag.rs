//! Files dragged onto the window from another program, on Wayland.
//!
//! winit, which iced draws windows with, reports no drag at all there: only
//! its X11 half knows of them. A drag is told only to the client whose surface
//! it is over, and by KWin only to the first data device that client made,
//! which is always the clipboard's. So they are heard of through that one, in
//! the copy of `smithay-clipboard` in `vendor/`.
//!
//! The compositor shows the person whether a drop would be taken, from what
//! this says of each place the pointer goes. That answer is the UI's, which
//! knows the panes, so it comes back through [`Listener::accept`].

use crate::paths::{self, Item};
use iced::Point;
use iced::futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use iced::window::raw_window_handle::RawWindowHandle;
use smithay_clipboard::drag::{self, DndAction, DragOffer};
use std::io::Read;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How dragged files are named: one `file:` URL a line.
const FILES: &str = "text/uri-list";
/// More than any list of files is, so that a program can't fill the memory.
const LONGEST: u64 = 16 * 1024 * 1024;
/// How long the program the files come from has to say which they are.
const PATIENCE: Duration = Duration::from_secs(5);

/// What a drag over the window did.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// It moved. [`Listener::position`] says where to, and there is no other
    /// of these until it has been asked: each one draws the window again, and
    /// a pointer moves far more often than that can be done.
    Moved,
    /// It left, or was called off.
    Left,
    /// It was let go of. Only what is on this machine is in the list, which
    /// is empty when nothing dragged was.
    Dropped { at: Point, items: Vec<Item> },
}

/// Hears of drags over one window. The next to start takes its place.
#[derive(Debug, Clone)]
pub struct Listener {
    over: Arc<Mutex<Option<Over>>>,
}

/// The drag that is over the window.
#[derive(Debug)]
struct Over {
    offer: DragOffer,
    at: Point,
    accepted: bool,
    /// [`Event::Moved`] has been sent, and the position not asked for since.
    told: bool,
}

impl Listener {
    /// Listens for drags over a window. `None` on X11, where there is no such
    /// clipboard to hear of them through.
    pub fn start(window: &dyn iced::window::Window) -> Option<(Self, UnboundedReceiver<Event>)> {
        let RawWindowHandle::Wayland(surface) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // A drag over another window, the panel's popup, is not for here.
        let ours = surface.surface.as_ptr() as usize;
        let (output, input) = unbounded();
        let over = Arc::new(Mutex::new(None));
        let listener = Self { over: over.clone() };
        let host = hostname();
        drag::listen(move |event| {
            let mut over = over.lock().unwrap_or_else(PoisonError::into_inner);
            let said = match event {
                drag::Event::Enter { offer, surface, x, y } => {
                    let files = offer.with_mime_types(|types| types.iter().any(|mime| mime == FILES));
                    let at = Point::new(x as f32, y as f32);
                    *over = (files && surface == ours).then_some(Over { offer, at, accepted: false, told: true });
                    over.is_some().then_some(Event::Moved)
                }
                drag::Event::Motion { x, y } => over.as_mut().and_then(|over| {
                    over.at = Point::new(x as f32, y as f32);
                    (!std::mem::replace(&mut over.told, true)).then_some(Event::Moved)
                }),
                drag::Event::Leave => over.take().map(|_| Event::Left),
                drag::Event::Drop { offer } => match over.take() {
                    Some(over) if over.accepted => {
                        receive(offer, over.at, host.clone(), output.clone());
                        None
                    }
                    over => {
                        offer.destroy();
                        over.map(|_| Event::Left)
                    }
                },
            };
            if let Some(said) = said {
                let _ = output.unbounded_send(said);
            }
        });
        Some((listener, input))
    }

    /// Where the drag is, in the window's own coordinates.
    pub fn position(&self) -> Option<Point> {
        let mut over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        over.as_mut().map(|over| {
            over.told = false;
            over.at
        })
    }

    /// Says whether a drop where the drag is now would be taken, which the
    /// compositor shows at the pointer.
    pub fn accept(&self, accepted: bool) {
        let mut over = self.over.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(over) = over.as_mut().filter(|over| over.accepted != accepted) else { return };
        over.accepted = accepted;
        let action = if accepted { DndAction::Copy } else { DndAction::None };
        over.offer.set_actions(action, action);
        over.offer.accept_mime_type(over.offer.serial, accepted.then(|| FILES.to_owned()));
        drag::flush(&over.offer);
    }
}

/// Reads what was dropped, on a thread of its own: the other program writes it
/// whenever it gets round to it.
fn receive(offer: DragOffer, at: Point, host: String, output: UnboundedSender<Event>) {
    std::thread::spawn(move || {
        let (done, list) = std::sync::mpsc::channel();
        if let Ok(pipe) = offer.receive(FILES.to_owned()) {
            drag::flush(&offer);
            // Left to end by itself if the program never answers.
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                let _ = pipe.take(LONGEST).read_to_end(&mut bytes);
                let _ = done.send(bytes);
            });
        }
        let list = list.recv_timeout(PATIENCE).unwrap_or_default();
        // Saying it is finished is an error unless an action was agreed on,
        // and an error here takes the whole window down.
        if offer.selected_action == DndAction::Copy {
            offer.finish();
        }
        offer.destroy();
        drag::flush(&offer);
        let items = files(&String::from_utf8_lossy(&list), &host);
        let _ = output.unbounded_send(Event::Dropped { at, items });
    });
}

/// The files in a `text/uri-list` that are on this machine, called `host`.
fn files(list: &str, host: &str) -> Vec<Item> {
    list.lines()
        .map(|line| line.trim_matches(['\r', '\0', ' ']))
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| Item::at(paths::from_url(line, host)?))
        .collect()
}

fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_files_leaves_out_what_is_not_on_this_machine() {
        let list = "# from a test\r\nfile:///tmp\r\nfile://elsewhere/tmp\r\nhttps://a/b\r\nfile:///no/such\r\nfile://here/usr\r\n";
        let paths: Vec<_> = files(list, "here").into_iter().map(|item| item.path).collect();
        assert_eq!(paths, [std::path::Path::new("/tmp"), std::path::Path::new("/usr")]);
    }
}
