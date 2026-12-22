# SplitLayout

The panes of one window, placed from the layout tree's `rect` fractions with `pane-gap` between them.

- **Provide:** the window's layers from `session.view`; each block's pixel rectangle is `rect` × the pane area, minus half a gap on each shared edge, snapped to whole device pixels.
- **Resizing:** the gap is the hit area. Dragging it calls `session.resize_pane` with the two blocks either side; the border moves when the next view arrives.
- **Dragging a border:** nothing is drawn in the gap. Over a gap the pointer turns into the resize cursor (left-right or up-down); while dragging, the panes follow on the next view.
- Keyboard resizing is a palette or bound action that moves the focused pane's border one step per press (`session.resize_pane`); it shows nothing extra.
- While the window has minimized floating panes, the MinimizedShelf takes 34px from the bottom of the pane area.
- **Moving a pane:** a tiled pane is dragged by its header, up to its controls; the pointer is an open hand over it and a closed one while dragging. The pane under the pointer is split evenly, and the dragged pane takes the half on the side of the nearest edge (`session.move_block`, once, on release). A floating pane can be split the same way.
- **The outline:** while dragging, a 2px `fg` outline with `pop-shadow-lg` shows the exact rectangle the pane will have after the drop, counting the space it leaves behind. It is hollow, because terminal text is never covered or tinted, and nothing else moves until the drop. Over its own place the outline is where the pane already is, and dropping there changes nothing.
- Escape, or letting go outside the panes, calls the move off. A zoomed pane and the layout's last pane can't be dragged.
- The gap stays empty `window-ground` except where that outline crosses it, so content never moves.
