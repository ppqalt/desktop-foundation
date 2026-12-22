# Control Center

`Super+Z` or `scripts/control-center` toggles the left sidebar. `Super+X` still
opens btop. Bluetooth and Nothing controls remain in the existing `Super+B`
widget.

## Live audio and network

A session-owned Rust audio service maintains one native PulseAudio connection to
PipeWire-Pulse. Its asynchronous subscriptions read only the affected output,
input or playback stream when its volume changes. Full discovery occurs at
connection establishment; topology and volume updates use separate messages.
The shell retains current values in memory while Control Center is closed.
Reopening does not start a scan. Disconnected services show unavailable controls.

NetworkManager retains its event-driven `nmcli monitor` read model. Both domains
reconnect with bounded backoff. Audio processing runs independently of Quickshell,
so restarting the shell does not interrupt queued audio commands.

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

The compact **System Maintenance** section observes the root-owned maintenance report. Its single **History** action expands transaction outcomes, package version changes, orphan removal, service restart failures, unverified recovery warnings, errors and reboot recommendations. The shell owns the file subscription even when the sidebar is unloaded. Opening the panel or expanding history does not start package queries or updates. Missing or invalid reports show an unavailable status rather than retaining a misleading success. Privileged policy and operations belong to the system maintenance service, separate from `df-update`.

Network details show device actions and saved connections, omitting
active non-VPN profiles already represented by a device. Network settings opens
NetworkManager's packaged `nmtui` in Kitty for adding networks or editing
credentials.

The left panel retains its desktop frame from `config/monitor.toml`: 720 logical
pixels, full output height, 14-pixel inner corners, 12-pixel outer padding and
a 55% opacity floor for Control Center glass. Opening/closing use the existing 240/180 ms
velocity-preserving slide. These are explicit desktop adaptations, not Google
component tokens. The right btop sidebar shares the palette-derived outline treatment.

## Split overview

The display edges of the glass darken only with two or more tiled windows on the active workspace. This shading
turns off on empty and floating-only workspaces, over fullscreen windows and
in Niri overview. The sidebar itself stays available in overview.

The network row opens connection details. Its trailing switch controls networking.
Output and microphone have separate mute buttons beside their device names.
Select a name or Application volumes to open Audio. Below 600 logical pixels
the tiles stack. The overview uses 16 px tile corners, 12 px audio insets,
14 px tracks and 32 px handles while preserving 48 px interaction targets.
These dimensions are DF adaptations. The sidebar gradient blends wallpaper
palette roles at constant alpha and stays neutral in OLED mode.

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

The overview's four-column grid reads `wallpapers` inside the XDG Pictures
directory (normally `~/Pictures/wallpapers`). To choose another directory, set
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

Volume shortcuts enqueue 3% adjustments through a private same-user Unix socket
and return without waiting for an acknowledgement. The native audio service
serializes every adjustment against confirmed state using asynchronous libpulse
operations. The key path performs no audio subprocesses, filesystem locking,
revision-file writes or device enumeration. Mute and application-volume controls
use the same connection.

Confirmed volume events reach the existing `Volume.present()` popup through the
shell watcher. Visual updates are coalesced without coalescing audio adjustments.
Volume-only changes update in-memory values without writing snapshot files.
Device selection remains a separate topology operation. No compositor frame-time
or CPU improvement is claimed without live measurement.

See [system maintenance](system-maintenance.md) for root policy, recovery and lifecycle details.
