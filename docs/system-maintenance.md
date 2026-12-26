# System maintenance

DF's system maintenance is a root-owned Rust one-shot. It updates repository
packages with a complete `pacman -Syu`, then validates the package database before
removing unused dependencies or old cached archives and restarting eligible
updated system services. It never updates AUR sources,
Flatpak applications or DF's Git checkout, and never reboots automatically.

## Checking session dependencies

Run `scripts/foundation maintenance check-session` to check the installed
Niri binary and available login, shell and lock binaries. On x86-64 the
system loader lists dependencies without starting a desktop. The check uses
fixed system paths and a clean environment. A successful check does not
exercise GPU initialization, PAM, plugins or user configuration.

DF checks these links after repository upgrades before cleanup and again
after orphan removal. The external Pacman hook also checks them. On failure,
stay logged in, repair the reported dependency and repeat the check. Review
maintenance history before using `maintenance resume`, which validates again.

## Installation and ownership

The normal package-enabled installer provisions maintenance. Installation enables
`desktop-foundation-maintenance.timer` for the next boot. It does not start an
upgrade during setup. The timer first runs after 10 seconds, then retries every
15 minutes. During the first 60 seconds of a run, unavailable routes or failed
repository checks are retried every five seconds without delaying desktop startup.
Each repository check retains its separate 180-second timeout; the retry window
limits when another check can start, not the total duration of a slow check.
Package, recovery and policy failures do not receive these short retries.
A successful check is not repeated in the same boot. A no-update check still
finishes enabled cleanup and service restarts. A successful no-op leaves the
latest transaction in History instead of inserting an empty entry.

The copied executable is `/usr/local/libexec/desktop-foundation-maintenance`.
Its service, policy and state are root-owned; the service never runs code from a
user-writable checkout. `df-update` publishes the validated helper alongside the
other build outputs and reconciles its protected copy when it changes. Existing
CachyOS installations that used the package-enabled installer also get first-time
setup through `df-update`. A saved `--no-packages` choice skips first-time setup.
Setup or refresh may prompt for administrator authentication in the update terminal.
If maintenance tools are missing, their package transaction uses a full pacman
upgrade. The maintenance timer begins work at boot. An explicit maintenance
restore prevents future automatic setup until an administrator installs it again.

`/etc/desktop-foundation/maintenance.toml` is the authoritative policy. It survives
reinstallation, source updates and uninstall. User-facing QML cannot authorize
package operations. `/var/lib/desktop-foundation-maintenance/report.json` is the
public, read-only status and history report. The updater carries existing report
history forward from the private directory. Private installation records, guards
and recovery files remain inaccessible to ordinary users.

DF retires its recorded Arch Update timer after system maintenance is configured.
It preserves the original user timer state for uninstall and keeps the original
tray-file deployment backup. Existing
Cachy Update packages are not forcibly removed. Uninstall disables maintenance,
waits for active package work to finish and removes only unchanged DF-owned assets.
Policy, history and recovery data remain available.

## Default policy

Automatic repository upgrades, orphan cleanup, package-cache cleanup, recovery
requirements and game deferral are enabled. Two installed-package archive versions
and the latest two recovery bundles are retained; the last successful bundle is kept as well if
it falls outside that range. History retains 50 transactions. Success is silent;
failures and reboot recommendations notify through the existing desktop shell.
The shell does not have to be running for maintenance itself to work.

Cache cleanup uses `paccache` from `pacman-contrib`. It retains the configured
number of archive versions for installed packages and removes archives of
uninstalled packages. Dedicated DF signed-recovery archives are stored separately
and are not package-cache candidates. Removed bytes are counted from actual cache
files, not estimated from command output.

Service discovery uses the separate `checkservices` utility from
`archlinux-contrib`. DF does not copy its GPL implementation. Discovery cannot
restart anything, launch pacdiff or re-execute PID 1. DF validates its results,
then restarts only active system services and verifies they return active in the
same system cgroup. Display managers, login sessions, the system bus, logind,
auditd and DF's own services are excluded. User applications and user services
are never restarted. Each service result is recorded; any failure requires
attention instead of reporting success. Set `restart_services = false` to disable
these restarts.

After an interrupted cleanup, an administrator can run
`sudo /usr/local/libexec/desktop-foundation-maintenance finish`. This performs the
same validated cleanup and service-restart stage without checking or installing
repository upgrades. It preserves safety pauses and requires verified recovery
before removing eligible orphan packages. It does not acknowledge failed or
interrupted package transactions; review those before using `maintenance resume`.

The report's reboot recommendation describes the current boot. Kernel and other
boot-critical upgrades retain that recommendation until reboot; historical
transaction flags remain available without triggering stale notifications.

Use `sudoedit /etc/desktop-foundation/maintenance.toml` to change policy. Examples:

```toml
enabled = true
run_on_boot = true
boot_delay_seconds = 10
retry_network = true
repository_upgrades = true
remove_orphans = true
clean_cache = true
restart_services = true
cached_versions = 2
require_recovery = true
defer_gaming = true
history_limit = 50
recovery_limit = 2
notify_failures = true
notify_reboot = true
# pause_reason = "Review the current distribution announcement"
```

`protected_packages` extends the packages excluded from orphan cleanup.
`high_priority_processes` identifies processes that defer new maintenance work.
The default list covers CS2, gamescope and Wine preloaders. Detection is based on
process names, including Linux's truncated process names; it does not identify
every game. Starting a game never interrupts an already active package operation.
Changes to the timer's boot delay require rerunning maintenance installation.

## Transaction safety and recovery

Update discovery uses `checkupdates` and its isolated database. Network failure
and package contention are deferred rather than reported as an up-to-date system.
The host sync database is not refreshed separately before a deferred upgrade.
Effective repository policies must require trusted package signatures, including
repositories that inherit their global policy. Conflicts and failed validation
pause automation for administrator review. DF does not execute news articles or
attempt to infer arbitrary manual distribution migration instructions. Set
`pause_reason` before such work when an announcement requires intervention.

By default, upgrades require one root Snapper configuration on Btrfs, a read-only
root snapshot and a verified archive of boot/ESP files. The archive is compared
with the live files and hashed. A pre-transaction guard checks that the installed
package state still matches recovery preparation while Pacman holds its own lock.
The same guard rechecks orphan eligibility before removal. DF never deletes
Pacman's database lock or bypasses its dependency solver.

Boot-archive verification is not a successful boot/recovery test. History keeps
`boot_tested=false`; physical recovery remains unverified until separately tested.
Root snapshots alone do not restore a separate EFI partition. Recovery bundles
include the snapshot reference, boot archive, covered mounts and archive digest
under `/var/lib/desktop-foundation/maintenance/recovery/`. Restore boot files only
as part of a deliberate recovery operation matched to the root snapshot. DF does
not automatically roll back an active system or change firmware boot order.

The service defers normal termination until owned package work and hooks finish.
It has no package-operation timeout and never stops a transaction when the shell
closes. Forced power loss cannot be made transactional; an unfinished operation
pauses the next run. If Pacman failed to prepare the transaction and no packages
changed, the next scheduled check retries automatically. After repairing and
reviewing a failure that prevents retries, resume with:

```sh
sudo /usr/local/libexec/desktop-foundation-maintenance resume
```

Resume validates the package database and records acknowledgement of unfinished
external transactions; it does not discard their package history. The next timer
attempt can then proceed. It does not remove a stale Pacman lock automatically.

Only genuine `pacman -Qdtq` orphans are considered. Optional dependencies, foreign
packages, protected packages and boot-critical package families are retained.
Removal is nonrecursive. Cache cleanup uses `paccache -rk2` by default, after a
successful upgrade and validation. Reported removed bytes are logical archive
sizes, not a promise of physical free-space gain on compressed/snapshotted storage.

## Control Center

System Maintenance replaces Cachy Update. A successful run shows “System optimized”
and the time since the last successful DF run. Later Pacman transactions do
not reset that timestamp. Select the status row to toggle history. Review,
Resolve and Inspect open the details. Restart opens the power menu for confirmation.
The history view shows only
the latest transaction, replacing the previous update. It expands timestamps,
duration, package versions, orphan removals, cache archive sizes, recovery evidence,
failures and reboot recommendations inline. The protected backend retains its
internal transaction ledger for interruption detection and recovery checks. The shell
watches the report while the panel is closed. Opening the panel starts no package
queries or maintenance commands; collapsed history creates no transaction rows.

A finite Pacman hook records external transactions. Completion means the ALPM
package transaction completed; it does not certify every external post-transaction
hook or boot outcome. Incomplete log transactions are distinguished and block
unattended upgrades until acknowledged. Only a bounded recent Pacman log tail can
be imported, so logs rotated before installation are not reconstructed.

## Verification boundaries

Unit fixtures exercise the orchestration and parser failure paths without
modifying host packages. Offscreen QML fixtures exercise the production status,
history and keyboard controls. Real package upgrades, power loss and boot rollback
are separate acceptance operations and are not performed by those tests.
