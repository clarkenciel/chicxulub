//! A finger on the glass, and what it is doing.
//!
//! One rule holds everywhere: sliding does the usual thing, which on a terminal
//! is to scroll, and holding still picks up what is under the finger. Letting
//! go of what was held opens its menu; sliding it moves it, or on a terminal
//! selects text. Each widget that cares follows its own [`Contact`], so that
//! they all count a hold and a slide the same way.

use crate::theme;
use iced::advanced::renderer::{Quad, Renderer as _};
use iced::mouse::Cursor;
use iced::touch::{self, Finger};
use iced::{Border, Color, Event, Point, Rectangle, Renderer, Vector};
use std::time::{Duration, Instant};

/// How long a finger rests before it is a hold: GTK's `gtk-long-press-time`,
/// and what Konsole waits before touch selects.
pub const HOLD: Duration = Duration::from_millis(500);

/// How far a finger goes before it is a slide and not an unsteady rest: GTK's
/// `gtk-dnd-drag-threshold`.
pub const SLOP: f32 = 8.0;

/// The ring round a finger that has held, wide enough to show past it.
const RING: f32 = 88.0;
const RING_LINE: f32 = 3.0;

/// How far along a touch is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Down, and so far only a tap.
    Down,
    /// Rested for [`HOLD`] without moving.
    Held,
    /// Moved, having been held first or not.
    Sliding { held: bool },
}

/// What an event meant for a [`Contact`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    /// Nothing: not this finger's, or no change.
    None,
    /// It has just become a hold.
    Held,
    /// It moved `by` since it last did. `first` is the move that made it a
    /// slide, whose distance is spent on finding that out: `by` is zero.
    Slid { held: bool, first: bool, by: Vector },
    /// It came up, having got this far.
    Lifted(Phase),
    /// The system took it, or a second finger came down, which calls off
    /// whatever the first was doing.
    Lost,
}

/// One finger, from when it comes down until it goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    finger: Finger,
    /// Where it came down.
    pub from: Point,
    /// Where it is now.
    pub at: Point,
    since: Instant,
    pub phase: Phase,
}

impl Contact {
    pub fn new(finger: Finger, position: Point, now: Instant) -> Self {
        Self { finger, from: position, at: position, since: now, phase: Phase::Down }
    }

    /// When it becomes a hold if it does not move: when to ask for a redraw,
    /// since a finger at rest sends no events.
    pub fn holds_at(&self) -> Instant {
        self.since + HOLD
    }

    pub fn is_held(&self) -> bool {
        self.phase == Phase::Held
    }

    /// Takes an event into account. After [`Step::Lifted`] or [`Step::Lost`]
    /// the contact is over, and is the caller's to drop.
    pub fn follow(&mut self, event: &Event, now: Instant) -> Step {
        let ripe = self.phase == Phase::Down && now >= self.holds_at();
        match event {
            Event::Window(iced::window::Event::RedrawRequested(_)) if ripe => {
                self.phase = Phase::Held;
                Step::Held
            }
            Event::Touch(touch::Event::FingerPressed { id, .. }) if *id != self.finger => Step::Lost,
            Event::Touch(touch::Event::FingerMoved { id, position }) if *id == self.finger => {
                let by = *position - self.at;
                self.at = *position;
                let held = match self.phase {
                    Phase::Sliding { held } => return Step::Slid { held, first: false, by },
                    Phase::Held => true,
                    Phase::Down => ripe,
                };
                if self.from.distance(*position) > SLOP {
                    self.phase = Phase::Sliding { held };
                    return Step::Slid { held, first: true, by: Vector::ZERO };
                }
                if ripe {
                    self.phase = Phase::Held;
                    return Step::Held;
                }
                Step::None
            }
            Event::Touch(touch::Event::FingerLifted { id, position }) if *id == self.finger => {
                self.at = *position;
                Step::Lifted(if ripe { Phase::Held } else { self.phase })
            }
            Event::Touch(touch::Event::FingerLost { id, .. }) if *id == self.finger => Step::Lost,
            _ => Step::None,
        }
    }

    /// The event that tells whatever is inside a widget that this finger is
    /// no longer its business, so a button it came down on lets go unpressed.
    pub fn lost(&self) -> Event {
        Event::Touch(touch::Event::FingerLost { id: self.finger, position: self.at })
    }
}

/// The finger and place of a press inside `bounds`, unless something in front
/// covers it (which is what a levitating cursor says).
pub fn pressed_in(event: &Event, cursor: Cursor, bounds: Rectangle) -> Option<(Finger, Point)> {
    match event {
        Event::Touch(touch::Event::FingerPressed { id, position })
            if matches!(cursor, Cursor::Available(_)) && bounds.contains(*position) =>
        {
            Some((*id, *position))
        }
        _ => None,
    }
}

/// Draws the ring that says a hold has registered, round a finger at `at`.
pub(crate) fn draw_ring(renderer: &mut Renderer, viewport: Rectangle, at: Point) {
    renderer.with_layer(viewport, |renderer| {
        renderer.fill_quad(
            Quad {
                bounds: Rectangle { x: at.x - RING / 2.0, y: at.y - RING / 2.0, width: RING, height: RING },
                border: Border {
                    color: theme::color(theme::Theme::dark().fg),
                    width: RING_LINE,
                    radius: (RING / 2.0).into(),
                },
                ..Quad::default()
            },
            Color::TRANSPARENT,
        );
    });
}

/// How fast a flick may set the scrollback going, in pixels a millisecond, and
/// how slow it goes before it stops.
const FASTEST: f32 = 6.0;
const FLICK: f32 = 0.2;
const REST: f32 = 0.03;
/// The time in which a flick loses all but 1/e of its speed.
const FRICTION: f32 = 325.0;
/// A finger still for this long before it lifts was not flicking.
const STALE: Duration = Duration::from_millis(60);

/// How fast a sliding finger is going, and the scroll it leaves behind.
#[derive(Debug, Clone, Copy)]
pub struct Flick {
    /// Pixels a millisecond, down positive.
    speed: f32,
    last: Instant,
}

impl Flick {
    pub fn new(now: Instant) -> Self {
        Self { speed: 0.0, last: now }
    }

    /// The finger moved this far down.
    pub fn moved(&mut self, by: f32, now: Instant) {
        let ms = (now.saturating_duration_since(self.last).as_secs_f32() * 1000.0).max(1.0);
        self.speed = (0.7 * by / ms + 0.3 * self.speed).clamp(-FASTEST, FASTEST);
        self.last = now;
    }

    /// The finger lifted: the scroll goes on by itself, if it was going at
    /// any speed.
    pub fn let_go(self, now: Instant) -> Option<Self> {
        (now.saturating_duration_since(self.last) < STALE && self.speed.abs() > FLICK)
            .then_some(Self { last: now, ..self })
    }

    /// How far it has gone since the last frame, or `None` once it is at rest.
    /// Zero for a frame already counted: iced can send one frame twice.
    pub fn step(&mut self, now: Instant) -> Option<f32> {
        if self.speed.abs() <= REST {
            return None;
        }
        let ms = (now.saturating_duration_since(self.last).as_secs_f32() * 1000.0).min(40.0);
        self.last = self.last.max(now);
        self.speed *= (-ms / FRICTION).exp();
        Some(self.speed * ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: Finger = Finger(1);

    fn at(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    fn moved(x: f32, y: f32) -> Event {
        Event::Touch(touch::Event::FingerMoved { id: ONE, position: at(x, y) })
    }

    fn lifted(x: f32, y: f32) -> Event {
        Event::Touch(touch::Event::FingerLifted { id: ONE, position: at(x, y) })
    }

    fn frame(now: Instant) -> Event {
        Event::Window(iced::window::Event::RedrawRequested(now))
    }

    #[test]
    fn a_short_touch_is_a_tap_and_an_unsteady_one_still_is() {
        let start = Instant::now();
        let mut contact = Contact::new(ONE, at(10.0, 10.0), start);
        assert_eq!(contact.follow(&moved(14.0, 14.0), start), Step::None);
        assert_eq!(contact.follow(&frame(start), start + HOLD / 2), Step::None);
        assert_eq!(contact.follow(&lifted(14.0, 14.0), start + HOLD / 2), Step::Lifted(Phase::Down));
    }

    #[test]
    fn a_rest_is_a_hold_whichever_event_finds_it_out() {
        let start = Instant::now();
        let late = start + HOLD;
        let touch = || Contact::new(ONE, at(10.0, 10.0), start);

        let mut contact = touch();
        assert_eq!(contact.follow(&frame(late), late), Step::Held);
        assert_eq!(contact.follow(&frame(late), late), Step::None, "said once");
        assert_eq!(contact.follow(&lifted(10.0, 10.0), late), Step::Lifted(Phase::Held));

        assert_eq!(touch().follow(&lifted(10.0, 10.0), late), Step::Lifted(Phase::Held));
        assert_eq!(touch().follow(&moved(12.0, 10.0), late), Step::Held);
        assert_eq!(touch().follow(&moved(40.0, 10.0), late), Step::Slid { held: true, first: true, by: Vector::ZERO });
    }

    #[test]
    fn a_slide_remembers_whether_it_was_held_and_never_becomes_a_hold() {
        let start = Instant::now();
        let late = start + HOLD * 2;
        let mut contact = Contact::new(ONE, at(0.0, 0.0), start);
        assert_eq!(contact.follow(&moved(0.0, 20.0), start), Step::Slid { held: false, first: true, by: Vector::ZERO });
        assert_eq!(
            contact.follow(&moved(0.0, 25.0), late),
            Step::Slid { held: false, first: false, by: Vector::new(0.0, 5.0) }
        );
        assert_eq!(contact.follow(&frame(late), late), Step::None);
        assert_eq!(contact.follow(&lifted(0.0, 25.0), late), Step::Lifted(Phase::Sliding { held: false }));
    }

    #[test]
    fn a_second_finger_calls_it_off_and_is_otherwise_ignored() {
        let start = Instant::now();
        let mut contact = Contact::new(ONE, at(0.0, 0.0), start);
        let two = Finger(2);
        let other = Event::Touch(touch::Event::FingerMoved { id: two, position: at(90.0, 0.0) });
        assert_eq!(contact.follow(&other, start), Step::None);
        let press = Event::Touch(touch::Event::FingerPressed { id: two, position: at(90.0, 0.0) });
        assert_eq!(contact.follow(&press, start), Step::Lost);
    }

    #[test]
    fn a_flick_slows_to_a_stop_and_a_finger_that_stopped_leaves_none() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut slide = Flick::new(start);
        for frame in 1..=5 {
            slide.moved(16.0, start + ms(16 * frame));
        }
        assert!(slide.let_go(start + ms(80) + STALE).is_none(), "it had stopped");
        let mut flick = slide.let_go(start + ms(82)).expect("it was moving");
        let mut now = start + ms(82);
        assert_eq!(flick.step(now), Some(0.0), "a frame counted once");
        let mut gone = 0.0;
        let mut frames = 0;
        while let Some(by) = flick.step(now) {
            assert!(by >= 0.0);
            gone += by;
            now += ms(16);
            frames += 1;
            assert!(frames < 300, "it stops");
        }
        assert!((200.0..400.0).contains(&gone), "{gone}");
    }
}
