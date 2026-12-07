# TitleBar

The window's top row: session and host on the left, empty draggable space, then the notification bell, the palette button and the window controls on the right.

- **Palette button:** a fat `>_` prompt glyph, solid `chrome-muted` like the bell (class `rt-palbtn`), tooltip "Command palette (ctrl+shift+p)". Not a magnifier: it opens the command palette, not a search of terminal output.

- **Provide:** the session label, the server's host label and client count from `session.list_clients`, and the window state from the compositor.
- **Integrated chrome (default):** the app asks KWin for no server-side decoration and draws this row itself. Dragging empty title bar space starts an interactive move (`xdg_toplevel.move`); double-click maximizes; right-click opens the window menu (`show_window_menu`).
- **What KWin allows:** on Wayland it supports both decoration modes and defaults to server-side, but honours a client that asks for client-side (`xdg-decoration`). From iced: open the window with `decorations: false`, move with `window::drag`, resize with `window::drag_resize`, and minimize/maximize/close through `window::` tasks. Frameless means two jobs come back to us: invisible resize edges (about 6px) around the window, and the window's own shadow, since KWin doesn't add one to an undecorated Wayland window. Check `decorations: false` turns off winit's fallback title bar.
- **Window controls** follow Plasma's default order and side: minimize, maximize, close, at the right edge. They are drawn to match the system's window decoration, not the Memphis set, so the window looks like every other window on the desktop: for Breeze, round `raised` buttons with thin line glyphs (a down chevron, a diamond, an ×); close fills `danger` on hover. Read the order and side from the desktop's settings (on Plasma, KWin's decoration button layout) rather than hard-coding them. This is what Firefox does: it draws its own title bar but takes the buttons' look and layout from the system theme. Close turns `danger` on hover.
- **No horizontal tabs for now.** Sessions and their tabs live in the VerticalTabs sidebar; how (or whether) a horizontal tab strip comes back is undecided.
- **System chrome (setting):** keep KWin's own title bar and drop this row's window controls.
- The bell opens the NotificationTray. It is always there: neutral grey when nothing is relevant, yellow while some notice still is.
- The host dot is solid `fg` when connected and a `danger` ring while the connection is lost.
- **The host block is the settings button.** Clicking the dot and server name (or Enter/Space when focused) opens settings. It is one button with a `raised` hover fill and the usual focus ring; its tooltip and accessible name say "Settings". In the collapsed VerticalTabs rail, the dot alone does the same.
