# WorkingIcon

A program is working: a cyan hammer on the diagonal, with no text. It appears in StatusBadge, Pane and VerticalTabs.

- Head and handle are one piece: a `status-working` fill with a single 1.5px `pop-ink` outline around the outside on light grounds; on dark the outline is drawn in the fill colour, so the hammer simply grows into that space, and no line where they meet. Class `rt-hammer` in the bundle.
- Built as the union of the two shapes: both are stroked at 3px (in `pop-ink` on light, in the fill colour on dark) with both fills drawn on top, so only the outer half of the stroke shows.
- Static and tilted, so it reads as a tool at rest, not a swing. No offset shadow: at 16px the doubled edge read as the icon vibrating.
- The protocol's optional `progress` percent is not shown: one static icon says "working" more clearly than a number that is usually missing.
- 16px, with "Working" as its tooltip and accessible name, like the blocked block and done check.
