# ContextMenu

The right-click menu. One look everywhere; what it lists depends on what was clicked.

- **Look:** `bg`, `radius-pop`, the hard `accent-shadow`, no border, 4px inset. Rows are 28px with the label on the left and the item's key binding on the right as `rt-kbd` chips, read from `client.keymap` so it matches the palette. Separators are 1px `line` with 4px around them. The keyboard-selected row is `raised` with a 1px `fg` inset ring, like the palette. Disabled rows use `opacity-disabled`. A destructive item goes last, after a separator, with its label in `danger`.
- **Behaviour:** opens at the pointer, flipped to stay inside the window; arrow keys move, Enter runs, Escape closes, typing a letter jumps to the first item that starts with it. The menu key and shift+F10 open it for the focused thing. No submenus: anything deeper goes to the command palette. Nothing animates.
- **By touch:** hold and let go; the menu opens where the finger was, as it lifts. Its rows are then 40px. The pane header's kebab opens the same menu as holding the header.
- **Items are actions.** Every item is an action from `client.keymap` (or a Lua action), so a menu never offers something the palette can't, and a rebinding shows up in both. Show only what applies right now; don't list unavailable items unless they teach something (Move down on the last session, disabled).

## What each menu offers

- **Pane (terminal area):** Copy (when there's a selection), Paste, Select all · Split right, Split down, Zoom pane, Float pane (Dock pane on a floating pane; neither on the layout's last pane), Minimize pane (floating panes only), New floating pane · Find…, Reset terminal · Close pane.
- **Link or path under the pointer:** Open link, Copy link, placed above the pane items when both apply, under a caption with the link's real target (see Terminal). A link the client refuses to open keeps Copy link and shows Open link disabled.
- **Pane header:** the pane items from Split right down, plus Rename….
- **Session row (VerticalTabs, expanded or the rail; the HorizontalTabs picker and its menu rows):** New tab, Rename… · Move up, Move down · Close session.
- **Tab row (a window under a session, in the rail's tab selector, or a HorizontalTabs tab):** Focus, Rename…, Move to session… (opens the palette) · Close.
- **Minimized pane (a MinimizedShelf entry):** Restore pane, Dock pane, Restore all panes · Rename… · Close pane.
- **Notice or tray row:** its action, Dismiss, and Copy message.
- **Title bar empty space:** not ours. Right-click asks KWin for its own window menu (`show_window_menu`), so move, resize, keep-above and desktops behave like every other window.
- **Text fields** (palette, prompts): the standard cut, copy, paste and select-all menu.

## Built in iced (notes)

- A column won't shrink-wrap to its widest row: one `Fill` row makes it full width, and a zero-height measuring row is skipped. The client measures with a hidden `Shrink` child of height 0 (`menu::Ruler`).
- `mouse_area` says that a right-click happened, not where, so a wrapper widget takes the position; the innermost wrapper claims the click, which is why a pane header's menu wins over its pane's.
- A key the menu answered also owns its release and repeats, so they never reach the terminal.
