# Desktop Foundation

A Niri desktop for Arch and CachyOS with graphite menus, wallpaper-derived colors,
Rust backends and a shared terminal setup.

![Application launcher](docs/screenshots/launcher.png)

## Install

The CachyOS universal installer provides a [verified one-command bootstrap](docs/bootstrap.md)
and one shared Rust installation engine. Run it as your normal login user.
This development installer remains local until publication is authorized; the
bootstrap documentation distinguishes the future public command from local use.

From an existing development checkout:

```sh
./scripts/universal-install inspect --json
./scripts/install --dry-run
./scripts/install
```

Standard includes the desktop, terminal, fonts, audio, Bluetooth, clipboard,
screenshots, Brave Origin Nightly, ChatGPT, Vesktop and btop sidebar. Existing
compatible dependencies, defaults and file managers are adopted where possible.
`./scripts/install-core` is a compatibility name for Standard. Optional integrations
use `./scripts/install-all` or `./scripts/install-module spotify|geode|odysseus`.
Standard does not install Steam, Spotify, Geode or Ollama.

Existing display managers, credential providers and bootloaders are preserved by
default. Security-sensitive replacements require named approval. Use `--no-packages`
when dependencies are already installed. [Installation options](docs/installation.md)
cover profiles, updates, repairs and recovery.

## Desktop

- Application launcher and searchable, pinnable clipboard history for text,
  images and copied files/folders.
- Bluetooth switch, paired-device connections and native Nothing/CMF controls.
- Session menu with suspend, logout, reboot and power off.
- Wallpaper-derived accents across the shell, terminal, notifications and apps.
- A toggleable corner clock and volume readout with instant bar updates.
- A sliding btop sidebar with a Rust lifecycle and wallpaper-derived colors.
- Scrolling columns, automatic single-column centering and manual centering.
- Kitty, Fish and Fastfetch with Google Sans fonts and cached package counts.
- Matrix login screen, AppArmor setup and boot configuration helpers.
- oo7 keyring with password unlocking through greetd.
- Odysseus launcher for an existing local Ollama/Compose installation.

Menus share the same card styling, keyboard navigation and animations. Applications
remain visible behind their dimmed, blurred backgrounds. Volume uses only a 100 ms
fade in/out; the bar and percentage update immediately.

| Shortcut | Action |
| --- | --- |
| Super+Space | Application launcher |
| Super+V | Clipboard history |
| Super+B | Bluetooth |
| Super+X | btop sidebar |
| Super+Shift+Q | Session menu |
| Super+Tab | Overview |
| Super+Shift+C | Corner clock |
| Super+T / Super+Enter | Terminal |
| Super+E / Super+W | Files / browser |
| Super+C | Center column |
| Super+R | Cycle column width |
| PageUp / PageDown | Volume +3% / −3% |
| End | Play/pause |
| Print / Super+Shift+S | Copy screen / selected region |

Menu shortcuts fire once per press. Arrow keys, Tab and the mouse wheel select;
Enter or a click activates. Escape closes. The default keyboard layout is Finnish;
edit `config/input.lua` to change it. [All bindings](docs/input-bindings.md).

## Wallpaper and colors

```sh
./scripts/wallpaper-set /path/to/image
./scripts/wallpaper-set /path/to/image --mode fit
./scripts/theme-rollback
```

Matugen supplies the accents while surfaces stay graphite. Theme changes are
cached and saved as complete runtime revisions. [Theme controls](theme/README.md)
include Brave and Spotify setup and reload commands.

## Tools

```sh
./scripts/doctor
./scripts/universal-install check
./scripts/shell-reload
./scripts/uninstall
```

See [recovery](docs/recovery.md), [application defaults](docs/application-roles.md),
[Bluetooth controls](docs/nothing-controls.md), [screenshots](docs/screenshots/README.md)
and [v0.20 release notes](docs/releases/0.20.md).

[Development](CONTRIBUTING.md) · [Architecture](docs/architecture.md) ·
[Rust commands](docs/backend.md) · [Fonts](fonts/README.md)
