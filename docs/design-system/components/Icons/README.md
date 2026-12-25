# Icons

The one icon family for every control the client draws: thick-line, round-capped outlines. Two things sit outside it on purpose. The window buttons (`rt-wm`) follow the system decoration. The status icons (WorkingIcon, BlockedIcon, the done check and the error ×) are their own coloured set.

- **Grid and stroke:** a 16×16 viewBox, drawn for 16px and checked at 32px. Strokes are 1.75 units with round caps and joins. There are no fills, except the dots of the drag grip and the kebab, and the active bell.
- **Sizes:** 16px everywhere. The exception is 12px for the VerticalTabs row actions (`vt-act`) and the MinimizedShelf entries, which use the same drawing scaled down; never redraw an icon for a size.
- **Colour:** `currentColor`, taken from the control: `chrome-muted` (or `muted` inside panels), and `fg` on hover. One colour per icon.
- **The bell** is the only icon with a state. It is an outline in `chrome-muted` when idle, and filled `pop-yellow` while notifications are active (with a `pop-ink` edge on light grounds; see NotificationTray).
- **Markup:** any `svg` inside an `rt-icon` button gets the style. Elsewhere, use `<svg class="rt-glyph" viewBox="0 0 16 16">`. `bundle.css` holds the one rule for both, plus `.dot` for filled dots. Draw a control icon nowhere else, and never as a typed glyph (`+`, `×`, `⌕`).
- **Accessibility:** every icon-only control carries its name as a tooltip and as its accessible name.

## Inventory

| Icon | Key | Drawn in |
| --- | --- | --- |
| New tab / session | `plus` | VerticalTabs rows and rail, “New session” |
| Close / dismiss | `close` | Pane header, Notice |
| Fold (open) | `fold-open` | VerticalTabs session rows, Notice “more” (flips when open) |
| Fold (closed) | `fold-closed` | VerticalTabs session rows |
| Toggle sidebar | `sidebar` | VerticalTabs |
| Split right | `split-right` | Pane header |
| Split down | `split-down` | Pane header |
| Zoom pane | `zoom` | Pane header |
| More (pane menu) | `kebab` | Pane header |
| Minimize pane | `minimize` | Floating pane header |
| Minimized pane | `floating` | MinimizedShelf entries |
| Notifications | `bell` | TitleBar (rt-bell) |
| Command palette | `palette` | TitleBar (rt-palbtn) |
| Find | `find` | Reserved: not drawn yet |
| Copy | `copy` | Reserved: not drawn yet |
| Paste | `paste` | Reserved: not drawn yet |
| Open / copy link | `link` | Reserved: not drawn yet |
| Rename | `rename` | Reserved: not drawn yet |
| Retry / resync | `retry` | Reserved: not drawn yet |
| Move up | `move-up` | Reserved: not drawn yet |
| Drag | `drag` | Reserved: not drawn yet |

Context menus are text only, so the reserved icons are drawn and ready but nothing shows them yet.

## Paths

```
plus         <path d="M8 3v10M3 8h10"/>
close        <path d="M4 4l8 8M12 4l-8 8"/>
fold-open    <path d="M4 6l4 4 4-4"/>
fold-closed  <path d="M6 4l4 4-4 4"/>
sidebar      <path d="M4 3h8a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM6.5 3v10"/>
split-right  <path d="M4 3h8a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 3v10"/>
split-down   <path d="M4 3h8a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM2 8h12"/>
zoom         <path d="M9.5 3H13v3.5M13 3l-4 4M6.5 13H3V9.5M3 13l4-4"/>
kebab        <circle class="dot" cx="8" cy="3" r="1.5"/><circle class="dot" cx="8" cy="8" r="1.5"/><circle class="dot" cx="8" cy="13" r="1.5"/>
minimize     <path d="M3.5 12h9"/>
floating     <path d="M5.5 2.5h5A1.5 1.5 0 0 1 12 4v3.5A1.5 1.5 0 0 1 10.5 9h-5A1.5 1.5 0 0 1 4 7.5V4a1.5 1.5 0 0 1 1.5-1.5zM3 13h10"/>
bell         <g transform="rotate(-14 8 8)"><path d="M8 2.6c2.4 0 3.7 1.8 3.7 4.2v2.1l1.5 2.1H2.8l1.5-2.1V6.8c0-2.4 1.3-4.2 3.7-4.2z"/><path d="M6.6 13.2a1.4 1.4 0 0 0 2.8 0z"/></g>
palette      <path d="M3 4l4 4-4 4M9 12h4"/>
find         <path d="M7 3a4 4 0 1 1 0 8a4 4 0 1 1 0-8zM10 10l3.5 3.5"/>
copy         <path d="M7 5.5h5.5A1.5 1.5 0 0 1 14 7v5.5a1.5 1.5 0 0 1-1.5 1.5H7a1.5 1.5 0 0 1-1.5-1.5V7A1.5 1.5 0 0 1 7 5.5zM10.5 5.5v-2A1.5 1.5 0 0 0 9 2H3.5A1.5 1.5 0 0 0 2 3.5V9a1.5 1.5 0 0 0 1.5 1.5h2"/>
paste        <path d="M5.5 3h-1A1.5 1.5 0 0 0 3 4.5v8A1.5 1.5 0 0 0 4.5 14h7a1.5 1.5 0 0 0 1.5-1.5v-8A1.5 1.5 0 0 0 11.5 3h-1M6.5 1.5h3a1 1 0 0 1 1 1v1a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1v-1a1 1 0 0 1 1-1z"/>
link         <path d="M6.5 11.5l-1 1a2.5 2.5 0 0 1-3.5-3.5l2.5-2.5a2.5 2.5 0 0 1 3.5 0M9.5 4.5l1-1a2.5 2.5 0 0 1 3.5 3.5l-2.5 2.5a2.5 2.5 0 0 1-3.5 0M6.5 9.5l3-3"/>
rename       <path d="M10.5 2.5l3 3-7.5 7.5H3v-3zM9 4l3 3"/>
retry        <path d="M13 8a5 5 0 1 1-1.6-3.7M13.5 2.2v4h-4z"/>
move-up      <path d="M8 13V3.5M4 7.5l4-4 4 4"/>
drag         <circle class="dot" cx="6" cy="4" r="1.2"/><circle class="dot" cx="10" cy="4" r="1.2"/><circle class="dot" cx="6" cy="8" r="1.2"/><circle class="dot" cx="10" cy="8" r="1.2"/><circle class="dot" cx="6" cy="12" r="1.2"/><circle class="dot" cx="10" cy="12" r="1.2"/>
```
