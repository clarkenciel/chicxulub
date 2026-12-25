Rex Terminal is a Linux desktop client for a Rex server, built in Rust with iced. Its job is to show many terminals at once without getting in their way: the panes are the product, the chrome is quiet, and colour appears only when something is happening. It is tuned for KDE Plasma 6 on Wayland and follows the desktop wherever the desktop has an opinion.

## Principles

1. **Terminals first.** Terminal text is never dimmed, tinted or covered. Chrome takes the edges: a 44px title bar (`titlebar-height`) and a 32px header per pane (`pane-header-height`). Everything else is grid.
2. **Ink is the structure.** Boxes are told apart by outlines and gaps, not by shade: a 1px `line` border on an idle pane, a 2px `fg` ring on the focused one, `pane-gap` between them. Content surfaces (`bg`, `term-bg`) barely differ from each other.
3. **Quiet panes, loud moments.** The app has no modes. Pops (`pop-yellow`, `pop-cyan`, `pop-pink`) appear only for a program's status (blocked, working), the one primary answer in a dialog, and the notification bell, which turns yellow while it has something to show (it is neutral grey otherwise). When the moment passes, the pop goes. At rest the whole window is stone and ink.
4. **Colour never carries meaning alone.** Every status has its own shape (a hammer, a tilted speech block, a check, a ×) and its name in words beside it or in its tooltip, the focused pane has a thicker outline as well as brighter text, and links are underlined.
5. **The desktop decides.** Light or dark, fonts, sizes, scaling and blur come from Plasma. The app adds nothing Plasma already provides.

## Linux and KDE Plasma

- **Theme:** read `color-scheme` from the XDG desktop portal (`org.freedesktop.appearance`) and switch between the `dark` and `light` themes live when it changes. Dark is the first theme and the fallback.
- **Fonts:** the UI is the system sans-serif face and the grid the system fixed-width face, resolved through fontconfig. On a default Plasma install those are Noto Sans 10pt and Hack 10pt, which this system ships as `fonts/` for previews. A font the person picks in Plasma's settings wins.
- **Sizes:** 10pt is 13.33px at 96 dpi. UI text rounds that to 13px (`body`, `pane-title`); the grid keeps 13.33px (`terminal`) and rounds the cell to whole device pixels at every scale, so fractional scaling (125%, 150%) never blurs text.
- **Window chrome:** integrated by default. The app asks KWin for no server-side decoration and draws its own `TitleBar`, with the window controls in Plasma's default order (minimize, maximize, close) on the right. A setting switches to KWin's own decoration for people who use a decoration theme everywhere.
- **Translucency and blur:** `window-ground` is translucent (85% dark, 90% light). Ask the compositor for blur behind it through `ext-background-effect-v1`, falling back to `org_kde_kwin_blur` on older KWin, and to the opaque `chrome` colour when neither is offered. Panes are always opaque: text never sits on blur.
- **Icons:** the client draws its controls from its own small Icons set (thick-line, `currentColor`), not the Plasma icon theme. The window buttons are the exception: they follow the system decoration. The app icon ships into `hicolor` with a symbolic tray glyph (see AppIcon).

## Color

The palette is Supp's stone and ink, extended with a terminal palette and status colours. Use the token, never its value.

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `window-ground` | `rgba(12,10,9,.85)` | `rgba(239,237,235,.9)` | Behind the panes: title bar, sidebar, pane gaps. |
| `chrome` | `#0c0a09` | `#efedeb` | `window-ground` without translucency. |
| `bg` | `#1c1917` | `#fafaf9` | Pane headers, palette, prompts, menus. |
| `term-bg` | `#1c1917` | `#fafaf9` | Behind the terminal grid. |
| `raised` | `#292524` | `#ffffff` | Selected row, kbd chips, notices. |
| `fg` | `#f5f5f4` | `#1c1917` | Text and the ink outline. |
| `muted` | `#a8a29e` | `#6f6862` | Secondary text on `bg`, `term-bg`, `raised`. |
| `chrome-muted` | `#a8a29e` | `#57534e` | Secondary text on `window-ground`. |
| `line` | `#44403c` | `#d6d3d1` | Idle borders and dividers. |
| `accent` | `#60a5fa` | `#2563eb` | Focus rings, hovered links, `accent-shadow`, and the selection arrow in the palette and prompts. |
| `danger` | `#f87171` | `#dc2626` | Errors and a lost connection, as text or outline. |
| `success` | `#4ade80` | `#15803d` | The done check mark, as text or stroke. |

- Set UI text in `fg`, secondary text in `muted`, and anything on the window ground in `chrome-muted`. `muted` is not checked against `window-ground`.
- Use `accent` only for the keyboard focus ring (`focus-ring`, 2px, 2px out), a hovered link, the `accent-shadow` under the palette, prompts and menus, and the selection arrow in their lists. It never fills a button.
- Use `danger` and `success` as text, outline or stroke. Never fill with them. Each always comes with its shape (× or a check) and its word, so the two are never told apart by hue alone.
- Put text on a pop only in `pop-ink`. Pops are 1.5–2.5:1 on the light grounds, so a pop shape always carries a 2px `fg` outline (1.5px on dots). Status icons are the exception: on dark they have no outline at all (the pops are 9–12:1 there) and the fill grows into the space the outline took; on light they carry a `pop-ink` outline.

### Contrast (WCAG 2, computed)

- `fg` is 16.0:1 on `term-bg` in dark and 16.7:1 in light, and at least 13.9:1 on every other ground.
- `muted` is at least 6.0:1 (dark) and 5.2:1 (light) on `bg`, `term-bg` and `raised`.
- `chrome-muted` holds at least 5.2:1 on `window-ground` even with a white wallpaper behind the dark theme or a black one behind the light theme, at the alphas above. Raising translucency breaks this: don't.
- `accent` is 6.0:1 on `raised` in dark and 4.95:1 on `term-bg` in light. On the light `window-ground` it drops to 4.4:1, so links never sit there.
- `pop-ink` is 12.9:1 on yellow, 10.9:1 on cyan and 7.5:1 on pink.

## Terminal palette

`ansi-0` to `ansi-15` are Supp's hues made into text colours: pops for magenta, yellow and cyan, Supp's accent for blue, and its danger for red, with green added. Each is at least 4.5:1 on `term-bg` in its theme, except the slots programs use as backgrounds (`ansi-0` in dark, `ansi-7` in light). Selection is `selection-bg` with `fg` text; search matches are `search-match`, the current match `search-current`. The `Terminal` card shows them together.

Send these colours to the server with `com.superlogical.terminal.set_theme` as the block's owner, with `scheme` set from the current theme, so programs that query the background or ask for light or dark get the right answer.

## Program status

A block's Program Status (OSC 7501) shows as a `StatusBadge` in its pane header and in the VerticalTabs sidebar (its own row, and the most urgent one on its session's row):

- **Working:** a `WorkingIcon`: a cyan hammer on the diagonal with a `pop-ink` outline, static, no text, "Working" in its tooltip. The protocol's optional `progress` percent is not shown.
- **Blocked:** a `BlockedIcon`: a yellow speech block tilted 10°, with `pop-ink` dots and no text; its tooltip says what it waits for ("Blocked · question"). The most urgent thing a pane can show, because a person has to act, but deliberately calm: no red, no exclamation mark.
- **Done:** a check mark in `status-done` (green, from `success`), no text, "Done" in its tooltip, until the pane is focused.
- **Error:** a chunky × in `status-error` with a `pop-ink` outline; no text, "Error" in the tooltip.

Urgency order is blocked, error, working, done. Show a program's `title` and `msg` as plain text only.

## Type

Two families: `sans` for the chrome and `mono` for the grid and keys.

| Style | Size / leading / weight | Where |
| --- | --- | --- |
| `heading` | 18 / 24 / 700 | Prompt and dialog titles. |
| `pane-title` | 13 / 16 / 600 | Pane titles, the host label. |
| `body` | 13 / 18 / 400 | Sidebar rows, palette rows, notices, menus. |
| `small` | 11 / 14 / 400 | Host details, categories, status words, owner notes. |
| `pop-label` | 13 / 16 / 800 | Labels on a pop fill. |
| `terminal` | 13.33 / 16 / 400 mono | The grid. |
| `kbd` | 11 / 14 / 400 mono | Key chips. |

Weights are 400 for text, 600 for titles, 700 for headings and bold terminal text, 800 only on pops. Use tabular figures for any number that updates (counts, sizes).

## Spacing, radius and elevation

- **Spacing** is a 4px step: `space-1` 4 to `space-8` 32. `pane-gap` and `pane-inset` are both 8px: the gap shows the window ground between panes and doubles as the resize hit area; the inset keeps glyphs clear of the pane's corner.
- **Radius:** `radius-pop` (4px) on every control, `radius-pane` (8px) on the boxes that hold content: panes, floating layers, the palette, prompts.
- **Elevation:** hard offsets only, never blurs. `panel-shadow` under floating layers (stone in dark, ink in light); `accent-shadow` under the palette, prompts, context menus, the rail's tab selector and the session picker menu; `panel-shadow` under notices too, with `danger` in its place for an error notice; `pop-shadow-sm` under the primary button; `pop-shadow-lg` under a pane or tab while it is dragged to a new place.
- **Layers:** tiled panes, then floating layers back to front, then a floating zoom, then notices, then the palette and prompts, then context menus. Every right-clickable thing has a ContextMenu whose items are keymap actions; see that card for what each target offers.

## Layout

- The title bar runs across the top: the host dot, the session picker and the selected session's tabs on the left (HorizontalTabs), then the bell, the palette button and window controls. A setting moves sessions and tabs to the VerticalTabs sidebar instead; only one of the two shows. HorizontalTabs is the default.
- While the active window has minimized floating panes, the MinimizedShelf sits under the pane area and takes 34px from it.
- Notices float in the window's bottom-right corner over the panes; the layout never moves for them. The bell beside the palette button keeps every notice that is still relevant, dismissed or not.
- The pane area fills the rest, `pane-gap` from every edge. Each block's rectangle is its layout `rect` × the pane area, minus half a gap on each shared edge, snapped to device pixels.
- The command palette and prompts open centred near the top, `palette-width` wide.

## States

- **Focused pane:** 2px `fg` ring, `fg` header text, controls visible. **Unfocused:** 1px `line`, `muted` header, controls hidden until hover. Terminal text keeps full contrast in both.
- **Zoomed:** the pane fills the window with a double border.
- **Owned elsewhere:** a dashed `Size from <client>` chip in the header; clicking it takes ownership.
- **Connection lost:** the host dot becomes a `danger` ring and a danger `Notice` appears. Panes stay readable and stop taking input.
- **Disabled:** `opacity-disabled`. **Stale records:** `opacity-hidden`. **Minimized layers:** not drawn; each waits on the MinimizedShelf, at full contrast.
- **Motion:** none, but for one thing: panes slide to a preview of their new places while one is dragged (see SplitLayout), since a jump would hide which pane went where. A flick through a pane's scrollback also runs on after the finger lifts, and slows to a stop. Nothing loops or pulses, and the palette and prompts appear without animation. A status changes by redrawing, not by moving.

## Touch

One rule everywhere: **slide for the usual thing, hold to pick something up.** A hold is a finger kept still for 500ms; it has moved once it is 8px from where it landed.

| On | Tap | Slide | Hold, let go | Hold, then slide |
| --- | --- | --- | --- | --- |
| Terminal | Click and focus | Scroll | Pane menu | Select text, then the menu with Copy |
| A file in a file browser | Click and focus | Scroll | Pane menu | Carry it to another pane |
| Pane header | Focus | Nothing | Header menu | Move the pane |
| Tab | Switch | Nothing | Tab menu | Reorder |
| Gap between panes | Nothing | Resize | Nothing | Resize |

- **A menu opens when the finger lifts, never during the hold**, so none appears and then vanishes when the finger goes on to slide. What shows that the hold has registered is a cue: a 2px `fg` ring, 88px across so it clears a fingertip, on a terminal; `pop-shadow-lg` on a pane or tab.
- **Calling it off:** a second finger, or sliding back to where the pane or tab came from. Escape works too.
- **Targets grow while a finger is in use:** the pane header folds to two 36×32 buttons, menu rows are 40px, and a gap can be taken from 8px either side. Moving or pressing the mouse puts its own sizes back.
- Every control without a gesture of its own is tapped like a click.

## Components

- **TitleBar**, **HorizontalTabs** and **VerticalTabs**: the integrated title bar, the session picker and tabs in it (the default), and the session sidebar (a setting).
- **Icons**: the one outline icon family for every control.
- **PanelIcon**: the Plasma system tray item and its popup. Built, except typing into the preview.
- **VerticalTabs**: the window list as a sidebar, expanded (a tree of windows and panes) or collapsed (a rail of window numbers).
- **Pane**, **SplitLayout**, **FloatingLayer**: blocks, how they tile and resize, and floating layers.
- **MinimizedShelf**: the row under the panes that holds minimized floating layers. Built, except moving along it with the keyboard and Rename….
- **StatusBadge**, **BlockedIcon** and **Notice**: what is happening, from quietest to loudest.
- **CommandPalette** and **Prompt**: actions from `client.keymap` and questions from Lua actions.
- **Button** and **Kbd**.
- **Terminal**: how the grid draws colours, selection, search, links and the cursor.
- **Window**: everything together.

All of them are plain HTML and CSS in `components/bundle.css`, written as the reference the iced widgets follow. Class names are the vocabulary; the Rust widgets take the same names.

## Iconography

The client draws every control icon from one family, **Icons**: a 16-unit grid with 1.75 round-capped strokes in `currentColor`, at 16px everywhere (12px only for the VerticalTabs row actions and MinimizedShelf entries). That covers plus, close, the fold chevrons, the sidebar toggle, split right and down, zoom, the kebab, minimize, the bell and the `>_` palette. Never type a glyph in place of one (`+`, `×`, `⌕`). Two sets stand apart on purpose. The window buttons match the system decoration, and the status icons (WorkingIcon, BlockedIcon, the check, the error ×) are filled pops. Programs get no icon: sidebar rows and pane headers name them in words. The app itself has one mark, the AppIcon; in the UI the name is set in type.

## Voice

Short, sentence case, and say what happens: "Split pane right", "Restore", "Size from laptop", "Connection lost. Reconnecting to studio…". Name keys the Linux way (ctrl, alt, shift, super). Name programs by their process name (nvim, cargo, fish), and people's devices by their client label. Palette rows teach the key by showing it beside the action.

## Decisions

Decided by danny, the first two on 2026-12-19 and the third on 2026-12-21. All three are built.

1. **Horizontal tabs are the default**: sessions and tabs in the title bar, with VerticalTabs as a setting. Built.
2. **Closing the window keeps the app running in the panel** while the tray icon is on; Quit in the tray menu ends the client. Built: Toggle Panel Icon turns the icon off, and closing then quits.
3. **Minimized floating panes wait on a shelf under the panes** (MinimizedShelf), chosen over a title bar button and entries beside the tab. The cost accepted with it: the terminals give up 34px while anything is minimized. Built, except moving along the shelf with the keyboard and the entry menu's Rename…, since panes have no names of their own yet.

## Learned from building it

Rules the Rust client found it needed. Each one is in `docs/learnings.md` in the repository, with the evidence.

- **A toast is for something that just happened.** A pane's notice floats into the corner only if the client saw that block in another state first. A block that was already blocked when the client started goes straight to the tray: the bell lights and the sidebar shows the status, but nothing toasts. So a restart never brings back a wall of notices, and no dismissal has to be stored.
- **Other sessions' status needs every session's events.** The sidebar's promise, a blocked agent visible without switching, needs `event_scope: "all"` at bootstrap. Only the shown session opens data streams and grids.
- **Name a pane from its processes, not from what it reported.** `title` and `pwd` hold only what a program said through OSC 0 and OSC 7, which a shell without integration never does. See Pane for the naming order.
- **New panes start where you are.** A split, a new tab and a new floating pane start in the focused pane's directory: the foreground process's, not the OSC 7 one, which after an ssh is the other machine's.
- **Hard offsets hold in iced.** A zero-blur iced shadow draws as a square step on wgpu and tiny-skia, so every elevated surface uses the container's own shadow. A snapshot test guards it.
- **The desktop takes Super chords first.** KWin binds many Meta chords before any window sees them. See Kbd.
- **Every surface that answers a key owns that key's release and repeats too**, or they leak to the terminal. Closing a menu with Escape, or running Rename… with Return, must not send the release on.
- **The app's desktop id is `chicxulub` in this client**, not `rex-terminal`, so a third-party client doesn't claim the name an official Rex app would want. See AppIcon.
- **Running in the panel means no window, not a hidden one.** Wayland can't hide a window, so closing into the panel destroys it, and Show opens a new one. The client is an iced daemon, and the main window is always named by its id. See PanelIcon.
