# NotificationTray

The bell in the title bar and the list behind it: every Notice that is still relevant, so one cleared from the corner can be found again.

- **Provide:** the current notices, each with its cause key, title, lead, kind (default or danger) and action.
- **Bell:** a `rt-winctl` button left of the palette button, in the title bar or the VerticalTabs control row. The bell is a solid, chunky Memphis shape tilted −14° (a dome with a flared lip, a round knob and a separate round clapper), always present. Idle (nothing in the tray) it is neutral `chrome-muted`, `fg` on hover; while the tray holds at least one notice it turns `pop-yellow` (with a 1px `pop-ink` edge on light grounds, where yellow alone is too faint). Static, so the tilt reads as a pose, not a ring. There is no count: the colour is the signal. Accessible name "Notifications".
- **What it holds:** every notice whose cause is still active, whether it is showing in the corner or was dismissed. Dismissing a toast only hides it from the corner; it stays here. A notice leaves the tray when its cause clears (reconnected, records reviewed, resynced), and only then.
- **Panel:** `notice-width` wide, dropping from the bell, on `bg` with a 1px `line` edge and `panel-shadow`. A header ("Notifications"; no count, since being listed already means a notice is relevant), then one 32px row per notice, newest first: the one-line title (danger lead in `danger`) and its action as a small secondary button. Clicking a row's title brings the notice back to the corner, expanded.
- Rows update in place with their notice (see Notice), so a retry count changes in the row rather than adding a row.
- Escape or a click outside closes the panel. Nothing animates.
- Empty: "Nothing needs you right now."
- **Done rows** (built): a pane whose program is done is listed after everything else under a small `muted` "Done" heading, with a Clear button; its title goes to the pane. Done rows never toast and never light the bell, and with only done rows the panel still opens with "Nothing needs you right now." They stay until the pane is focused or cleared (one row, or all of them with Clear Done, `client.notices.clear_done`), and come back once the program finishes again.
- **Order:** blocked panes, then errors, then every other notice, newest first within each, then the done rows.
- Known difference in the client: a row's hover colour stops while the pointer is over its action button.
