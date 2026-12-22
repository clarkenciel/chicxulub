# PanelIcon

Rex Terminal's item in the Plasma system tray: a monochrome glyph that gets a yellow dot when something needs you. Right-click opens a short menu, and left-click opens the Inbox and Sessions popup. It is the NotificationTray's list, reachable without the window. All of it is built in this client except typing into the preview (see the end of this card).

- **Provide:** the Notices model (the same one the bell reads), the session list with each session's most urgent status, and a data stream for the one pane being previewed.
- **Protocol:** a StatusNotifierItem on the session bus, with its menu over `com.canonical.dbusmenu`. Plasma draws the icon, tooltip and menu. Rex Terminal draws only the popup.

## The icon

- **Glyph:** `rex-terminal-symbolic` from AppIcon, at 22px. It uses KDE's `current-color-scheme` stylesheet, so Plasma recolours it for the panel.
- **Needs you:** `rex-terminal-attention-symbolic` is the same glyph with a solid `pop-yellow` dot (r 3.75) at the top right. The dot has a 1px `pop-ink` edge, and a gap is cut into the card behind it. This is the only fixed colour in the glyph. It matches the lit bell, and the dot is a shape, so colour isn't the only signal. Set it as `AttentionIconName` and switch `Status` to `NeedsAttention`.
- **What lights it:** the same items that light the bell: a blocked pane, an error, or any notice. A Done pane never lights it, because it isn't asking for anything.
- **Status:** `Active` at rest, so it stays visible as Zellij's does, and `NeedsAttention` while something needs you. Plasma's own tray settings decide whether to hide it, so the app has no "Hide icon" item.
- **Tooltip:** the title is "Rex Terminal". The body names up to three items that need you, in words and in urgency order ("Blocked: claude in web"), then "and N more". At rest it says the host and "Nothing needs you right now." There's no count on the icon.
- **Clicks:** left-click (`Activate`) toggles the popup on the Inbox tab. Middle-click (`SecondaryActivate`) shows the main window. Right-click opens the menu. Scrolling does nothing.

## The menu (right click)

Plasma draws the menu, so it looks like every other tray menu, and ContextMenu's look doesn't apply. It follows ContextMenu's rules where they make sense: every item is a keymap action, there are no submenus, and Quit goes last after a separator. It shows no key chips, because window shortcuts don't work from the panel.

1. Show inbox · Show sessions
2. Show Rex Terminal · New session · Clear done (disabled when there is nothing done)
3. Settings…
4. Quit

Some Zellij items are left out on purpose. Plasma's Do Not Disturb and per-app notification settings cover "Pause notifications" and "Notifications". Plasma's tray settings cover "Hide icon". "Detach all" and "stop all sessions" don't apply: sessions live on the Rex server, so quitting the client never stops them, and the menu says only "Quit".

## The popup (left click)

- **Window:** a separate undecorated window, 880 × 520. It has the main window's look: `window-ground` with blur, `radius-pane` and `panel-shadow`, and it follows the light or dark theme. The top row is `titlebar-height` high. It holds two `rt-tab`s, Inbox and Sessions, with no counts. Then come the host block and a close button.
- **Body:** a 320px list on `bg` with a 1px `line` edge on the left, and a read-only Pane on the right that shows the selected item's live screen. The preview shows the newest rows that fit, never scaled, and its header says how much is shown ("last 12 rows of 120×40"). Terminal text stays at full contrast.
- **Rows:** 32px `rt-item`s, as in the palette. Each row has the status icon, the program in `fg`, its title or message in `muted`, and the session name at the right in `small`. The selected row is `raised` with a 1px `fg` inset ring and the `accent` arrow.
- **Inbox groups:** **Needs you** lists blocked panes, then errors, then notices, newest first in each. A danger notice keeps its `danger` lead. **Done** comes last. A footnote says working panes are listed under Sessions.
- **Sessions:** one row per session with its most urgent status (VerticalTabs' rule). "shown" marks the session the main window shows, and "New session" is the last row. The preview is the session's last focused pane.
- **Keys** are shown in a 32px footer as `rt-kbd` chips. They come from `client.keymap`:
  - enter goes to the pane (or opens the session) and brings the main window forward.
  - alt+enter lets you type in the preview, which gets the focused pane ring. esc gives the keyboard back to the list.
  - c clears a Done row.
  - tab switches tabs.
  - esc closes the popup.
  - The arrow keys move the selection.
- **Closing:** esc, the × button, another click on the icon, or losing focus closes the popup, as with Plasma's own popups. Only one popup is open at a time. Nothing animates.
- **Empty:** "Nothing needs you right now.", the same words as the bell's tray.

## Closing the main window

Decided (danny, 2026-12-19): while the panel icon is on, closing the main window hides it, and the client keeps running in the panel. The icon, the inbox and the sessions stay live. Quit in the menu ends the client. A setting turns the icon off, and closing the window then quits as it does today.

## How it fits the NotificationTray

One list, two views. The Notices model is the only source. The bell's panel is the small view inside the window, and the popup is the larger view with a preview. Both list the same rows in the same order with the same actions, and clearing a row in one view clears it in the other. Taking this on changes the model in three ways:

1. **Error panes join the list** as a pane cause, with the same rules as blocked ones (open question 5 in the notifications plan). Built.
2. **Done panes join the list.** They stay until the pane is focused or you clear them, which matches StatusBadge's "until the pane is focused". They are listed but never light the bell or the icon. The bell's panel shows them under a Done heading. Built.
3. **"Clear" applies only to Done rows.** A row under Needs you leaves only when its cause clears, so the list still describes the present and isn't a log. This is why there's "Clear done" instead of Zellij's "Clear all notifications". Built, as the Clear Done action (`client.notices.clear_done`).

## Building it (notes, unverified)

- `ksni` implements StatusNotifierItem and dbusmenu over zbus. Check that it can share the zbus 5 already in the lockfile.
- The popup is a second iced window, opened in daemon mode. Before calling `Activate`, Plasma passes an XDG activation token (`ProvideXdgActivationToken`, a KDE extension). winit applies a token when it creates a window, so a new popup can take focus. Going to a pane still has to raise the main window, which is the open problem in the notifications plan.
- On Wayland the app can't place its own window next to the panel. KWin places the popup. If that looks wrong, a layer-shell surface (KWin supports `zwlr_layer_shell_v1`) could anchor it to the panel's edge, at the cost of a second windowing path.
- The preview opens one data stream for the selected block while the popup is open, and closes it when the selection moves away. A background session has no grid until then.

## In this client (chicxulub)

Built: the item, its two glyphs, the tooltip, the menu, closing the window into the panel, and the popup. Not yet built: Alt+Enter, typing into the preview.

- **Names:** the item's id is `chicxulub` and its title "Chicxulub", and the menu says "Show Chicxulub", for the same reason as AppIcon's desktop id. The glyphs are `chicxulub-symbolic` and `chicxulub-attention-symbolic` in `hicolor/symbolic/apps`. **Install them where Plasma looks** (`$XDG_DATA_HOME/icons` or an `icons` dir on `XDG_DATA_DIRS`). Only an icon Plasma finds by name there follows the panel's colours. If they aren't installed, the item sets `IconThemePath` to `share/icons` beside the binary, or to the source tree's `assets/icons`, so the glyph still shows. But Plasma then draws it with a loader of its own that leaves the file's fallback `#232629`, which is dark on a dark panel. This was seen with the Sweet Plasma theme over Breeze Dark.
- **The attention glyph has no mask.** Plasma draws tray icons with QtSvg, which does not support `<mask>`, so the gap behind the dot is an open card outline that stops where the r 5.25 circle would cut it. Both glyphs carry KDE's `current-color-scheme` stylesheet so Plasma recolours them.
- **`ksni` on async-io.** It shares the zbus 5 build iced already has (through mundy, also async-io). The tokio feature would switch that shared zbus to tokio.
- **A daemon.** The client runs as an iced daemon, so it lives on with no window. Closing the window while the item is on the bus destroys the window. Raise Window (`client.window.show`, the menu's "Show Chicxulub", or a middle click) opens a new one at the old size. A Wayland window can't be hidden, and a newly created window is what KWin lets come forward. With the icon off, or with no tray to register with, closing quits as before.
- **Toggle Panel Icon** (`client.panel_icon.toggle`) is the setting. It is remembered per client and on by default. A `--screenshot` run never shows the icon.
- **While the window is in the panel, no pane counts as being looked at,** so a blocked focused pane raises its notice and lights the icon.
- **The popup is a window of its own** (`src/popup.rs`): undecorated, 880 × 520, with the main window's ground and blur, and placed by KWin, because a Wayland client can't place a window. A left click on the icon opens it on the Inbox, and another left click closes it. Show inbox and Show sessions open it on that tab, or switch the tab of the one already open. It closes on Esc, on its × button, when a row is opened, and when it loses the keyboard. It opens even while the main window is in the panel. Opening a row brings the main window forward, or opens a new one.
- **The Inbox is the bell's list,** read from the same `Notices`. Pressing `c` on a done row clears it from both. The Sessions tab gives one row per session, with its most urgent status and its focused pane's name. The shown session is marked "shown", and New session is the last row. Clicking a row selects it, and clicking it again opens it, as Enter does.
- **The preview is read-only and live.** A pane the main window already draws is previewed from that grid. Any other pane gets a stream of its own (`Command::Preview`), which follows the selected row and stops when the popup closes. If the main window comes to show that block, the stream is handed over to it. The preview draws the newest rows that fit, at the window's cell size and never scaled, and its header says "last N rows of C×R".
- **The footer's keys are fixed, not read from the keymap:** ↑↓, Home/End, Enter, `c`, Tab, Esc. Alt+Enter (type into the preview) is not built, so the preview takes no input.
- Every menu item is a keymap action: Show Inbox (`client.inbox.show`), Show Sessions (`client.sessions.show`), Raise Window, New Session, Clear Done, Settings and Quit (`client.quit`).
