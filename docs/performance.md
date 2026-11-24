# Performance measurement

Record software versions, profile, output refresh rate and scale, hardware,
workload and power state with each comparison. Keep fresh shell processes and
processes that have already opened a surface in separate groups. Compare repeated
samples under the same conditions.

## Shell processes

```sh
scripts/baseline PID --seconds 10
scripts/startup
scripts/bench --runs 3 --seconds 5 --output work/bench.json
scripts/bench --runs 3 --seconds 5 --trace
scripts/launcher-bench
```

`baseline` reports RSS, PSS, CPU time as a percentage of one core and main-thread
context switches. `startup` measures launch through backend readiness, including
readiness-probe overhead, and cleans up its process.

`bench` starts owned shell processes and records fresh and warmed samples, memory,
CPU ticks, surviving-thread context-switch deltas, process-family endpoints,
backend readiness and probe creation/destruction IPC roundtrips. `--trace` adds a
finite process-execution trace. Process endpoints miss short-lived subprocesses;
use the trace when measuring process creation.

CPU ticks have kernel sampling resolution. Context switches measure scheduling
activity; wakeup sources require a scheduling trace. PSS accounts for shared pages.
Popup IPC timings include the harness and end at reported creation/focus readiness.
First-frame presentation requires separate compositor or graphics instrumentation.

## Sessions and boots

```sh
scripts/doctor --startup --save before
scripts/doctor --startup --save after
scripts/doctor --startup --compare
scripts/doctor --startup --benchmark
scripts/boot-report --boots 4 --save before
```

Startup samples are saved under
`$XDG_CACHE_HOME/desktop-foundation/startup/samples`. Boot reports are saved under
`~/.cache/desktop-foundation/boot-audit/optimization`.

The startup report uses service and journal timestamps; retained user-manager
events are separated from the current session. Comparison deduplicates captures
of the same Niri process launch. Keep cold-boot logins and same-boot relogins in
separate groups. Close foundation popups before the explicit popup benchmark.

Boot reports separate firmware, loader, kernel, initrd and userspace stages.
They record the booted kernel release when the kernel journal is available.
Compare several boots of each release before changing the default entry.
Menu interaction affects loader time. Keep kernel source and journal receipt
timestamps separate when calculating intervals. `current_unit_resources` records
the activation time, enablement state, cgroup memory and cumulative CPU of key
system and session units. Compare cgroup samples under the same workload and
at the same point after login. Compare visual readiness separately from the
time taken to reach `graphical.target`.

On systemd initramfs boots, `initrd_udev_stop_wait` measures the time between
PID 1 requesting and completing udev shutdown before switching root. This can
show that device work is keeping early boot open even after the root filesystem
is mounted. The interval alone cannot identify the device or justify changing
GPU, storage or encryption hooks.

If Docker appears behind the network-online wait in `systemd-analyze
critical-chain graphical.target`, inspect the [workload startup policy](local-ai.md#configuration).
Keep the NetworkManager wait service available for consumers such as remote
mounts. Recheck the critical chain on a subsequent cold boot after moving Docker
off the automatic startup path.

### Defer CachyOS mirror catch-up until after boot

The vendor mirror timer can immediately catch up on a missed run after power-on.
That work can inflate the boot completion time even when the greeter has
already started. `boot-report` separates the greeter, graphical target and
mirror job. Compare the same physical milestones across cold boots.

For a machine that already enables `cachyos-rate-mirrors.timer`, the optional
DF units below start that timer five minutes after boot. This retains the vendor
schedule and missed-run handling. Manually starting `cachyos-rate-mirrors.service`
still ranks immediately. From the DF checkout, install the two reviewed units
as root-owned files, then change which timer starts at boot:

```sh
sudo install -m 0644 session/system/desktop-foundation-mirrors-delay.timer \
  session/system/desktop-foundation-mirrors-delay.service /etc/systemd/system/
sudo systemctl enable desktop-foundation-mirrors-delay.timer
sudo systemctl disable cachyos-rate-mirrors.timer
```

The change takes effect on the next boot. Reinstalling DF preserves the enabled
delayed timer. When comparing, check that the
mirror timer starts after five minutes and that the interactive boot milestones
are measured separately from ranking. Restore the original startup links with
`sudo systemctl enable cachyos-rate-mirrors.timer` followed by
`sudo systemctl disable desktop-foundation-mirrors-delay.timer`.

## Profiling

```sh
scripts/shell-profile --seconds 15
scripts/shell-profile --seconds 15 --popups
```

The profiler samples the resident shell and captures a QML trace from an isolated
shell copy. `--popups` adds open/close cycles. Logs, JSON and `shell-qml.qtd` are saved
under `~/.cache/desktop-foundation/boot-audit/optimization`. The debug trace adds
overhead, so compare ordinary measurements separately.

For targeted native profiling, use a finite capture:

```sh
perf stat -p PID -e task-clock,context-switches,cpu-migrations -- sleep 30
timeout 30s strace -f -c -p PID
heaptrack quickshell --path shell
```

Check available perf events and kernel permissions before capturing. Use QML
profiling alongside heaptrack to inspect binding evaluation, allocation and
animation activity. See [tooling](tooling.md) for dependencies and
[startup](startup.md) for the session service layout.

The opt-in [Lucky38 performance profile](lucky38-performance.md) covers the
EAC-compatible binfmt policy, clipboard generations, cache coalescing and readiness instrumentation.
