//! The PanelIcon: this client's item in the Plasma system tray.
//!
//! A StatusNotifierItem on the session bus, with its menu over
//! `com.canonical.dbusmenu`, both by way of `ksni`. Plasma draws the icon,
//! the tooltip and the menu; nothing here draws a pixel. The UI tells the item
//! what to show ([`Shown`], worked out from the same Notices the bell reads)
//! and hears back what was clicked ([`Event`]).
//!
//! `ksni` runs on its async-io executor, not tokio, so that it shares the one
//! zbus build iced already brings (which is async-io too) and needs nothing
//! of the runtime the UI's tasks run on.

use crate::actions::Action;
use crate::notices::{Cause, Kind, Notices};
use iced::futures::{SinkExt, Stream};
use ksni::TrayMethods;
use std::path::{Path, PathBuf};

/// The glyph at rest, from the AppIcon card.
pub const ICON: &str = "chicxulub-symbolic";
/// The same glyph with the yellow dot, while something needs the person.
pub const ATTENTION_ICON: &str = "chicxulub-attention-symbolic";
/// What the item, its tooltip and its menu call the app.
const NAME: &str = "Chicxulub";
/// How many items needing the person the tooltip names before "and N more".
const NAMED: usize = 3;

/// What the icon shows: whether it is lit, its tooltip's lines, and what of
/// its menu applies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    /// Something needs the person: the attention glyph and `NeedsAttention`.
    pub lit: bool,
    /// The tooltip's body, a line each.
    pub tooltip: Vec<String>,
    /// Whether Clear done has anything to clear.
    pub any_done: bool,
}

/// What the icon shows for these notices, on this host.
///
/// The same items that light the bell light the icon; done rows never do.
/// The tooltip names up to three of them in words and in the list's own
/// urgency order ("Blocked: claude in web"), then how many more there are.
/// At rest it names the host and says nothing needs the person.
pub fn shown(notices: &Notices, host: &str) -> Shown {
    let needs: Vec<String> = notices
        .needs_you()
        .map(|notice| match (&notice.cause, notice.content.kind) {
            (Cause::Pane(_), Kind::Danger) => format!("Error: {}", notice.title()),
            (Cause::Pane(_), _) => format!("Blocked: {}", notice.title()),
            _ => notice.title(),
        })
        .collect();
    let tooltip = if needs.is_empty() {
        vec![host.to_owned(), crate::notices::EMPTY.to_owned()]
    } else {
        let mut lines: Vec<String> = needs.iter().take(NAMED).cloned().collect();
        if needs.len() > NAMED {
            lines.push(format!("and {} more", needs.len() - NAMED));
        }
        lines
    };
    Shown { lit: notices.lit(), tooltip, any_done: notices.done().next().is_some() }
}

/// What the icon heard.
#[derive(Debug, Clone)]
pub enum Event {
    /// The item is on the bus. Keep the handle to change what it shows.
    Ready(Handle),
    /// There is no tray to be in (no StatusNotifierWatcher, or no host), so
    /// the client behaves as if the icon were off.
    Unavailable(String),
    /// A left click (`Activate`).
    Activate,
    /// A middle click (`SecondaryActivate`).
    SecondaryActivate,
    /// A menu item: each one is a keymap action.
    Perform(Action),
}

/// The running item, to change what it shows.
#[derive(Clone)]
pub struct Handle(Option<ksni::Handle<Tray>>);

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("panel::Handle")
    }
}

impl Handle {
    /// A handle to no item, which shows nothing: for a test of what the UI
    /// does while an icon is on the bus.
    pub fn detached() -> Self {
        Self(None)
    }

    /// Shows `shown`, and has Plasma read the item again.
    pub async fn show(self, shown: Shown) {
        if let Some(handle) = self.0 {
            handle.update(move |tray| tray.shown = shown).await;
        }
    }
}

/// Takes the item off the bus when the stream that put it there is dropped,
/// which is what happens when the icon is turned off.
struct OnDrop(ksni::Handle<Tray>);

impl Drop for OnDrop {
    fn drop(&mut self) {
        // The awaiter is only for waiting; the request is already sent.
        drop(self.0.shutdown());
    }
}

/// The item itself, as `ksni` serves it.
pub struct Tray {
    shown: Shown,
    events: tokio::sync::mpsc::UnboundedSender<Event>,
    theme_path: String,
}

impl Tray {
    fn send(&self, event: Event) {
        // The UI has gone: nothing is listening, and nothing need be done.
        let _ = self.events.send(event);
    }
}

impl ksni::Tray for Tray {
    // Not `MENU_ON_ACTIVATE`: a left click is ours, for the popup.
    fn id(&self) -> String {
        "chicxulub".to_owned()
    }

    fn title(&self) -> String {
        NAME.to_owned()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::ApplicationStatus
    }

    /// `Active` at rest, so the item stays in the panel; Plasma's own tray
    /// settings decide whether to hide it.
    fn status(&self) -> ksni::Status {
        if self.shown.lit { ksni::Status::NeedsAttention } else { ksni::Status::Active }
    }

    fn icon_theme_path(&self) -> String {
        self.theme_path.clone()
    }

    fn icon_name(&self) -> String {
        ICON.to_owned()
    }

    fn attention_icon_name(&self) -> String {
        ATTENTION_ICON.to_owned()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: NAME.to_owned(),
            // The description is a subset of HTML, and a program's title is
            // plain text, so it is escaped.
            description: self.shown.tooltip.iter().map(|line| escape(line)).collect::<Vec<_>>().join("<br>"),
            ..ksni::ToolTip::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(Event::Activate);
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.send(Event::SecondaryActivate);
    }

    /// The PanelIcon card's menu: every item a keymap action, no submenus,
    /// no key chips (window shortcuts do not work from the panel), and Quit
    /// last after a separator.
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::MenuItem::Separator;
        vec![
            item("Show inbox", Action::ShowInbox, true),
            item("Show sessions", Action::ShowSessions, true),
            Separator,
            item(&format!("Show {NAME}"), Action::ShowWindow, true),
            item("New session", Action::NewSession, true),
            item("Clear done", Action::ClearDone, self.shown.any_done),
            Separator,
            item("Settings\u{2026}", Action::Settings, true),
            Separator,
            item("Quit", Action::Quit, true),
        ]
    }

    /// The watcher went away (Plasma restarting, say). Keep the item: it
    /// registers again when the watcher is back.
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        true
    }
}

fn item(label: &str, action: Action, enabled: bool) -> ksni::MenuItem<Tray> {
    ksni::menu::StandardItem {
        label: label.to_owned(),
        enabled,
        activate: Box::new(move |tray: &mut Tray| tray.send(Event::Perform(action))),
        ..ksni::menu::StandardItem::default()
    }
    .into()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The item, for `Subscription::run`: it goes on the bus when the stream
/// starts and comes off it when the stream is dropped.
pub fn stream() -> impl Stream<Item = Event> {
    iced::stream::channel(16, |mut output: iced::futures::channel::mpsc::Sender<Event>| async move {
        let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
        let tray = Tray { shown: Shown::default(), events, theme_path: theme_path() };
        match tray.spawn().await {
            Ok(handle) => {
                let _off = OnDrop(handle.clone());
                if output.send(Event::Ready(Handle(Some(handle)))).await.is_err() {
                    return;
                }
                while let Some(event) = heard.recv().await {
                    if output.send(event).await.is_err() {
                        return;
                    }
                }
            }
            Err(error) => {
                let _ = output.send(Event::Unavailable(error.to_string())).await;
            }
        }
        // Nothing more will come. A stream that ended would be started again
        // by the subscription, and a tray that is not there now will not be
        // there a moment later either.
        std::future::pending::<()>().await;
    })
}

/// Where the glyphs are, for Plasma to look in before the icon theme: the
/// `share/icons` beside an installed binary, else this source tree's own
/// `assets/icons`. Empty when neither has them, which leaves it to the theme.
/// Where Plasma should look for the glyphs: nowhere special when they are
/// installed in an icon directory it already searches, since only then does
/// it recolour them with the panel's colours. A tray item with an
/// `IconThemePath` is drawn by a loader of its own, which recolours with the
/// application palette rather than the Plasma theme's, so with a Plasma theme
/// that differs from the colour scheme the glyph comes out the wrong shade.
fn theme_path() -> String {
    if icon_dirs().iter().any(|dir| has_glyphs(dir)) {
        return String::new();
    }
    let installed = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join("share/icons")));
    let source = Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons"));
    [installed, source]
        .into_iter()
        .flatten()
        .find(|dir| has_glyphs(dir))
        .map(|dir| dir.display().to_string())
        .unwrap_or_default()
}

/// The icon directories of the XDG base directory spec, which Plasma searches
/// by name.
fn icon_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")));
    let dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_owned());
    home.into_iter()
        .chain(dirs.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from))
        .map(|dir| dir.join("icons"))
        .collect()
}

fn has_glyphs(dir: &Path) -> bool {
    let apps: PathBuf = dir.join("hicolor/symbolic/apps");
    [ICON, ATTENTION_ICON].iter().all(|name| apps.join(format!("{name}.svg")).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blockinfo::State;
    use crate::notices::PaneState;

    fn pane(id: &str, state: State) -> PaneState {
        PaneState {
            block_id: id.to_owned(),
            name: format!("claude{id}"),
            session: Some("web".to_owned()),
            state,
            status: String::new(),
            focused: false,
            news: true,
            reachable: true,
        }
    }

    #[test]
    fn at_rest_it_names_the_host_and_is_not_lit() {
        let shown = shown(&Notices::default(), "studio");
        assert!(!shown.lit);
        assert_eq!(shown.tooltip, ["studio", "Nothing needs you right now."]);
        assert!(!shown.any_done);
    }

    #[test]
    fn it_names_three_items_in_urgency_order_then_how_many_more() {
        let mut notices = Notices::default();
        notices.sync_panes(&[
            pane("1", State::Error),
            pane("2", State::Blocked),
            pane("3", State::Blocked),
            pane("4", State::Error),
            pane("5", State::Done),
        ]);
        let shown = shown(&notices, "studio");
        assert!(shown.lit);
        assert!(shown.any_done);
        assert_eq!(shown.tooltip[0..2], ["Blocked: claude3 in web", "Blocked: claude2 in web"]);
        assert_eq!(shown.tooltip[2], "Error: claude4 in web");
        assert_eq!(shown.tooltip[3], "and 1 more");
        assert_eq!(shown.tooltip.len(), 4, "a done pane is not named");
    }

    #[test]
    fn done_alone_does_not_light_it() {
        let mut notices = Notices::default();
        notices.sync_panes(&[pane("1", State::Done)]);
        let shown = shown(&notices, "studio");
        assert!(!shown.lit);
        assert!(shown.any_done, "but Clear done is offered");
    }

    #[test]
    fn the_tooltip_escapes_what_a_program_said() {
        assert_eq!(escape("a <b> & c"), "a &lt;b&gt; &amp; c");
    }

    #[test]
    fn the_source_tree_has_both_glyphs() {
        assert!(has_glyphs(&Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons")));
    }
}
