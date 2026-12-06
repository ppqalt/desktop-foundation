# Sidebar consistency

The Control Center keeps a fixed layer-shell surface and translates its scene.
`SidebarMotion.phase` exposes closed, opening, open and closing. Its position
owns the panel transform and rounded compositor blur region. Input uses the
same rounded geometry, with input disabled during closing and while parked.
The surface unmaps only when position reaches zero. Backend completion can
continue while the presentation is parked.

Repeated requests for the current target are idempotent. Reversals preserve
position and velocity. Near an endpoint, a bounded braking segment prevents
overshoot without reducing the configured total duration toward zero. Normal opening and closing remain 240 ms and 180 ms. Reduced motion
settles immediately, including when enabled during an animation.

The retained renderer avoids QML reconstruction on every opening. Wallpaper
preview resources remain retained near the viewport; hidden requests stop.
Native monitor requests use the existing control socket while warm. Startup
and recovery use the finite helper. An uncertain delivered toggle is never
retried.

## Transparency

`config/desktop.toml` owns `appearance.surface_opacity` (0.50) and
`appearance.nested_opacity` (0.04). User partial overrides remain in
`~/.config/desktop-foundation/desktop.toml`. Theme reload refreshes these values
and the Control Center's effective sidebar style. Text and icons keep their
normal alpha. Nested Control Center groups use a light tonal fill rather than
another full surface background.

`config/monitor.toml` can explicitly override `background_opacity`. Otherwise
Kitty and the Control Center use the shared default. Native notification
backgrounds use the same opacity when the theme is generated. Mako's own
configuration and externally owned application surfaces remain separate.
Secure lock coverage is unchanged.

Blur radius, passes, noise and saturation remain centralized in
`config/window-appearance.toml` and the generated Niri theme. The Control Center
requests a rounded, translated blur region using Quickshell's native
BackgroundEffect protocol. Both blur and input regions use
`Intersection.Intersect`; Quickshell otherwise combines them with the complete
window rectangle. The Control Center layer rule leaves blur unset so a missing
client region disables the effect instead of forcing full-window blur. This
suppresses blur before the first moving frame and after close.

A private real-Wayland trace confirmed rounded regions growing from a one-pixel
strip and returning to `set_blur_region(nil)` after two opening/closing cycles.
The retained offscreen fixture checks the region intersection modes as well as
motion and hidden state. Offscreen checks alone do not prove compositor blur.

## Verification and remaining gap

Automated coverage includes 100 motion reversals, same-target requests,
mid-motion reduced-mode changes, retained-view identity, hidden state freshness,
closed blur/input regions, shared control/gallery interactions and socket
transport recovery. Rust and QML fixtures exercise production implementations.
Live screenshots cover opening, open, closing and closed on DP-1 at
2560×1440, 279.961 Hz. Closed screenshots show no Control Center backdrop.

`tools/benchmarks/sidebar/bench.py` records Qt frameSwapped events or native
placement submissions. These are not physical scanout timestamps. Measurements
on the live display include other running desktop applications. They do not
certify the 3.57 ms physical frame budget or a gaming workload.

Kitty 0.51.1 still moves its layer surface through os-panel margins. Its supported
remote API cannot jointly translate scene content, input and blur regions inside
a fixed surface. Shader animation alone cannot satisfy that contract. A complete
native-side solution needs a Kitty or compositor extension; the fixed-geometry
requirement is not complete for this sidebar. Its motion now retains configured
durations on reversal and uses the output refresh period rather than an 8 ms
polling interval. The owned stopped btop process is resumed before shutdown so
its normal save path remains available.

Quickshell currently warns that it was compiled against Qt 6.12.0 while runtime
Qt is 6.12.1. No package replacement is included in this change. Live validation
must not be treated as proof that this ABI mismatch is harmless.

Five alternating before/after runs with eight openings per run exclude the first
opening from warm statistics (35 warm openings per version). Both versions used
the production blur namespace and 50% surface alpha. First-moving submission
P50/P95/P99 was 93/102/103 ms before and 75/85/89 ms after. Frame submission gaps
were 4/8/896 ms before and 5/8/9 ms after. Request-to-open P99 fell from 1095 ms
to 326 ms. Qt timestamps have 1 ms resolution. Other desktop applications remained
active; these results demonstrate removal of long lifecycle stalls, not a locked
280 FPS or compositor presentation timing. The current median frame gap remains
above the ideal 3.57 ms physical refresh interval.

The native five-run check completed 40 opening/closing cycles. All five hidden
btop checks reported state T and zero CPU ticks across 0.5 seconds. Native
placement submissions had P50/P95/P99 intervals of 3.572/3.593/3.615 ms across
4,642 moving intervals. These are controller timings, not Kitty frame or physical
presentation timestamps. Live native screenshots cover entry, open, exit and
closed; fixed-surface parity remains unresolved.
