# Foundation installer

`foundation-installer` is an unprivileged, one-shot Rust installation engine.
It adds no resident daemon. Its dependencies are serde/JSON, SHA-256 and libc;
it can build before the graphical backend's SQLite/Wayland/system dependencies.

The supported entry points, source transport and publication limits are in
[bootstrap](../../docs/bootstrap.md) and [installation](../../docs/installation.md).

## Ownership boundaries

- `inspect.rs` probes hardware, services, package providers, default applications,
  credential providers, outputs and previous deployment ownership. Probes run
  through an injected runner. Niri reports current modes and scaling; a DRM
  fallback reports capabilities without inventing another compositor's layout.
- `plan.rs` derives typed phases and prerequisites. It reuses compatible packages
  and file managers, reports unavailable modules, and does not install GPU/kernel
  replacements, Steam, container workloads or bootloader changes.
- `engine.rs` executes the reviewed plan, records intent before each phase,
  checkpoints configuration/native binaries and handles source ancestry/recovery.
- `journal.rs` owns bounded, private, no-follow JSON publication and locking.
- `snapshot.rs` preserves bytes, modes, extended attributes/ACLs, timestamps and
  symlink targets. It uses SHA-256 receipts, fsync and target-filesystem staging
  so rollback can resume after retirement or publication, including across mounts.
- `runner.rs` bounds captured probes and kills their process groups on timeout.
  Interactive package/build operations inherit the terminal and are not killed
  by a short probe timeout. Arguments are passed directly without shell evaluation.

Existing rendering/deployment, preferences, MIME, root login and optional-app
adapters remain narrow integration boundaries. They retain their original
journals. The old Python orchestrator no longer provisions packages or services.

## Recovery contract

User configuration and release binaries are checkpointed per invocation. A failed
upgrade can restore the immediately previous installed configuration and ignored
native binaries, rather than invoking the old uninstaller's pre-Foundation restore.
Current/previous immutable theme revisions are preserved in the checkpoint.

Only known publication phases can claim changed paths. Downloads/builds cannot
absorb unrelated user edits into their receipts. A later or ambiguous change
stops automatic recovery. A process killed during a publisher before its final
receipt may need manual review; this is safer than guessing which edits to undo.

Source updating accepts a clean fast-forward or retains a checkout already ahead
of the pinned revision. Dirty/diverged work is preserved and blocks an automatic
fast-forward. Recovery creates a new branch at the saved commit; it never resets
an advanced branch or deletes commits. Independent modules/packages-only modes
cannot update the owning desktop's Git source as a side effect.

Package transactions and approved system-service/login changes are retained and
reported separately. `rolled_back` means the engine's configuration checkpoint
was restored; it does **not** mean pacman, AUR, greetd or application add-on changes
were reversed. Those adapters keep their separate recovery journals. The engine
does not remove packages, encrypted keyrings, browser profiles or game/account data.

Checkpoint content is bounded to 128 MiB and 20,000 nodes per capture; private
JSON journals are bounded to 16 MiB. Recovery targets must be normalized real
paths under the login user's home. Symlink leaves are preserved; symlink parents
and special files are refused. Unusual external XDG layouts need reviewed support.
The checks protect ownership and observed filesystem state, not a malicious
process racing with the same Unix user identity.

All transaction journals, snapshots, source recovery branches, retired files and
original deployment backups are retained. They are not automatically pruned.
Deployment uses transaction-specific backup names so an earlier failed attempt's
retained backups cannot block a new installation or be overwritten. Review and
archive completed recovery generations before manually reclaiming their storage.

## Validation

Run `cargo test --locked --manifest-path native/installer/Cargo.toml` and the
repository's `scripts/check` / `scripts/test`. Fixtures exercise actual local Git
ancestry/fast-forwards/recovery, cross-filesystem publication, process timeouts,
read-only modes, interrupted journals and simulated package/build failures.
System packages, display managers, Bluetooth hardware and container workloads
are never changed by these fixtures. They do not certify a fresh physical install.
