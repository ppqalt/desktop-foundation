# Desktop Foundation

A barless, Rust-based desktop for CachyOS built around Niri.

## Install

```sh
git clone https://github.com/ppqalt/desktop-foundation.git "$HOME/desktop-foundation"
cd "$HOME/desktop-foundation"
./scripts/install --standard
```

Choose one profile by replacing `--standard` in the command above.

| Profile | Flag | Includes |
| --- | --- | --- |
| Minimal | `--minimal` or `--core` | Core desktop and terminal |
| Focused | `--focused` | Desktop apps and a simplified interface, without Steam or recording by default |
| Standard | `--standard` | Desktop apps, Steam, recording and firmware |
| Everything | `--everything` or `--personal` | Personal app selection and add-ons |

With no profile flag, DF uses Minimal on first install and reuses your last selection afterward.

<details>
<summary>Extras and installer options</summary>

- **Extras** — Repeat `--extra NAME` for `steam`, `spicetify`, `geode`, `recording` or `brave-nightly`. Everything has its own add-ons and does not accept extras.
- **Hardware** — `--profile NAME` or `--hardware-profile NAME`
- **Performance** — `--performance-profile NAME` or `--performance-profile off`
- **Niri** — `--patched-niri` or `--stock-niri`
- **Login** — `--greeter` or `--no-greeter`
- **Host settings** — `--host-defaults` or `--no-host-defaults`
- **Packages** — `--no-packages` skips package operations but still builds and deploys DF.
- **App cleanup** — [`--cleanup-apps`](docs/installation.md#applications-and-launcher-visibility) asks pacman to remove Alacritty, Meld and Lutris for this run only.
- **Boot** — `--clean-boot` enables optional GRUB cleanup.
- **Preview** — `--dry-run` or `--plan` previews changes. `--check` checks prerequisites.
- **Help** — `--help` or `-h`

</details>

## Shortcuts

| Keys | Action |
| --- | --- |
| Super+Space | Applications |
| Super+V | Clipboard |
| Super+B | Bluetooth |
| Super+Z | Control Center |
| Super+X | System monitor |
| Super+Shift+Q | Session |
| Super+Tab | Overview |
| Super+Shift+C | Clock |
| Super+T | Terminal |
| Super+E / Super+W | Files / browser |
| Insert / Delete | Next / previous track |
| Pause/Break | Transparency Mode |
| Shift+Pause/Break | Microphone monitoring |

```sh
df-update
./scripts/wallpaper-set /path/to/image
```

[All shortcuts](docs/input-bindings.md) · [Configuration](docs/configuration.md) · [Theme](theme/README.md) · [Updates](docs/updating.md) · [Recovery](docs/recovery.md)
