# StatusBadge

One Program Status record (OSC 7501), read with `com.superlogical.terminal.program_status`.

- **Provide:** the record's `state`, plus `kind` (blocked: permission, question or auth). Use the root record, or the most urgent child.
- **Every state has its own shape**, so colour never carries meaning alone: Working is a `WorkingIcon` (a cyan hammer with a `pop-ink` outline) with no text, "Working" in its tooltip; Blocked is a `BlockedIcon` (a tilted yellow speech block, the word and kind in its tooltip); Done is a check mark in `status-done` (green) with no text, "Done" in its tooltip; Error is a chunky Memphis × in `status-error` with a 1.5px `pop-ink` outline, no text, "Error" in its tooltip. `idle` shows nothing.
- The optional `progress` percent from the protocol is ignored: one static icon says "working" more clearly than a number that is usually missing.
- The working hammer, the blocked block and the error × carry a 1.5px `pop-ink` outline on light grounds, where pops are only 1.5–2.5:1. On dark there is no outline: the fill grows into its space, so the shapes read a little bolder. The done check is a 3.25px stroke.
- `title` and `msg` come from the program: show them as plain text in a tooltip, never as markup, and never send them back.
- Nothing animates, and no status icon has an offset shadow: at 16px a doubled edge reads as the icon shaking.
- Rate-limit desktop notifications: one per block per state change, and only for blocked and error.
