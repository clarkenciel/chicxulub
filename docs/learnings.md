# Learnings log

Insights we've earned while building, kept apart from the
[design doc](./Rex%20terminal%20design%20doc.md) so that the design stays a statement of intent and
this stays a record of what turned out to be true.

Newest first. One entry per insight, in this shape:

```
## YYYY-MM-DD — Short title
**What we found.** …
**Why it matters.** …
**What changed.** …
```

Protocol specifics live in [protocol-findings.md](./protocol-findings.md) and the server's own
reference in [rex-api-protocol.md](./rex-api-protocol.md); entries here link to them rather than
repeat them.

---

## 2026-12-06 — A zero-blur shadow is a hard offset in iced, here, and the test is the tripwire

**What we found.** The design system's elevation is hard offset shadows, never blurs, and
`HardShadow::to_iced` spells that as an iced `Shadow` with `blur_radius: 0.0`. `iced_wgpu`'s quad
shader computes the shadow's alpha as `1.0 - smoothstep(-blur, blur, max(dist, 0.0))`, and with a
zero blur that is `smoothstep(0.0, 0.0, x)`: WGSL leaves it undefined when the edges are equal, so
the shadow could have rendered as nothing, as a solid block or as garbage, depending on the GPU.
Measured instead of assumed: a `container` with `panel_shadow` rendered through `iced_test` draws
exactly the offset band — `#57534e` for the four pixels right of and below the box, the ground
colour one pixel past it and on the left and top, square and with an 8px radius — on both the wgpu
renderer (an Intel GPU, `xe` driver) and tiny-skia. The edge is a step, not a ramp.

**Why it matters.** Every elevated surface — floating layers, the palette, prompts, notices,
menus — rests on it. Had it failed, each would have needed its own hand-drawn offset quad.

**What changed.** Nothing: surfaces use `container`'s own `shadow`, with `HardShadow::to_iced`.
`a_container_shadow_with_no_blur_is_a_hard_offset` in `tests/snapshots.rs` asserts the band's colour
at its inner and outer edge and the ground just past it, for both a square and a rounded box. It
passing here is evidence about *this* GPU and driver, not a guarantee of the spec: if a machine
ever draws a solid block or nothing, that test is where it shows, and the fix is a one-child widget
that draws a rounded quad at the offset before its child.

## 2026-12-06 — Return reaches a focused field twice, because the key listener hears everything

**What we found.** The command palette ran its action twice for one press of Return, so choosing
"Close Pane" closed two. Keys are listened for globally — the panes have no focus of their own, and
every key belongs to the focused terminal — and `iced::event::listen_with` hands over the event
**whatever its `Status`**, so a key a focused widget already consumed arrives as well. With the
search field's `on_submit` on one side and the key listener on the other, one keystroke produced
two messages, both carrying the same action.

The headless suite could not see it: `Simulator` doesn't apply the focus task, so the field is never
focused there and `on_submit` never fires. The bug only existed in the real window.

**Why it matters.** Both halves are things this client needs — the global listener is how keys reach
the terminal at all, and a search field has to answer Return — so this is a standing hazard for
every panel with a field in it, not a one-off.

**What changed.** `run_action_named` in `src/ui.rs` does nothing unless the palette is open, and
running an action closes it; the second message finds it closed and stops there. The rename field
answers Return only through the key handler and has no `on_submit`, which is the other way to be
safe. `tests/snapshots.rs` sends both halves of one keystroke and asserts one command comes out —
with the guard removed it gets `[ClosePane, ClosePane]`, which is exactly the bug.

## 2026-12-06 — A snapshot name was a prefix, so `x` and `x-y` shared a test's files

**What we found.** The snapshot harness found a render by listing every PNG whose name started with
`{name}-`, since `iced_test` appends the renderer's name itself. A render called `palette` therefore
owned the files of one called `palette-search`, cleared them, and the test that lost the race failed
with "no PNG written for …", which says nothing about the real mistake. `claim` only rejects an
*identical* name, so it never caught this.

**Why it matters.** It fails on a clean checkout, intermittently or every time, and reads as a
rendering fault rather than a naming collision.

**What changed.** Each render now has a directory of its own in `target/snapshots/<name>/`, holding
`render-<renderer>.png`, so the lookup matches a directory name exactly and one render's name can no
longer be the start of another's. Baselines moved the same way. No test has to avoid any name.

## 2026-12-06 — Only a session that still has a window can be held for undo, and a switch resized the wrong one

**What we found.** Two things about ending a session, one from the reference and one from a real
failure.

`session.destroy` takes `undoable`, but "it only has an effect … for a session that has a window".
Closing the last window first and destroying the empty session afterwards therefore leaves nothing
to undo, while destroying the session *instead* of closing its last window keeps the whole session,
hidden, for about a minute; `client.undo_close` then brings it back with its window and its ID, and
the client attaches to it like a new session. Measured through a live server, not just read.

The other: every session switch sent `com.superlogical.terminal.resize` for the blocks of the
session being left, naming the new session, and the server answered `not_found`, which the backend
printed as "command failed". `apply_view` announces the blocks that went and the blocks that arrived
before it sends the new view, so for that moment the UI held the old view with every grid forgotten,
and `push_sizes` read that as panes needing a size. It is easiest to see after clicking a session
tab, and has nothing to do with whether the target is empty.

**Why it matters.** The first decides *how* the client closes a session; the order is the whole
difference between a close that can be taken back and one that cannot. The second is a log line on
every click that hides whatever else is going wrong.

**What changed.** `Action::CloseTab` and `Action::ClosePane` in `src/backend.rs` call
`session.destroy` when the close would take the session's last window, and `refresh_view` does the
same for a shown session that goes from having windows to none (a shell exiting, another client),
which cannot be undone but is cleaned up all the same. A session that was empty when it arrived is
never closed, since another client may be about to fill it. `push_sizes` in `src/ui.rs` skips panes
whose grid it does not hold.

## 2026-12-06 — The Super key is the desktop's first, and only a probe says which chords survive

**What we found.** Rex for Mac hangs every shortcut off Command, which is why `ctrl` stays free for
the programs in the terminal. Super is the same key here, and the server already speaks that
spelling: it calls the modifier `cmd` whatever the platform calls it, so `cmd+d` is a key this
client can ship and a real server resolves it back unchanged. What doesn't carry over is that the
key belongs to the application. **A Linux desktop binds Super chords itself and takes them before
any window sees them.** Measured against this machine's own `kglobalshortcutsrc`, KWin holds
`Meta+1` through `Meta+9` (taskbar entries), `Meta` with each arrow (tiling), `Meta+Alt` with each
arrow (window switching), `Meta+Shift+Left/Right` (move to screen), `Meta+PgUp`/`Meta+PgDown`
(maximize, minimize), `Meta+W` (overview), `Meta+V` (clipboard), `Meta+Tab`, `Meta+L` and
`Meta+G`. A straight mirror of Rex's defaults loses tab switching, pane focus, page scrolling,
paste and close — most of the navigation.

The failure is also invisible from inside the client: a chord the compositor took never arrives at
all, so it looks exactly like a binding that didn't fire.

**Why it matters.** It decides what "use the Super key like the Mac app" can mean on this platform,
and it is not something the client can detect, work around, or report — the event simply isn't
there.

**What changed.** `src/actions.rs` ships two `defaults` layers rather than one. `super` is Rex's own
set, spelled `cmd`, so muscle memory carries between clients and `ctrl+shift` goes back to the
programs in the terminal — the complaint that started this. `fallback` underneath holds one key the
desktop can't take for each action whose Rex spelling it usually does, and `ctrl+shift+p` for the
command palette, which reaches everything else. `tests/keymap.rs` resolves both layers through a
live server and matches them back, which is also what proves the spellings survive the round trip:
a key the server can't read comes back as written and would silently never fire.

**And the settings panel has a probe, because nothing else can answer this.** `src/ui.rs` shows the
last key the client received, in the spelling a binding would use (`shift+cmd+p`) beside the one a
person reads (`Shift+Super+P`), and what the keymap says it would do. A chord that never appears
there is one the desktop ate; that is the whole diagnosis, and it needs no list of anyone's
shortcuts.

**Also: the palette's two halves come from one call.** `client.keymap` returns the server's actions
in `actions` and deliberately "doesn't repeat the actions you sent", so the command palette merges
the reply with this client's own catalogue. Two rules from the reference decide what is shown: a
block *method* has no `title` ("bind it, but don't show it in a menu"), and an action whose schema
has required arguments can't be run from a list at all — which is why Rex declares `pane.split.left`
beside `pane.split`.

## 2026-12-06 — `Frame::with_clip` clips nothing, and only a widget can

**What we found.** Smooth scrolling moves a grid by a fraction of a row, which cuts the row above
the view and the row at the bottom against the pane's edges, so something has to clip. Two earlier
entries worked out that `Frame::with_clip` sets a clip region without translating into it, and then
that meshes drawn inside one never reach the screen. The whole truth is worse: **`with_clip` cannot
clip at all** in iced 0.14. In `iced_tiny_skia` the paste that ends it copies the drafted frame's
primitives and text into the parent and **throws its clip bounds away**; in `iced_wgpu` the clip
survives only as a property of the *meshes*, in untranslated coordinates, and the text carries none.
Measured, not inferred: a lead row drawn at `y = -5` inside a clip at the pane's own rectangle
landed five pixels above the pane, in the pane above it.

What does clip is the renderer's own `with_layer`, which is how a `scrollable` keeps its content
inside itself — and it clips text as well as meshes, because the layer's bounds apply to everything
drawn in it. A `Canvas` never calls it: its `draw` only translates.

**Why it matters.** It is the difference between smooth scrolling being possible and not. Without a
clip the only options are to overdraw into the neighbouring pane or to drop the cut rows' glyphs,
and both are visible every time you touch the wheel.

**What changed.** The pane area is a `Widget` of its own now (`src/panes.rs`), not a `Canvas`: its
`draw` wraps each pane in `with_layer` and draws the grid into a `Frame` of that pane's size. That
is what the design doc asked for all along ("a custom iced widget … draws the visible rows"), and it
makes the clip real. `tests/snapshots.rs` has the test that would have caught every version of this:
a pane scrolled by two and a half rows, and the band just above it asserted to be the colour of the
pane above, undisturbed.

**Also: a layer's quads are painted before its geometry.** The pane borders were `fill_quad`s drawn
after the content and vanished anyway, because a renderer paints a layer's quads first and the
pane's own background then covered them. They are four rectangles in the frame now, drawn last.

**And a snapshot's name is a file, so two tests must not share one.** Two tests both rendered
`badge-error`; they run at the same time, each clears and writes that file, and the one that read
first got half a PNG — which surfaced as `UnexpectedEof` in whichever test lost the race, saying
nothing about the real mistake. The harness now claims each name and fails loudly on a second use.

## 2026-12-06 — Seeding from `format` leaves a seam, and the order decides which way it fails

**What we found.** A test that printed one line and then slept attached to a permanently blank
screen, about half the time. The cause is the gap between the two reads a client has to make: a
`rex.data.terminal.v1` stream opens with a snapshot in Ghostty's format, which rio-vt cannot read,
so the screen comes from `com.superlogical.terminal.format` instead — and those are two separate
reads of the same terminal with output flowing between them.

Reading the screen *first* and then opening the stream loses everything printed in between: it is in
the snapshot that gets discarded and nowhere else, and the screen stays wrong until something
redraws it. That is what the blank screen was.

Opening the stream first doesn't settle it either. The server answers the call and forwards the
terminal's output independently, so output in that window may be in the screen already, or not, or
both. There is no order that is exactly right without parsing Ghostty's snapshot.

**Why it matters.** It is silent, it is a race, and when it bites the screen is wrong for as long as
the program stays quiet — which for a program that prints once and waits is forever.

**What changed.** `attach_stream` in `src/backend.rs` opens the stream first and reads the screen
after, keeping whatever the stream sends meanwhile and applying it **on top of** the screen: a line
printed twice is a better failure than a line that never appears at all. What the stream says about
the terminal rather than its output — a `resize`, a `theme` — is kept and applied too, since the
screen's escape sequences don't carry it. Same code on first attach and on a stream that had to
start over.

## 2026-12-06 — The keymap's spellings are the server's, and a probe is how you learn them

**What we found.** `client.keymap` returns bindings "in their standard spelling", and nothing
documents what that spelling is beyond a handful of examples. Sending a layer of candidate keys and
reading back what came out recovers the whole grammar, because **a key the server can read comes
back normalised and one it can't is kept exactly as written**. So spelling every candidate in
capitals and looking at what changed is the whole experiment.

The result: modifiers are `ctrl`, `alt`, `shift`, `cmd`, in that order, and `cmd` is what the Super
key is called whatever the platform calls it (`super`, `win`, `meta`, `command` are all accepted and
all come back as `cmd`). The key itself is a single character, one of a short list of names — `esc`,
`enter`, `tab`, `space`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup`, `pagedown`, `up`,
`down`, `left`, `right`, `f1`–`f25` — or a physical key as `[KeyD]`, the W3C code in brackets.
`escape` and `page_up` are accepted and normalise to `esc` and `pageup`. `capslock`, `numpad_0`,
`pause` and the media keys are **not** readable at all, so a binding for one has to name it as
`[CapsLock]`. Bindings match the *unshifted* key, so plus is `ctrl+shift+=`, not `ctrl++`.

**Why it matters.** A client that parses these wrong doesn't fail loudly: the binding just never
fires, and the key goes to the terminal as if nothing were bound. And the client has to write them
as well as read them, because its own defaults go to the server as a layer.

**What changed.** `src/keymap.rs` parses only the canonical forms and treats everything else as
unreadable, which means it matches nothing and the key reaches the program — the safe way to be
wrong. The default layer in `src/actions.rs` is written in those forms, and `tests/keymap.rs` holds
the resolved keymap from a live server against this client's own matcher, so a spelling that stops
round-tripping fails a test rather than a keystroke.

**Also, two things settled.** The server **does** honour `XDG_CONFIG_HOME` for `init.lua` — one of
the open questions in [protocol-findings.md](./protocol-findings.md) — so a test can load its own
actions and bindings. And a key bound to a Lua *function* really does come back as a binding for
`client.key.forward`, exactly as documented, which is the one action name a client must understand
but not perform.

## 2026-12-06 — A terminal's modes report `set`, not `enabled`

**What we found.** `com.superlogical.terminal.modes` lists each mode as
`{name, number, set, default?, ansi?}`. A test that waited for `"enabled": true` waited forever
while the mode had been on the whole time.

**Why it matters.** Only that the field name is worth writing down; it is the kind of thing that
costs a confused ten minutes. The same reply also carries `screen`, which is `alternate` or
`primary` — a second way to ask what the alternate-screen flag in our own grid already says.

**What changed.** Nothing in the client. `tests/input.rs` now drives a wheel event at a program that
asked for SGR mouse reporting and finds `ESC [ < 64 ; 1 ; 1 M` on its screen, which is the
end-to-end proof that the `wheel` payload's field names are right — the findings doc warned that a
misspelled field there is a silent no-op.

## 2026-12-05 — `title` and `pwd` are what a program said, not what is true

**What we found.** Every tab opened as "Window bbe473c4". The client was right and the design doc's
Rex integration table was the thing at fault: it maps "Title and working directory" to the `title`
and `pwd` methods, and those hold only what a program **reported** — OSC 0 for the title, OSC 7 for
the directory. A shell with no shell integration reports neither, which is the ordinary case, so
both come back empty forever and there is nothing to name a pane with. Checked against the live
server: `{"title":""}` and `{}` for a zsh sitting at its prompt.

What the server knows anyway is in `process`, and it is the better answer: `child` is the process
the terminal started, `foreground` is the shell at its prompt or the command it is running, and
`process_changed` follows it. For the same block that had no title, `foreground` was `hx`.

**Why it matters.** It is the difference between a client that names every tab and one that names
none, and it isn't visible from the method list — `title` and `pwd` look like the obvious answer
and quietly aren't.

**Naming is the client's job, and Rex agrees.** The server computes no display name on purpose:
`block.label` is the flavor (`"shell"` for every one of them), `window.label` is generated once at
creation, and the reference defines a label as "a name a person *chooses* and can change". Rex's
own Mac and iOS clients generate the name and even expose it as a setting — *Prefer generated
titles*, "Show the running program and its directory instead of titles that shells set", with the
action `client.setting.terminal.titles.prefer_generated`.

**What changed.** `src/blockinfo.rs` keeps both processes and names a terminal in this order: a
title a program set, else the running program and its directory the way Rex words it ("hx —
chicxulub"), else the directory alone, else the shell's own name. "The command running in it" is a
foreground process whose pid differs from the child's — a shell at its prompt *is* its own
foreground process, and "chicxulub" says more there than "zsh — chicxulub" would.

**A generated label can be told from a chosen one.** The first cut named every tab after its
terminal, which talks over a window someone renamed with `session.set_window_label`. A new window's
label is exactly `"Window "` plus the last eight characters of its ID, so
`Window::has_generated_label` recognises the server's own handiwork and nothing else; a chosen name
wins, and if the server ever changes that form the method returns false and the client shows the
label, which is the safe way to be wrong.

**Name a process by `argv0`, not by `name`.** The reference says to use "the first of script,
argv0, and name that is present", and on NixOS the reason is plain: `sleep` resolves through a
symlink into a multi-call binary, so `name` is `coreutils` and only `argv0` says `sleep`.

**Also, two things about testing this.** A command only becomes the foreground process when the
shell puts it in its own process group, so `sh -c 'sleep 900'` reports the shell — the test needs
`sh -mc` to turn job control on, and a trailing `; true` to stop the shell execing a lone final
command into itself. And the client now reads every window's terminals rather than only the drawn
ones: a tab for a window you can't see is exactly the one that has to say what is happening behind
it. Block events already arrive for the whole attached session, so following them costs nothing.

## 2026-12-05 — "Changed" events fire on change; "report" events fire on every report

**What we found.** A terminal's own events don't behave alike, and the difference decides how a
client has to read them. `program_status_changed` is sent "for every report, even one that changes
only `updated_at`", so a client that misses one gets another a moment later. `title_changed` and
`pwd_changed` are sent only when the value actually *changes*, and are coalesced on top of that —
"some changes are skipped, but the newest is always sent". A program that prints the same title
again produces nothing at all.

Both halves bit. A test whose program looped printing the same title, directory and status every
second saw the status arrive and the title never, because the title changed exactly once and that
one event landed before the client was listening. And because the coalescing runs on the server's
own schedule, `title_changed` can arrive *after* a `program_status_changed` the program printed
earlier — event order on the control connection is not the order the program wrote the sequences.

**Why it matters.** It makes "call it once and then follow the event", which every one of these
methods says in its own description, load-bearing rather than an optimisation: without the read at
attach there is no second chance at a title. And it rules out writing a test — or a client — that
infers one event from another having arrived.

**What changed.** `src/backend.rs` reads `title`, `pwd`, `program_status` and `ports` once when a
block becomes visible and then follows the events, and `tests/rex_features.rs` waits for the whole
picture rather than for one event it assumes implies the rest. The payload shapes are in
[protocol-findings.md](./protocol-findings.md) — they are not in the API reference at all, which
documents the methods but not the block events; they come from `block_creator.list`, where
`api.events` is an object keyed by event name.

**Also.** `block_event` does reach a client that bootstrapped with `event_scope: "session"`: the
bootstrap's attach to the session it shows is what carries it. That was a prediction in the
findings doc and is now a passing test.

## 2026-12-05 — The renderer can now be read back, and it catches what it was built for

**What we found.** `iced_test`'s `Simulator` will build the real widget tree without a window and
hand back a drawn frame, which closes the gap the last three entries kept running into: every grid
held the right cells while the screen showed nothing. Two things about it are worth knowing. It
takes its renderer from `ICED_TEST_BACKEND`, and with nothing set it uses **wgpu** — the same
renderer the app uses, which matters because both clip bugs were wgpu's behaviour and a tiny-skia
suite would have been blind to them. And the only way it gives up its pixels is by writing a PNG,
named after the renderer that drew it, so the harness writes one and reads it back.

**Why it matters.** The useful assertion turned out not to be a golden image. A committed PNG only
holds if the renderer, the scale and the font all match, and the font does not: `makeFontsConf`
also includes `/etc/fonts/conf.d` and `~/.nix-profile/share/fonts`, so inside the devShell
`monospace` still resolves to whatever the host has (Hack, here) rather than to the DejaVu the
flake names. A region's colour survives all of that.

**What changed.** `tests/common/snapshot.rs` builds an `App`, feeds it the same `backend::Event`s
the backend sends, draws it at a fixed 1024×768, and exposes the frame as colours: `dominant` over
a rectangle, `ink` against a background, `contains`, and a `sketch` that prints a coarse picture of
the frame in a failure message. `tests/snapshots.rs` asserts on pane rectangles, the cursor's cell,
a cell's background colour, glyphs reaching the screen, the focus border, draw order for floating
layers and zoom, and that a click lands on the pane under it. `App` and `Message` are public for
this, with their fields still private; the suite is behind the `snapshots` feature so `checks.unit`
needs no renderer.

**It was checked against the bugs it exists for.** Putting `with_clip` back — in both the form that
clipped without translating and the form that translated and dropped every mesh — fails 7 of the 11
tests. Both were green across the whole model-level suite when they shipped.

**Also.** Every run leaves its frames in `target/snapshots/`, so there is always something to open
and look at. `CHICXULUB_SNAPSHOTS=compare` turns on byte-exact baselines in `tests/snapshots/` and
`=update` rewrites them; they are off by default and nothing is committed, because of the font.

## 2026-12-05 — A session outlives its last window, and bootstrap will hand you that one

**What we found.** Starting against a server that already had sessions sometimes opened to an
empty window, while `rex window ls` plainly showed a window existing. A session does not end when
its last window closes: a session whose shell exited stays on the server with nothing in it, and
`session.bootstrap` attaches "the first session it can", which can be exactly that one. The client
then had a valid view with no windows and nothing to draw, and no way out of it.

It compounded itself. Because the client used to create a session whenever bootstrap reported
none, each start could leave another labelless session behind — `dusty-grotto`, `sunlit-cove` and
friends are the server's own generated labels, so a pile of them is a pile of sessions *we* made.

**Why it matters.** The failure looks like the client has lost the server rather than like it
picked the wrong session, and nothing on screen says which session is being shown.

**What changed.** `open_session` in `src/backend.rs` now prefers a session that actually has
windows, attaching to the others before making anything new; if every session is empty it opens a
window in the one it has rather than creating another session; and only a server with no sessions
at all gets a fresh one. `tests/startup.rs` builds the exact state — two sessions, one emptied —
and checks the client lands on the one with a window and creates nothing.

**And the UI now says which session it is showing.** A client that shows one of several things has
to name the one it picked: without that, landing on the wrong session is indistinguishable from the
client being broken. `src/ui.rs` has a session strip above the window tabs, with the current
session highlighted and the rest a click away — the same shape Rex for macOS uses, where a session
is a group of windows and windows are its tabs.

**Also.** An empty session's view omits `windows` rather than sending null, which `#[serde(default)]`
already handled — but the reference documents these arrays as "array of objects or null", and serde
rejects an explicit null even with a default. They now go through a deserializer that treats null
as empty, with tests for both shapes.

## 2026-12-05 — A ctrl combination must not pass its control character on as text

**What we found.** Ctrl+F, Ctrl+B and Ctrl+P did nothing in a shell. iced takes its `text` from
winit's `text_with_all_modifiers()`, so Ctrl+F arrives carrying `U+0006` — and we forwarded that as
the text the key typed. Given `key_f` + `ctrl` + text `U+0006`, the server encoded "ctrl plus
U+0006", which has no legacy form, so it emitted the Kitty sequence `CSI 6;5u`. A shell ignores
that, so the keys appeared dead. With the text left empty the server encodes the key itself and
sends `0x06`, which is `forward-char`.

**Why it matters.** It fails silently and looks like the shell's fault rather than the client's,
and the same mistake covers Enter, Tab, Backspace and Escape, whose `text` is also a control
character.

**What changed.** `src/keymap.rs` drops text that is entirely C0 controls or DEL, since a key that
"types" a control character is really an encoding of that key, not text. `tests/input.rs` checks
the three keys arrive as `0x06`, `0x02` and `0x10` by reading them back through `cat -v`.

## 2026-12-05 — iced's `with_clip` silently drops every mesh inside it

**What we found.** There was no cursor, and an editor's selections never appeared. Both are
rectangles, and `Frame::with_clip` renders the text drawn inside it while quietly discarding the
meshes. A magenta square drawn at the clip's own origin didn't appear either, so it isn't a
coordinate problem: inside a clip, `fill_rectangle` and `fill` simply don't reach the screen, and
only `fill_text` does.

**Why it matters.** Backgrounds and the cursor are the parts of a terminal that aren't glyphs, so
this removed exactly the half of the renderer that text hides. It also explains why milestone 2
looked perfect: that version had no clip at all, and the clip arrived with panes in milestone 3.

**What changed.** `src/ui.rs` translates with `with_save` instead and draws only the cells that fit
in the pane, so the content stays inside without a clip region. The deeper lesson is that the
headless tests could not have caught any of it — every grid held the right cells the whole time —
and that the design doc's snapshot layer (`checks.snapshots`, `iced_test`) is the only thing that
would. That layer is still unbuilt, and until it exists the renderer needs eyes on it.

## 2026-12-05 — Starting a server is a CLI call, not something to reimplement

**What we found.** `rex server start` is idempotent, returns only once the server is accepting
connections, and with `--json` prints the endpoint it is listening on. It also knows where a
personal server's socket belongs, which depends on `REX_RUNTIME_DIR` and the account.

**Why it matters.** A desktop client should open to a terminal rather than to an error, which means
it has to cope with no server and no sessions. Working out the socket path ourselves would
duplicate logic that changes with the server's own conventions, and racing to create the socket
would be worse.

**What changed.** `src/launch.rs` probes the socket first — a plain `UnixStream::connect`, cheaper
than spawning anything — and only shells out to `rex server start --json` when nothing answers. It
honours `REX_AUTOSTART=0` the way the rest of the ecosystem does, and refuses to autostart a
non-local endpoint, since a Tailscale or SSH host is someone else's machine. The empty-server half
is in the backend: when `session.bootstrap` returns no `selected_session`, it calls
`session.create` with one shell and then `session.attach`, because bootstrap's `attach_all` is not
enough to open a data connection.

## 2026-12-05 — iced's `with_clip` clips without translating

**What we found.** Every pane but the top-left one drew blank. `Frame::with_clip(region, …)` sets
the sub-frame's `clip_bounds` to the region but gives it an **identity** transform
(`Frame::new(bounds)` in `iced_wgpu`), so drawing "inside" a clip still uses canvas coordinates.
Each pane drew its grid at the canvas origin and was then clipped to its own rectangle, which
erased all of them except the pane that happened to sit at the origin. The fix is one
`frame.translate(…)` to the region's origin inside the closure.

**Why it matters.** It is the opposite of what the name suggests, and it fails in the most
misleading way: the pane whose origin is (0, 0) looks perfect, so the layout appears to work.

**What changed.** `src/ui.rs` translates before drawing each pane. More importantly, it showed
where the headless tests stop: the backend tests were green the whole time, because every grid
genuinely had its content — the bug was purely in turning that into pixels. A screenshot found in
one look what no amount of model-level testing would have.

## 2026-12-05 — The backend stops when the UI can no longer send commands

**What we found.** A test that read backend events but dropped the `Command` sender from
`Event::Ready` saw the backend shut down immediately after the first view. The select loop treats a
closed command channel as "the UI is gone" and returns.

**Why it matters.** It is the behaviour we want in the app — nothing should keep running once the
window closes — but it makes the command sender part of the contract rather than an optional
convenience, and a test that ignores it fails in a way that looks like a server problem.

**What changed.** Nothing in `src/backend.rs`; the test harness in `tests/session_sync.rs` holds the
sender, as the real UI does. Worth remembering when writing any other driver for the backend.

## 2026-12-05 — Never test a terminal against a login shell

**What we found.** The first grid-oracle test passed its text assertions while the program under
test had never run. A shell *echoes the command you type*, so `screen.contains("ORACLE-TWO")`
matched the echo of `printf '…ORACLE-TWO…'` rather than its output. Separately, a machine with no
`~/.zshrc` runs `zsh-newuser-install`, which swallows keystrokes — in an early spike it ate a
character and turned `echo` into `cho`.

**Why it matters.** Both failures are silent and look like success. A terminal client's tests are
especially exposed, because the thing under test is the same thing that echoes the input.

**What changed.** Integration tests start their block with a program rather than a login shell
(`rex new … -- sh -c '…'`, or `cat` for input tests): no prompt, no shell startup, output on screen
as soon as the block starts. Assertions match whole lines, never substrings. Tests also poll until
the expected line appears, because the reference says output "can take a moment".

## 2026-12-05 — rio-vt and Ghostty agree, so far

**What we found.** With the grid seeded from `format` with `format: "vt"` and the live stream
applied on top, our rio-vt grid matched the server's Ghostty screen line for line, and bold and
the 256-colour red survived into our cell attributes.

**Why it matters.** The design doc's drift risk is real in principle, but it isn't showing up on
ordinary output, so the resync path can stay a fallback rather than something to run routinely.

**What changed.** Nothing yet. The oracle is now a test (`tests/grid_oracle.rs`), so divergence
shows up as a failure rather than a visual bug.

## 2026-12-05 — rio-vt 0.5.32 needs no lock, which retires a logged risk

**What we found.** The design doc flagged that "the 0.5.32 docs and the example on main already
disagree on the terminal lock type". In 0.5.32 as shipped, `Processor::advance` takes
`&mut Crosswords` directly, with no lock type involved, which is what its own examples do.

**Why it matters.** It removes a piece of uncertainty from the terminal core, and confirms driving
`Processor` directly rather than through `performer::Machine` — there is no local PTY to wrap.

**What changed.** `src/terminal.rs` is the only module that touches rio-vt, and it hands the rest of
the client a plain `Screen` of resolved cells. The pin on an exact version stays.

## 2026-12-05 — iced loads its graphics libraries at run time

**What we found.** Outside the flake's devShell the app panics immediately with
`WaylandError(Connection(NoWaylandLib))`. iced reaches Wayland, X11, libxkbcommon and the Vulkan
loader through `dlopen`, so they must be on `LD_LIBRARY_PATH`, not just present at build time.

**Why it matters.** It fails at startup with an error that names a library rather than the real
cause, and `cargo build` succeeding says nothing about it.

**What changed.** Nothing — the flake's devShell already sets `LD_LIBRARY_PATH`. Worth knowing that
`cargo run` outside `nix develop` cannot work, and that this is the first thing to check if the app
won't open a window.

## 2026-12-05 — Two iced 0.14 shapes that fight type inference

**What we found.** `Subscription::run_with` takes a plain `fn(&D) -> S` pointer, so the stream must
be a nameable type: a function returning `impl Stream` won't coerce, and an async closure inside
trips the higher-ranked lifetime check. Returning `Pin<Box<dyn Stream + Send>>` works. Separately,
`.theme(|_| Theme::Dark)` fails with "implementation of `Fn` is not general enough" until the
closure's argument is annotated `|_: &App|`.

**Why it matters.** Both produce errors that point at the whole `iced::application(…)` chain rather
than the offending line, so they cost more time than they should.

**What changed.** `src/ui.rs` uses a named `backend_stream` returning a boxed stream, and annotates
the theme closure. The compiler's own suggestion was right for the second one.

## 2026-12-05 — The terminal stream is not VT bytes, and that reshapes the terminal core

**What we found.** A `rex.data.terminal.v1` stream opens with a snapshot in **Ghostty's** snapshot
format, then the program's output, with Rex's own messages interleaved as APC sequences
(`ESC _ rex1;<nonce>;<json> ESC \`). Measured on a fresh 80×24 zsh: 1,727 bytes of snapshot, then a
`resize` message, then clean VT. The reference is explicit that the snapshot is for emulators built
on Ghostty.

**Why it matters.** The design doc has each stream task "feed every received byte to rio-vt's
`Processor`". Doing that would hand rio-vt 1.7 KB of foreign binary on the first read and garble the
grid before any output arrived. This is the rio-vt/Ghostty divergence the doc logged as a gradual
drift risk, except it bites on byte one.

**What changed.** A pre-parser sits in front of rio-vt (`src/stream.rs`), splitting the stream into
snapshot, Rex messages, and VT bytes. The snapshot is discarded and the grid is seeded from
`com.superlogical.terminal.format` with `format: "vt"` instead — which promotes the design doc's
fallback to the primary path and makes first attach and resync the same code. The snapshot has no
announced length, so the boundary is the first APC sequence carrying the right channel nonce.

## 2026-12-05 — The server's own API reference is the only real protocol spec

**What we found.** The public docs at superlogical.com document the CLI and Lua layers and say
nothing about the wire format. The server serves its own full reference, built from its own API, at
`/llms.txt` (Markdown), `/llms.html`, and `/api/help` (JSON with JSON Schema per method). The same
document is compiled into the `rex` binary as a Go template, so it can be read without a server
running.

**Why it matters.** The design doc treated the wire formats as the project's main unknown and gated
UI work on a spike against a running server. Most of that was answerable from the shipped binary
before a server existed, and the parts that weren't were small.

**What changed.** The rendered reference is checked in at
[rex-api-protocol.md](./rex-api-protocol.md) and regenerated with `chicxulub … spec`, so protocol
questions never need a live server again. Note `/llms.txt` sits at the root, not under `/api` like
every endpoint it documents.

## 2026-12-05 — Revision negotiation makes a client version gate unnecessary

**What we found.** The client sends `api_revision` and `api_min_revision` in its hello; the server
picks the newest both speak, names it in the welcome, and translates every later message into that
revision's shapes. Confirmed by accident: a build still claiming revision 17 against a revision-31
server got `api_revision: 17` back and every call worked.

**Why it matters.** The design doc's risk table plans to read `api_revision` from `server.version`
at connect and "refuse unknown ranges with a clear message". That would refuse servers that would
have worked, and it duplicates something the handshake already does properly.

**What changed.** Pin the revision the client is written against and let the server adapt. The only
failure worth handling is a 1008 close meaning no shared revision.

## 2026-12-05 — Schemas can be wrong by omission, and the server won't tell you

**What we found.** `block.event`'s `mouse` and `wheel` payloads appear in neither `/llms.txt` nor
`block_creator.list`, which declares only server→client block events. Their fields are in the
server's compiled types. Worse, every field is optional and the server ignores fields it doesn't
know, so a bad *value* fails loudly (`unknown wheel delta mode`) while a misspelled *field* is a
silent no-op.

**Why it matters.** Input that silently does nothing is the hardest kind of bug to find in a
terminal, where the obvious explanation is always "the program ignored it".

**What changed.** Mouse and wheel payloads are written down in
[protocol-findings.md](./protocol-findings.md), and the client should validate these payloads itself
rather than trusting the server to reject a mistake.

## 2026-12-05 — Probing a live server is how you recover an undocumented schema

**What we found.** Sending a deliberately invalid enum value makes the server name the field and the
constraint in its error (`decoding mouse event payload: unknown mouse action "nonsense"`). Sending
an empty payload shows which fields are required. Together they recover a schema the docs omit.

**Why it matters.** It's faster than reading the server's types, and it tests the server actually
running rather than the one we read about.

**What changed.** Nothing structural, but it's the first tool to reach for on the next undocumented
shape.
