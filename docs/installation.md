# Installation

Desktop Foundation supports CachyOS with Niri. Start with a normal
login user, sudo, network access, working graphics, Git and Python. For a new
installation, clone into `~/desktop-foundation` and run the installer as that
user. Existing deployments use their recorded checkout as the source for
updates and recovery. Installer
orchestration is native Rust; Python remains necessary for the not-yet-migrated
privileged helpers.

Malformed arguments and `--help` are handled before bootstrapping or building.
Do not run the installer with sudo: a mutable root invocation is rejected before
bootstrap/build, and the normal-user workflow requests authentication for its
privileged steps. The installer runs its selected doctor checks before reporting
success; no separate validation command is needed to finish installation.

## CachyOS host defaults

For new systems, **Encrypt system** in the CachyOS installer is the recommended
choice for a LUKS2 root. DF works with encrypted and unencrypted installations
and preserves existing disk layouts.

All layers apply CachyOS settings, Ananicy Cpp, systemd-oomd, Bpftune, Bluetooth,
Cachy Update's timer and the CachyOS gaming packages by default. A timer refreshes
the mirror lists after the initial ranking. VRAM tools use the kernel's `dmem`
controller and protect the focused Niri application starting at the next login.
CachyOS provides `game-performance %command%` as a Steam launch option that
temporarily selects the performance power profile for a game. Existing game
launch options are preserved.

Profile-sync-daemon remains available. New installations leave its startup
disabled because it mounts and copies browser profiles at login. To opt in, run
`systemctl --user enable psd.service` and sign out before starting it in a new
session. Existing PSD enablement, settings and browser profiles are preserved.

The host profile applies [Quad9 over QUIC via Blocky](dns.md) to the
discovered NetworkManager default connection when systemd-resolved is in use.
It enables UFW with the package defaults on an unconfigured host (deny incoming
and forwarded traffic, allow outgoing), preserving existing UFW rules and other
configured firewalls. Remote installs defer these network changes. The installer
removes persistent Docker, containerd and Ollama startup links while running
jobs continue. Foundation's [local AI launcher](local-ai.md) starts what it needs
on demand.

`--no-host-defaults` saves the choice to skip this host profile on future installs.
`--host-defaults` reselects it. These choices do not undo settings already applied.
Desktop-only updates do not reapply the host profile.

## Minimal installation on CachyOS

On a fresh machine using the default hardware profile, managed Niri and DF login,
install the selected repository dependencies before compiling the desktop:

```sh
./scripts/bootstrap --greeter --niri-build --cachyos-host
./scripts/install --core
```

This first command resolves core, greeter, Niri, CachyOS and the Quickshell
and oo7 repair build tools together. Check the [core manifest](../packages/core.toml)
and [bootstrap](../scripts/bootstrap) for the exact dependencies. The regular
installer also provisions the authentication wallpaper build tools before
compiling the backend. On a machine with an existing display manager, let the
installer detect it or skip the greeter group. Keep packages enabled for local
builds of patched Niri and version-specific repairs.

## Automated Standard installation

Run `./scripts/install --standard` as the login user and authenticate with sudo.
The installer keeps that interactive sudo ticket alive only while it runs.
Standard batches core, GNOME utilities, signed stable Brave Origin, ChatGPT,
Vesktop, [Steam with Proton-CachyOS](steam.md), paru, recording, firmware and patched-Niri build dependencies into one
`pacman -Syu --needed --noconfirm --ask=4` transaction when packages are missing.
Exact equivalents from enabled CachyOS repositories are preferred in their
configured order (preserving the configured ISA level); Foundation does not enable unsupported ISA repositories or change
repository priority. The solver chooses providers, accepts replacements and
removes declared conflicts atomically, retaining signature/dependency checks.
There is no broad file overwrite or dependency bypass.

A fresh checkout may first need a small compiler bootstrap transaction. Building
patched Niri requires a later local-package transaction. All profiles preserve the existing kernel selection.
Niri dependency installation, rollback, restoration and the paru source-build
fallback also run without package confirmation prompts. Sudo authentication
remains required; no passwordless administrator access is installed.

Niri recovery first uses a readable exact signed stock package. Pacman locations
may point to an already cached `file://` archive or a configured HTTP(S) mirror.
DF uses the detached signature embedded in pacman's repository metadata (`%g`)
when available, otherwise the repository's `.sig` endpoint. Both paths require
verification with pacman's trusted keyring and the exact installed package
identity before replacing Niri. An unreadable cache automatically falls back to
a mirror using private download state; system cache permissions stay unchanged.

After updating the failed checkout to the fixed source, repeat
`./scripts/install --standard`. Existing packages and Cargo build outputs are
reused. Completed patched-Niri archives are reused only when makepkg's
`.BUILDINFO` matches the current PKGBUILD, its patch checksum matches, and the
package identity matches the recipe. Candidate validation and signed rollback
verification still run before installation; deployment and subsequent setup
then continue automatically.
Unavailable historical stock packages or invalid signatures stop safely; cache
permissions are never relaxed. The active compositor keeps running.

A normal installation checks ownership and managed links first, bootstraps only missing compiler/build dependencies (without starting desktop services), and builds the release
backend automatically. Bootstrap reuses the pinned Rust toolchain when both
`rustc` and Cargo work, avoiding an unnecessary toolchain-server check on reruns.
If either tool is missing or fails its version check, bootstrap installs the pinned
toolchain. `scripts/bootstrap --dev`
adds development components to the pinned version without changing your global
Rust default. A normal rerun rebuilds the selected checkout before
starting its installer, so an older executable cannot omit newly added components.
Inspection uses an existing executable only after its source digest matches this checkout. A stale executable is rejected without rebuilding or changing the desktop. It verifies any existing deployment owner before running
package setup. Inspection (`--dry-run`, `--plan`, `--check`) never installs packages
or builds the backend; run `scripts/bootstrap --build-only` and `scripts/build-backend` first if
you want to use those inspection options on a completely fresh checkout.

```sh
scripts/install-core --dry-run
scripts/install-core
```

The default installation provides the Niri desktop, Quickshell and terminal
configuration. It builds both Rust backends and the pinned patched Niri package, retains a signed
stock-compositor recovery package, deploys configuration and enables
Bluetooth and AppArmor. Existing application associations are left alone. When no display-manager service is configured, the installer provides greetd
with tuigreet and a plain background. An existing configured manager (including
SDDM, GDM, LightDM or greetd) is preserved automatically. An explicit
`--greeter` cannot replace another manager and is rejected before native package
or deployment actions. `--no-greeter` always preserves the login setup. The keyring
uses oo7 and unlocks separately from greetd. Choose Niri at login. If the
Foundation session is inactive during installation, it loads the installed theme
at the next graphical login. `scripts/doctor` remains available for later
troubleshooting. See [keyring setup](keyring.md).

Standard adds paru, stable Brave Origin from the CachyOS pacman repository, ChatGPT, Vesktop, Steam, Nautilus, Papers, Loupe, GNOME Text Editor, GPU Screen Recorder/FFmpeg and firmware. Browser MIME defaults migrate only from unset/Nightly entries; unrelated defaults are preserved:

```sh
scripts/install --standard --dry-run
scripts/install --standard
```

Add supported extras explicitly, for example:

```sh
scripts/install --minimal --extra steam --extra spicetify
scripts/install --minimal --extra geode
```

Geode also selects Steam and may remain pending until Geometry Dash has been
installed and launched once. The currently selectable extras are `steam`,
`spicetify`, `geode`, `recording` and `brave-nightly`; Odysseus continues to use its existing manual setup.
Minimal leaves recording, the firmware bundle, GNOME utilities and browser provisioning optional. Standard and Personal include recording and firmware; Personal retains its legacy application/add-on choices.

Successful installations save their selected layer, extras, hardware profile
and greeter choice in `$XDG_STATE_HOME/desktop-foundation/installation.toml`.
Running `scripts/install` again reuses them; an explicit layer replaces the
saved layer and extras. `--no-packages` and `--dry-run` are one-time options.

The legacy Personal installer (`--everything` is also an alias) remains available:

```sh
scripts/install-all --dry-run
scripts/install-all
```

`scripts/install` defaults to Minimal on a new installation and reuses the last
saved selection afterward; `scripts/install-all` selects the legacy personal
profile and includes GPU Screen Recorder and FFmpeg. The recorder, `ffmpeg` and
`ffprobe` are checked when the feature is selected, including check/deploy-only
modes. A missing tool stops the install before configuration deployment, rather
than surfacing after a replay has been captured. See [personal applications](personal-apps.md) for package sources and setup.

| Option | Purpose |
| --- | --- |
| `--dry-run` or `--plan` | Show packages, application roles, deployment paths and ownership conflicts |
| `--check` | Inspect the selected installation layer |
| `--cleanup-apps` | Preview dependencies and ask pacman to remove Alacritty, Meld and Lutris on this run |
| `--no-packages` | No package operations; still builds/deploys and may configure selected services, security and login |
| `--no-host-defaults` | Persistently skip the CachyOS host profile |
| `--stock-niri` | Save a stock-compositor preference; restore a managed patched installation to its signed original |
| `--patched-niri` | Build/install patched Niri (default for every profile) |
| `--no-greeter` | Always preserve the login setup; automatic detection already preserves configured managers |
| `--hardware-profile NAME` or `--profile NAME` | Select a directory under `profiles/`; default is `default` |
| `--greeter` | Explicitly configure greetd; another configured manager is never replaced |
| `--clean-boot` | Apply the GRUB/mkinitcpio cleanup and boot optimization helpers |

On a conventional kernel, if AppArmor needs activation, its kernel/bootloader prerequisites are checked
before native installation authentication, component builds or deployment. The
initial CLI bootstrap/build may already have run. Existing activation is preserved;
unsupported boot setups stop early rather than failing after desktop deployment.
See [AppArmor](APPARMOR.md) for the read-only check and native bootloader guidance.

The installed Niri must accept the generated KDL, including its blur and
background effects. The installer checks that configuration before deployment.
Greeter setup checks tuigreet's None background before writing login files. Existing display-manager configuration is detected through systemd's
`display-manager.service` alias and active/enabled SDDM, GDM, LightDM, LXDM and greetd units. Broken aliases and custom unit files are preserved
rather than treated as permission to replace login. Existing PAM settings remain
untouched when its manager is preserved; keyring auto-unlock then depends on that
manager's existing PAM integration.

The default profile uses automatic outputs and Finnish input. Shared input lives
in `config/input.toml`; Niri output overrides belong in `profiles/NAME/niri.kdl`.
The `dual-display-example` profile shows an explicit output layout.

The default `niri-foundation` package uses Niri-spicy. At the next normal login,
Foundation enables Ctrl+wheel overview zoom after verifying the patched Niri IPC
peer. See [Niri package integration and recovery](../patches/niri/README.md).

## Applications and launcher visibility

The CachyOS host profile selects gaming packages individually. Existing apps
remain installed by default. To remove Alacritty, Meld and Lutris on the current
machine, inspect `scripts/install --cleanup-apps --dry-run` and then run
`scripts/install --cleanup-apps`. Review pacman's removal list before confirming.
DF checks dependencies first. If Lutris requires removing the
`cachyos-gaming-applications` bundle, DF keeps the other installed gaming
packages explicit. Cleanup applies once and cannot be combined with
`--no-packages`. Super+T and Super+Return use Kitty by default.

DF creates per-user overrides under `$XDG_DATA_HOME/applications` (normally
`~/.local/share/applications`). The 13 desktop IDs in `deploy_units.rs` use
`NoDisplay=true`. Vendor commands, actions and file associations remain available.
CachyOS Hello and Bluetooth Manager stay visible. Deployment refreshes overrides
from packaged entries and journals the originals for restore. A raw listing of
/usr/share/applications still includes the vendor entries. Check the effective
desktop IDs in the launcher.

## Reinstall and update

Use `df-update` for Desktop Foundation updates. DF rebuilds its managed Niri
package when the pinned recipe changes and requests authentication for package
changes. It preserves the running compositor, hardware profile and current
wallpaper, palette and user preferences. `df-update --dry-run` checks the local
prerequisites without fetching or deploying. See [updating](updating.md).

Keep the checkout and `$XDG_STATE_HOME/desktop-foundation` state directory. Inspect
the chosen revision and run the same installer's dry-run before reinstalling.
Missing packages are installed with a full pacman upgrade. AUR recipes are built
as the login user and presented for review.

Kitty, Fish and Fastfetch configuration directories are managed as complete units.
Their originals and other replaced paths are saved in the deployment journal.
MIME defaults have a separate journal for the designated application-role keys.
Rerunning preserves the original backups. An externally replaced managed path or
owned MIME key must be resolved before installation can continue.

After a reported error, inspect the named path or helper journal, resolve the
cause and rerun. Keep the journals and backups available for recovery. Package
installation and the later configuration steps have separate recovery paths.

## Boot and login integration

AppArmor requires kernel activation as well as profile loading. If activation is
needed, the installer configures the supported Limine or GRUB setup. See
[AppArmor](APPARMOR.md) for boot prerequisites and post-reboot validation.

`--clean-boot` requires an existing GRUB setup with drop-in support, mkinitcpio
presets and the CachyOS main-kernel menu policy required by `boot-optimize`.
Mount the installed boot filesystem first. A dracut installation needs its own
native boot configuration. See [boot setup and optimization](boot-optimization.md)
for changes, prerequisites and restore order.

Greetd and PAM configuration are backed up under
`/var/lib/desktop-foundation/system`. Login changes take effect at the next boot.
The clean-boot path also separates boot output on tty8 from the greeter on tty1;
see [console routing](greeter-console.md).

## Restore

```sh
scripts/uninstall
scripts/uninstall --greeter
```

The first command restores managed user configuration and preferences. The second
also restores greetd/PAM files. Packages remain installed. Spotify's optional
links, configuration and tool backup use `scripts/spotify-setup restore`.
Privileged boot helpers have separate restore commands. Follow
[recovery](recovery.md) when restoring an interrupted deployment or boot setup.

## Browser channels and migration

Standard installs `brave-origin-bin` through pacman without AUR fallback. Paru is
still included for general use. Add `--extra brave-nightly` for parallel Nightly;
this does not change Standard's selected browser. Legacy Personal keeps its
existing Nightly browser choice.

The shared policy sets only `BrowserThemeColor`; both channels use Brave's
`/etc/brave/policies/managed` directory. The existing allowlisted preference seed
applies once to fresh profiles; existing unowned profiles and later interactive
changes are preserved. Open browsers defer setup rather than being restarted.

`brave-config migrate` copies a closed, compatible Nightly root to a previously
absent Stable root, verifies file contents and publishes without replacing a
concurrently created destination. It never merges or removes profiles, exports
keys, resets data, or overrides downgrade protection. Existing Stable roots are
preserved. Newer Nightly roots remain pending until Stable is compatible; DF's
browser shortcut retains Nightly for that launch instead of opening an empty
Stable profile. Direct package desktop entries are upstream launchers; avoid
opening a new Stable profile yourself if you intend to migrate the old root.

For an existing Brave Origin profile on Minimal, close Brave completely and run
`./scripts/brave-config apply --channel stable` to apply the [bundled preferences](../browser/brave/preferences.json).
Review the 30-day history limit before applying. DF records the original managed values
for `./scripts/brave-config restore --channel stable`. Extensions and the
[wallpaper theme](../browser/brave/README.md#extensions-and-theme) have separate setup steps.

Use `--channel nightly` for Nightly preferences. Custom source roots can be supplied to `migrate` with
`--user-data-dir`; ambiguous/custom profiles are never merged automatically.
Copied encrypted storage remains dependent on the original account/keyring.
A byte-verified copy is not proof of browser sign-in/password compatibility.

## Completion

Fresh installations use Coastal Cliffs Storm (1440p, 140 fps) in fill mode.
DF copies the MKV into the configured wallpaper folder, normally
`~/Pictures/wallpapers`. Existing selections survive reinstalls.
Core installs mpvpaper for video playback.
If the player is missing, DF displays a still frame. Replay starts at login
only when explicitly enabled in recording settings and GPU Screen Recorder is
installed. See [optional login behavior](startup.md#optional-login-behavior).
NetworkManager/Bluetooth are enabled and started after validation;
active networkd/ConnMan configurations are preserved instead of replaced.

See [audit resolutions](installer-audit-resolution.md) and
[recovery](recovery.md).

### Plymouth and encrypted boot

Package-enabled installations (Minimal, Standard and Everything/Personal) remove
Plymouth and the two CachyOS Plymouth themes through `scripts/plymouth-setup`.
This is independent of `--clean-boot` and does not change the kernel LSM policy,
root/encryption identifiers, firmware boot order or the selected display manager.
Focused preserves the existing Plymouth and initramfs setup by default.
`--no-packages`, dry-run and inspection do not remove packages.

The helper keeps the original mkinitcpio configuration and installs a final hook
filter: `sd-encrypt` remains intact, and legacy `plymouth-encrypt` is replaced with
`encrypt`. Both Limine-managed images and older preset images are rebuilt and
inspected before package removal. Encrypted systemd images must contain the
console password agent. Boot files and exact cached package archives are retained
under `/var/lib/desktop-foundation/plymouth/`; rerunning the install resumes an
interrupted rebuild without replacing those originals. Unavailable exact package
archives stop cleanup rather than discard package recovery.

Custom
UKI-only/signing setups require explicit review and are not silently rewritten.
A fresh encrypted boot still requires physical verification; image inspection is
not evidence that the passphrase prompt and subsequent login worked on hardware.

### Authentication and session locking

Package-enabled profiles install `swaylock` (recovery) and `swayidle` (event-driven
lock/optional idle notifications), native authentication assets and user lock units.
Super+L locks; Super+Right retains focus-right navigation. Idle locking defaults off;
confirmed locking before suspend is mandatory. DF-owned greetd can authorize one
initial Niri session after a verified supported LUKS2 root unlock, without saving
or reusing the passphrase. Existing display managers remain conventional.
See [authentication and recovery](authentication.md) for the trust policy, keyring
behavior, configuration and hardware acceptance limits.

## Focused

`scripts/install --focused --dry-run` previews the Focused profile.
`scripts/install --focused` installs the standard app bundle and extra wallpaper
image support, with the CachyOS host defaults and gaming support libraries.
Steam and the recording bundle are excluded by default.

The Focused settings keep the clock hidden at login, limit Control Center to
wallpapers, and omit recording, Transparency Mode, local AI and btop shortcuts.
Bluetooth remains available through its popup. Focused disables screen corner
masks and uses square app windows. The overview keeps its standard rounding,
and animations and opacity use the standard defaults. User overrides still
apply.

To use the settings without the install profile, copy
`config/presets/focused.toml` to
`~/.config/desktop-foundation/desktop.d/focused.toml` and
`config/presets/focused-window-appearance.toml` to
`~/.config/desktop-foundation/window-appearance.d/focused.toml`, then reload
Foundation.

Installation, `df-update`, and Niri login select the highest advertised refresh
rate at each active display's current resolution. The change is applied through
Niri IPC. Disabled displays and saved output configuration are preserved.
