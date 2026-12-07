# Icons

One icon family for everything the client draws itself: thick-line, round-capped outlines. Window buttons follow the system decoration instead, and the status icons (hammer, speech block, check, ×) stay their own coloured set.

- **Grid and stroke:** 16×16 viewBox, drawn for 16px and checked at 32px; 1.75-unit strokes with round caps and joins; no fills, except dots (drag grip) and the active bell.
- **Colour:** `chrome-muted` (or `muted` inside panels), `fg` on hover. One colour per icon.
- **The bell** is the one icon with a state: an outline when idle, filled `pop-yellow` while notices are pending (with a `pop-ink` edge on light grounds).
- **Inventory:** plus (new tab or session), close/dismiss, fold chevrons, sidebar toggle, split right, split down, zoom pane, bell, `>_` palette, find, copy, paste, link, rename, retry/resync, move up, drag grip.
- Every icon-only control carries its name as a tooltip and accessible name.
