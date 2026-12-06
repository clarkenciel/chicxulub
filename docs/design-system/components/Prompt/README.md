# Prompt

A question a Lua action asked with `rex.ui`, arriving as `client_prompt_requested`, drawn in the command palette's shape rather than as a dialog with buttons.

- **Provide:** the prompt's title, and either a text field or a list of choices; reply with `client.reply` as `{"text": …}`, `{"ids": […]}` or `{"cancelled": true}`.
- **Shape:** the palette's box and width: `bg`, a 1px `line` edge and the hard `accent-shadow` (the palette keeps `panel-shadow`), no heavy border. The blue offset marks it as something waiting on your answer. It floats centred near the top of the window, over the panes, like the palette. One 44px row holds the question (600 weight, then a `muted` ›) and the field inline. Choices use the palette's rows, filtered by what is typed. The selected row has no box or ring: its text goes bold and a small solid arrow points at it from a fixed 15px slot on the left (empty on other rows, so nothing shifts). The arrow is a compact take on Supp's DropArrow: the same rounded head and shaft, flipped to point right and made shorter and fatter (a thick shaft half the original length), filled `accent` to match the prompt's shadow, with a `pop-ink` edge on light grounds and no offset shadow at this size. A 28px footer holds the key hints, right-aligned in `muted`.
- No buttons: Enter answers (the selected row for a pick), Escape cancels. The hints name both.
- The control API documents the reply and `client_prompt_ended`, but not the prompt event's own fields beyond what `rex.ui` takes (`title`, `placeholder`, `value`, `items` with `id`, `title`, `subtitle`, `detail`). Show only those; don't claim which action asked unless the event carries it.
- The same prompt may be open on other devices: close it at once on `client_prompt_ended`, whatever its reason.
