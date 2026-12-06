# BlockedIcon

A program is blocked waiting on you: a yellow speech block with three dots and no text, tilted 10° the way Memphis tilts its shapes. It appears in pane headers, VerticalTabs and StatusBadge.

- **Provide:** the Program Status record's `kind` (permission, question or auth) for the tooltip and accessible name: "Blocked · question".
- A squarer box (1.25px corner radius) with a long triangular tail, rotated −10° around its centre. It's static, so it reads as a pose, not a wobble.
- `status-blocked` fill. On light grounds a 1.5px `pop-ink` outline (yellow is only about 1.5:1 there); on dark no outline, and the block grows into its space and `pop-ink` dots. No offset shadow: at 16px the doubled edge reads as the icon shaking. 16px in tabs and pane headers.
- It reads as "waiting on your reply", not "something broke": no red, no exclamation mark. The shape carries the meaning, so the word lives in the tooltip.
- It is the most urgent status, so it wins a session row's single status slot.
- Rate-limit desktop notifications for it: one per block each time it becomes blocked.
