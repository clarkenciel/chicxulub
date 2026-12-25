# Protocol findings

Dec 5, 2026

Answers to the open questions in the [design doc](./Rex%20terminal%20design%20doc.md).

All of it is now **confirmed against a live rex 1.0.1 server** (API revision 31) by the Milestone 1
spike, `chicxulub spike`. The full reference is in [rex-api-protocol.md](./rex-api-protocol.md),
fetched from that server; the public docs at superlogical.com cover only the CLI and Lua layers and
say nothing about the wire format.

## Open question 1 — control connection framing

**Settled.** A WebSocket at `GET /api/control`, subprotocol `rex.control.v1` (missing subprotocol is
a 1002 close). Every message in both directions is one JSON object in one WebSocket **text**
message; a binary message is a 1003 close. `permessage-deflate` without context takeover is offered
and optional.

The client sends a `hello` within 5 seconds or the server drops the connection with no close frame:

```json
{"type":"hello","api_revision":31,"client":{"kind":"app","name":"chicxulub","version":"0.1.0"}}
```

The server's first message is always a `welcome`:

```json
{"type":"welcome","protocol":"rex.control.v1","api_revision":31,"resumed":false,
 "limits":{"max_message_bytes":1048576},
 "client":{"id":"client:<uuid>","reconnect_token":"<token>"}}
```

Requests and responses:

```json
{"type":"request","id":"1","method":"session.view","payload":{"session_id":"session:<uuid>"}}
{"type":"response","id":"1","seq":0,"payload":{...}}
{"type":"response","id":"2","seq":0,"error":{"code":"not_found","message":"...","status":404}}
```

Four things differ from what the design doc assumed:

- Arguments go in **`payload`**, not `args`. Block methods are the exception-shaped case: their own
  arguments nest under `payload.args`, beside `payload.session_id` and `payload.block_id`.
- `id` is a **non-empty string**, not a number. A number is a 1002 close, and so is reusing the
  `id` of a request still in flight.
- Events are **doubly wrapped**: `{"type":"event","seq":N,"payload":{"type":"<name>","payload":{...}}}`.
  A session event arrives inside a `session_event` carrying `session_id`; a block event inside a
  `block_event` inside that. A terminal's bell is three envelopes deep.
- Reconnect is by **`reconnect_token`**, not by re-presenting a client ID. Each `welcome` mints a new
  one and retires the old. On resume `seq` restarts at 1 and missed events are gone, so the client
  must re-read state.

`seq` works as the design doc guessed: a response's `seq` is the last event queued when the request
started, so apply the result, drop events at or below it, then apply the rest. Revisions settle the
rest — a `session_view_changed` at or below the held revision is already included.

Error codes are a closed list of 13 (`bad_request`, `not_found`, `method_not_found`,
`session_not_found`, `conflict`, `not_supported`, `refused`, `client_unavailable`, `too_large`,
`revision_too_low`, `timeout`, `internal`), each with an HTTP-shaped `status`; branch on `code` and
fall back to `status`.

**Revision negotiation replaces the design doc's version gate.** The doc planned to read
`api_revision` from `server.version` and refuse unknown ranges. Instead the client sends
`api_revision` and `api_min_revision` in the hello, the server picks the newest both speak, names it
in the welcome, and *translates every message* to that revision. Confirmed by accident: an early
build claimed revision 17 against this revision-31 server and the welcome came back
`api_revision: 17`, with every call working. So pin the revision we wrote against and the server
adapts. Sharing no revision is a 1008 close.

### Live values from this server

| | |
| --- | --- |
| `api_revision` | 31 (supports 0–31) |
| `limits.max_message_bytes` | 1,048,576 (1 MiB); every server allows at least 65,536 |
| Keepalive | server pings every 120s, waits 60s, closes with 1001 after 3 misses |
| Reconnect grace | 60s, for both the control connection and a data stream |
| Data ticket lifetime | `expires_in_ms: 60000` |
| Method / event count | 106 methods, 30 events |

### Endpoints

`/api/control` and `/api/data` are WebSockets. `GET /api/help` is every method as JSON with its
JSON Schema. The API reference as Markdown is at **`/llms.txt`**, at the root — *not* under `/api`,
unlike every endpoint the reference itself lists. `/llms.html` serves it as HTML.

### `session.bootstrap` result shape

Confirmed, since the design doc depends on it and the reference describes only its fields:

```
{ attach_all: { sessions: [{session_id, label}] },
  client_id,
  data_tickets: [{session_id, block_id, data_ref_id, subprotocol, ticket, expires_in_ms}],
  selected_session: { session: {session_id, label},
                      view: { session_id, label, revision, active_window_id,
                              windows: [{ window_id, label, focused_block_id,
                                          layers: [{ layer_id, kind, bounds,
                                                     blocks: [{block_id, creator_name, flavor,
                                                               host_id, label}],
                                                     layout: {block_id, rect} }] }] } },
  server_status: {...} }
```

`kind` is `tiled` or `floating`, and `bounds` and `rect` are `[x, y, w, h]` fractions — so the
design doc's "no split arithmetic on the client" holds exactly.

## Open question 2 — what `rex.data.terminal.v1` carries

**Settled, and it is not raw VT bytes.** A WebSocket at `GET /api/data`, same subprotocol as the
ticket, never compressed, all **binary** messages. Bytes flow server→client only; input goes over
the control connection. The HELLO names no subprotocol — the WebSocket handshake does.

Fixed-layout handshake frames, unsigned little-endian:

| Message | Size | Layout |
| --- | --- | --- |
| HELLO | 17 | `0x01`, then the ticket's 16 bytes (the `ticket` field is 22 base64url chars, no padding) |
| RESUME | 25 | `0x02`, the latest 16-byte reconnect token, then stream bytes received as u64 |
| WELCOME | 32 | `0x81`, a 16-byte reconnect token, 3 zero bytes, resume grace in ms as u32, then a u64 channel nonce, never zero |
| REJECT | 2 | `0x82`, then a reason byte (`0x01`–`0x07`) |

A HELLO burns its ticket even when refused, so always get a fresh ticket from `data.connect`; never
retry one. Reason `0x02` means this client already has a connection to that block's data source —
the fix is a RESUME, not a retry. Resume counts must be byte-exact or the server ends the stream.

**The stream's shape, and the problem in it.** After the WELCOME the stream is:

1. a snapshot of the terminal **in Ghostty's snapshot format**,
2. then everything the program writes,
3. with Rex's own messages interleaved as APC sequences, `ESC _ rex1;<nonce>;<json> ESC \`, where
   `<nonce>` is the WELCOME's channel nonce in decimal. The nonce exists so a client can tell a real
   message from one a program printed; skip any whose nonce doesn't match.

The APC messages carry `resize` (`cols`, `rows`, `cell_width_px`, `cell_height_px`, `owner`),
`theme` (`foreground`/`background`/`cursor` as `RRGGBB`, `palette` entries as `index=RRGGBB`,
`scheme`), and `child_exited` (`exit_code`, after which the stream stays open).

Item 1 breaks the design doc's "feed every received byte to rio-vt's `Processor`". The snapshot is a
Ghostty-internal format — the reference says so outright: "The snapshot format is meant for terminal
emulators built on Ghostty. To read a terminal's screen as text instead, call
`com.superlogical.terminal.format`." Feeding it to rio-vt would garble the grid.

**Confirmed on a real stream.** A fresh zsh in an 80×24 terminal:

```
ghostty snapshot bytes: 1727
rex message: Resize { cols: 80, rows: 24, cell_width_px: 8, cell_height_px: 16, owner: None }
vt bytes for the emulator: 661     # starts 1b 5b 31 6d — ESC[1m, valid VT
```

The `resize` arrives immediately after the snapshot, as the reference says. Searching for that first
well-nonced `rex1` sequence finds the end of a snapshot of text, but **not of one with a picture in
it**: raw pixels can hold `ESC _`, which hides the message. The snapshot's own records say where it
ends (see open question 5), and the search is only for a snapshot that can't be read. No `theme` followed, because this
terminal used only built-in colours — the reference says `theme` comes "unless every color is built
in", so a client must not wait for one.

## Open question 3 — `mouse` and `wheel` payloads

**Settled.** They go through `block.event`, whose `event` is `{type, payload}`. A client may send
only `key`, `paste`, `mouse`, `wheel`, and `focus`; every other type is server-only and is rejected
with `bad_request`. These shapes are not in `/llms.txt` or `block_creator.list` (which declares only
server→client block events); they come from the server's compiled schemas, and the enums below were
each confirmed by sending a bad value and reading the error.

**`mouse`**

| Field | Meaning |
| --- | --- |
| `action` | `press`, `release`, or `motion`. An unknown value fails with `unknown mouse action` |
| `button` | `left`, `right`, `middle`, or an extra button spelled as a word from `four` to `eleven`. Usually unknown for motion |
| `buttons` | The buttons held down *after* this event, each mapped to true. Motion with a button held is a drag. Null means none |
| `x` | The column of the cell, counting from 0 at the block's left edge |
| `y` | The row of the cell, counting from 0 at the block's top edge |
| `pixel` | `{x, y}` from the block's top-left corner, or null when only the cell is known |

**`wheel`**

| Field | Meaning |
| --- | --- |
| `delta_x` | How far to scroll sideways, in `delta_mode` units. Positive scrolls right |
| `delta_y` | How far to scroll up or down. Positive scrolls down |
| `delta_mode` | The unit of the deltas: `pixel`, `line`, or `page`. An unknown value fails with `unknown wheel delta mode` |

**One `wheel` event is one report, whatever its delta.** Measured against a program in SGR mouse
mode: `line` −1, `line` −3, `pixel` −1, `pixel` −16 and `pixel` −100 each produced exactly one
`ESC [ < 64 ; … M`. The magnitude is not read at all, so a client must count notches itself and
send one event per notch: forwarding a trackpad's stream of small pixel deltas as-is makes every
few pixels a full notch for the program.

**`wheel` also takes `x` and `y`**, though no schema lists them: the cell under the pointer, from
0, the same as `mouse`'s. Without them every report says the pointer is at the first cell. A
`wheel` with `x: 5, y: 7` arrived as `ESC [ < 64 ; 6 ; 8 M`.

**`mouse` is encoded by the server for the program's own mode**, press, motion with `buttons` held
and release (`ESC [ < 0 ; 5 ; 3 M`, `… 32 ; 7 ; 3 M`, `… 0 ; 7 ; 3 m` in mode 1002). A
`modifiers` field is ignored.

**A shell flavor's `cwd` option that names no directory is not an error**: the block starts, in
the home directory. So passing a pane's directory to a new one is safe even when it has gone.

**`paste`** is `{"text": "..."}`. **`focus`** is `{"action": "in"}` or `{"action": "out"}`.

Every field is optional: `block.event` with an empty `payload` succeeds, and the server ignores
fields it doesn't know. So validation catches a bad *value* but never a missing or misspelled field
— a typo in `delta_y` is silently a no-op, which is worth a client-side check.

**Confirmed on a real program.** The client writes these payloads as Rust types
(`proto::ClientBlockEvent`), so each field name exists once and the compiler checks it, and
`tests/input.rs` drives a `wheel` at a program that turned on SGR mouse reporting and finds
`ESC [ < 64 ; 1 ; 1 M` on its screen. `delta_y` negative is a wheel turn *up*, as the table says.
Worth knowing for that test: `com.superlogical.terminal.modes` reports each mode as `set`, not
`enabled`, and the reply also carries `screen`, which is `alternate` or `primary`.

## Open question 4 — the full event list

**Settled.** 30 events, all described in the reference's Event Reference.

Server-wide: `client_call_requested`, `client_changed`, `client_joined`, `client_left`,
`client_perform_requested`, `client_performed`, `client_prompt_ended`, `client_prompt_requested`,
`client_script_events_dropped`, `event_dropped`, `hosts_changed`, `keymap_changed`,
`session_created`, `session_destroyed`, `session_moved`, `tailscale_status_changed`.

Per session (inside a `session_event`): `active_window_changed`, `block_closed`, `block_created`,
`block_event`, `block_owner_changed`, `client_connected`, `client_connection_changed`,
`client_disconnected`, `creator_changed`, `session_label_changed`, `session_view_changed`,
`window_closed`, `window_created`, `window_label_changed`.

Which ones a connection receives depends on how it attached. `session.bootstrap` counts as
`attach_all` with the given `event_scope` plus an `attach` per session, and `block_event` needs
either `event_scope: "all"` or a real `session.attach` on that session. The design doc's bootstrap
asks for `event_scope: "session"`, which **excludes `block_event` for sessions it did not
individually attach** — fine for v1, since it attaches the session it shows.

## Block event payloads

The 30 events above are the *control* events, and the reference documents them. A terminal's own
events arrive inside one of them — a `block_event` inside a `session_event` — and the reference
documents neither their payloads nor even their names. They come from `block_creator.list`, under
`creators[].api.events`, which is an **object keyed by event name**, not an array; each value is the
payload's JSON Schema. `rex api call block_creator.list` prints the lot.

`com.superlogical.terminal` sends fifteen: `bell`, `child_exited`, `clipboard_written`,
`desktop_notification`, `ports_changed`, `process_changed`, `program_resume_changed`,
`program_status_changed`, `program_status_removed`, `progress_report`, `pwd_changed`,
`selection_copied`, `size_changed`, `title_changed`, `url_clicked`.

The ones Milestone 4 reads:

| Event | Payload |
| --- | --- |
| `title_changed` | `title` (required), `owner` (`{pid, name}` or null) |
| `pwd_changed` | `pwd` (required; a `file://` URL from OSC 7, a plain path from OSC 9 or 1337), `owner` |
| `program_status_changed` | `id` (required), `record` (required), `reason` (required, today always `report`). `record` holds `id`, `state`, `kind`, `progress`, `app`, `effective_app`, `title`, `msg`, `updated_at`, `owner` |
| `program_status_removed` | `ids` (required, never empty; the root record is `""`), `reason` (`clear`, `child_exited`, `reset`, `prompt`, `foreground`, `evicted`) |
| `ports_changed` | The whole `ports` reply: `status`, `ports`, `processes`, and `truncated`/`id` when it didn't fit |
| `clipboard_written` | `text` (left out when empty or too large), `id`, `bytes`. No `text` with a non-zero `bytes` means read it with `clipboard_read` |
| `process_changed` | `generation`, `foreground` (or null), `ancestors`. Not `child`: the process the terminal started never changes, so it comes only from the `process` reply |

A process object omits the fields it doesn't have rather than sending null — `script` and `cwd`
are simply absent — while `foreground` and `child` themselves are null when there is none. And
`title` and `pwd` hold only what a *program* reported, so a shell without shell integration leaves
both empty; `process` is what the server knows regardless. See the learnings log.

Three things about them are easy to get wrong:

- **The event's `id` and the record's `id` are different fields.** On `program_status_changed` the
  event's `id` is always present, as an empty string for the root record; the record's own `id` is
  *left out* for the root. Read the event's.
- **A changed event only fires on a change; a report event fires on every report.** A program that
  prints the same title again produces no `title_changed`, while `program_status_changed` is sent
  "for every report, even one that changes only `updated_at`". So a client that misses a title event
  gets no second chance until the title really changes — which is why reading each field once when
  a block becomes visible is not an optimisation but the thing that makes it correct.
- **`title_changed` and `pwd_changed` are coalesced**, so they arrive on the server's schedule and
  can land *after* a `program_status_changed` the program printed earlier. Event order on the
  control connection is not the order the program wrote the sequences.

**`block_event` does reach a bootstrap client.** The note under Open question 4 was right: our
`session.bootstrap` with `event_scope: "session"` attaches the session it shows, and that attach is
what carries `block_event`. Confirmed live in `tests/rex_features.rs`.

## Open question 5 — Kitty graphics

**Settled: the stream carries pictures, and chicxulub draws them.** The stream is everything the
terminal's program writes, so Kitty graphics commands reach the client as ordinary VT bytes.
`src/pictures.rs` takes them from rio-vt and `src/grid.rs` draws them. Sixel is supported by neither
the server nor the client.

A program may name a file instead of sending the picture (`t=f` or `t=t`). The server reads the file
and sends its contents on as `t=d`, so the name doesn't matter to a client on another machine. When
it can't read the file, the command is passed on still naming it. A client must not act on that: the
path is the server's, and `t=t` asks the terminal to delete the file. `PathGuard` drops them.

### Pictures that were already open (rex 1.1.0-preview.4)

A client that attaches after a picture was shown gets the placeholder cells from `format`, and no
picture in the VT output that follows. The picture is in the Ghostty snapshot that starts the
stream, for a shell and for the file viewer alike. Ghostty's public source documents the format, in
`src/terminal/snapshot/`: a header (`GHOSTSNP`, `u16` version 1), then records of `u16` type, `u32`
length, `u32` CRC32C (over the six bytes before it and the payload) and payload, all little-endian.

| Type | Record | |
|---|---|---|
| 1–4 | terminal, screen, page, history | skipped: the screen's text comes from `format` |
| 5, 6 | ready, finish | empty markers: the screen is complete, the snapshot is complete |
| 7 | continuation | the bytes of a sequence the program was part-way through; skipped, so a picture cut there is lost |
| 8 | Kitty image storage | |
| 9 | Kitty image payload | one picture, as uncompressed pixels |
| 10 | Kitty image placements | where pictures sit |

`src/ghostty.rs` reads types 8 to 10. The libghostty documentation calls version 1 a work in progress
with no compatibility promise, so it checks the version and every length and CRC, and a picture it
can't read leaves the "Picture not shown" panel.

The file viewer also sends its whole picture again after its `reload` method, no larger than its pane
has room for. A resize only places the picture again, by ID. Nothing makes an ordinary shell program
send its picture twice.

## Opening and dragging files (rex 1.1.0-preview.4)

- `session.open_items` opens files and folders beside a block. Without `with` the server picks the
  flavor, by its `open` claims and the person's own `open.handlers`. `block_creator.list` gives each
  flavor's claims as `open: [{types: ["*/*"], rank: "fallback"}]`; only the viewer has one by
  default. A folder's type is `inode/directory`.
- A block says in the view what it takes part in: `drag: true`, and `drop: ["file", "directory",
  "text/plain"]`. An entry without a slash is a kind of item, and one with a slash is a media type.
- `drag` (through `block.method`, `{"at": {"x", "y"}}`) answers with the items under a cell, or with
  none. `drop` takes them. Their `path` goes along only when both blocks have the same `host_id`; for
  a file from the desktop, that is the server's own, from `server.status`. An item's `ref` is never
  passed on.
- `drop` may answer with `send`, naming items whose content it wants over `rex.data.bytes.v1`.
  chicxulub doesn't send any yet, and says so. On one machine that only happens for a file the block
  can't read.
- A `drag` block gets no press until chicxulub knows whether it is a click or a drag, since the file
  browser would act on the press.

## Consequences for the design

1. **The terminal core needs a pre-parser in front of rio-vt.** It splits the stream into the
   leading Ghostty snapshot, the Rex APC messages, and the VT bytes rio-vt should see. Implemented
   in `src/stream.rs`. The snapshot gives only its pictures, and the grid is seeded from
   `com.superlogical.terminal.format` with `format: "vt"` and the `extra_*` flags instead. This
   promotes the design doc's fallback ("if the stream does not start with the current screen, seed
   from `format`") to the primary path, and makes the resync action and the first attach the same
   code. It also leaves a seam — two reads of one terminal, with output flowing between them —
   which is why the stream is opened *before* the screen is read; see the learnings log.
2. **`resize` and `theme` arrive on the stream, not only as methods.** The client learns a block's
   authoritative size and colours from the APC messages, which is how it follows a block it does not
   own. Don't wait for a `theme`: it is absent when every colour is built in.
3. **Reconnect is cheaper than the doc assumed.** A dropped data connection resumes byte-exactly
   with a RESUME, needing no new ticket and no control connection, so a stream survives a control
   reconnect independently. The doc's "automatic resync after a stream reconnect" is only needed
   after a *refused* resume. Both paths are in `src/backend.rs`; `tests/reconnect.rs` takes the
   server away under a running client and checks it comes back.
4. **Ordered methods are a server-side list.** The doc has the control task serialise input through
   one queue; the server already runs a named set of methods one at a time in arrival order and
   everything else concurrently. `block.event` and `client.key` are in that set, and `block.method`
   is not — matching the doc's note that a block method needing to follow earlier keys should go
   through `client.action`.

## Key spellings, for `client.keymap`

Not documented beyond examples, and recovered by probing a live server: a key the server can read
comes back **normalised**, and one it can't is kept **exactly as written**, so spelling candidates
in capitals and looking at what changed recovers the grammar.

A binding's key is zero or more modifiers and then one key, joined with `+`:

| Part | What the server reads | Canonical form |
| --- | --- | --- |
| Modifiers | `ctrl` (`control`), `alt` (`opt`, `option`), `shift`, `cmd` (`command`, `super`, `meta`, `win`) | `ctrl+alt+shift+cmd`, in that order |
| A character | Any single character, including punctuation: `d`, `1`, `,`, `[`, `=`, `+` | itself, lower-cased; `plus` → `+`, `bracketleft` → `[` |
| A named key | `esc`(`ape`), `enter`, `tab`, `space`, `backspace`, `delete`, `insert`, `home`, `end`, `pageup` (`page_up`), `pagedown`, `up`, `down`, `left`, `right`, `f1`–`f25` | the short form: `esc`, `pageup` |
| A physical key | `[KeyD]`, `[Digit1]`, `[ArrowUp]` — the W3C `KeyboardEvent.code` in brackets | unchanged |

**Not readable:** `capslock`, `pause`, `menu`, `printscreen`, every numpad name (`numpad_0`, `kp0`),
the media and browser keys, and word forms such as `minus`, `semicolon`, `return`, `del`, `pgup`.
Name those as physical keys — `[CapsLock]`, `[Numpad0]` — or not at all.

Bindings match the **unshifted** key, so plus on a US layout is `ctrl+shift+=`, never `ctrl++`.
`A` normalises to `a`, which is a *different* binding from `shift+a`. A sequence is one element per
key: `ctrl+b>c` in the configuration file comes back as `["ctrl+b", "c"]`.

A key bound to a Lua function has no name, and comes back as a binding for `client.key.forward`:
the way to perform it is to send the key to `client.key`, with the earlier keys of a sequence in
`prefix`.

**Declaring actions makes a client drivable, and obliges it to answer.** The `actions` a client
sends to `client.keymap` are the ones the server will let another client ask for with
`client.perform`, which is what `rex -C <client> do <action>` is. The request arrives as
`client_perform_requested` and the caller *waits*, with its later requests queued behind it, so a
client that declares actions must answer every one — with `client.reply`, even when the answer is
`not_supported`. That also makes the design doc's "live client" test layer work with no extra
socket: `tests/keymap.rs` splits a pane from the command line.

## Prompts, confirmed end to end

A `rex.ui.input` or `rex.ui.pick` in a configuration file action reaches a client of kind `app` as
`client_prompt_requested`, with `event_scope: "session"` — it is addressed to the client, not
scoped to a session. `client.reply` with `{"text": …}`, `{"ids": […]}` or `{"cancelled": true}`
ends it, and the action carries on with the answer. A kind the client doesn't know should be
refused at once with `error.code: "not_supported"`, so the action hears why instead of waiting out
its timeout. Covered by `tests/keymap.rs`.

## Still to verify

- [x] ~~Whether the server honours `XDG_CONFIG_HOME` for `init.lua`~~ — **it does**. The server
      reports the path it used in `client.keymap`'s `config.path`, and an `init.lua` written there
      before `server start` is loaded; `server.config_reload` picks up a later one.
- [ ] How the server compares peer credentials, which decides the container tier's UID mapping.
      `server.status` reports `admission: peer_credentials` and `you: uid 1000 over unix`.
- [x] ~~The Ghostty snapshot's internal framing~~ — documented in Ghostty's source; see open
      question 5. Reading its text records too would close the seam between the screen read from
      `format` and the stream's own first bytes. Nothing does that yet.

## The Rex integration table checks out

Every method and event the design doc's Rex integration table names exists on this server, under
`com.superlogical.terminal`:

| Design doc feature | Confirmed |
| --- | --- |
| Program Status | `program_status`, plus `program_status_changed` and `program_status_removed` events |
| Program Resume | `program_resume_records`, plus `program_resume_changed` |
| Title and working directory | `title`, `pwd`, plus `title_changed`, `pwd_changed` |
| Listening ports | `ports`, plus `ports_changed` |
| Clipboard | `clipboard_read`, plus the `clipboard_written` event |
| File drop and download | `upload_begin`, `download_begin` |
| Size, colours, ownership | `resize`, `set_theme`, `size`, `format`, `write`, `modes`, `clear`, `reset` |

The doc notes Lua prompts need "control API revision 17"; this server is at 31, so
`client_prompt_requested` and `client.reply` are available.

There are also methods and events the doc doesn't plan for, worth knowing before Milestone 4:
`blob_read`, `input_mode`, `list_dir`, `process`, and the events `bell`, `desktop_notification`,
`progress_report`, `selection_copied`, `url_clicked`, `process_changed`, `size_changed`.
`desktop_notification` and `progress_report` in particular are things a desktop client would
normally surface.

Three other creators exist, each with one flavor: `com.superlogical.fs` (file transfer),
`com.superlogical.tunnel` (`dial` and `listen`), and `com.superlogical.onboarding`.
