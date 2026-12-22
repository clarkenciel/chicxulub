# MinimizedShelf

The row under the panes where minimized floating layers wait, one entry each, so a hidden pane is always named and one click away. Built (`src/shelf.rs`), except the two gaps marked below.

- **Provide:** the active window's layers whose `state` is `minimized`, in the server's layer order, each with its name and the most urgent Program Status among its panes.
- **When it shows:** only while the active window has a minimized layer. It never shows empty, and the other tabs' minimized panes are not on it: their status reaches the tab's own status slot.
- **Size:** 26px high plus a `pane-gap` above it, so the pane area gives up 34px. The terminals resize once when the first pane is minimized and once when the last comes back; entries in between change nothing. The panes still fill the rest, and floating bounds stay fractions of the pane area.
- **Entry** (`ms-chip`): the `floating` icon at 12px, the pane's name (see Pane for the order; a layer with several panes takes its last focused pane's name and a count, "lazygit +1"), then a 16px status slot. A 1px `line` border, `chrome-muted` text, `raised` fill and `fg` text on hover. Never dimmed: the text must keep 4.5:1. From 96px to `tab-max-width`; a longer name ends in an ellipsis and its tooltip gives all of it.
- **Restoring:** a click, or Enter on a focused entry, calls `session.set_layer_state` with `state: "normal"` and `focus: true`, which also raises the layer and returns it to its old bounds. Going to a minimized pane any other way (the palette, a notice's action, a sidebar row) restores it the same way.
- **Right-click:** Restore pane, Dock pane, Restore all panes · Rename… · Close pane. Not built: Rename…, since panes have no names of their own to give yet (the pane header's menu has none either). An entry has no × of its own, so a click meant to restore can't end a program.
- **Overflow:** when entries no longer fit at 96px, the last ones fold into a **+N** button (`ht-more`) that carries their most urgent status and opens a menu upward, in the context menu's look.
- **Keyboard:** Tab reaches the shelf after the panes' controls, the left and right arrows move along it, Escape returns to the terminal. Not built: the client gives keyboard focus only to text fields so far, never to a button in the chrome. The entries are reached by `pane.restore_floating` and the palette meanwhile.
- **With other things:** notices sit above the shelf, never on it. A zoomed pane leaves the shelf in place, so a blocked program stays visible. With VerticalTabs the shelf sits under the panes only, not the sidebar.
- **Shared state:** the server holds it, so a pane minimized here is minimized on every client, and one minimized from another client appears here.
- Nothing animates: the entry appears and the layer goes in one redraw.
