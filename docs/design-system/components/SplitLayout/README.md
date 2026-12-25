# SplitLayout

The panes of one window, placed from the layout tree's `rect` fractions with `pane-gap` between them.

- **Provide:** the window's layers from `session.view`; each block's pixel rectangle is `rect` × the pane area, minus half a gap on each shared edge, snapped to whole device pixels.
- **Resizing:** the gap is the hit area. Dragging it calls `session.resize_pane` with the two blocks either side; the border moves when the next view arrives.
- **Dragging a border:** nothing is drawn in the gap. Over a gap the pointer turns into the resize cursor (left-right or up-down); while dragging, the panes follow on the next view.
- Keyboard resizing is a palette or bound action that moves the focused pane's border one step per press (`session.resize_pane`); it shows nothing extra.
- While the window has minimized floating panes, the MinimizedShelf takes 34px from the bottom of the pane area.
- **Moving a pane:** a tiled pane is dragged by its header, up to its controls; the pointer is an open hand over it and a closed one while dragging. The pane under the pointer is split evenly, and the dragged pane takes the half on the side of the nearest edge (`session.move_block`, once, on release). A floating pane can be split the same way.
- **The preview:** while dragging, every pane slides to where the drop would put it, the dragged one included, in 140ms and easing out. The dragged pane passes in front and carries `pop-shadow-lg`. The preview counts the space the pane leaves behind, so nothing moves again when the drop is made. Terminals keep their size until then, so programs aren't told to redraw while the pointer wanders. The side to drop on is read from where the panes were at rest, not from where they have slid to, or the preview would never settle.
- **By touch:** hold the header for 500ms, until the pane lifts on `pop-shadow-lg`, then slide. Without the hold, a slide on a header does nothing. A gap needs no hold, and a finger can take it from 8px either side, but not over a pane's controls.
- Over its own place the panes slide back to where they started, and dropping there changes nothing.
- Escape, a second finger, or taking the pane outside the pane area, slides everything back and calls the move off. So does a server that hasn't made the move within 2 seconds. A zoomed pane and the layout's last pane can't be dragged.
- The gap stays empty `window-ground`, except for the shadow of a pane being dragged, so content never moves by itself.
