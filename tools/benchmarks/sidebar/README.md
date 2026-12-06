# Sidebar measurements

Run from the repository root:

```sh
python tools/benchmarks/sidebar/bench.py --live --retain --runs 5 --count 10 --output /tmp/sidebar.json
python tools/benchmarks/sidebar/bench.py --live --retain --runs 5 --count 8 --monitor-binary native/foundation/target/release/desktop-foundationctl --output /tmp/monitor.json
```

Without `--live`, the tool uses an isolated headless Weston/Niri session. Its
advertised refresh may differ from the physical display. `--live` creates brief
input-transparent test surfaces on the actual output. The native benchmark
service never takes keyboard focus. It uses private configuration and state.
It does not launch a game, mutate browser profiles or change production priorities.

For comparisons, alternate baseline and candidate runs with the same compositor,
blur rules, desktop workload and surface alpha. Keep shader preparation outside
the warm timed region on both sides. Exclude each process's first opening from
warm statistics and report cold results separately. Never run two measurement
cases concurrently. Failed cases are errors, not fast samples.

`matrix.py` runs five rotated repetitions of Nice and CPUWeight combinations
under idle, CPU-worker and isolated GPU contention. These synthetic loads do
not substitute for game testing. It changes only owned transient services.

Qt samples use millisecond wall-clock timestamps; native traces use monotonic
nanoseconds. Both describe submission, not display presentation. Check the
actual output mode in each artifact. The native probe verifies the named btop
child is stopped and accrues zero CPU ticks while hidden; Kitty also has helper
children that must not be mistaken for btop.
