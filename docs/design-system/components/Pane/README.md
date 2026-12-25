# Pane

One terminal block: a header row and the terminal grid.

- **Provide:** the block's name, its Program Status, whether another client owns it, and the `Crosswords` grid to draw.
- **Naming:** `title` and `pwd` hold only what a program reported (OSC 0, OSC 7), and a shell without integration reports neither, so name from `com.superlogical.terminal.process` instead, in this order: a title a program set; else the running program and its directory ("hx — chicxulub"); else the directory alone (a shell at its prompt); else the shell's name. Name a process by `argv0`, not `name` (on NixOS `name` can be `coreutils`). A window's label wins over all of these when a person chose it; the server's generated one ("Window " and eight characters of its ID) does not.
- **New panes** (split right, split down, new tab, new floating pane) start in this pane's directory: the foreground process's, not the OSC 7 one. A directory that has gone is safe to pass; the shell starts at home.
- **Focused:** a 2px `fg` ring (border plus 1px shadow) and `fg` header text. Unfocused panes keep a 1px `line` border and `muted` header text. Never dim the terminal text itself: it must keep its own contrast.
- **Controls:** split right, split down, zoom, the kebab (⋮), close; a floating pane adds minimize before close (see FloatingLayer). The kebab, More, opens the header's ContextMenu under itself, left edges aligned. They show on hover and on the focused pane only, so the header stays quiet.
- **Header as a handle:** dragging a tiled pane's header moves the pane (see SplitLayout); a floating pane's header moves its layer (see FloatingLayer). A click still only focuses. A finger holds the header first, then slides.
- **Folded controls:** a pane narrower than 300px shows only the kebab and close. So does every pane while a finger is in use, at 36×32 each with a 2px gap; everything left out is in the kebab's menu. Holding a button and letting go opens the menu instead of pressing it.
- **Owner note:** when another client owns the block, its size follows that client. Say so with a dashed `rt-owner` chip: "Size from laptop". Clicking it calls `session.own_block` with `mode: "take"`.
- **Zoomed:** the pane fills the window; its border turns double so it never looks like a single-pane window.
- The grid sits `pane-inset` inside the border so the `radius-pane` corner never clips a glyph.
