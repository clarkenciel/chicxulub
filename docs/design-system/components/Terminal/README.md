# Terminal

How the grid looks: the 16 ANSI colours, selection, search matches, hyperlinks and the cursor. The client draws this itself from rio-vt's `Crosswords`; this card shows the rules.

- **Text:** `terminal` style (Hack at Plasma's 10pt), `fg` on `term-bg`. Cell height is rounded to whole device pixels so fractional scaling never blurs lines.
- **ANSI 0–15:** `ansi-0` … `ansi-15`. Every one is at least 4.5:1 on `term-bg` except the background slots (`ansi-0` in dark, `ansi-7` in light), which programs mostly use behind text. 256-colour and true-colour values from programs are drawn as sent.
- **Selection:** `selection-bg` with `fg` text, whatever the cell's colour was.
- **Precedence:** selection wins fill and text, then a search match, then a link. The current match's `fg` ring still draws through a selection, and a link's underline survives under both.
- **Search:** every match on `search-match`; the current one on `search-current` with `pop-ink` text and a 1px `fg` ring. The query is literal and case-insensitive; match case is a toggle on the find bar (alt+c). A capital in the query never switches case on by itself.
- **Hyperlinks** (OSC 8): dotted underline at rest; `accent` and a solid underline on hover. A link's text can lie about its target, so clicking only gives the pointer cursor and a link opens only from the ContextMenu, under a caption with the real target (at most 300 characters, cut from the end so the scheme and host stay). Only `http`, `https`, `mailto` and local `file` open.
- **Mouse:** a program that asked for the mouse gets left and middle presses, drags and releases, and the wheel, at the cell under the pointer; the click that focuses a pane reaches it too. Shift takes the pointer back for a selection of ours or the scrollback, and the right button is always the pane's menu. The client counts wheel notches itself and sends one event per notch, since the server sends one report per event whatever its size.
- **Cursor:** `cursor` with `cursor-text` under a block cursor; bar and underline shapes as the program asks. Unfocused panes draw a hollow block.
- **Theme:** `set_theme` sends `term-bg`, `fg`, `cursor` and the 16 colours to the server as the block's owner, with `scheme` from the current theme, so programs that ask for light or dark get the right answer.
