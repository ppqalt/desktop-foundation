# Native screensavers

Screensavers are configured through TOML only. There is no Control Center or
gallery settings panel. AltGr+S (Niri's Mod5+S) starts the selected screensaver;
`scripts/foundation screensaver start` provides the same action from a terminal.

Automatic activation is disabled by default. Enable `general.enabled` to start
Matrix after two idle minutes. Display power-off after activation also defaults
to off. Session locking has its own policy.
Any key press or mouse button dismisses the saver. Pointer movement and scrolling
leave it running.

## Configuration and lifecycle

`config/screensaver.toml` is the base. Sorted user `screensaver.d/*.toml` files and
`~/.config/desktop-foundation/screensaver.toml` provide partial overrides through
the existing bounded TOML loader. The optional CLI setter validates the complete effective result
before atomic publication, serializes writers, preserves unrelated keys, and retains
the original user file as `screensaver.toml.before-ui`. TOML comments are not preserved by the serializer. Invalid initial files leave the saver disabled with an error. A later invalid
reload retains the last validated settings and reports the error.

```
scripts/foundation screensaver settings
scripts/foundation screensaver set general.selected dvd
scripts/foundation screensaver set general.enabled true
scripts/foundation screensaver start
scripts/foundation screensaver stop
scripts/foundation config reload
```

Quickshell owns one idle-notify subscription for activation. Activation is
latched so later mouse motion does not dismiss the saver. Output surfaces handle
key presses and mouse buttons for dismissal. It is event driven; no idle daemon, browser,
continuous process scans or pixel-change polling are introduced. The existing
swayidle locker retains its own lock/suspend responsibility. New visible process
IDs trigger a bounded native Steam metadata check; environment contents are never
returned or logged. `general.exclude_apps` accepts comma-separated exact Niri app
IDs for unrecognized games. Steam app IDs, gamescope and visible Steam-game
processes inhibit automatic activation, including in pause menus. Invisible games
do not prevent a saver over another workspace.

Native Wayland idle inhibitors protect supported video players. Pausing should
release the player's inhibitor. A client that holds it while paused will still
block the saver; DF does not override other applications' explicit inhibition.
Known video file URLs also inhibit while Playing. Browser MPRIS alone cannot
reliably distinguish a music video, audio-only tab and ordinary video, so client
names are deliberately not used as proof. Spotify and other music metadata do
not block activation. Test each browser's actual pause/inhibitor behavior on the
reference host before claiming universal video detection.

Ordinary recording inhibits activation; the background replay buffer does not.
Manual Start deliberately bypasses automatic media/game policy. Output hotplug
uses Quickshell's native output model. Each output has its own overlay, random
seed and frame clock. Secure session-lock surfaces cover these ordinary overlays.
Shell reload/crash destroys the saver surfaces without altering the secure locker.
A bounded locker-service check gates each activation. Normal lock requests retire
the saver after the locker service is ready, avoiding animation underneath it.
This advisory lifecycle never authorizes unlocking.

`general.display_off_seconds` is additional time after activation, zero by
default. If enabled, DF uses Niri's monitor-power actions and wakes on dismissal.
Animation scheduling stops while outputs are off. Unexpected compositor/helper
failures appear as errors rather than a claimed successful transition.

## Independent effect settings

`[general]` contains selection and idle policy only. `[matrix]` owns brightness,
speed, size, fps_limit, columns, trail_length, glyph_cycle and bloom. `[dvd]` owns
brightness, speed (logical pixels/second), size, fps_limit and width. Changing a
Matrix value cannot change DVD playback, or vice versa.

Legacy shared render keys are resolved after all layers have merged. `scripts/foundation
screensaver migrate` converts the main user file to independent tables and retains
its original bytes as `screensaver.toml.before-independent-controls`. Legacy DVD
speed is multiplied by the old shared speed to preserve its previous motion.
Migration writes a single schema-version-2 snapshot of the effective values.
It is idempotent; drop-ins remain untouched, and their old shared keys are ignored
by the versioned snapshot. CLI setters perform this migration before new edits.
After manual edits, apply with `scripts/foundation config reload`.

## Rendering and upstream provenance

Matrix uses Rezmason/matrix's classic glyph atlas and ports its column-rain,
wobble and derivative-based MSDF reconstruction to portable Qt GPU shaders.
Source pin: `5ba90490453ceceb6812d6b1bc658a99a92411d0`.
The upstream MIT notice is retained in `shell/assets/screensavers/MATRIX-LICENSE`.
DF's own source retains its existing 0BSD license. This is a native classic-mode
port, not a browser embedding or full implementation of upstream's alternate
styles, camera, volumetric modes or effects. Glyph cycling is deterministic and
time based; restrained local MSDF glow replaces upstream's multiresolution bloom.
Full visual parity with every upstream parameter is not claimed.

A glyph-resolution GPU pass computes rain once per cell; a native output-resolution
pass reconstructs sharp glyphs. It does not evaluate the rain equations once per
screen pixel. The background is exactly RGB zero. Bloom is localized and bounded.
DVD uses an original vector interpretation of the logo with saturated collision
colors, triangular time-based reflection and no near-corner snapping or forced hits.
Long frames can cross several walls without escaping the output bounds.

`matrix.fps_limit=0` and `dvd.fps_limit=0` follow each output's Qt/Wayland frame clock. The renderer requests
no fixed 60 Hz cap or fixed output dimensions. Actual 1440p/280 Hz presentation
and GPU cost require physical measurements; software-rendered shader tests do not
establish that performance. Optional frame caps trade fluidity for power use.
Inactive saver surfaces do no animation work.

Portable shader bundles are checked in so fresh installs do not need shader
compilation tools. Sources remain adjacent; rebuild with `scripts/dev shaders`
using Qt's qsb. There are no new runtime dependencies beyond DF's existing Qt,
Quickshell, SVG and Niri packages.
