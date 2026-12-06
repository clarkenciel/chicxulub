# FloatingLayer

A floating layer from `session.view`, drawn over the tiled layout at its `bounds`.

- **Provide:** the layer's bounds as fractions of the window, its blocks (often one), and its place in the layer order.
- A 2px `fg` border and `panel-shadow` set it apart; the header is its drag handle (`session.resize_layer` on release, never on every frame).
- Minimized layers are not drawn; list them in the palette as "Show <title>" at `opacity-hidden`.
- A floating zoom (`zoomed_block_id` that is not the tiled zoom) draws in front of everything.
