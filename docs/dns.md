# DNS configuration

The CachyOS installer defaults to Quad9 over QUIC through Blocky on the
NetworkManager default connection when systemd-resolved is in use. Use
`--no-host-defaults` to skip this installer action. DNS changes apply only to
the selected connection. VPNs and other connections keep their own DNS and
may take precedence for their domains.

```sh
scripts/dns plan
scripts/dns status
scripts/dns verify
scripts/dns journals
scripts/dns apply
scripts/dns apply --connection UUID
scripts/dns restore --connection UUID
```

Without a UUID, apply selects the sole active non-VPN default connection.
Use `nmcli connection show --active` to find a UUID when multiple default
connections exist. The selected connection must be active on one device.
NetworkManager must be configured to use systemd-resolved, with the system
resolver pointing to its stub.

## Quad9 over QUIC

On a fresh DF setup, `desktop-foundation-blocky.service` uses the packaged Blocky
binary and listens on `127.0.0.1:53` and `[::1]:53`. DF verifies that the local
resolver reaches Quad9 over QUIC before switching the connection. NetworkManager
uses the loopback listeners and ignores DNS offered by DHCP on that connection.
Blocky forwards queries to `dns.quad9.net:853` over QUIC. It uses authenticated
DNS-over-TLS to bootstrap the upstream hostname with Quad9's four service IPs.

When an active, boot-enabled `blocky.service` already supplies working Quad9
over QUIC on the loopback listeners, DF reuses it. This includes CachyOS Hello's
Quad9 over QUIC setup. A conflicting Blocky configuration is preserved and the
connection stays as it was. DF's own service has a separate unit and leaves
`/etc/blocky/blocky.yml` to its existing owner.

The installer includes `blocky` and `bind` in the CachyOS host profiles.
Installing missing packages or a new DF service requires administrator
authorization. `scripts/dns verify` checks the active link's loopback DNS
servers and queries Quad9's protocol-reporting TXT record through that link.
A working QUIC configuration reports `"transport":"quic"`. Use
`scripts/dns verify --connection UUID` to check a specific QUIC connection.

## Overrides and recovery

`plan` reads `config/dns.toml`, followed by sorted
`$XDG_CONFIG_HOME/desktop-foundation/dns.d/*.toml` files and finally
`$XDG_CONFIG_HOME/desktop-foundation/dns.toml` (defaulting to `~/.config`).
`transport = "auto"` selects QUIC for the Quad9 preset and strict DNS-over-TLS
for AdGuard or custom providers. Use these settings to keep Quad9 over TLS.

```toml
provider = "quad9"
transport = "tls"
```

The Quad9 preset uses `9.9.9.9`, `149.112.112.112`, `2620:fe::fe` and
`2620:fe::9` with the authentication name `dns.quad9.net`. AdGuard's preset
filters advertisements and trackers. Custom TLS settings require a hostname
and usable IP addresses. Plain DNS requires an explicit `transport = "plaintext"`.
This backend rejects DNS-over-HTTPS.

The original DNS settings are saved in a private journal before a profile
changes. A failed application attempts restoration. For interrupted operations,
run `restore` with the same active UUID. It preserves later external edits and
retains the journal if restoration cannot be confirmed. Restore recovers the
connection settings and ends automatic DNS management for that connection.
It leaves the shared Blocky service available to other connections.

`df-update --local` and GitHub-based updates reuse the same DNS workflow.
When automatic host defaults are enabled, the updater can move active,
journaled DF DNS defaults to Quad9 over QUIC while retaining their originals.
Explicit DNS settings, externally edited profiles, restored connections, and
remote sessions stay outside automatic migration. Older versions of the updater
can apply the migration with Blocky already installed. If the first update
reports pending DNS dependencies, rerun `df-update` with the newly installed
updater to provision them.

Other applications can use their own resolvers. Browser DNS-over-HTTPS settings
are outside this policy.
