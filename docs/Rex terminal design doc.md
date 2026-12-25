# Rex terminal: design doc

Dec 5, 2026 · @danny

## Summary and goals

Rex Terminal is a desktop Rex client written in Rust. It attaches to a rex server, keeps a local copy of each terminal block's screen in rio-vt, and draws sessions, windows and splits with iced. The rex server runs every shell, owns every PTY and keeps all scrollback, so the client never spawns a local shell or answers terminal queries itself.

Goals for v1:

- Attach to a local rex server over its Unix socket, list its sessions, and show one session's windows, splits and floating layers, kept in sync with other clients.
- Render each terminal block from a rio-vt grid, with smooth pixel scrolling through scrollback.
- Send keys through the server so its Lua key bindings run, and set size and colours as the block's owner.
- Show the Program Status (OSC 7501) and Program Resume (OSC 7577) records the server keeps for each terminal.

Not in v1: packaging and distribution (this is a personal tool, run from the flake), local shells without a server, remote servers over Tailscale or SSH (the transport layer is built so they can be added later), pairing and Tailscale administration (the `rex` CLI covers those), and inline images.

## Background: what Rex provides

Rex pairs native terminal apps with a multiplexer server that runs on Linux, FreeBSD or Windows ([docs index](https://www.superlogical.com/rex/docs/llms.txt)). The server stores session state and keeps each terminal's screen and history while no app is connected, so session restore happens on the server, not in the client ([docs](https://www.superlogical.com/rex/docs/llms-full.txt)). The server's terminal tracks modes under Ghostty's names, so the authoritative terminal state is a Ghostty terminal on the server; the client's rio-vt grid is a mirror of it.

The server API (from `GET /api/help`, 82 methods plus block methods) organises everything as follows:

| Object | ID form | What the client does with it |
| --- | --- | --- |
| Session | `session:<uuid>` | Attach to it to get its view and events; one session is shown at a time |
| Window | `window:<uuid>` | Shown as a tab, in the order `session.view` lists |
| Layer | `layer:<uuid>` | One tiled layer that fills the window, then floating layers from back to front, each with `[x, y, w, h]` bounds as fractions of the window |
| Split | `split:<uuid>` | A node of a layer's layout tree, with a direction and a ratio |
| Block | `block:<uuid>` | A running thing made by a creator and flavor; terminals are `com.superlogical.terminal.shell` |
| Client | `client:<uuid>` | This app's connection; it keeps the same ID when it reconnects |

A client uses two kinds of connection:

- **Control connection.** Method calls and replies, plus events numbered by `seq` with no gaps. `session.bootstrap` sets it up in one call.
- **Data connections.** One WebSocket to `/api/data` per block stream, opened with a single-use ticket from `data.connect` or from `session.bootstrap`'s `data_tickets`. Terminal output uses the subprotocol `rex.data.terminal.v1`; file transfers use `rex.data.bytes.v1`.

## Architecture

The client has three layers: connections to the server, a local model of each session and terminal, and the iced UI that draws them. All terminal state that matters lives on the server; the client's copies exist to draw quickly.

&#91;embedded content: client architecture · server, two connection kinds, three client layers\]

Output flows down the right-hand column, one stream per terminal block. Structure and input go through the left-hand column: the control task keeps the session model current, and the UI sends input back through it.

| Crate | Used for |
| --- | --- |
| `iced` | Window and its own chrome, the sidebar, panes, the terminal widget |
| `rio-vt` | `Processor` and `Crosswords`: parsing the stream and holding each block's grid |
| `tokio`, `tokio-tungstenite` | Control and data connections |
| `serde`, `serde_json` | API requests, replies and events |

## Design system

The client's appearance comes from a design system kept at [docs/design-system](./design-system),
and nothing in the code invents a colour, a size or a typeface. `src/theme.rs` transcribes its
tokens, and tests parse `tokens.json` at build time so the two cannot drift apart unnoticed: a
token without a field in `Theme` fails a test rather than a review.

Its principles decide more than the palette. Terminals are never dimmed or tinted, so chrome takes
the edges and colour appears only when a program has something to say. Boxes are told apart by
outlines and gaps rather than by shade, which is why `bg` and `term-bg` are the same value and a
focused pane is a thicker ring rather than a brighter fill. No status is told by hue alone: each
carries its own drawn shape and its word in a tooltip. Nothing animates but the panes, which slide to a preview while one is dragged.

| Piece | Where |
| --- | --- |
| Tokens: colour, spacing, radius, elevation, type | `src/theme.rs`, from `docs/design-system/tokens.json` |
| Drawn shapes: status icons, chrome glyphs, the bell, the prompt arrow | `src/icons.rs` |
| Primitives: buttons, key chips, the dialog shell | `src/components.rs` |

**Dark only.** The system defines a light theme and the client does not implement one: `Theme` is a
value with a `dark()` constructor and call sites read fields off it, so adding light is a second
constructor rather than a rewrite. Reading `color-scheme` from the XDG portal, which the system
asks for, would need a D-Bus dependency and is not worth it yet.

### Where this client departs from the system

Two places, each decided deliberately rather than drifted into. They are listed here because a
difference nobody wrote down becomes a bug report later.

Two others were on this list and have left it: the **always-present bell** and the **palette's
accent shadow** were both departures from v1 of the system, and v2 specifies both — the bell's
idle `chrome-muted` and lit `pop-yellow` are now in the NotificationTray README and the CSS, and
`accent-shadow`'s usage text now names the command palette. We and the system's author reached the
same conclusion separately, which is the best outcome a departure can have.

| Departure | The system says | Why we differ |
| --- | --- | --- |
| The pane body has **no top inset**: `pane-inset` is 8 on the left, right and bottom and 0 on top | `.rt-pane-body { padding: var(--pane-inset) }`, uniform | The inset exists so the `radius-pane` corner never clips a glyph. At the top the header already covers both corners, so the inset bought nothing but air — and with the header text centred in its 32px it put 22.5px between that text and the first row against 6.5px between rows. `panes::body_padding()` is the one source of truth, and `grid_area` derives from it so the size we report can't disagree with what we draw. |
| The **search bar is anchored to its pane's top-right corner** | Dialogs float centre-top, as the palette and prompts do | Centre-top covers the rows where the matches are. A find bar that hides what you are finding is the wrong trade, so this one follows the palette in style but not in placement. |

**Elevation is hard offsets, never blurs**, which rests on an iced behaviour worth knowing about —
see the zero-blur shadow entry in [learnings.md](./learnings.md).

**Fonts** are the system sans and fixed-width faces resolved through fontconfig: Noto Sans at 13px
for the chrome and Hack at 13.33px with a 16px line box for the grid, both pinned by the flake. The
cell height is rounded to whole device pixels at every scale so fractional scaling never blurs
text, and the cell width comes from Hack's measured advance rather than a guessed ratio.

## Components

### Server transport

A `Transport` trait hides how the client reaches a server. It opens the control connection and each data connection for one endpoint, and nothing above it knows which kind of endpoint it is. Endpoints use the strings that `hosts.list` and the `rex` CLI's `-S` option already use, such as `unix:///tmp/rex.sock` or `studio.tail1234.ts.net`.

| Transport | Endpoint | Status |
| --- | --- | --- |
| `UnixTransport` | `unix://` path to the local server's socket | v1 |
| `TailscaleTransport` | The server's tailnet HTTPS address | Later |
| `SshTransport` | A host reached over SSH, forwarding the remote server's socket as `ssh -L` does | Later |

The control task and the stream tasks take a `Box<dyn Transport>`, so adding Tailscale or SSH means one new implementation and no change to the tasks, the model or the UI. Reconnect logic and ticket handling sit above the trait and stay shared.

### Control task

One tokio task owns the control connection. Its first request is `session.bootstrap` with `event_scope: "session"`, the preferred session, and a `data_tickets` entry for `com.superlogical.terminal` / `terminal` / `rex.data.terminal.v1`, so the reply carries a data ticket for every visible terminal. It applies the returned view first, then every event whose `seq` is higher than the reply's. A `session_view_changed` event carries only a revision and can arrive out of order, so the task calls `session.view` only when the revision is higher than the one it holds.

### Block stream tasks

One task per visible terminal block opens a WebSocket to `/api/data`, sends the ticket in the HELLO message, and feeds every received byte to rio-vt's `Processor` for that block's `Crosswords` grid. It drives `Processor` directly rather than through `performer::Machine`: there is no local PTY to wrap, and the server's terminal already answers queries such as device attributes. Any reply rio-vt produces for the PTY is dropped, because sending it would answer the program twice.

A new block, a reconnect, a window moved between sessions, or an undone close each needs a fresh ticket from `data.connect`. Tickets work once and expire.

### Terminal core

Each terminal block has one rio-vt `Crosswords` behind its lock: grid, local scrollback, modes, and `TerminalDamage` for redrawing only changed rows. The stream task writes to it and the renderer reads it. If the stream does not start with the current screen, the task seeds the grid from `com.superlogical.terminal.format` with `format: "vt"` and the `extra_*` flags (cursor, modes, palette, scrolling region, tab stops and so on) before it applies streamed bytes.

### iced UI

- **Window chrome.** The client draws its own frame. It asks KWin for no server-side decoration, keeps the surface translucent so the compositor can blur the wallpaper behind `window-ground`, and rounds the window to `radius-pane`. Minimize, maximize and close sit in Plasma's order in the control strip; empty strip space and the sidebar's empty top start a window move, a double-click there toggles maximize, a right-click opens the compositor's own menu, and invisible 6px edges start a resize. `--system-chrome` hands the frame back to KWin and drops our three buttons. There is no drop shadow: KWin draws none for an undecorated window, and both ways to get one — an oversized transparent surface we paint ourselves, or `org_kde_kwin_shadow` plumbed by hand — cost more than the gain.
- **Sidebar.** Sessions and their windows live in a vertical sidebar; there is no horizontal tab strip. Expanded it is 208px: a host block with a connection dot, one row per session with its windows nested beneath, and "+ New session" at the foot. Collapsed it is a 52px rail of session initials, where hovering one floats its window list over the panes without moving them. The connection dot keeps the same pixels in both states — one constant places it and a test asserts the two agree — because it is the one thing on screen that never changes meaning, and a control that jumps when its neighbours collapse reads as a glitch. Clicking it opens the settings panel, which is where "what am I attached to" is answered at length; the dot is the short version of the same question. A session row carries the **most urgent** status among every pane of every one of its windows, so a blocked agent is visible without switching sessions; a window row carries the status of its **most recently focused** pane. The two rules can disagree, and that disagreement is the point — the session tells you something needs you, the window tells you where you left off.
- **Every session is live.** The control connection bootstraps with `event_scope: "all"`, so block events arrive from sessions the client is not showing and the sidebar stays current for all of them. Only the shown session opens data streams and holds grids; the rest are read one call chain at a time, behind everything else, so a server with many terminals fills in gradually rather than in a burst.
- **Panes.** The layout tree's `rect` fractions give each block's pixel rectangle directly, so no split arithmetic happens on the client to draw them. A custom layout widget places one widget subtree per pane at its rectangle, inset by half a `pane-gap` on each shared edge and snapped to whole device pixels. Each pane is a 32px header above its grid: the title and working directory, an owner chip when another client holds the block, the scroll and port indicators, a status icon, and split, zoom and close controls that appear on hover or focus. The grid starts directly under the header, with the body's inset on three sides but not the top — see the departures table above. How far a pane is scrolled back is a development overlay, drawn only under `--debug-overlays`: it is a row count that means something while debugging the scrollback and nothing to anyone else. Dragging a border calls `session.resize_pane`; the server's next view moves it.
- **Terminal widget.** A custom iced widget per pane draws the visible rows of a `Crosswords`, the cursor, the selection, search matches and hyperlinks, clipped with the renderer's `with_layer`. It is a widget rather than a `Canvas` because a canvas cannot clip at all in iced 0.14, and smooth scrolling needs a real clip. Smooth scrolling keeps a fractional pixel offset and draws one extra row from local scrollback. It applies only to scrollback; on the alternate screen the wheel goes to the program.
- **Selection, search and links** come from `Crosswords` rather than from a second implementation of our own. Three overrides can land on one cell, and they are ordered: selection wins its fill and text, then a search match, then a link — a selection is the person's, a match was found for them. The current match keeps its `fg` ring through a selection so the search never loses its place. Local selection is gated on the program having asked for mouse reports, not on the alternate screen, so a pager that never asked still lets you select; Shift forces it when a program does hold the mouse.
- **A link is untrusted input.** Only `http`, `https`, `mailto` and `file` are opened, never through a shell, never without the person choosing the menu item, and the real target is shown first — see [learnings.md](./learnings.md).
- **Dragging.** The `pane-gap` is the resize hit area; dragging it sends `session.resize_pane` continuously, because the design draws no local preview and the border would otherwise not move until release. A floating layer moves by its header and sends `session.resize_layer` once, on release, following the pointer locally meanwhile. A tiled pane also moves by its header, once the pointer has gone 6px: every pane slides to where the drop would put it, and the release sends one `session.move_block`. That preview is the one place the client does split arithmetic (`Window::rects_after_move`), because the server has no way to ask what a move would give. The panes stay as previewed until the server's view agrees, or slide back after 2 seconds without one. The backend coalesces queued resizes, keeping the latest per block pair and per layer.
- **Touch.** The rule is to slide for the usual thing and hold to pick something up: a slide scrolls a terminal or resizes a gap, and a hold of 500ms comes before moving a pane, reordering a tab or selecting text. Holding and letting go opens the context menu, on release, so that no menu shows and then goes away when the finger slides on. `touch::Contact` tells these apart, from iced's own finger events, and the pane layout turns a held slide into the same drag a pointer makes. In a pane that things can be dragged out of, a held slide asks the block what is there, as a mouse drag does, and selects only if it has nothing. A slide in a terminal goes through the wheel's path as pixels, so a program that has the wheel gets notches and our scrollback gets the pixels, with a flick on top. While a finger is what is pointing, pane headers fold to a three-dot menu and close, and menu rows grow to 40px. Moving the whole window by touch is left to the compositor's own gestures: winit 0.30 starts such a move with the pointer's serial only.
- **Panels.** One panel at a time sits over the panes and holds the keyboard while it is open, as a Lua prompt does; a prompt arriving closes it, because something is waiting on the prompt. The **command palette** (`client.palette.toggle`, `Shift+Super+P` as in Rex for Mac) lists every action in one place: this client's own, which it declared, and the server's, which come back in `client.keymap`'s `actions` — the configuration file's and each block creator's. A block *method* has no title and is left out, as the reference says to; so is any action whose schema has required arguments, which is why Rex ships a separate action per direction. Each row carries the key bound to it, so the list teaches the shortcut while it is used, and the server's own actions run through `client.action` with `origin: "palette"`. The **settings panel** (`client.settings`, `Super+,`) shows what the client is attached to, where the configuration file is, the keymap's diagnostics, and every resolved binding grouped the same way — plus a probe that reports the last key the client received, in the spelling a binding would use. The probe is the only way to tell a key the desktop swallowed from a key that did nothing. **Rename Session** (`session.rename`, which Rex calls it too, with no key by default) is a third panel: one field, prefilled with the session's name, where Enter sends `session.set_label` and Esc cancels. The text is made acceptable before it is sent — control characters become spaces, it is trimmed and cut to the server's 128 characters — and an empty field is sent as empty, which the server answers with the name it generated. The strip is not refreshed by hand; it follows `session_label_changed`. It is a panel of this client's own and not a prompt, because nothing on the server is waiting for the answer, and a `client.perform` of it is refused like the other panels.
- **Notices and the tray.** A notice is keyed by its *cause* — the connection, one restart's `instance_id`, one pane — so a cause never has two of them and an update rewrites the one it has. Dismissing takes a notice out of the corner but not out of the tray behind the bell, which holds every notice whose cause is still live; a cause that clears removes both together. The causes raised today are the connection, a server restart, and **a pane that has gone blocked**: the client reconciles the tray against the blocked panes after every event that can change them, rather than reacting to transitions, so the tray is a statement about the present and not a log. A blocked pane that is the focused pane of the session on screen raises nothing, because the person is already looking at it; one anywhere else offers "Go to pane", which switches session and window before focusing the block. **A toast is for something that just happened**, so a pane notice only floats into the corner when this client watched that pane go from calm to blocked. A pane that was already blocked the first time the client ever saw it goes straight to the tray: the bell lights and the sidebar shows it, but nothing pops. That is what stops a restart from replaying every toast the person had already dismissed, and it is kept as a per-block rule rather than a "during startup" one because background sessions load lazily — a session arriving a minute in must not announce its history either. Taking these to the desktop's own notification service is planned but not built; the research, including why raising our own window on Wayland is the hard part, is in [notifications-plan.md](./notifications-plan.md). The notice clears when the view reports that pane focused — arrival, not intent — because clearing on the click would only invite the next reconcile to post it again.

### Input

The client sends keys, not escape sequences. `client.key` takes the physical key (its W3C code in snake case, such as `key_a`), the modifiers, the modifiers the layout used, the typed text, the unshifted code point, a composing flag, and press, release or repeat. The server runs Lua bindings first and then encodes the key for the program, so the client needs no key encoder.

- Key sequences: the client gets its bindings from `client.keymap`, waits for a sequence to finish, then sends its last key with the earlier keys in `prefix`.
- Default keys go in two `defaults` layers. The upper one, `super`, is Rex for Mac's own shortcuts spelled the way the server spells them — `cmd`, which is this platform's Super — so that a binding learned on one Rex client means the same here, and `ctrl` stays with the programs in the terminal. The lower one, `fallback`, exists because Super is not the application's alone: a Linux desktop binds Super chords itself and takes them before any application sees them, so it holds one key the desktop can't take for each action whose Rex spelling it usually does (tabs by number, pane focus, page scrolling, paste) plus `Ctrl+Shift+P` for the command palette, which is the way back to everything else.
- Client actions such as split or close pane are declared to `client.keymap` and carried out with session methods such as `session.new_split` and `block.close` (with `undoable: true` when a person closed it). Closing the last window or pane of the session being shown closes the session too, with `session.destroy` and `undoable: true`, because a session outlives its last window and an empty one is clutter; the server can only hold a session for undo while it still has a window, so the client destroys it instead of closing the window first. A session that merely arrives empty is left alone, since another client may be about to fill it.
- Paste, mouse, wheel and focus go through `block.event` with types `paste`, `mouse`, `wheel` and `focus`.

### Size, colours and ownership

When clients disagree about a block's size, the block follows its owner. The client calls `session.own_block` with `mode: "take"` for the block a person is typing in and `"request"` for other visible blocks. On every pane resize it sends `com.superlogical.terminal.resize` with columns, rows and cell size in pixels, and on theme changes `set_theme`; both apply once the client owns the block.

## Rex integration

The server parses both Rex escape-sequence protocols itself, so the client reads their results through block methods and never parses OSC 7501 or 7577. No `vte` tap sits on the stream: the server sets `OSC7577_TOKEN` when it starts each shell, checks every report's MAC and time, and stores the records. The `vte` crate stays out of v1; rio-vt's own parser handles the screen.

| Feature | Read with | What the client shows |
| --- | --- | --- |
| Program Status (OSC 7501) | `program_status` | A badge per pane and tab for `working` (with progress), `blocked` (with what it waits for), `done` and `error` |
| Program Resume (OSC 7577) | `program_resume_records`, then the `program_resume_changed` event | The record a restart would resume, and whether a trust rule covers it. Commands and environment values can hold secrets, so they are never logged |
| Title and working directory | `title`, `pwd` | Pane and tab labels |
| Listening ports | `ports`, then `ports_changed` | Links to dev servers running in the terminal |
| Clipboard writes | `clipboard_written` event, `clipboard_read` | Copies text a program sent with OSC 52 to the system clipboard |
| File drop and download | The block's own `drag` and `drop` methods; later `rex.data.bytes.v1` streams | Drag a file from the desktop, or out of the file browser, onto any pane that takes it; a terminal types its path. Copying between machines, and dragging out to the desktop, are still to come |
| Opening files | `session.open_items` | "Open in new pane" and "Open with…" on a path or file link, and "Open File…" in the palette |
| Lua prompts | `client_prompt_requested`, `client.reply` | Text-input and pick prompts that `rex.ui` actions ask for (needs control API revision 17) |
| Undo close | `client.undo_close` | Brings back a pane, window or session closed in the last minute |

Methods in the first column belong to `com.superlogical.terminal` unless they name another prefix.

**Connecting and identity.** v1 connects over the server's Unix socket, where the server identifies the client by peer credentials. Tailscale and SSH come later, as new transports (see Server transport). Pairing a device is managed only over the local socket, so the client leaves it to the `rex` CLI.

## Concurrency and failure handling

The iced UI runs on the main thread; a tokio runtime runs the control task and one stream task per terminal block. Each stream task is the only writer of its block's grid, and the UI only reads it, so the one lock per grid is held briefly by one writer and one reader.

**Ordering.** On one control connection, the server runs `client.key`, `client.action`, `block.event` and the focus and layout methods one at a time, in the order they arrive. The control task therefore sends input from a single queue, never from parallel calls. `block.method` does not wait in that line, so a block method that must follow earlier keys goes through `client.action` instead.

**Redraws.** A stream task never waits on the UI. After a batch of bytes it marks its block dirty and sends one wake-up message through an iced subscription; the UI redraws dirty blocks at most once a frame, using `TerminalDamage` to limit the rows it draws.

**Failures and recovery:**

| Situation | What the server does | What the client does |
| --- | --- | --- |
| Client falls more than 8 MiB of events behind | Closes the control connection rather than skip events | Reconnects and calls `session.bootstrap` again for a fresh snapshot |
| Control connection drops | Keeps the client for up to 60 seconds as `lost`, then detaches it | Reconnects with the same client ID; owned blocks come back if no one took them |
| Server restarts (`instance_id` changes) | Restores sessions; view revisions jump ahead | Fetches `client.keymap` again and re-sends any `client.set_script` scripts |
| Window moved to another session, or a close undone | Ends the blocks' data streams | Gets new tickets with `data.connect` and opens the streams again |
| `session.bootstrap` fails | Part of the setup may already have happened | Closes the connection and starts over on a new one |
| Data ticket expires or is refused | Rejects the HELLO | Gets a new ticket; never retries the old one |

**Drift.** The client's rio-vt grid and the server's Ghostty terminal can read the same bytes differently. A "resync" action, and an automatic one after a stream reconnect, rebuilds a block's grid from `format` with `format: "vt"`.

## Testability

The client must be drivable and inspectable from code, so tests can send input, wait for a state and snapshot the UI without a person at the keyboard. Four layers cover it, from fastest to most realistic:

| Layer | What it tests | How |
| --- | --- | --- |
| Headless UI | Layout, panes, terminal widget rendering | `iced_test`'s `Simulator` runs the view without a window, simulates clicks and typing, and compares PNG snapshots against stored baselines. Recorded end-to-end runs use its `.ice` format and `iced_tester` |
| Fake server | Control and stream task logic, reconnects, event ordering | A `FakeTransport` behind the `Transport` trait replays recorded control events and data streams |
| Grid oracle | rio-vt against the server's Ghostty | After a scripted run, compare each block's `Crosswords` text with the server's `format` output (`text`, then `vt` with extras) |
| Live client | The real app against a real local server | `run --screenshot PATH --screenshot-after MS` starts the app, waits, writes a PNG of its own window and exits. This is how a change is confirmed to have reached the screen without capturing the rest of the desktop. The planned form is a set of test actions declared to `client.keymap` — `test.snapshot_ui`, `test.dump_grid`, `test.wait_idle` — called with `client.perform` (for example through `rex api call`), so the automation path is Rex's own and needs no extra socket |

Output formats are part of the design: a UI snapshot is a PNG plus a JSON dump of the session model, and a grid dump is per-row text plus attributes, so diffs stay readable. Test actions are compiled in only with a `test-hooks` feature.

## Development environment

Development happens on NixOS, and the project's own flake provides everything: the Rust toolchain, the libraries iced needs, and pinned rex servers for tests, with nothing installed system-wide. Rex publishes a Nix flake that packages the release binary rather than building from source ([Linux install docs](https://www.superlogical.com/rex/docs/linux/installation.md)); the project flake takes it as an input, so `flake.lock` pins the exact server version every developer and CI run tests against.

| Flake output | What it gives |
| --- | --- |
| `devShells.default` | Rust toolchain, `rex` CLI and server, the design system's fonts (Noto Sans and Hack), and the runtime libraries for iced's wgpu and tiny-skia renderers (Wayland, X11, libxkbcommon, Vulkan loader, fontconfig) |
| `apps.test-server` | Starts an isolated personal rex server with `rex -S <socket> server start`, its state and config in a temporary directory, and prints the socket path |
| `packages.default` | The client, run with nix run; no release packaging |
| `checks.unit`, `checks.snapshots` | `cargo test` and the headless `iced_test` snapshot suite, with fonts pinned by the flake so snapshots render the same everywhere |
| `checks.e2e` | A NixOS VM test that runs a rex server and the client, and drives it through the test actions in Testability |

**Isolated test servers.** Each integration test starts its own personal server so tests never touch the developer's real sessions. The harness sets `REX_RUNTIME_DIR` and `XDG_STATE_HOME` to a temporary directory and passes the socket path with `-S`; it sets `REX_AUTOSTART=0` so a stray `rex` command can't start a server elsewhere ([server modes](https://www.superlogical.com/rex/docs/linux/server-modes.md)). A personal server stops on its own about 10 seconds after its last session and connection close, so the harness also stops it explicitly with `server.stop` at teardown, to keep test runs short.

**Isolation tiers.** Test servers run at three levels of isolation. The deciding constraint is the v1 transport: a Unix socket only crosses a boundary that shares the host kernel, and the server identifies callers by the socket's peer credentials.

| Tier | Isolation | How the client reaches the server | Use for |
| --- | --- | --- | --- |
| Personal server process | Temporary directories and environment variables | The socket path passed with `-S` | Fast integration tests, run on every change |
| NixOS container (systemd-nspawn) | Separate system, shared kernel | The container's socket directory bind-mounted to a host path | Shared-server mode through the NixOS module, server restarts, reconnects |
| NixOS VM test or microVM (microvm.nix) | Separate kernel | Not over a Unix socket; a forwarder would hide the client's credentials | `checks.e2e` now, with client and server in the same VM; Tailscale and SSH transports later, across two machines |

One `nixosConfigurations.rex-test` in the flake defines the server, and both the container and the VM test use it, so every tier above the first runs the same server configuration.

A container that uses private user namespaces maps UIDs, so the client's host UID may not match what the server sees and peer-credential checks may refuse it. The container tier uses the host's UIDs, or connects through the shared server's `rex` group.

**To confirm in the spike:** whether the server honours `XDG_CONFIG_HOME` for `init.lua`, so tests can load their own key bindings and resume rules; and how the server compares peer credentials, which decides the container tier's UID mapping.

## Open questions, risks and milestones

The wire formats are the main unknown: the server's method reference describes what each call does, but not how messages are framed. A spike against a running server should settle these before UI work starts.

**Open questions:**

- [x] How the control connection is framed. Settled: one JSON object per WebSocket text message at `/api/control`, subprotocol `rex.control.v1`. The server's own reference is checked in at [rex-api-protocol.md](./rex-api-protocol.md).
- [x] What `rex.data.terminal.v1` carries. Settled, and not what was assumed: a Ghostty snapshot, then VT bytes, with Rex's messages interleaved as APC sequences. See the stream entry in [learnings.md](./learnings.md).
- [x] The payload shapes of `mouse` and `wheel` events for `block.event`. Recovered by probing a live server; written down in [protocol-findings.md](./protocol-findings.md).
- [x] The full list of events and their fields. Block events are in `block_creator.list` under `api.events`, not in the method reference.
- [x] Whether the stream forwards Kitty graphics, and whether to render them. It does, and they are drawn; see open question 5 in [protocol-findings.md](./protocol-findings.md).

**Risks:**

| Risk | Effect | Mitigation |
| --- | --- | --- |
| Undocumented protocol changes | Client breaks on a server upgrade | Retired: the handshake already negotiates a revision both ends speak and the server translates to it, so a version gate of our own would refuse servers that work. Pin the revision we are written against; the only failure worth handling is a 1008 close meaning no shared revision |
| rio-vt API churn (pre-1.0) | Build breaks on update | Pin an exact version; keep rio-vt behind one module. The lock-type worry was unfounded — `Processor::advance` takes `&mut Crosswords` |
| A zero-blur shadow is undefined in WGSL, so hard-offset elevation may not render on some GPU | Every elevated surface loses its shadow, or gains a solid block | Measured correct here and covered by a test that fails loudly elsewhere; the fallback is a one-child widget drawing the offset quad itself |
| rio-vt and Ghostty interpret sequences differently | Local screen drifts from the server's | Resync from `format` (see Drift above) |
| Local scrollback only covers what streamed since connect | Smooth scrolling has little history to show | Seed scrollback from `format` on attach, if the stream doesn't send it |

**Milestones:**

1. ~~Protocol spike: a CLI that bootstraps, lists sessions, opens one data stream and dumps its bytes.~~ Done.
2. ~~One terminal: a single block in an iced window, rio-vt grid rendered, keys through `client.key`, resize as owner.~~ Done.
3. ~~Whole session: layout tree, floating layers, zoom, focus kept in sync with other clients.~~ Done.
4. ~~Rex features: status badges, resume records, clipboard, file drop, prompts.~~ Done.
5. ~~Polish: smooth scrolling, reconnect and resync, keymap and Lua prompt support.~~ Done.
6. Design system, in four parts: the token foundation and fonts; pane chrome and the drawn icons; the sidebar, the control strip and client-side window decoration; then the dialog shell, notices, the notification tray and context menus.
7. ~~The interactions the design system assumes and the client still lacks: dragging a pane gap to resize and a floating layer to move, selecting and copying terminal text, searching the grid, and OSC 8 hyperlinks.~~ Done.

Still open after that: a light theme and following the desktop's `color-scheme`; the session-number
chips the sidebar shows while the shortcut modifier is held; detecting bare filesystem paths in
output, which the ContextMenu card asks for beside links; and the remaining context-menu rows that
need actions the client does not have — renaming a pane or window, reordering sessions, and closing
a session outright.

## Sources

- Rex server API reference, from the server's `GET /api/help` (attached JSON)
- [Rex docs index](https://www.superlogical.com/rex/docs/llms.txt) and [full docs](https://www.superlogical.com/rex/docs/llms-full.txt)
- [Program Status Protocol](https://www.superlogical.com/rex/docs/build/program-status.md) and [Program Resume Protocol](https://www.superlogical.com/rex/docs/build/program-resume)
- [rio-vt `Machine` docs, 0.5.32](https://docs.rs/rio-vt/0.5.32/rio_vt/performer/struct.Machine.html) and [rio-vt crate docs](https://docs.rs/crate/rio-vt/latest)
- [rio-vt `pty_latency` example](https://github.com/raphamorim/rio/blob/main/rio-vt/examples/pty_latency.rs)
