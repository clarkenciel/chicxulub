# Kbd

A key or chord, in `kbd` mono on `raised` with a 2px bottom edge.

- **Provide:** the binding as `client.keymap` spells it. Show a sequence as one chip per key, in order.
- Name modifiers as Linux does: ctrl, alt, shift, super. Never ⌘ or ⌥.
- The server spells the Super modifier `cmd`; show it as super.
- KWin takes many Super chords before any window sees them (super+1…9, super with the arrows, super+pgup/pgdown, super+w, super+v, super+tab, super+l, super+g), and a chord it takes never arrives at all. So the client ships Rex's own `cmd` set plus a fallback layer with a key the desktop can't take for each action it usually would, and ctrl+shift+p for the palette. The settings panel shows the last key received, in both spellings, so a person can see which chords the desktop ate.
