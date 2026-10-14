# Installation

The universal installer targets CachyOS and runs as the normal login user. Its
shared Rust engine inspects the machine before generating a plan. The standalone
[one-command bootstrap](bootstrap.md) obtains a complete verified source revision
and builds that engine; it does not assume lucky38's hardware or configuration.

This development installer is local until publication is authorized. The bootstrap
documentation distinguishes its tested local transport from the GitHub command
that becomes available after publication.

## Standard, all and independent modules

From an existing development checkout:

```sh
scripts/universal-install inspect --json
scripts/install --dry-run
scripts/install
```

Standard includes Niri, Quickshell, Kitty, Fish, Fastfetch, Brave Origin Nightly,
paru, ChatGPT Desktop, Vesktop, btop with its sidebar, fonts, Matugen, audio,
Bluetooth, clipboard, screenshots, notifications and session components. It
adopts a supported existing file manager when possible.

Standard does not provision Spotify, Spicetify, Geode, Steam or Ollama.
`scripts/install-core` remains a compatibility name for Standard.
`scripts/install-all` explicitly selects Standard plus supported optional
integrations; missing application prerequisites are reported instead of
installing unrelated applications. Optional add-on activation can remain pending
(for example an unsupported game build or first application login); it does not
undo Standard installation. Explicit independent module checks remain strict.

```sh
scripts/install-all --dry-run
scripts/install-module spotify --dry-run
scripts/install-module geode --dry-run
scripts/install-module odysseus --dry-run
```

Independent modules share the same inspection, dependency and conflict engine;
their existing adapter journals retain application-specific recovery.
[Spotify](../apps/spotify/README.md) retains the pinned user-local client,
Spicetify and Marketplace.
[Geode](../apps/geode/README.md) requires an existing supported Geometry Dash
installation and Proton prefix. Steam remains CachyOS's responsibility.
[Odysseus](local-ai.md) remains independent and does not automatically provision
Ollama. Docker access and security-sensitive service configuration require review.

## Options and approvals

| Option or command | Purpose |
| --- | --- |
| `inspect` | Read hardware, operating system, package and existing installation metadata |
| `plan` or `--dry-run` | Inspect the selected operations and conflicts without applying them |
| `check` or `--check` | Verify installation without applying or deploying |
| `--json` | Emit JSON for inspection, plan, status or dry-run; applying operations keep JSON journals |
| `--mode standard\|all` | Select the Standard or explicit all-integrations mode |
| `--no-packages` | Build and deploy using already installed dependencies |
| `--packages-only` | Provision planned dependencies without desktop deployment |
| `--profile NAME` or `--hardware-profile NAME` | Select a directory under `profiles/` |
| `--no-greeter` | Explicitly preserve the existing display manager |
| `--greeter` | Request the supported greetd integration, subject to conflict approvals |
| `--approve ID` | Approve one named security-sensitive or replacement decision from the plan |
| `--yes` | Accept ordinary automation prompts; it does not grant every conflict approval |

The default preserves an existing display manager, keyring provider and bootloader.
On a machine without a display manager it proposes greetd and asks for explicit
`display-manager` approval; `--no-greeter` keeps a deliberately text-only login.
It never restarts the functioning display manager or converts Limine to GRUB.
A fresh login setup is separately identified in the plan. Preserved credential
providers retain their existing PAM hooks; oo7 hooks are not silently substituted.
Encrypted keyring data and personal application accounts are not reset.

`scripts/bootstrap` now delegates to the shared engine's packages-only operation.
`scripts/paru-bootstrap` delegates to its independent paru operation. They do not
maintain separate package resolution, service or AUR build paths.
The old Python installation module is only a compatibility delegate and
read-only ownership/configuration reader used by doctor.

## Machine detection and safe coexistence

CPU, graphics devices and current drivers, kernel/modules, outputs, filesystems,
bootloader, display managers, package providers, audio/Bluetooth infrastructure,
defaults and previous journals inform the plan. Automatic output detection is
not a reason to overwrite personal output settings or install lucky38's profile.
The default Niri profile uses automatic outputs; the current profile and
`config/input.lua` retain their keyboard/input semantics.

Existing compatible packages are reused. Missing signed-repository dependencies
are deduplicated into a full `pacman -Syu --needed` transaction. AUR builds run as
the login user with explicit recipe review; they never run as root. The installer
does not use blanket overwrite, dependency bypass, forced package removal or a
partial system upgrade as conflict handling.

Niri must validate the generated configuration, including the required native
blur/background effects, before deployment. An unsupported compositor build
stops with a diagnostic instead of reducing visual quality.

## Update, repair, interruption and recovery

Keep the owning checkout and `$XDG_STATE_HOME/desktop-foundation` journals/backups.

```sh
scripts/universal-install update --dry-run
scripts/universal-install update
scripts/universal-install repair --dry-run
scripts/universal-install resume --dry-run
scripts/universal-install rollback --dry-run
scripts/universal-install check
```

The remote bootstrap adopts the deployment owner's checkout. Its verified staged
installer hands source updating to the journaled engine. Clean ancestor updates
can fast-forward; dirty/diverged files or local development commits remain
protected. No automatic reset, stash or branch replacement discards local work.

Installation phases record durable intent and completion. Resume verifies the
recorded operations instead of blindly repeating every mutation. Failure
diagnostics identify the phase and appropriate journal. Configuration recovery
uses per-invocation checkpoints plus the existing ownership mechanisms and refuses to overwrite later external
changes. Packages and user data are retained; an installed package transaction
is not advertised as reversible configuration.

Kitty, Fish and Fastfetch directories, generated Niri configuration and managed
services retain the deployment journal's original backups. Application roles
retain their separate MIME/default ownership journal. Repeating installation
preserves these original recovery paths.

For existing adapter recovery:

```sh
scripts/uninstall
scripts/uninstall --greeter
```

The first restores managed user configuration/preferences. The second also
restores journaled greetd/PAM files. Both retain packages and personal data.
Optional application adapters retain their own restore commands.
Consult [recovery](recovery.md) for interrupted or externally modified ownership.

## Boot and login helpers

The universal installer preserves boot configuration. `--clean-boot` is not an
automatic installation path. Existing explicit helpers for
[AppArmor](APPARMOR.md), [boot optimization](boot-optimization.md) and
[console routing](greeter-console.md) remain separately reviewable, with their
own prerequisites and restore commands.

Greetd/PAM files use the existing privileged system ownership journal under
`/var/lib/desktop-foundation/system`. Approved login changes take effect at the
next physical login or boot; the active desktop is not restarted to force them.
[Keyring setup](keyring.md) documents credential-provider acceptance and recovery.

## Verification limits

Automated fixtures exercise package resolution, transaction failures, recovery,
hardware metadata and transport without installing into the host. Source checks
and generated configuration validation do not certify every physical CachyOS
configuration. A fresh-machine installation and a fresh physical login must be
reported separately from isolated checks and lucky38's read-only acceptance.

The [engine recovery contract](../native/installer/README.md) describes exact
limits. `rolled_back` restores the user configuration/native-binary checkpoint;
package and approved system-service/login changes may remain. Optional application
adapters have separate journals. No general system rollback is claimed.

For development against an existing live owner, use a read-only candidate plan:

```sh
native/installer/target/release/foundation-installer --root /path/to/owning-checkout --source-root /path/to/candidate plan --json
```

Applying a different source requires a pinned source update through the bootstrap,
or selecting the reviewed source in the owning checkout. A candidate must not
masquerade as another checkout's deployment owner.
