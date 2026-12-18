# Steam and Proton-CachyOS

Standard installs native Steam and enrolls the desktop user. Personal and the
Steam and Geode extras also enroll. Focused alone leaves Steam alone.
For an existing Standard installation with Steam installed, exit Steam fully and
run `df-update --local` from the updated DF environment. For an older Standard
installation without Steam, rerun `./scripts/install --standard` to install the package.

From the DF checkout, run these as the desktop user.

| Command | Effect |
| --- | --- |
| `./scripts/foundation steam check` | Read the config, report pending changes and check the managed manifest if present |
| `./scripts/foundation steam export` | Print the portable settings for review |
| `./scripts/foundation steam enroll` | Enable maintenance and apply the profile, deferring while Steam runs |
| `./scripts/foundation steam apply` | Apply once without enabling maintenance |
| `./scripts/foundation steam update` | Check official nightlies manually after initial installation |
| `./scripts/foundation steam history` | List local tool switches with timestamps and build names |
| `./scripts/foundation steam rollback` | Switch to the previous compatible retained build |

## Profile and first launch

[The profile](../config/steam.json) contains allowlisted interface, accessibility,
library, notification, download, shader, overlay and streaming preferences.
Export includes only settings shared across accounts and any detected matching beta, runtime and
tool settings. Review the JSON before replacing the profile. Never commit raw VDFs.
DF merges the managed keys into existing files on enrollment and updates.
It sets only the global compatibility mapping (ID 0). Per-game overrides,
launch options and separately installed tools remain available.

DF selects `publicbeta` and removes the SteamRT3 client opt-out after backing it
up. The Steam launcher downloads the client on startup. External launcher
overrides still apply. On a new installation, sign in once and exit Steam.
The next user timer pass applies preferences to the newly created local config.
Run `./scripts/foundation maintenance proton` to process pending work immediately.

## Builds and recovery

The [initial release](https://github.com/CachyOS/proton-cachyos/releases/tag/cachyos-11.0-20261205-nightly)
has [pinned asset digests](../config/proton-baseline.json). DF uses glibc's
x86-64-v3 capability check, falls back to generic x86-64 and selects arm64
on AArch64. Client availability depends on the distribution. Updates use
the GitHub release asset SHA-256 digest. DF verifies the archive before extraction
and checks the tool before switching the `compatibilitytools.d/proton-cachyos-latest`
link. Its Windows-to-Linux manifest leaves native games eligible for native launch.

The DF session starts `desktop-foundation-proton.timer` two minutes after
activation and checks every 15 minutes. A new successful system maintenance report
triggers one user-level nightly check. Steam activity defers work. A rollback
holds the rejected release until another nightly appears or a manual update runs.
Rollback changes the tool only. DF never migrates prefixes, games or saves.

The private state directory defaults to `~/.local/state/desktop-foundation/steam`
under XDG state. Retained builds consume disk space. Keep the active and previous
builds for rollback. Configuration replacements are atomic per file. To restore
settings, exit Steam and copy the desired files from a timestamped `backups`
directory to their corresponding Steam paths. The optional `steamrt-opt-out`
backup corresponds to `.steam-disable-steamrt64-client`. Backups can contain
sensitive account data and must stay private.
