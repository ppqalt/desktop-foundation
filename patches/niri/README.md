# Niri-spicy for Desktop Foundation

## Display library compatibility

The pinned Rust bindings require libdisplay-info 0.3. The package links that
version statically so a system upgrade to 0.4 cannot break startup. Review
the pinned source and checksum for security updates until the bindings can
use the distribution version again. DF checks cached binaries with the
dynamic loader and runs the installed compositor with `--version` before
reporting it current.

## Automatic refresh rate

`highest-refresh.patch` selects the highest non-interlaced refresh rate at the
monitor's preferred resolution, rather than accepting a 60 Hz preferred timing.
If there is no preferred mode, it uses the largest advertised resolution. The
same compositor selection path handles login, hotplug and automatic mode resets.
Explicit `output` modes, custom modes and modelines retain priority.
The manual `foundation refresh-rate --apply` command can override the current
rate for this session; installation, updates and login do not force it. No polling
or extra process is involved. Package 26.04-10 includes this policy; an older
running compositor needs a new session after package installation.


## Wide overview previews

Starting with 26.04-16, `overview-strip.patch` extends the preview background
and rounded mask to cover visible tiles beyond the normal viewport. The
wallpaper scales uniformly and crops vertically to fill the strip. Windows,
input coordinates and scrolling keep their original layout. Empty workspaces
keep their original preview size. The patch adds no offscreen render pass.

## Rounded workspace previews and fullscreen feather

`overview-feather.patch` is applied after the input and shadow-stacking patches
in the managed package. Every workspace preview has rounded corners (default
24 overview logical pixels). Only confirmed fullscreen content also receives a
16px feather from that rounded boundary into the cached overview backdrop when
enabled. DF's generated config uses a subtle 4px feather; disable or adjust it through
`[overview]` in `window-appearance.toml` (see
[configuration](../../docs/configuration.md)). The compiled fallback is unchanged.

The patch also keeps floating overview drops within the workspace working area,
preventing windows from becoming vertically clipped after dropping near a preview
edge. It uses native floating placement policy and leaves ordinary desktop dragging
unrestricted. The regression reproduces the original failure and covers three
overview zoom levels; details are in [Niri rendering](../../docs/niri-shadows.md).
Maximized windows retain the ordinary crisp rounded edge; each workspace selects
its own style from its committed content, without depending on view movement.
Individual window rendering and the normal desktop remain unchanged.

`overview { workspace-feather 0; }` disables fullscreen feathering while retaining
rounding. `workspace-corner-radius 0` disables rounding. Both accept values up to
128; zero for both disables the mask. These optional settings require patched
Niri. Foundation's shared config omits them, keeping stock recovery valid.

For fullscreen content, the outer rounding grows by the feather width so the
opaque core keeps rounded corners instead of becoming square as the fade widens.

The blend follows overview progress (including reversal and reduced motion),
uses each output/capture target's own backdrop and damages the previous fade
extent on close. It adds no blur pass or full-workspace offscreen buffer. Shader
failure falls back to existing rendering. The package check stage tests pixels
on software EGL and an available Vulkan device; see [workspace rendering](../../docs/niri-shadows.md)
for the test and activation limits. A fresh normal login activates a newly
installed compositor; configuration reload cannot replace its code.

## Overview shadow containment

The workspace patch also bounds static tiled/floating window shadows to the
workspace wallpaper rectangle. Normal window content remains horizontally
unbounded, as in Niri's overview. Shader output is not globally cropped, and
ordinary desktop shadows keep their current settings. The real EGL regression
checks outside pixels, retained interior shadows and retained outside window
content across display scales and zoom values. Atomic window-animation snapshots
keep their existing behavior. See [shadow boundaries](../../docs/niri-shadows.md).

## Ctrl+wheel input

`overview-ctrl-scroll.patch` adds an opt-in setting to Niri's native overview
wheel handler. The rebuilt compositor retains the same configuration key and
input behavior.

The patch adds this compositor configuration:

```kdl
overview {
    ctrl-scroll-workspaces true
}
```

With overview open, vertical wheel events with exactly Ctrl adjust the overview
zoom: up zooms in and down zooms out. Zoom uses a short 120ms ease-out transition,
retargeted from the currently rendered value. Detents accumulate into the latest
target immediately, with no input cooldown or delayed event queue. Animation state
is shared across output/workspace option clones and evaluated on Niri's frame
clock, rather than regenerating layout configuration on each frame. Animation-off
settings bypass the transition; configuration reload clears obsolete motion.
The overview remains open. Zoom changes
are clamped between 15% and 75% and apply to all outputs. The setting retains
its original name for compatibility. Ctrl scrolling uses an independent wheel-detent accumulator without an additional cooldown, so partial high-resolution wheel events do not leak into workspace scrolling. Ordinary
wheel, horizontal wheel, touchpad gestures and other modifier combinations keep
their existing behavior. The existing exclusion for layer surfaces is preserved.

The patch also gives overlay-layer surfaces pointer priority over the hot corner. This lets a screenshot selector cover the corner without changing or reloading the user's hot-corner settings; closing or crashing the selector naturally removes the overlay. This behavior still needs physical-session acceptance.

Outside overview the new zoom branch is unreachable. There are no global bindings,
input grabs, replayed events, IPC listeners or background processes.

## Build and integration status

`scripts/build-niri-package` builds a pinned, separate `niri-foundation` pacman
package without installing it. It provides `niri=26.04` and conflicts with stock
`niri`, so an unattended repository upgrade cannot silently replace this package
with stock Niri. The executable and IPC command remain `niri`. Both source
commits are pinned in the PKGBUILD. Niri-spicy resolves Smithay and its DRM helpers
from the sibling Smithay source checkout, and Cargo uses the checked-in lockfile.
The build verifies all four patch checksums, normalizes paths in Rust diagnostics,
runs Niri's configuration and compositor library tests, and retains the archive in
private state.

Niri-spicy provides HDR, color management, tearing controls, explicit sync and
an opt-in Vulkan renderer. Existing configurations keep their settings. To use
Vulkan, install the ICD for your GPU and add `vulkan-renderer` to Niri's `debug`
block. Set `NIRI_TEST_REQUIRE_GPU=1` when building with working EGL and Vulkan drivers
to require both renderer suites to run. The default package check reports Vulkan
skips when the host has no usable Vulkan device.

The normal installer now builds and installs this package in every installation
profile, including Minimal and Everything (`install-all`). There is no second
patching command. `--stock-niri` saves a stock-compositor preference; on a managed
installation it restores the original signed package. `--no-packages` performs
source/configuration deployment only and leaves compositor packages alone.

Before replacement, `scripts/niri-package install` retains the exact installed
stock package and its verified distribution signature, checks the candidate's
package identity and validates the active configuration with the candidate.
If the exact signed recovery package cannot be obtained, installation stops.
The package and rollback journal live under
`$XDG_STATE_HOME/desktop-foundation/niri-package`, separately from deployment
ownership and original configuration backups. Do not remove that directory.
Package operations use sudo, or `--gui-auth` for a real polkit administrator
prompt. Pacman still asks before replacing the conflicting package.

The existing compositor keeps running. At a later fresh login, `session-start`
checks the executable of the actual Niri IPC peer, including an old executable
inode retained across package replacement. Only a matching patched compositor
activates the managed input capability and reloads its configuration. This avoids
sending an unsupported option to a still-running stock compositor. Explicit
`overview_ctrl_scroll = false` in user input settings remains authoritative.

`df-update` checks packages only after this component has been installed and
managed. An unchanged verified recipe/package needs neither rebuilding nor
administrator authentication. A changed pinned recipe rebuilds and verifies the
package before installation; authentication is required for package changes.
A foreign replacement or modified recovery artifact stops safely. The package's
`niri` provider/conflict prevents routine stock upgrades from silently removing
the patch. Maintainers should review the two source revisions together when updating the recipe.

Recovery commands, run as the desktop user from the owning checkout:

```sh
scripts/niri-package status
scripts/niri-package restore
```

Restore verifies the retained signature and hash, disables the managed capability,
regenerates existing theme configuration and reinstalls the exact original stock
package. It does not end the current graphical session; use a later normal login
to run stock Niri. User input settings and wallpaper/palette remain intact.
A failed replacement attempts recovery to the previous verified patched package,
or the original stock package on first installation. Interrupted transactions
retain their journal and can be retried. Package and configuration deployment
are separate transactions, not a single operating-system snapshot.

The default without a managed capability remains false for stock Niri. The
managed file is `desktop-foundation/niri-package-input.toml` under XDG config;
do not edit it manually. It supplies a default before profile/user overrides when
patched, and a compatibility ceiling when restoring stock. User preferences are
preserved rather than rewritten. `config input` reports the effective setting and
its source files.

## Deferred acceptance

Before activation, verify source compatibility and configuration reload,
up/down wheel detents, rapid repeated scrolling, zoom limits, behavior on
multiple monitors, and unchanged browser Ctrl+wheel outside overview. Touchpad
Ctrl scrolling is deliberately unchanged; the requested navigation is for mouse
wheel events. Ordinary touchpad overview gestures remain native.

## Source and license

The sources are [Niri-spicy](https://github.com/losnoco/niri/tree/spicy-main)
and [its Smithay fork](https://github.com/losnoco/smithay/tree/spicy-master).
Niri is licensed under GPL-3.0-or-later. Upstream copyright and license notices
apply to the patched source.

## Resident shortcut dispatch and live overview

`shortcut-dispatch.patch` adds bounded nonblocking socket dispatch for resident
Foundation actions. The compositor retains a worker instead of spawning an
application scope for each successful delivery. Generated managed bindings
preserve the original command as a cold-service fallback. Ordinary application
launches retain their existing path. Configuration generation checks both running
and installed compositor capabilities, including stock recovery.

`live-overview.patch` opts mpvpaper's existing Background surface into the overview
backdrop. Package 26.04-13 uses the same per-target backdrop texture for the live
background and rounded workspace perimeter, preventing static-image patches at
the corners. Overview applies three GPU blur passes with offset four; workspace
previews stay sharp and ordinary surfaces retain their configured light blur.
The existing backdrop buffer returns to its static source outside overview or
when playback is unavailable. Frame callbacks follow the buffer actually shown,
so mpvpaper's automatic pause does not stop visible overview playback. It uses
the same decoder and removes repeated backdrop-list capacity shrinking.

These extensions activate on a fresh Niri login after installing the rebuilt
package. Compilation establishes source compatibility. Playback, input and frame
pacing still require runtime acceptance. No benchmark improvement is claimed.
