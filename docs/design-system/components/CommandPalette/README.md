# CommandPalette

Every action the client can run, searched by title and keywords.

- **Provide:** the `actions` from `client.keymap` (the client's own, the configuration file's, and each block creator's that has a `title`), their bindings, and the server's `diagnostics` for any you show.
- Rows: title (matched letters bold and underlined), `category` in `muted`, then the keys as `rt-kbd` chips. A configuration action shows its `source` (init.lua:12) after its category.
- The selected row is `raised` with a 1px `fg` inset ring. No coloured side stripes.
- Enter runs the action through `client.action` (or the client's own handler); Escape closes. Open it from the title bar button or its binding.
- Block methods without a `title` stay out of the list: they can be bound, not browsed.
