//! Reusable primitives from the design system: the key chip, the button, and
//! the dialog the command palette, prompts and panels sit in.
//!
//! Every colour, size and weight comes from [`crate::theme`]; nothing here
//! names a number the tokens already have. Where iced 0.14 cannot say what the
//! CSS says, the substitute is described next to it.

use crate::icons;
use crate::palette::Piece;
use crate::theme::{
    self, BODY, HardShadow, KBD, POP_LABEL, PANE_TITLE, SMALL, TextStyle, Theme as Tokens, metrics,
    space,
};
use iced::advanced::renderer::Renderer as _;
use iced::advanced::widget::{Operation, Tree, tree};
use iced::advanced::{Clipboard, Layout, Shell, layout, overlay, renderer};
use iced::mouse::{self, Cursor};
use iced::widget::{Space, column, container, rich_text, row, span, text};
use iced::{
    Alignment, Background, Border, Color, Element, Event, Font, Length, Padding, Pixels, Rectangle,
    Renderer, Size, Theme, Vector,
};

/// How far a dialog sits below the top of the window.
pub const DIALOG_TOP: f32 = 40.0;
/// How far a primary button moves when pressed into its shadow.
const PRESS: f32 = 3.0;

/// The tokens every component reads. Only the dark theme exists.
pub fn tokens() -> Tokens {
    Tokens::dark()
}

fn rgb(rgb: crate::terminal::Rgb) -> Color {
    theme::color(rgb)
}

/// A line of text in one step of the type scale.
pub fn styled<'a>(content: impl text::IntoFragment<'a>, scale: TextStyle, color: Color) -> iced::widget::Text<'a> {
    text(content)
        .font(scale.font)
        .size(scale.size)
        .line_height(Pixels(scale.line_height))
        .color(color)
        .wrapping(text::Wrapping::None)
}

/// A line of 11px `muted` text: a category, a hint, a source.
pub fn muted<'a>(content: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    styled(content, SMALL, rgb(tokens().muted))
}

// ---------------------------------------------------------------------------
// Kbd
// ---------------------------------------------------------------------------

/// A key chip: mono 11/14 on `raised`, a 1px `line` border and a 2px bottom
/// edge.
///
/// iced's `Border` has one width for all four sides, so the chip is two boxes:
/// a `line` box with 1px, 1px, 2px, 1px of padding, and the `raised` face
/// inside it. The face leaves exactly a 1px border and a 2px bottom.
pub fn kbd<'a, M: 'a>(label: impl text::IntoFragment<'a>) -> Element<'a, M> {
    kbd_faded(label, 1.0)
}

/// A key chip at `alpha` of its own opacity, for one inside a disabled row.
/// (iced has no opacity of its own, so every colour of the chip is scaled.)
pub fn kbd_faded<'a, M: 'a>(label: impl text::IntoFragment<'a>, alpha: f32) -> Element<'a, M> {
    let tokens = tokens();
    let fade = move |color: Color| Color { a: color.a * alpha, ..color };
    let face = container(styled(label, KBD, fade(rgb(tokens.fg))))
        .padding(Padding { top: 1.0, right: space::S1, bottom: 0.0, left: space::S1 })
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(rgb(tokens.raised)))),
            border: Border { radius: (metrics::RADIUS_POP - 1.0).into(), ..Border::default() },
            ..container::Style::default()
        });
    container(face)
        .padding(Padding { top: 1.0, right: 1.0, bottom: 2.0, left: 1.0 })
        .style(move |_| container::Style {
            background: Some(Background::Color(fade(rgb(tokens.line)))),
            border: Border { radius: metrics::RADIUS_POP.into(), ..Border::default() },
            ..container::Style::default()
        })
        .into()
}

/// A binding as chips: one chip per key, in the order they are pressed. A
/// chord (`ctrl+shift+c`) is a single key, so a single chip.
pub fn kbd_keys<'a, M: 'a>(keys: &[String]) -> Element<'a, M> {
    let mut chips = row![].spacing(space::S2).align_y(Alignment::Center);
    for key in keys {
        chips = chips.push(kbd(key.clone()));
    }
    chips.into()
}

// ---------------------------------------------------------------------------
// Button
// ---------------------------------------------------------------------------

/// What a button is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The answer a dialog is for. One per dialog or notice.
    Primary,
    Secondary,
    /// Where something ends a program. Never filled.
    Danger,
}

/// A design-system button. Without `on_press` it is disabled.
pub struct Button<'a, M> {
    label: String,
    kind: Kind,
    small: bool,
    on_press: Option<M>,
    _lifetime: std::marker::PhantomData<&'a ()>,
}

impl<'a, M: Clone + 'a> Button<'a, M> {
    pub fn new(label: impl Into<String>, kind: Kind) -> Self {
        Self {
            label: label.into(),
            kind,
            small: false,
            on_press: None,
            _lifetime: std::marker::PhantomData,
        }
    }

    pub fn primary(label: impl Into<String>) -> Self {
        Self::new(label, Kind::Primary)
    }

    pub fn secondary(label: impl Into<String>) -> Self {
        Self::new(label, Kind::Secondary)
    }

    pub fn danger(label: impl Into<String>) -> Self {
        Self::new(label, Kind::Danger)
    }

    /// The notice and tray row's size: 24 high, 11px.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    pub fn on_press(mut self, message: M) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Whether it can be pressed. A disabled button is drawn at
    /// `opacity-disabled`.
    pub fn enabled(self, enabled: bool) -> Self {
        if enabled { self } else { Self { on_press: None, ..self } }
    }

    fn view(self) -> Element<'a, M> {
        let tokens = tokens();
        let kind = self.kind;
        let enabled = self.on_press.is_some();
        let (height, pad, scale) = if self.small {
            (24.0, space::S2, TextStyle { size: SMALL.size, line_height: SMALL.line_height, ..PANE_TITLE })
        } else {
            (32.0, space::S3, PANE_TITLE)
        };
        let scale = if kind == Kind::Primary {
            TextStyle { size: scale.size, line_height: scale.line_height, ..POP_LABEL }
        } else {
            scale
        };

        // Centred in the button's height, which `text` does by being as tall
        // as its parent.
        let label = text(self.label)
            .font(scale.font)
            .size(scale.size)
            .line_height(Pixels(scale.line_height))
            .wrapping(text::Wrapping::None)
            .height(Length::Fill)
            .align_y(Alignment::Center);

        let mut button = iced::widget::button(label)
            .height(Length::Fixed(height))
            .padding(Padding::from([0.0, pad]))
            .style(move |_, status| style(&tokens, kind, status));
        if let Some(message) = self.on_press {
            button = button.on_press(message);
        }

        // Pressing a primary button moves it into its shadow. A style can
        // drop the shadow but cannot move the box, so a wrapper does.
        let offset = if kind == Kind::Primary { Vector::new(PRESS, PRESS) } else { Vector::ZERO };
        Element::new(Pressable { inner: button.into(), offset, enabled })
    }
}

impl<'a, M: Clone + 'a> From<Button<'a, M>> for Element<'a, M> {
    fn from(button: Button<'a, M>) -> Self {
        button.view()
    }
}

/// One button's look in one state. `opacity-disabled` has no property in an
/// iced style, so a disabled button's colours are faded by that alpha instead.
fn style(tokens: &Tokens, kind: Kind, status: iced::widget::button::Status) -> iced::widget::button::Style {
    use iced::widget::button::Status;
    let disabled = status == Status::Disabled;
    let fade = |color: Color| {
        if disabled { Color { a: color.a * metrics::OPACITY_DISABLED, ..color } } else { color }
    };
    let faded_shadow = |shadow: HardShadow| iced::Shadow {
        color: fade(shadow.to_iced().color),
        ..shadow.to_iced()
    };
    let border = |color: Color| Border {
        color: fade(color),
        width: 2.0,
        radius: metrics::RADIUS_POP.into(),
    };
    let hovered = matches!(status, Status::Hovered | Status::Pressed);
    match kind {
        Kind::Primary => iced::widget::button::Style {
            background: Some(Background::Color(fade(rgb(tokens.pop_yellow)))),
            text_color: fade(rgb(tokens.pop_ink)),
            border: border(rgb(tokens.fg)),
            // Pressed, it has moved onto where the shadow was.
            shadow: if status == Status::Pressed {
                iced::Shadow::default()
            } else {
                faded_shadow(tokens.pop_shadow_sm)
            },
            ..iced::widget::button::Style::default()
        },
        Kind::Secondary => iced::widget::button::Style {
            background: None,
            text_color: fade(rgb(tokens.fg)),
            border: border(if hovered { rgb(tokens.fg) } else { rgb(tokens.line) }),
            ..iced::widget::button::Style::default()
        },
        Kind::Danger => iced::widget::button::Style {
            background: None,
            text_color: fade(rgb(tokens.danger)),
            border: border(rgb(tokens.danger)),
            ..iced::widget::button::Style::default()
        },
    }
}

/// Draws its child moved by `offset` while the left button is held on it.
///
/// Everything else is the child's: layout, events, and the style it picks for
/// being pressed.
struct Pressable<'a, M> {
    inner: Element<'a, M>,
    offset: Vector,
    enabled: bool,
}

impl<'a, M> iced::advanced::Widget<M, Theme, Renderer> for Pressable<'a, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.inner.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.inner.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let held = tree.state.downcast_mut::<bool>();
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
                if self.enabled && cursor.is_over(layout.bounds()) =>
            {
                *held = true;
                shell.request_redraw();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if *held => {
                *held = false;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        let pressed = *tree.state.downcast_ref::<bool>() && cursor.is_over(layout.bounds());
        let draw = |renderer: &mut Renderer| {
            self.inner.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
        };
        if pressed {
            renderer.with_translation(self.offset, draw);
        } else {
            draw(renderer);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.inner.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}

impl<'a, M: 'a> From<Pressable<'a, M>> for Element<'a, M> {
    fn from(pressable: Pressable<'a, M>) -> Self {
        Element::new(pressable)
    }
}

// ---------------------------------------------------------------------------
// The dialog shell
// ---------------------------------------------------------------------------

/// `.rt-dialog`: 560 wide, `bg`, a 1px `line` border, `radius-pane`, clipped.
///
/// `shadow` is the one thing that varies by purpose: `panel_shadow` for
/// panels the person opened to look at, `accent_shadow` for the command
/// palette and for a prompt, whose blue offset marks a surface waiting on an
/// answer.
pub fn dialog<'a, M: 'a>(content: impl Into<Element<'a, M>>, shadow: HardShadow) -> Element<'a, M> {
    dialog_sized(content, shadow, metrics::PALETTE_WIDTH)
}

/// The same shell at another width, for a panel with a table in it.
pub fn dialog_sized<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    shadow: HardShadow,
    width: f32,
) -> Element<'a, M> {
    let tokens = tokens();
    container(content)
        .width(Length::Fixed(width))
        .clip(true)
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.bg))),
            border: Border {
                color: rgb(tokens.line),
                width: 1.0,
                radius: metrics::RADIUS_PANE.into(),
            },
            shadow: shadow.to_iced(),
            ..container::Style::default()
        })
        .into()
}

/// A dialog over the window: centred across, [`DIALOG_TOP`] from the top.
pub fn floating<'a, M: 'a>(dialog: Element<'a, M>) -> Element<'a, M> {
    container(dialog)
        .padding(Padding { top: DIALOG_TOP, ..Padding::ZERO })
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Start)
        .into()
}

/// One pixel of `line` across, the bottom border of a row.
pub fn rule<'a, M: 'a>() -> Element<'a, M> {
    let tokens = tokens();
    container(Space::new())
        .width(Length::Fill)
        .height(Length::Fixed(1.0))
        .style(move |_| container::Style {
            background: Some(Background::Color(rgb(tokens.line))),
            ..container::Style::default()
        })
        .into()
}

/// A row 44 tall with only a 1px `line` bottom border, padded 16 at the
/// sides. (`Border` has one width for every side, so the bottom edge is a
/// rule below a 43px row.)
pub fn bottom_bordered<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    column![
        container(content)
            .width(Length::Fill)
            .height(Length::Fixed(SEARCH_HEIGHT - 1.0))
            .padding(Padding::from([0.0, space::S4]))
            .align_y(Alignment::Center),
        rule(),
    ]
    .into()
}

/// The palette's search row and the prompt's question row.
pub const SEARCH_HEIGHT: f32 = 44.0;
/// A list row.
pub const ROW_HEIGHT: f32 = 32.0;
/// The prompt's footer.
pub const FOOTER_HEIGHT: f32 = 28.0;
/// The prompt's pointer slot.
pub const POINTER_SLOT: f32 = 15.0;

/// A text field with nothing around it: it sits inside a row that has the
/// border, and takes `fg`, `muted` and the selection colours from the tokens.
pub fn bare_input<'a, M: Clone + 'a>(placeholder: &str, value: &str) -> iced::widget::TextInput<'a, M> {
    let tokens = tokens();
    iced::widget::text_input(placeholder, value)
        .font(BODY.font)
        .size(BODY.size)
        .line_height(Pixels(BODY.line_height))
        .padding(0)
        .style(move |_, _| iced::widget::text_input::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            icon: rgb(tokens.muted),
            placeholder: rgb(tokens.muted),
            value: rgb(tokens.fg),
            selection: rgb(tokens.selection_bg),
        })
}

// ---------------------------------------------------------------------------
// List rows
// ---------------------------------------------------------------------------

/// Which list a row belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    /// The command palette: the selected row is boxed and ringed.
    Palette,
    /// A prompt's choices: the selected row has no box, goes bold and gets the
    /// pointer arrow. `marked` is a choice already made in a `multiple` pick.
    Pick { marked: bool },
}

/// One row of a list.
pub struct ListRow<'a, M> {
    pub kind: Rows,
    pub title: Vec<Piece>,
    /// The category (and source) in the palette, the subtitle in a pick.
    pub label: String,
    /// A pick's detail, after the label.
    pub detail: String,
    /// The first key bound to it, one chip per key.
    pub keys: Vec<String>,
    pub selected: bool,
    pub on_press: M,
    pub _lifetime: std::marker::PhantomData<&'a ()>,
}

impl<'a, M: Clone + 'a> ListRow<'a, M> {
    pub fn view(self) -> Element<'a, M> {
        let tokens = tokens();
        let selected = self.selected;
        let pick = matches!(self.kind, Rows::Pick { .. });

        let bold = Font { weight: iced::font::Weight::Bold, ..BODY.font };
        let plain: String = self.title.iter().map(|piece| piece.text.as_str()).collect();
        let spans: Vec<iced::widget::text::Span<'a, (), Font>> = self
            .title
            .into_iter()
            .map(|piece| {
                // Matched letters are weight 700 and underlined, in the same
                // colour with no background. A chosen pick row is all 700.
                // TODO: CSS offsets the underline by 2px; iced's span has an
                // underline and no offset, so it sits where the font puts it.
                let heavy = piece.matched || (pick && selected);
                span(piece.text)
                    .font(if heavy { bold } else { BODY.font })
                    .size(BODY.size)
                    .line_height(Pixels(BODY.line_height))
                    .color(rgb(tokens.fg))
                    .underline(piece.matched)
            })
            .collect();
        // TODO: iced's text has no ellipsis, so a title too long for its row
        // is cut by the clip rather than ending in "…".
        let title = container(Element::from(Labelled {
            inner: rich_text(spans).wrapping(text::Wrapping::None).width(Length::Shrink).into(),
            label: plain,
        }))
        .width(Length::Fill)
        .clip(true);

        let mut line = row![]
            .spacing(space::S2)
            .align_y(Alignment::Center)
            .height(Length::Fill);
        if pick {
            // A fixed slot, empty on the other rows, so nothing shifts.
            let slot: Element<'a, M> = if selected {
                icons::pointer(&tokens)
            } else {
                Space::new().into()
            };
            line = line.push(container(slot).width(Length::Fixed(POINTER_SLOT)));
        }
        line = line.push(title);
        if !self.label.is_empty() {
            line = line.push(muted(self.label));
        }
        if !self.detail.is_empty() {
            line = line.push(muted(self.detail));
        }
        if let Rows::Pick { marked: true } = self.kind {
            line = line.push(styled("\u{2713}", SMALL, rgb(tokens.accent)));
        }
        if !self.keys.is_empty() {
            line = line.push(kbd_keys(&self.keys));
        }

        // A pick's rows start 8 in, the arrow's slot taking the rest.
        let padding = if pick {
            Padding { left: space::S2, right: space::S3, ..Padding::ZERO }
        } else {
            Padding::from([0.0, space::S3])
        };
        let boxed = selected && !pick;
        iced::widget::button(line)
            .width(Length::Fill)
            .height(Length::Fixed(ROW_HEIGHT))
            .padding(padding)
            .on_press(self.on_press)
            .style(move |_, _| iced::widget::button::Style {
                // `raised` and a 1px inset `fg` ring. A border is drawn inside
                // the box, which is what an inset ring is.
                background: boxed.then(|| Background::Color(rgb(tokens.raised))),
                text_color: rgb(tokens.fg),
                border: Border {
                    color: rgb(tokens.fg),
                    width: if boxed { 1.0 } else { 0.0 },
                    radius: metrics::RADIUS_POP.into(),
                },
                ..iced::widget::button::Style::default()
            })
            .into()
    }
}

/// A list's padding: 4 all round.
pub fn list<'a, M: 'a>(rows: iced::widget::Column<'a, M>) -> Element<'a, M> {
    container(rows).padding(space::S1).width(Length::Fill).into()
}

// ---------------------------------------------------------------------------
// Prompt row and footer
// ---------------------------------------------------------------------------

/// The prompt's question row: the question in 600 `fg`, a `›` in 400 `muted`
/// with an 8px left margin, then the field, which fills.
pub fn question_row<'a, M: 'a>(question: &str, field: Element<'a, M>) -> Element<'a, M> {
    let tokens = tokens();
    let question = styled(question.to_owned(), PANE_TITLE, rgb(tokens.fg));
    let chevron = container(styled("\u{203a}", BODY, rgb(tokens.muted)))
        .padding(Padding { left: space::S2, ..Padding::ZERO });
    bottom_bordered(
        row![row![question, chevron].align_y(Alignment::Center), field]
            .spacing(space::S2)
            .align_y(Alignment::Center)
            .into(),
    )
}

/// The footer: 28 tall, right-aligned, 12 between hints. Each hint is a chip
/// with a 4px margin after it, then its word.
pub fn footer<'a, M: 'a>(hints: &[(&str, String)]) -> Element<'a, M> {
    let mut line = row![Space::new().width(Length::Fill)]
        .spacing(space::S3)
        .align_y(Alignment::Center);
    for (key, word) in hints {
        line = line.push(
            row![kbd(key.to_string()), Space::new().width(Length::Fixed(space::S1)), muted(word.clone())]
                .align_y(Alignment::Center),
        );
    }
    container(line)
        .width(Length::Fill)
        .height(Length::Fixed(FOOTER_HEIGHT))
        .padding(Padding::from([0.0, space::S4]))
        .align_y(Alignment::Center)
        .into()
}

// ---------------------------------------------------------------------------
// Rich text that can be found
// ---------------------------------------------------------------------------

/// Passes a child through unchanged and tells an `operate` pass what text it
/// shows.
///
/// iced's `rich_text` reports nothing to an operation, so a row title made of
/// spans is invisible to anything that looks for text by content, a test
/// included. The label here is the title as one string.
struct Labelled<'a, M> {
    inner: Element<'a, M>,
    label: String,
}

impl<'a, M> iced::advanced::Widget<M, Theme, Renderer> for Labelled<'a, M> {
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.inner)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.inner));
    }

    fn size(&self) -> Size<Length> {
        self.inner.as_widget().size()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.inner.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.text(None, layout.bounds(), &self.label);
        self.inner.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.inner.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: Cursor,
        viewport: &Rectangle,
    ) {
        self.inner.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
    }
}

impl<'a, M: 'a> From<Labelled<'a, M>> for Element<'a, M> {
    fn from(labelled: Labelled<'a, M>) -> Self {
        Element::new(labelled)
    }
}

/// A vertical scrollable whose bar is a thin line at the edge, so it does not
/// sit over a selected row's ring.
pub fn scroll<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> iced::widget::Scrollable<'a, M> {
    use iced::widget::scrollable::{Direction, Scrollbar};
    iced::widget::scrollable(content)
        .direction(Direction::Vertical(Scrollbar::new().width(4).scroller_width(4).margin(0)))
}

/// Gives `inner` a name an `operate` pass can find, without changing how it
/// looks or behaves: the stand-in for an accessible name, which iced 0.14 has
/// no attribute for. A control drawn as a glyph is found, and clicked, by it.
pub fn named<'a, M: 'a>(inner: impl Into<Element<'a, M>>, label: impl Into<String>) -> Element<'a, M> {
    Element::new(Labelled { inner: inner.into(), label: label.into() })
}
