# CommandPalette

Fuzzy search over everything: every action the client can run, and every session, window and pane, in one ranked list. It floats on `bg` with a 1px `line` edge and the hard `accent-shadow`, like prompts and context menus.

- **Provide:** the `actions` from `client.keymap` (the client's own, the configuration file's, and each block creator's that has a `title`) with their bindings and the server's `diagnostics` for any you show; and the sessions, windows and panes with their names, working directories, running programs and Program Status.
- **One list, no sections.** Every match is ranked by its fuzzy score alone. With an empty query, show recent items first (last-focused panes and last-run commands).
- **Rows:** a kind tag in a fixed 52px column (`cmd`, `session`, `window`, `pane`) in `muted` 11px, then the title (matched letters bold and underlined; a pane adds its working directory in `muted`), then on the right its status icon if any, keys as `rt-kbd` chips for commands, and where it lives in `muted`: `Session › window` for a pane, `in Session` for a window, the category for a command (a configuration action adds its `source`, `init.lua:12`).
- **Minimized panes** stay in the list as `pane` rows, with "minimized" before where they live ("minimized · Editor › nvim"). Enter restores and focuses one.
- **Matching:** commands on title and keywords; sessions and windows on name; panes on title, working directory and running program.
- **Selection:** as in Prompt: no box or ring, bold title, and the small `accent` arrow in a fixed 15px slot on the left (empty on other rows, so nothing shifts). No coloured side stripes.
- **Enter:** runs a command through `client.action` (or the client's own handler); on a session, window or pane, switches to it and focuses it. Escape closes. Open it from the title bar's `>_` button or its binding.
- Block methods without a `title` stay out of the list: they can be bound, not browsed. So does an action whose schema has required arguments, since a list can't supply them; declare a variant with them filled in instead (as Rex does with `pane.split.left`).
- `client.keymap` doesn't repeat the actions the client sent, so merge its reply with the client's own catalogue.
- In iced, lay each matched and unmatched run out as its own text: cosmic-text shapes a plain ASCII word with its first letter's attributes, so the bold would otherwise run to the end of the word.
