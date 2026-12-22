# Notice

A raised box floating in the bottom-right corner of the window, set off by a hard Memphis drop shadow rather than a heavy border, for something about the connection or the session, with the action that fixes it.

- **Provide:** a one-line title (a bold lead when it helps), optional detail text, at most one action, and what dismissing means for it.
- **Width:** fixed at `notice-width` (360px). The title is one line and truncates with an ellipsis; the full text is in the expanded view.
- **Collapsed** (the default): the title, a chevron to expand, and × to dismiss. **Expanded:** the title, then the detail in `muted` and the action as a secondary button, right-aligned. The chevron flips; nothing animates.
- **Dismiss** hides the notice from the corner, not its cause: it stays in the NotificationTray behind the title-bar bell while the cause is active. It returns to the corner only if the cause changes (a new disconnect, a new restart). A dismissed connection-lost notice also leaves the host dot's `danger` ring as the reminder.
- **Update in place.** Each notice is keyed by its cause (the connection, a restart's `instance_id`, a pane). When the state behind it changes while it is still shown or in the tray, such as a retry count, a countdown or "reconnected", update that notice's text in place; never push a second notice for the same cause. An update doesn't reopen a dismissed notice.
- **Default** (anything informational): `raised` with a 1px `line` border and the neutral `panel-shadow`. **Danger** (connection lost, server refused): a hard 3px `danger` offset shadow and a `danger` lead, and it opens expanded. Red is kept for errors; no other colour.
- **Reconnecting** says what the client knows: "Attempt 3; next try in 2s", the wait at the time, not a ticking countdown. There is no "of N", because the client never gives up. Retry now cuts the wait short.
- **At startup**, a pane that is already blocked is not news: its notice goes to the tray dismissed, so the bell lights but nothing toasts. Only a change the client watched toasts.
- Uses: connection lost and reconnecting; a server restart (`instance_id` changed) with Program Resume records to review; a grid that may have drifted from the server's, with Resync; an API revision the client doesn't support.
- **Placement:** notices float in the bottom-right corner of the window (`rt-toasts`), above the panes and below the palette and prompts, newest at the bottom, `space-4` from the edges. The pane layout never moves for them. While the MinimizedShelf shows, they sit `space-4` above it.
- Each stays until its cause clears (reconnected, records reviewed, resynced), the person acts on it, or they dismiss it. When the cause clears it leaves the corner and the tray together.
