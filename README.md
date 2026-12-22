# Desktop Foundation

A barless, Rust-based desktop for CachyOS built around Niri.

## Install

All installation profiles keep your existing kernel selection.
CachyOS installations use [host defaults](docs/installation.md#cachyos-host-defaults)
for gaming, performance and networking.

```sh
git clone https://github.com/ppqalt/desktop-foundation.git "$HOME/desktop-foundation"
cd "$HOME/desktop-foundation"
./scripts/install --standard
```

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
