# Control Center

`Super+Z` or `scripts/control-center` toggles the left sidebar. `Super+X` still
opens btop. Bluetooth and Nothing controls remain in the existing `Super+B`
widget.

## Live audio and network

A shell-owned Rust read model subscribes to PipeWire/PulseAudio (`pactl subscribe`)
and NetworkManager (`nmcli monitor`). It reads current state at shell startup and
on relevant events, including while Control Center is closed. Reopening projects
those already-current values before the slide finishes; opening does not launch a
new device scan. There is no Refreshing label. Cold startup or a disconnected
service shows unavailable controls and neutral readouts rather than presenting
saved values or 0% as current.

The helper coalesces event bursts for 35 ms, ignores self-generated PulseAudio
client events, and blocks when idle. Sink volume changes read only outputs;
microphone and playback-stream changes read only their affected lists. Topology,
default-device changes and explicit refreshes retain full audio discovery.
Audio and network readbacks each have at most one worker in flight, with queued
events coalesced. Device queries cannot block the volume-feedback poll loop. Failed
subscriptions mark that domain unavailable and reconnect with bounded backoff;
failed readbacks also retry only the unavailable domain with backoff, so recovery
does not depend on a new external event. The other domain remains usable. Ctrl+R explicitly requests fresh readback. This
is one stdio session owned by Quickshell and its two read-only subscriptions,
not a detached daemon or periodic sampler. Closing stdin
or stopping the shell helper reaps its owned children. Actual hardware state can
still take an event delivery and readback to propagate; this does not claim
instantaneous observation of a change that has not reached the services yet.

Actions retain their existing validated Rust operations and confirmed readback.
Per-domain epochs invalidate watch results started before a newer action or
confirmation. Local pending values and pressed sliders keep their existing
ownership; event updates never recreate a stream's slider merely because its
volume changed. Unavailable/removed devices cannot be used through stale IDs.

The shell also remembers confirmed snapshots in memory and in the private `0600`
file `$XDG_CACHE_HOME/desktop-foundation/control-center/snapshot-v1.json`.
This is disposable historical display data, never desired settings or live truth.
The production live view does not bootstrap interactive values from disk.
PipeWire and NetworkManager remain authoritative. Partial writes merge confirmed
sections; identical data is not rewritten, and unsafe/corrupt/future files are
preserved. Cache I/O failures are logged without blocking the live read model.

`DF_CONTROL_LIVE_TEST=1 tests/test-control-center` checks values before the opening
slide finishes, external changes while closed, action confirmation, obsolete
event rejection, helper/service recovery and held application sliders.
The standard material-widget suite includes this fixture and the legacy
`DF_CONTROL_MEMORY_TEST=1` cache/standalone fixture. Native control-center tests
exercise real watch protocol, inert service events, idle-query suppression,
in-flight epochs, monitor restart and child cleanup, alongside private cache
validation. They do not mutate physical audio/network settings.

The overview contains a network summary and two audio cards: output and
microphone. Each audio card has a device-details action, mute button, short
volume slider and percentage. Device selection opens an Audio view inside the
same frame. **Application volumes** opens that same Audio view, with one slider per active playback stream. Multiple streams from one app remain independently adjustable. Audio changes are subscribed to for the shell lifetime; stream identity is verified before setting volume. Stream rows are updated by serial in place, so asynchronous snapshots do not recreate a pressed slider or drop its pointer grab. Device and application sliders retain pointer-owned values until release. Networking, audio, application volumes, recording, updates and wallpapers use shared tonal section containers. The overview scrolls without a visible scrollbar.

The compact Cachy Update section shows the last completed Arch Update cache. **Details** expands per-source counts and cached package names; **Check**, immediately to its right, runs `arch-update --check` asynchronously without installing updates. **Update** opens the existing Cachy Update terminal for review and authenticated installation. Its terminal handoff has no JSON body and is handled as a launcher, not a failed device response. Pending state prevents duplicate checks; failures remain visible and cached details remain available. Closing the sidebar does not abandon a running check.
Network details show device actions and saved connections, omitting
active non-VPN profiles already represented by a device. Network settings opens
NetworkManager's packaged `nmtui` in Kitty for adding networks or editing
credentials.

The left panel retains its desktop frame from `config/monitor.toml`: 720 logical
pixels, full output height, 14-pixel inner corners, 12-pixel outer padding and
75% background opacity. Opening/closing use the existing 240/180 ms
velocity-preserving slide. These are explicit desktop adaptations, not Google
component tokens. The right btop sidebar shares the palette-derived outline treatment.

## Material components

The Control Center uses Google's Material 3 specifications, mapped at one dp to
one Qt logical pixel before output scaling:

| Component | Specification used |
| --- | --- |
| Filled cards | 12 dp corners, 16 dp content inset, `surfaceContainerLow` |
| Small action/toggle buttons | 40 dp visual height within a 48 dp input target; 16 dp horizontal inset; 20 dp leading symbols and 8 dp icon-label gap |
| Button shapes | Full rounding at rest; 12 dp selected toggle corners; 8 dp pressed corners |
| Small sliders | 24 dp tracks, 8 dp track corners, 44×4 dp handle, 2 dp pressed handle, 6 dp handle gap, 48 dp input height |
| Device dropdowns | 56 dp filled field; 48 dp menu rows |
| Device/action lists | 56/72 dp single/two-line items with 16 dp body and 14 dp supporting text |
| Heading | Headline Small, 24/32 dp |
| Text and state | Paired Material foreground/container roles, distinct keyboard focus, on/off or selected state, and disabled treatment |

Controls read `shell/theme/Material.qml`. Google Material Symbols Rounded paths
are bundled there under Apache-2.0 with their license. Fonts use the existing
Google Sans Flex family; no icon-font package is required.

Rust preserves Matugen's complete dark role pairs in `semantic.json.material`.
The existing top-level graphite roles remain unchanged for other surfaces.
Material cards have opaque tonal fills, so their text contrast is independent
of the wallpaper behind the translucent frame. Error messages use the Material
error-container/on-error-container pair. Invalid or incomplete Material schemes
and text pairs below 4.5:1 are rejected before publication. The baseline Material
dark scheme in `theme/fallback/material.json` is used for reset and older
palette consumers.

Small shape/state effects use Google's documented fast spatial/effects Bézier
fallbacks (350/150 ms). Slider values have no interpolation: the bar and number
respond immediately, including during keyboard repeats. The standalone volume
OSD keeps its existing fades.

Sources: [buttons](https://m3.material.io/components/buttons/specs),
[sliders](https://m3.material.io/components/sliders/specs),
[color roles](https://m3.material.io/styles/color/the-color-system),
[typography](https://m3.material.io/styles/typography/type-scale-tokens),
[motion](https://m3.material.io/styles/motion/overview/specs).

## Keyboard operation

| Keys | Action |
| --- | --- |
| Arrows / WASD on actions | Move spatially to the next available control; no wrapping at an edge |
| Enter / Space | Activate an action or open a device menu |
| Left/Right or A/D on sliders | Decrease/increase volume immediately |
| Up/Down or W/S on sliders | Move to another control |
| Up/Down or W/S in open menus | Highlight a device |
| Enter / Space in open menus | Select the highlighted device |
| Escape | Close an open device menu first, then return from details, then close the panel |
| Tab / Shift+Tab | Traverse the focus chain |
| Ctrl+R | Refresh state |

Returning from details restores the initiating control's focus. Focused controls
scroll into view. WASD handling is confined to the non-text controls in this
panel; it does not install global shortcuts or intercept typing elsewhere.
The layer uses on-demand keyboard focus and does not block other windows.

## Runtime

The existing Rust backend validates and performs device operations. Audio
requests run independently of network requests; rapid volume updates coalesce.
Port descriptions provide concise overview labels while full device descriptions
and stable identifiers remain available in the device picker. Selecting a device
reroutes existing streams as well as future streams.

The panel starts its opening motion only after its own first frame is presented.
Wallpaper discovery waits until the opening slide has settled,
so constructing a large wallpaper grid cannot block the slide. Audio/network
values come from the existing live read model before the first visible content. A close request
before the first frame cancels entry, and deferred initialization respects that
close rather than reopening the panel.

The production panel does not poll device state. Closing finishes the slide and
parks the retained renderer. Hidden views do not project incoming audio/network
snapshots or update their application rows. The shell's read model stays current;
`present()` projects it synchronously before opening motion. Existing animation
duration and curves are unchanged. Passwords remain in the native network editor
rather than the Control Center's arguments, logs or state files.

Isolated checks use simulated device services and an offscreen Qt window. They
cover arrows/WASD, Enter/Space, menu/back focus, immediate volume changes,
independent request queues, animation reversal, first-frame entry, deferred discovery, early cancellation and safe disposal without exercising
live device controls.

## Wallpaper selector

The overview's four-column grid reads `Wallpapers` inside the XDG Pictures
directory (normally `~/Pictures/Wallpapers`). To choose another directory, set
`directory = "~/My Wallpapers"` in `~/.config/desktop-foundation/wallpapers.toml`.
Absolute paths are supported. Image names are
shown on hover and exposed to accessibility tools; the active wallpaper has a
checkmark. Arrows/WASD navigate, Enter/Space applies, and Tab joins the existing
focus chain. A partial row retains the same tile width.

Rust inventories PNG, JPEG, WebP, GIF, BMP, TIFF, AVIF, TGA, QOI, PNM, PBM,
PGM, PPM, PAM, ICO, HDR, OpenEXR and Farbfeld images and caches small, rounded
PNG previews. JPEG XL and HEIC/HEIF are also available when the installed FFmpeg
can decode them. Formats unsupported by the wallpaper renderer are converted to a
cached PNG while the original remains the selected source. QML displays previews asynchronously without shader masks or
per-tile offscreen effects. Changed/deleted images invalidate their cached
previews. The directory is read when entering the overview, without a watcher or
polling daemon.

Selection uses the native wallpaper/theme transaction. The checkmark moves only
after success; a failed change keeps the old theme and selection. Closing hides
the panel immediately through its existing animation, while an explicit apply
finishes before safe view disposal. No apply worker remains afterward.

`cargo test --locked --manifest-path native/foundation/Cargo.toml --test wallpapers`
checks discovery, preview caching/visible pixels, four-column geometry, keyboard
navigation, failure handling and closing during a fake application. It uses an
offscreen QML host and never changes the running desktop's wallpaper.

Both sidebar shortcut entry points now dispatch a single shell IPC call rather
than probing readiness first. A missing shell reports failure immediately; an
unknown toggle outcome is never retried. Other shell commands retain their
bounded readiness path. This reduces launch-path work without changing the
existing opening/closing animation durations. Native Kitty/btop startup still
occurs on demand and is not claimed to be instantaneous.

### Volume-key feedback

The existing native audio/network watcher also forwards volume readout messages
through its stdout pipe. Volume shortcuts use a private, versioned Unix socket
instead of starting a Quickshell IPC client for every update. The shell still
calls the same `Volume.present()` implementation, with unchanged animations.
This adds no process or polling while idle.

The socket accepts only bounded volume/mute packets from the same user. Restart
ownership is locked; active foreign paths are preserved. When the watcher is
unavailable or its acknowledgement times out, shortcuts retain the Quickshell IPC
and notification fallback. Slow device readbacks run outside the feedback poll
loop. This removes query-induced acknowledgement delays without extending the
shortcut timeout; it does not guarantee a compositor frame deadline.
