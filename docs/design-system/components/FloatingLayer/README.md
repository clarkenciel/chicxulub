# FloatingLayer

A floating layer from `session.view`, drawn over the tiled layout at its `bounds`.

- **Provide:** the layer's bounds as fractions of the window, its blocks (often one), and its place in the layer order.
- A 2px `fg` border and `panel-shadow` set it apart; the header is its drag handle (`session.resize_layer` on release, never on every frame).
- Minimized layers are not drawn; list them in the palette as "Show <title>" at `opacity-hidden`.
- A floating zoom (`zoomed_block_id` that is not the tiled zoom) draws in front of everything.
- **Making one:** Float pane (`pane.float`, super+alt+enter) lifts the focused pane into a floating layer, or docks it if it already floats. Dock pane (`pane.dock`) puts it back beside the largest tiled pane, split the long way. New floating pane (`pane.new_floating`) opens a shell in a floating layer, in the focused pane's directory. `pane.dock` and `pane.new_floating` are this client's names.
- **Placement:** a new float takes the middle 70% of the window, and each one after it steps down and right so it never hides the one before. Floats always stay inside the window.
- **The layout's last pane does not float.** The server allows it, but then nothing can be placed back into the empty layout, because every method that places a block needs a block or split to anchor on. Rex for Mac refuses it too.
