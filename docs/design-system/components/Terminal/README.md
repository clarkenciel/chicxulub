# Terminal

How the grid looks: the 16 ANSI colours, selection, search matches, hyperlinks and the cursor. The client draws this itself from rio-vt's `Crosswords`; this card shows the rules.

- **Text:** `terminal` style (Hack at Plasma's 10pt), `fg` on `term-bg`. Cell height is rounded to whole device pixels so fractional scaling never blurs lines.
- **ANSI 0–15:** `ansi-0` … `ansi-15`. Every one is at least 4.5:1 on `term-bg` except the background slots (`ansi-0` in dark, `ansi-7` in light), which programs mostly use behind text. 256-colour and true-colour values from programs are drawn as sent.
- **Selection:** `selection-bg` with `fg` text, whatever the cell's colour was.
- **Search:** every match on `search-match`; the current one on `search-current` with `pop-ink` text and a 1px `fg` ring.
- **Hyperlinks** (OSC 8): dotted underline at rest; `accent` and a solid underline on hover.
- **Cursor:** `cursor` with `cursor-text` under a block cursor; bar and underline shapes as the program asks. Unfocused panes draw a hollow block.
- **Theme:** `set_theme` sends `term-bg`, `fg`, `cursor` and the 16 colours to the server as the block's owner, with `scheme` from the current theme, so programs that ask for light or dark get the right answer.
