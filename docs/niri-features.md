# Managed Niri and scheduler defaults

DF defaults to OpenGL with fixed refresh and synchronized presentation.
Set `renderer = "auto"` to prefer Vulkan on a detected physical Vulkan 1.3+
primary GPU, or `renderer = "vulkan"` to request it explicitly. The Niri
package retries OpenGL if initial Vulkan renderer creation fails. Renderer changes take effect at the next login, without restarting an
active session. Blur, overview edges, shadows and corner masks retain their
existing implementation.

`config/niri.toml` contains managed defaults. Partial user overrides belong in
`~/.config/desktop-foundation/niri.toml`; hardware profiles may also supply a
`niri.toml`. Existing native output modes, scale, HDR, tearing and VRR settings
remain authoritative. `renderer = "gles"` provides an explicit rollback.

HDR, VRR and tearing are opt-in. Ctrl+Shift+F minimizes if unoccupied, and
the minimized strip is enabled. Set `vrr = true` or `tearing = "fullscreen"`
in the managed settings to enable them. The compositor negotiates VRR and
explicit sync with the driver. NVIDIA asynchronous fence scheduling is native,
automatic and remains enabled. Highest-refresh selection is supplied by the
existing highest-refresh package patch; explicit output modes take precedence.

HDR remains opt-in, for example:

```toml
[outputs."DP-1"]
hdr = true
hdr_mode = "on" # or "auto" for fullscreen HDR content only
sdr_white_nits = 203
peak_luminance_nits = 0 # use EDID peak, rather than an invented monitor limit
```

Native colour management and tone mapping remain available. Driver/EDID checks
can refuse HDR or VRR. Parser acceptance is not evidence that a display actually
entered either mode. A shell output-topology event requests a finite, coalesced
configuration refresh; no new polling service runs.

## CAKE

New installations include the signed repository `scx-scheds` and `scx-tools`
packages. DF configures the existing `scx_loader.service` for `scx_cake` in Auto
mode, with empty arrays for every CAKE argument mode. No additional daemon or
scheduler flags are introduced. A different explicit `default_sched`, or an
enabled legacy `scx.service`, is preserved. Existing flags for other schedulers
are preserved. Unsupported running kernels defer activation, while retaining
boot configuration for a compatible kernel.

The original loader configuration is retained at
`/var/lib/desktop-foundation/scheduler/original.toml`. Configuration can be
reconciled with `sudo ./scripts/foundation scheduler apply`. Normal Cachy Update
system upgrades update both scheduler packages. `df-update` checks the current
repository metadata for installed scheduler upgrades; when available it uses a
full pacman system upgrade, never a partial library upgrade, then reconciles the
loader. Administrator authentication remains required for package/system writes.

Verify with `scxctl get`, `/sys/kernel/sched_ext/root/ops`, and
`systemctl is-enabled scx_loader.service`. A running process alone is not proof
that the kernel accepted the scheduler.
