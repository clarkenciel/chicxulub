//! The design system's MinimizedShelf: the row under the panes where the
//! window's minimized floating layers wait, one entry each, so a hidden pane is
//! always named and one click away.
//!
//! It shows only while the window being shown has a minimized layer, and then
//! takes [`TAKES`] from the bottom of the pane area: its own height and a
//! `pane-gap` above it. Entries are sized to their names between [`TAB_MIN`]
//! and `tab-max-width`, as tabs are, and what does not fit folds into a "+N"
//! button with the most urgent status among them, by the title bar's own
//! [`tabs::fit`].
//!
//! Like [`crate::tabs`], nothing here holds state.

use crate::blockinfo::{BlockInfo, State};
use crate::icons::{self, Glyph};
use crate::menu::{self, Target};
use crate::panes::{rolled_up, urgency};
use crate::session::{Layer, Window};
use crate::sidebar::{font, rgb, status, tip, tokens, word};
use crate::tabs::{self, GAP, TAB_MIN};
use crate::theme::{metrics, space};
use crate::ui::Message;
use iced::widget::text::Wrapping;
use iced::widget::{button, container, row, text, tooltip};
use iced::{Alignment, Background, Border, Element, Length, Padding, Pixels, Point};
use std::collections::HashMap;
use std::sync::Arc;

/// The row's height, which is an entry's.
pub const HEIGHT: f32 = 26.0;
/// What the pane area gives up while the shelf shows.
pub const TAKES: f32 = HEIGHT + metrics::PANE_GAP;
/// The `floating` glyph, at the compact size.
const GLYPH: f32 = 12.0;
/// The status slot.
const SLOT: f32 = 16.0;
/// An entry's padding, `0 space-2 0 6px`, and its 1px border on both sides.
const PAD: (f32, f32) = (6.0, space::S2);
const BORDER: f32 = 2.0;

/// One minimized layer, as its entry shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub layer_id: String,
    /// The pane the entry is named for, which its menu's Dock and Close act on.
    pub block_id: String,
    /// The pane's name, with a count when the layer holds more than one
    /// ("lazygit +1").
    pub name: String,
    /// The most urgent status among the layer's panes.
    pub state: Option<State>,
}

/// The window's minimized layers, in the server's order. A layer with no
/// pane has nothing to name and nothing to restore, so it has no entry.
pub fn entries(window: &Window, info: &HashMap<String, Arc<BlockInfo>>) -> Vec<Entry> {
    window.minimized().filter_map(|layer| entry(window, layer, info)).collect()
}

fn entry(window: &Window, layer: &Layer, info: &HashMap<String, Arc<BlockInfo>>) -> Option<Entry> {
    // The layer's focused pane when the window says, else its first. The view
    // keeps no focus per layer, and a minimized layer never holds the
    // window's own.
    let named = layer
        .blocks
        .iter()
        .find(|block| window.focused_block_id.as_deref() == Some(block.block_id.as_str()))
        .or(layer.blocks.first())?;
    let label = info
        .get(&named.block_id)
        .map(|info| info.label())
        .filter(|label| !label.is_empty())
        .unwrap_or_else(|| "Terminal".to_owned());
    let name = match layer.blocks.len() {
        0 | 1 => label,
        many => format!("{label} +{}", many - 1),
    };
    let state = layer
        .blocks
        .iter()
        .filter_map(|block| rolled_up(info.get(&block.block_id)?).map(|(state, _)| state))
        .max_by_key(|state| urgency(*state));
    Some(Entry { layer_id: layer.layer_id.clone(), block_id: named.block_id.clone(), name, state })
}

/// What an entry needs to show all of a name this wide.
fn need(label_width: f32) -> f32 {
    BORDER + PAD.0 + GLYPH + GAP + label_width + GAP + SLOT + PAD.1
}

fn label_width(name: &str) -> f32 {
    tabs::measure(name, 13.0, 16.0, font(400))
}

/// Which entries show at `room` wide, and how wide each is drawn.
pub fn fit(entries: &[Entry], room: f32) -> tabs::Fit {
    let widths: Vec<f32> = entries
        .iter()
        .map(|entry| need(label_width(&entry.name)).clamp(TAB_MIN, metrics::TAB_MAX_WIDTH))
        .collect();
    tabs::fit(&widths, None, room, tabs::more_width)
}

/// The shelf, drawn from the window being shown.
pub(crate) struct Shelf {
    pub entries: Vec<Entry>,
    /// The width it has, which is the pane area's.
    pub width: f32,
    /// Where the row's top-left corner is in the window, for the "+N" menu.
    pub origin: Point,
    /// The "+N" menu is open.
    pub more_open: bool,
}

impl Shelf {
    pub fn view<'a>(self) -> Element<'a, Message> {
        let plan = fit(&self.entries, self.width);
        let mut line = row![].spacing(GAP).align_y(Alignment::Center);
        for &(index, width) in &plan.shown {
            line = line.push(chip(&self.entries[index], width));
        }
        if !plan.hidden.is_empty() {
            let shown: f32 = plan.shown.iter().map(|(_, width)| width + GAP).sum();
            let at = Point::new(self.origin.x + shown, self.origin.y);
            let hidden: Vec<&Entry> = plan.hidden.iter().map(|&index| &self.entries[index]).collect();
            line = line.push(more(&hidden, at, self.more_open));
        }
        container(line).width(Length::Fill).height(HEIGHT).clip(true).into()
    }
}

/// One entry: the `floating` glyph, the name and the status slot. A click
/// restores the layer; it has no × of its own, so a click meant to restore
/// can never end a program.
fn chip<'a>(entry: &Entry, width: f32) -> Element<'a, Message> {
    let tokens = tokens();
    let line = row![
        icons::glyph(Glyph::Floating, GLYPH, rgb(tokens.chrome_muted)),
        container(text(entry.name.clone()).size(13.0).line_height(Pixels(16.0)).font(font(400)).wrapping(Wrapping::None))
            .width(Length::Fill)
            .clip(true),
        status(entry.state, true),
    ]
    .spacing(GAP)
    .height(Length::Fill)
    .align_y(Alignment::Center);
    let face = button(line)
        .padding(Padding { top: 0.0, right: PAD.1, bottom: 0.0, left: PAD.0 })
        .width(width)
        .height(HEIGHT)
        .style(move |_, status| {
            let over = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                // Never dimmed: the name keeps its full contrast.
                background: over.then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(if over { tokens.fg } else { tokens.chrome_muted }),
                border: Border { color: rgb(tokens.line), width: 1.0, radius: metrics::RADIUS_POP.into() },
                ..button::Style::default()
            }
        })
        .on_press(Message::RestoreLayer(entry.layer_id.clone()));
    let words = match entry.state {
        Some(state) => format!("Restore {} \u{b7} {}", entry.name, word(state)),
        None => format!("Restore {}", entry.name),
    };
    let face = tip(crate::components::named(face, format!("Restore {}", entry.name)), words, tooltip::Position::Top);
    menu::context(face, Target::Minimized(entry.layer_id.clone()))
}

/// "+N": the entries that did not fit, with the most urgent status among
/// them. Its menu opens upward from the shelf.
fn more<'a>(hidden: &[&Entry], at: Point, open: bool) -> Element<'a, Message> {
    let tokens = tokens();
    let count = hidden.len();
    let worst = hidden
        .iter()
        .filter_map(|entry| entry.state.map(|state| (entry.name.clone(), state)))
        .max_by_key(|(_, state)| urgency(*state));
    let line = row![
        text(format!("+{count}")).size(13.0).line_height(Pixels(16.0)).font(font(400)).wrapping(Wrapping::None),
        icons::glyph(Glyph::ChevronDown, GLYPH, rgb(if open { tokens.fg } else { tokens.chrome_muted })),
        status(worst.as_ref().map(|(_, state)| *state), true),
    ]
    .spacing(GAP)
    .height(Length::Fill)
    .align_y(Alignment::Center);
    let ids = hidden.iter().map(|entry| entry.layer_id.clone()).collect();
    let face = button(line)
        .padding(Padding { top: 0.0, right: space::S1, bottom: 0.0, left: space::S2 })
        .height(HEIGHT)
        .style(move |_, status| {
            let lit = open || matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: lit.then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(if lit { tokens.fg } else { tokens.chrome_muted }),
                border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
                ..button::Style::default()
            }
        })
        .on_press(Message::Menu(menu::Msg::Open { target: Target::MoreMinimized(ids), at }));
    let noun = if count == 1 { "pane" } else { "panes" };
    let words = match worst {
        Some((name, state)) => format!("{count} more minimized {noun} \u{b7} {name} {}", word(state).to_lowercase()),
        None => format!("{count} more minimized {noun}"),
    };
    tip(face, words, tooltip::Position::Top)
}

/// The "+N" menu: the entries that did not fit, each with its status. Each
/// restores its layer, and a right-click on one opens that entry's own menu.
pub(crate) fn more_items(entries: &[Entry], ids: &[String]) -> Vec<Vec<menu::Item>> {
    let rows = ids
        .iter()
        .filter_map(|id| entries.iter().find(|entry| entry.layer_id == *id))
        .map(|entry| {
            menu::Item::new(entry.name.clone(), Message::RestoreLayer(entry.layer_id.clone()))
                .status(entry.state)
                .context(Target::Minimized(entry.layer_id.clone()))
        })
        .collect();
    vec![rows]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{LayerState, SessionView};

    fn fixture() -> SessionView {
        serde_json::from_str(include_str!("../tests/fixtures/view.json")).expect("the captured view")
    }

    #[test]
    fn only_minimized_layers_have_entries() {
        let mut view = fixture();
        let window = &mut view.windows[0];
        assert!(entries(window, &HashMap::new()).is_empty());

        window.layers[1].state = Some(LayerState::Minimized);
        let found = entries(window, &HashMap::new());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].layer_id, window.layers[1].layer_id);
        assert_eq!(found[0].block_id, window.layers[1].blocks[0].block_id);
        assert_eq!(found[0].name, "Terminal", "a pane with nothing known about it");
        assert_eq!(found[0].state, None);
    }

    #[test]
    fn a_layer_of_several_panes_counts_the_rest() {
        let mut view = fixture();
        let window = &mut view.windows[0];
        window.layers[1].state = Some(LayerState::Minimized);
        let extra = window.layers[0].blocks[0].clone();
        window.layers[1].blocks.push(extra);
        assert_eq!(entries(window, &HashMap::new())[0].name, "Terminal +1");
    }

    #[test]
    fn entries_that_do_not_fit_fold_into_more() {
        let entry = |id: &str| Entry {
            layer_id: id.to_owned(),
            block_id: id.to_owned(),
            name: id.to_owned(),
            state: None,
        };
        let all: Vec<Entry> = (0..6).map(|n| entry(&format!("pane {n}"))).collect();
        let roomy = fit(&all, 2000.0);
        assert_eq!(roomy.shown.len(), 6);
        assert!(roomy.hidden.is_empty());

        let narrow = fit(&all, 3.0 * TAB_MIN + 60.0);
        assert!(!narrow.hidden.is_empty());
        assert!(narrow.shown.iter().all(|(_, width)| *width >= TAB_MIN));
        assert_eq!(narrow.shown.len() + narrow.hidden.len(), 6);
    }
}
