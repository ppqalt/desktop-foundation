# Universal installer implementation and validation — 2026-10-14

The new Rust installer is implemented on `feature/universal-installer` in the
separate development checkout. The live manifest owner remains
`~/Projects/desktop-foundation`, branch `lucky38/live-main-20261014`, commit
`ec7037c9541644a59253689ac030bcb7cfff93a8`. It was not switched or deployed.

## Implementation

The old Python orchestration combined dependency provisioning, desktop deployment,
optional applications, keyring changes and boot helpers. Installation entry points
now use one standalone `foundation-installer` Rust engine. Existing deployment,
rendering, preference/MIME and root/application recovery adapters are retained.

Standard selects the required desktop plus Brave Origin Nightly, paru, ChatGPT
and Vesktop. It excludes Steam, Spotify/Spicetify, Geode and Ollama. All adds only
optional integrations with existing prerequisites. Pending add-on activation does
not undo the completed Standard desktop. Independent Spotify/Spicetify,
Geode and existing Odysseus launcher modules share the planner. Steam remains a
CachyOS responsibility; Odysseus never starts/provisions container/model workloads.

Host inspection includes CPU, GPUs/bound drivers, kernel/modules, filesystems,
boot metadata, display managers, package/providers, audio/Bluetooth service state,
application defaults, credential provider, output modes and deployment ownership.
Niri reports actual output layout/modes/scaling; DRM fallback reports supported
modes without guessing another compositor's current scale. Missing GPU drivers
block activation instead of guessing a kernel/driver or changing boot arguments.

Existing file managers and verified compatible ChatGPT/Vesktop packages are
adopted. Existing display managers and credential/PAM providers are preserved.
Fresh greetd and AUR recipes require explicit named approvals; --yes does not
supply those approvals. Repository packages use full pacman -Syu --needed.

The bootstrap pins a complete Git commit over HTTPS, verifies Git objects and
builds the minimal locked Rust crate. Downloaded-script SHA-256 is verified before
execution. It adopts the recorded deployment owner and does not reset/stash/clean
local work. Bootstrap prerequisite operations have retained audit receipts.

## Recovery and limits

Private versioned journals record intent/completion. Per-invocation checkpoints
preserve managed configuration, current/previous immutable theme revisions and
ignored release binaries. Rollback preserves bytes, permissions, xattrs/ACLs,
timestamps and symlinks, and can resume across filesystems/interrupted publication.
Later edits and ambiguous interrupted publishers stop recovery without overwrites.
Transaction-scoped backup names retain old evidence without backup-name collisions.

Git recovery keeps old/new commits and creates a recovery branch. Packages,
approved system-service/login changes and optional add-on adapter changes have
separate retained state. Configuration rollback is not a general system rollback.
Checkpoints require normal user-owned paths under HOME; unusual external XDG
layouts and hostile same-user filesystem races are outside the automatic contract.
All recovery generations are retained; there is no automatic deletion policy.

## Validation

- `scripts/check`: PASS, including ShellCheck/shfmt, QML lint/format, Fish/Lua/Python
  syntax, generated Niri validation, Cargo format/Clippy and all native tests.
- Rust: **141 passed** (82 backend tests plus 59 installer tests).
- Python: **320 passed, 2 skipped**, 322 run. The skips are the existing opt-in Qt
  clipboard/Niri IPC runtime cases; no fresh physical-session acceptance is claimed.
- Bootstrap: 19 isolated tests passed, included in the Python total. They cover the
  exact checksum-pinned documented command, failed/corrupt downloads, owner adoption,
  preserved local branches/commits, root refusal and wrapper argument routing.
- Installer fixtures cover fresh/repeated plans, missing/variant dependencies,
  inactive credential providers, existing display managers, hybrid GPUs, DRM/Niri
  outputs, unsupported drivers, interrupted journals, rollback conflicts, retained
  package failures and isolated module behavior.
- A real local Git fixture fast-forwards source, replaces an ignored native binary,
  forces failure and proves old source/config/binary recovery while retaining the
  advanced original branch and both commits.
- Release build: PASS. The standalone stripped installer is approximately 2 MiB;
  its locked graph has 21 external packages and adds no resident process.
- Lucky38 read-only plan: VALID; **no missing repository/AUR packages**, no service
  change proposed, profile `lucky38` retained and current oo7 provider preserved.
  Compatible installed `chatgpt-bin` and `vesktop` are reused.
- The candidate's check command against the live owning checkout: PASS / HEALTHY.
  An initial false failure caused by forcing ASCII locale was fixed by using
  C.UTF-8, with a regression test; no desktop repair/restart was needed.
- Before/after preservation records matched all 48 recorded paths/process fields,
  including manifest/backups, encrypted keyring directory, selected theme/profile,
  MIME configuration and Niri/Quickshell/service identities. `/boot/limine.conf`
  was permission-denied to read and is recorded as unavailable, not hash-verified.
  No bootloader writes or privileged install commands were executed.

Ignored local evidence is under `work/installer-*.log` and JSON files in this
checkout. The live owner and development working trees were clean after commits.

## Publication and physical acceptance

Nothing was pushed or tagged. The documented GitHub bootstrap becomes usable only
after these files are published; current public main does not contain them.
The local bootstrap/engine and isolated integration behavior were tested. No fresh
CachyOS VM/physical installation, candidate live deployment, reboot/login,
SDDM/greetd replacement, new keyring migration or physical Bluetooth/audio/visual
acceptance was performed during this installer-only task.

## Local milestones

- `9f5f316` Preserve credential providers and adopt existing file managers safely.
- `cba3433` Add verified bootstrap and shared Rust installer entry points.
- `07473da` Support installer checkpoints without replacing credential providers.
- `51b8f40` Add typed Rust installation planning and guarded recovery engine.
- `c55f6b8` Harden installer diagnostics and recovery preservation contracts.
- `0b0d950` Route legacy workflows through the native installer and document safe operation.
- `9067bf1` Record initial validation and live desktop preservation.
- Final follow-up: preserve Standard installation when an optional add-on reports pending prerequisites; add positive All-mode coverage.

See [installation](installation.md), [bootstrap](bootstrap.md),
[recovery](recovery.md) and the [engine contract](../native/installer/README.md).
