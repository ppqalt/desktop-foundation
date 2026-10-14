# Playback volume reliability

Foundation keeps the existing 3 percentage point steps, 100% limit, channel
balance, mute state and volume OSD. The volume helper is still a finite Rust
command. It does not change the default output, move playback streams, change
the codec, restart services or bypass an effects processor.

## Why the displayed percentage could be misleading

Previously the helper ran `wpctl set-volume @DEFAULT_AUDIO_SINK@` and then
independently read `@DEFAULT_AUDIO_SINK@` for the OSD. Neither command checked
where playback actually went. A stream can remain pinned to a different output,
and reconnecting or changing codec can replace a node or change the default
between these commands. A successful write therefore did not establish that the
reported value belonged to the playing output.

On the read-only lucky38 snapshot taken during this work, Nothing Ear (3) was
the default output with LDAC at 96 kHz. JamesDSP's virtual sink also existed,
with `monitor.channel-volumes=false`, and its configured output was the Nothing
sink. A monitor-fed effects path must not assume that changing the virtual
sink's channel volume attenuates the monitor feed. This is a concrete reason to
control the downstream playback output while retaining the entire effects path.
There were no active playback streams in that snapshot. It does **not** reproduce
the reported intermittent audible failure or establish its sole cause.

## Target selection and verification

A bounded `pw-dump` snapshot supplies the current default, node names and serials,
channel volumes, playback states and links. The helper:

1. Uses the default physical output when it is playing or no other output is
   playing. If only one other physical output is playing, it controls that output.
2. For a virtual effects default, follows its links, including a same-client
   capture/playback bridge. It controls the unique downstream physical output.
   With no complete bridge yet, it can use the sole playing physical output or,
   when all outputs are idle, the sole physical output.
3. Refuses an ambiguous effects route rather than changing a random output.
4. Writes to the stable sink name using `pactl set-sink-volume`, never a cached
   numeric PipeWire ID. It computes an absolute value for every channel to keep
   the existing balance and prevent a delayed retry from doubling the step.
5. Reads a fresh graph and requires the same output name, serial, channel count
   and PipeWire server cookie, detecting audio-server restarts even if node
   numbers happen to be reused. It checks
   the resulting value with allowance for Bluetooth absolute-volume quantization.
   A disappeared/replaced sink or an unchanged ordinary 3% write produces an
   actionable failure and no stale success OSD. The helper never repeats a write
   whose completion may be uncertain.

PipeWire channel gains are linear; the user-facing WirePlumber/Pulse volume is
their cubic root. Both target calculations and OSD readback use that conversion.
Readback rounding retains ties-to-even behavior. Muting is preserved.

The existing cross-process lock serializes adjustments. The OSD owner consumes
an atomically published private feedback record for the latest validated write.
It no longer resolves a possibly different default output while presenting a
previous write. Concurrent key repeats remain separate 3% adjustments.

## Diagnostics

Run:

```sh
scripts/foundation volume diagnose
scripts/foundation doctor --json
```

Volume diagnostics are read-only and include the default and selected sink,
available sinks, codec/profile, software and channel gains, virtual-sink monitor
volume policy, active stream output paths, and a selection error when applicable.
They do not include media titles, Bluetooth protocol payloads or application
command lines. No diagnostic worker or polling timer remains running.

`verification: "audio-service-readback-only"` and
`audible_loudness_verified: false` are intentional. The graph can confirm the
service's route and volume value; it cannot confirm earbud firmware behavior or
what a person hears. Hardware may acknowledge an absolute-volume value without
applying it audibly. That case still requires cooperative playback testing and
BlueZ transport inspection; this change does not force a new hardware-volume
policy or claim physical acceptance.

## Cost and checks

The old successful command spawned two `wpctl` processes plus the OSD IPC client.
The new command spawns two bounded `pw-dump` snapshots and one targeted `pactl`
write plus the OSD IPC client. This adds one process per requested adjustment,
trading a small finite request cost for route/identity/readback verification.
There is no additional resident RAM or idle polling. Snapshot output is limited
to 2 MiB and each subprocess to three seconds. Error reporting is bounded.

Deterministic Rust tests cover wrong idle defaults, monitor-fed effects routes,
ambiguous outputs, DSP capture/playback bridges, replaced sink serials, unchanged
absolute-volume readback, quantization, cubic gain conversion, balance, caps,
missing state and malformed channel values. Isolated CLI tests use fake graph
and audio executables to verify targeted writes, unchanged effects routing,
unchanged/replaced readback failures, OSD fallback and absence of stale feedback.
Eight concurrent CLI calls retain every step and deliver the final value.
`tests/test_volume_pipewire.py` additionally runs real `pactl` and `pw-dump`
against an explicit private PipeWire instance with two synthetic null sinks and
a fake OSD. It verifies real cubic gain conversion, balance, caps, mute and
preservation of the effects default. That fixture does not load ALSA, BlueZ or a
session manager and cannot use inherited audio sockets. Physical loudness and
Bluetooth reconnect acceptance remain separate checks.
