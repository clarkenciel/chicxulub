# Pane

One terminal block: a header row and the terminal grid.

- **Provide:** the block's title (`com.superlogical.terminal.title`, else the foreground process name), its working directory (`pwd`), its Program Status, whether another client owns it, and the `Crosswords` grid to draw.
- **Focused:** a 2px `fg` ring (border plus 1px shadow) and `fg` header text. Unfocused panes keep a 1px `line` border and `muted` header text. Never dim the terminal text itself: it must keep its own contrast.
- **Controls:** split right, split down, zoom, close. They show on hover and on the focused pane only, so the header stays quiet.
- **Owner note:** when another client owns the block, its size follows that client. Say so with a dashed `rt-owner` chip: "Size from laptop". Clicking it calls `session.own_block` with `mode: "take"`.
- **Zoomed:** the pane fills the window; its border turns double so it never looks like a single-pane window.
- The grid sits `pane-inset` inside the border so the `radius-pane` corner never clips a glyph.
