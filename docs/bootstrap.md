# One-command bootstrap

The standalone transport is `scripts/install-desktop`. It obtains the checkout
and builds the small Rust installation engine; the shared engine handles desktop
inspection, planning, packages, configuration, recovery and verification.

## Publication status

This installer is being developed locally and has not been pushed. The GitHub
command below is the publication command, not a claim that GitHub already serves
these files. It will stop safely until a published revision contains this exact
bootstrap and the universal installer. No release or push is implied by running
the local regression suite.

After publication, run this single command as your normal CachyOS login user:

```sh
bash -c 'set -euo pipefail; f=$(mktemp); trap '\''rm -f -- "$f"'\'' EXIT; curl --fail --show-error --location --proto =https --proto-redir =https --tlsv1.2 --output "$f" https://raw.githubusercontent.com/ppqalt/desktop-foundation/main/scripts/install-desktop; printf "096f0f667caf38b0208b06d22387ac778a4c3ea9fade025de0a75fef73be670d  %s\n" "$f" | sha256sum --check --status; bash "$f"'
```

The command finishes the download, checks the documented SHA-256, and only then
executes the script. A changed bootstrap requires its updated published command;
do not remove the checksum check to bypass a mismatch. HTTPS certificate checking
remains enabled. No downloaded stream is executed while it is arriving.

The bootstrap resolves `main` once to a full commit ID, fetches that exact commit
over HTTPS, checks its Git object identity and connectivity, and only executes
the complete checkout. This establishes the selected Git revision and transport
integrity; it is not a claim that commits have a separately verified author
signature. Use `--revision FULL_COMMIT` to select a reviewed revision.

## Local use before publication

From the development checkout, inspect without changing the desktop:

```sh
scripts/universal-install inspect --json
scripts/universal-install plan --json
scripts/install --dry-run
```

These commands may build the installer under `native/installer/target`; they do
not authorize package provisioning, deployment or service changes. If the Rust
compiler is missing, they explain the prerequisite and stop. The bootstrap's
`--dry-run` similarly refuses to install missing signed build prerequisites.

The engine requires Rust toolchain 1.98.1. A fresh bootstrap obtains missing Git,
Rustup, GCC, Python and curl from the existing signed repositories using a full
`pacman -Syu --needed` transaction. It installs the minimal user Rust toolchain
without changing the user's default toolchain. No AUR build runs as root. Python
remains required for the existing ownership-preserving deployment adapters.

## Existing installations and local work

The default checkout is `~/Projects/desktop-foundation`. If a deployment journal
already records a checkout owner, that owner wins, including over `--checkout`.
The journal and checkout must belong to the login user. A file, symlink,
unrelated Git origin or malformed journal produces a diagnostic instead of an
overwrite.

For existing owners the bootstrap builds a verified staged installer, then
passes the original checkout and exact target revision to the engine. The engine
owns any journaled source update. The bootstrap never switches an existing
branch, resets files, stashes changes, removes local commits or replaces an
existing checkout. Dirty or diverged source is resolved through the engine's
conflict plan, not a destructive Git shortcut.

`--use-existing` explicitly selects the owner's current source instead of
requesting a remote source update. It can include local development changes.
For a fully local operation use `scripts/universal-install` directly; the remote
bootstrap normally performs remote revision inspection.

Example transport options after publication:

```sh
scripts/install-desktop --revision FULL_COMMIT --dry-run
scripts/install-desktop --checkout "$HOME/Projects/desktop-foundation" -- --mode all
scripts/install-desktop --use-existing --dry-run
```

`--root`, `--source-root` and `--update-ref` are internal ownership options and
cannot be forwarded through the remote bootstrap. Use `--checkout` for a fresh
installation, or the journaled owner's checkout for updates.

## Shared entry points

| Entry point | Shared-engine operation |
| --- | --- |
| `scripts/install` | Standard installation by default |
| `scripts/install-core` | Compatibility name for Standard |
| `scripts/install-all` | Standard plus supported optional integrations |
| `scripts/install-module spotify` | Independent Spotify/Spicetify integration |
| `scripts/install-module geode` | Independent Geode integration |
| `scripts/install-module odysseus` | Independent Odysseus integration |
| `scripts/universal-install update` | Update using the current checkout |
| `scripts/universal-install repair` | Repair using the current checkout |
| `scripts/universal-install resume` | Resume an interrupted journal |
| `scripts/universal-install rollback` | Recover recorded reversible operations |
| `scripts/universal-install check` | Verify the selected installation |

Standard includes the requested desktop, ChatGPT and Vesktop. Steam, Spotify,
Geode and Ollama are not Standard defaults. Steam remains CachyOS's responsibility;
Odysseus does not implicitly provision Ollama. Optional integrations retain their
existing separate ownership and backup mechanisms.

## Transport failures and recovery

Failed resolution or download cannot execute partial source. Private staging
directories are removed on failure. Publication uses a non-clobbering rename;
an occupied destination is preserved. For updates, the staged source stays
available until engine execution ends, then only that private staging directory
is removed.

A private `bootstrap-*.log` receipt records prerequisite/toolchain intent before
those operations. Their package additions remain installed if a later download
or build fails.

Package transactions, source updates, desktop deployment and optional adapters
have different recovery guarantees. Consult the installation journal and
[recovery documentation](recovery.md); installed packages and personal data are
not removed merely to undo configuration.

`tests/test_installer_bootstrap.py` uses isolated local Git fixtures and fake
engine commands to cover pinned source, tag peeling, failed downloads, journals,
local branches/commits, wrong origins, occupied destinations, root refusal,
argument routing and dry-run prerequisites. The explicitly gated fixture
transport is not used by the documented command. These tests do not claim a
fresh real CachyOS installation or live desktop activation.
