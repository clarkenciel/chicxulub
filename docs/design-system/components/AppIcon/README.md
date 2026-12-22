# AppIcon

Rex Terminal's app icon, the **Wiggle underscore**: a terminal card tipped −8° with a `>_` whose underscore *is* the yellow Memphis zigzag, running off the card's right edge over a pink offset. Plasma shows it on the desktop, in the launcher, in the task manager and in the window bar. The system tray uses a monochrome symbolic glyph instead.

## Full-colour icon

- Drawn on a 64-unit grid. The card is `pop-cyan` with a 3-unit `pop-ink` outline and an `rx` of 8, and it sits on a `pop-pink` offset of +4,+4. The caret is a 5.5-unit `pop-ink` stroke. The wiggle is three zigs: a 7.5-unit `pop-ink` stroke under a 4.5-unit `pop-yellow` one.
- Everything rotates −8° around the centre. The wiggle starts at x 29 and passes the card edge at x 52, which is the joke: an underscore that won't stay in the box.
- The ink outlines keep it legible on both Breeze dark and Breeze light panels. One drawing serves every size from 16 to 256, so there is no separate small master.

## Symbolic tray glyph

- Drawn on a 22-unit grid in the thick-line icon style: an outlined card (1.75), a caret (1.75) and a two-zig wiggle (1.5), all with round caps and joins, tipped −8°.
- It uses the KDE `current-color-scheme` stylesheet (`ColorScheme-Text`, `stroke: currentColor`), so Plasma recolours it for the panel.

## Files

The files are in the **AppIcon** asset group:

| File | Install to |
| --- | --- |
| `rex-terminal.svg` | `share/icons/hicolor/scalable/apps/` |
| `rex-terminal-{16,22,32,48,64,128,256}.png` | `share/icons/hicolor/<n>x<n>/apps/rex-terminal.png` |
| `rex-terminal-symbolic.svg` | `share/icons/hicolor/scalable/status/` (the tray) |

## Desktop entry

```ini
[Desktop Entry]
Type=Application
Name=Rex Terminal
GenericName=Terminal Multiplexer
Comment=Client for the rex terminal multiplexer
Exec=rex-terminal %U
Icon=rex-terminal
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass=rex-terminal
```

Set the iced window's `application_id` (on Wayland), or its WM class (on X11), to `rex-terminal`. Then KWin matches the window to this entry and shows the icon in the task manager and the window bar.

**In this client** (chicxulub), the desktop id, icon name, `StartupWMClass` and Wayland `application_id` are all `chicxulub`, not `rex-terminal`: a desktop id is a global namespace, and a third-party client should not claim the name an official Rex app would want. All four must match, or KWin can't tie the window to its entry. On X11 the window also carries an embedded 64px icon. The panel item adds `chicxulub-attention-symbolic`, the same glyph with the yellow dot (see PanelIcon). Both symbolic glyphs carry the `current-color-scheme` stylesheet.
