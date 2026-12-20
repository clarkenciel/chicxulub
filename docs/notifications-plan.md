# Desktop notifications: a plan

Not built. This is the research written down so it is not lost, with the decisions it still needs
marked. Target is the author's own setup: **NixOS, KDE Plasma 6, Wayland**.

The goal, in the user's words: *"a push notification from my OS opens up to the pane in question."*

## The shape of it

**The notifying half is easy and the raising half is the problem.** Showing a notification,
replacing it, closing it, and getting a click back into the client are all straightforward. Making
our own window come to the front when the click arrives is, on Wayland, not currently possible
through anything iced exposes. That is the whole risk in this feature, so it is stated first.

## Mechanism: zbus, directly

Talk `org.freedesktop.Notifications` on the session bus with
[`zbus`](https://docs.rs/zbus), which is **already in our lockfile** by way of `iced_winit`. About
150 lines: a proxy for `Notify`, `CloseNotification` and `GetCapabilities`, and a signal stream for
`ActionInvoked`, `ActivationToken` and `NotificationClosed`.

| | zbus direct | XDG portal (`ashpd`) | `notify-rust` |
| --- | --- | --- | --- |
| Actions | Yes; `default` fires on a body click | Yes, but KDE's backend has bug history — a `default-action` click emitted no `ActionInvoked` until Plasma 6.4.1 | Yes |
| Activation token | **Yes.** Plasma emits `ActivationToken(id, token)` just before `ActionInvoked` | No, not for an unsandboxed app | **No** — the API hides it |
| Needs | The running Plasma daemon | `xdg-desktop-portal` + the KDE backend, and an app id that an unsandboxed binary does not really have | Same as zbus |
| Dependency cost | ~zero, already compiled | A larger tree | Pulls **zbus 6**, duplicating the zbus 5 we already build |

The portal loses because it is built for sandboxed apps; `notify-rust` loses because it hides the
one signal the hard part depends on. Pin zbus to `5` so the already-compiled copy is shared, and
use its default async-io runtime — it spawns its own executor thread and does not need our tokio
reactor.

## Getting the click back into iced

Mirror how the backend already feeds the UI. A new `src/desktop.rs` holds a subscription stream
that owns the zbus connection, yields `desktop::Event::{Invoked, Closed}`, and takes outbound
requests over a channel handed over as its first item — exactly the shape `backend.rs` already
uses. zbus runs on its own thread, so nothing blocks the iced loop and no iced-specific trick is
needed.

`ActivationToken` arrives just before `ActionInvoked` for the same id, so keep the last token and
attach it when the matching invocation lands.

The in-app half already exists: `Do::GoToPane(block_id)` switches session and window and then
focuses the block. Lift that arm into a `fn go_to_pane(&mut self, block_id)` so the notice button
and the OS click share one path rather than two that drift.

## Raising the window: the obstacle

Verified by reading the vendored sources, not assumed:

- `iced::window::gain_focus` calls winit's `focus_window`, whose **Wayland implementation is an
  empty function body** (`winit-0.30.13/src/platform_impl/linux/wayland/window/mod.rs:629`). It
  cannot raise.
- winit consumes an `xdg_activation_v1` token **only at window creation**
  (`platform/startup_notify.rs`). There is no public way to apply one to a window that already
  exists, and iced exposes none of it.
- `iced::window::request_user_attention` *does* work, but not through an urgency hint (that is
  X11). On Wayland winit requests its **own** `xdg_activation_v1` token for our surface
  (`wayland/window/mod.rs:520`) and then calls `activate(token, surface)` with it
  (`wayland/types/xdg_activation.rs:73`). That token carries no input serial, so KWin treats it as
  a request for attention: the taskbar entry flashes and the window does not come forward.

So winit already binds the protocol and activates an existing surface; the only thing missing is a
way to pass *our* token instead of its own. The token Plasma hands us is real and we have nowhere
to put it. **Without further work, a click switches the pane inside the client and the window may
stay where it is.**

Routes out, in the order they are worth considering:

1. **A side-channel Wayland client in our own process.** Take the raw display and surface handles,
   wrap them with `wayland-backend`'s `client_system` feature, bind `xdg_activation_v1` on a
   private queue, and call `activate(token, surface)`. `wayland-protocols` and sctk are already in
   the tree. This is the plausible route and it is **unverified**; it involves `unsafe` and a
   foreign display pointer. It is cheaper than it looks:
   - winit already enables `wayland-backend`'s `client_system` feature (`winit/Cargo.toml:277`,
     through `wayland-dlopen`), so it adds no new build features.
   - iced 0.14 hands out the raw handles: `iced_runtime::window::Window` is
     `HasWindowHandle + HasDisplayHandle`, reachable through `window::run`.
   - Running the activation inside that `window::run` closure on the iced thread means the surface
     cannot be destroyed partway through. Expect about 60 lines and one `unsafe` block.
2. **Accept the degraded behaviour** — switch the pane, call `request_user_attention`, and be
   honest in the docs that the window does not come forward.
3. Patch or fork winit/iced to expose `activate(token)`. The winit side is about 15 lines, but iced
   only exposes raw handles, not winit's `Window`, so iced_winit would need patching too. Ongoing
   maintenance cost for two forks; not recommended over route 1.
4. KWin scripting over D-Bus. Plasma-only and hacky; not recommended.

Whether KWin's focus-stealing prevention honours a token applied this way is also unverified.
**Spend half a day on a spike before committing to route 1.**

## What we notify about

An OS notification is a **second sink on the state `Notices::sync_panes` already reconciles**, not
a second rule. A pane notice that is newly announced means notify; one that clears means close.
The `seen_calm` rule carries over unchanged, so a client restart with already-blocked panes raises
no OS notifications either — the same reasoning as the learnings entry on in-memory notification
state.

One deliberate difference from the in-app rule. In-app we suppress the *focused pane*, because the
person is looking at it. For the OS the question is whether the **window** is focused at all:

- Window unfocused → notify, including for the pane that is focused inside it.
- Window focused → no OS notification. This matches Rex for Mac, where an open feature request
  asks for an opt-in to notify while focused, which tells us the default is not to.
- Window regains focus on the blocked pane → close that notification.

`window_focused` is not tracked today; `iced::window::Event::{Focused, Unfocused}` exist and the
subscription already runs.

`Error` is an in-app notice too (`Cause::Pane`, in `danger`), so the OS sink gets it for free
from the same reconciliation, with no OS-only path. Connection and restart notices are not worth
notifying about: they are visible on return and a restart recovers itself.

## Lifecycle

Keep `os_ids: HashMap<Cause, u32>` beside `Notices`.

| Event | Call |
| --- | --- |
| Newly announced | `Notify` with `replaces_id = 0`; store the returned id |
| Text changed while live | `Notify` with `replaces_id = <stored>`; Plasma updates in place |
| Cause clears | `CloseNotification(id)`, drop the entry |
| Dismissed in Plasma | `NotificationClosed(id, 2)` arrives; drop it and **do not** re-notify until the cause clears and recurs — the same idea as `shown: false` |
| Clean exit | Close every stored id |

**`NotificationClosed` is noisy; only reason 2 means dismissed.** A single body click on Plasma
6.6.6 produced three closes for one id: `(id, 3)` from Plasma *before* the client had called
`CloseNotification`, another `(id, 3)` after it, and finally `(id, 1)`. So the handler must:

- accept repeated or late closes for an id it has already dropped, and
- treat only reason 2 (dismissed by the user) as "do not re-notify". Treating every close as a
  dismissal would make a click suppress future notifications.

Across a client restart the id map is gone and the spec has no way to enumerate what the daemon is
holding. Two mitigations, and they are a genuine choice: set the `transient` hint so Plasma keeps
no history (nothing goes stale, but a missed notification is gone), or encode the block id in the
action key (`goto:<block_id>`) so a fresh client can still service a click on an old notification
— at the cost of two clients on one session both reacting.

Plasma sends every signal to the whole bus (`destination=(null)`), not only to the connection that
created the notification. So the stateless key does work for a restarted client. It also means
every client receives every click, including clicks on other apps' notifications: **filter
`ActionInvoked` and `ActivationToken` by the ids we issued** (or, for the stateless key, by the
`goto:` prefix), and accept that two chicxulub clients would both act on a `goto:` click.

## Payload

`app_name` and icon `chicxulub`; hints `desktop-entry = "chicxulub"` (which also feeds Plasma's
token attribution) and `category`; normal urgency; the existing `notices::pane_blocked` lead and
text as the summary, its detail as the body. Check `GetCapabilities` for `actions` at startup and
fall back to a plain notification with a log line if it is missing.

On this machine (Plasma 6.6.6, spec 1.2) `GetCapabilities` returns `body body-hyperlinks
body-markup body-images icon-static actions persistence inline-reply sound x-kde-urls
x-kde-origin-name x-kde-display-appname inhibitions`. `actions` is there, so the fallback is for
other desktops. `persistence` is there, so notifications stay in history unless we set `transient`.

**The Wayland `application_id` is not set today** — `window_settings` in `src/ui.rs` sets none.
Without it KWin cannot tie the window to a desktop entry. One line, and it is a prerequisite.

## Nix

Nothing new to build: zbus is pure Rust, so `buildInputs` is unchanged. Optionally add `dbus`
(`busctl`, `dbus-monitor`, `dbus-run-session`) and `libnotify` (`notify-send`) to the devShell for
development. If the side-channel raise is built, `libwayland-client` is needed and `wayland` is
already in both `buildInputs` and `LD_LIBRARY_PATH`.

For an installed rather than `nix run` setup, the package needs a `.desktop` entry via
`makeDesktopItem` plus the `copyDesktopItems` hook, or Plasma shows a generic name and the
`desktop-entry` hint resolves to nothing.

The `checks.unit` sandbox has no session bus, so keep the D-Bus layer behind a trait and unit-test
the reconcile logic against a recording fake.

## What Rex already provides: nothing to hang this on

Searched the Rex docs, changelog and community feedback:

- **No server-side notification concept, and no Linux one.** The Mac app's Program Activity
  settings are client-side.
- Rex for Mac ships exactly this feature — mac preview.13 added program notifications, and
  preview.15 fixed clicking a notification for a closed tab. Our design is the analogue of
  something that already works, which is reassuring.
- `rex://session/<id>/block/<block_id>` **deep links are requested but unshipped**. That is the
  clean future answer to the app-not-running case, so do not build a bespoke one now.
- A reported Mac bug — a done notification firing twice per Claude Code turn with the same
  identifier — is an argument for keying and replacing by cause, which is what this plan does.

## Steps

| # | Step | Size |
| --- | --- | --- |
| 1 | Track `window_focused` from `window::Event::{Focused, Unfocused}` | 1 hr |
| 2 | Set the Wayland `application_id`; add the `.desktop` item to the flake | 1 hr |
| 3 | Lift the `GoToPane` arm into `go_to_pane(block_id)` | 30 min |
| 4 | `src/desktop.rs`: a `Sink` trait, its zbus implementation, the subscription, `Message::Desktop` | ½ day |
| 5 | Map announce/update/clear onto the sink with `os_ids`; unit-test against a fake sink | ½ day |
| 6 | Close on re-focus and on exit; handle `NotificationClosed` | 1 hr |
| 7 | `request_user_attention` as the fallback after a click | 1 line |
| 8 | **Spike: does KWin raise an existing window for a notification token?** (no-code test below) | 30 min |
| 9 | Build the side-channel raise, only if the spike survives | ½ day |

Steps 1–7 are about a day and a half and deliver everything except the window coming forward.

## Decisions still open

1. zbus `5` (shares the compiled copy) or `6` (current, duplicates it). **Recommend 5.**
2. After the spike: side-channel raise, or accept taskbar attention only.
3. `transient` notifications, or persistent with a stateless action key.
4. Notify while the window is focused: never (recommended) or opt-in.
5. ~~Whether `Error` becomes an in-app notice first.~~ Done: it does.
6. Whether to pursue not-running activation, or wait for Rex's `rex://` deep links.

## Verified on this machine (2026-12-06)

Plasma 6.6.6, KWin focus-stealing prevention at the default (Low). Captured with `dbus-monitor`
while `notify-send -A default=Open -A other=Other` waited for a click on the body:

```
ActivationToken      (55, "kwin-340")      destination=(null)
ActionInvoked        (55, "default")       destination=(null)
NotificationClosed   (55, 3)               destination=(null)
  ← client calls CloseNotification(55)
NotificationClosed   (55, 3)
NotificationClosed   (55, 1)
```

- Plasma emits `ActivationToken` just before `ActionInvoked` for the same id, and a body click
  fires `default`.
- The token (`kwin-…`) is issued by KWin against the click, not made up by plasmashell. That is the
  best sign so far that KWin will honour it.
- Signals go to the whole bus, not only to the sender; see Lifecycle.
- `NotificationClosed` fires several times per click; see Lifecycle.
- `GetCapabilities`; see Payload.

## Unverified

- That KWin raises an **existing** window when handed a notification token.
- That handing winit's display and surface pointers to a second `wayland-client` binding works.
- Whether Plasma launches the app from the `desktop-entry` hint when it is not running.

### Quick tests

**Does KWin raise an existing window for the token?** This separates KWin's policy from our own
code. KDE apps that register a single-instance D-Bus service accept
`org.freedesktop.Application.Activate` with an `activation-token` and then activate their existing
window with it, which is exactly the operation route 1 performs. Elisa is one such app. Put Elisa
behind another window, send a notification, click its body, and hand the token to Elisa:

```sh
dbus-monitor --session "interface='org.freedesktop.Notifications',member='ActivationToken'" &
busctl --user call org.freedesktop.Notifications /org/freedesktop/Notifications \
  org.freedesktop.Notifications Notify 'susssasa{sv}i' \
  chicxulub-test 0 "" "raise test" "Click the body" 2 default Open 0 0
# click, read the token string from the monitor, then:
busctl --user call org.kde.elisa /org/kde/elisa org.freedesktop.Application Activate \
  'a{sv}' 1 activation-token s <token>
```

Elisa coming forward means KWin honours the token, and route 1 only has to get the pointers right.
As a control, run the same `Activate` with a made-up token: that should only flash the taskbar
entry. If neither raises, Elisa may simply be ignoring the token, so try `khelpcenter` before
concluding anything.

**Does Plasma launch the app from `desktop-entry` when it is not running?** Install a throwaway
`chicxulub-test.desktop` whose `Exec` writes its environment to a file, run `kbuildsycoca6`, and
send a notification with the `desktop-entry` hint through `busctl`, which exits immediately, so the
sender is already gone. Click the notification body. If the file appears, Plasma launches the app,
and if `XDG_ACTIVATION_TOKEN` is in its environment, the new window can be activated at creation
through winit's `startup_notify`. Remove the `.desktop` file afterwards.
