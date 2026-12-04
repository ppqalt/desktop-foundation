# Niri configuration

Deployment renders shared input and window settings into native KDL. Bindings
live in `bindings.kdl`; output overrides live in `profiles/NAME/niri.kdl`.

The shell adapter is `shell/adapters/niri/Adapter.qml`. See
[compositor state and requests](../../docs/compositor-interface.md),
[bindings](../../docs/input-bindings.md) and
[window appearance](../../docs/window-appearance.md).

Managed Niri automatically chooses the highest advertised refresh rate at the
preferred resolution. An explicit `mode "WIDTHxHEIGHT@HZ"` in a profile overrides
this policy; omitting the rate chooses the highest at that requested resolution.
The policy also applies after output hotplugging. It requires `niri-foundation`
26.04-9 or newer; stock Niri keeps its own automatic mode policy.
