# SplitLayout

The panes of one window, placed from the layout tree's `rect` fractions with `pane-gap` between them.

- **Provide:** the window's layers from `session.view`; each block's pixel rectangle is `rect` × the pane area, minus half a gap on each shared edge, snapped to whole device pixels.
- **Resizing:** the gap is the hit area. Dragging it calls `session.resize_pane` with the two blocks either side; the border moves when the next view arrives.
- **Dragging a border:** nothing is drawn in the gap. Over a gap the pointer turns into the resize cursor (left-right or up-down); while dragging, the panes follow on the next view.
- Keyboard resizing is a palette or bound action that moves the focused pane's border one step per press (`session.resize_pane`); it shows nothing extra.
- While the window has minimized floating panes, the MinimizedShelf takes 34px from the bottom of the pane area.
- The gap stays empty `window-ground` at all times, so content never moves.
