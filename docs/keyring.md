# Keyring

Desktop-foundation uses the packaged `oo7` Secret Service provider. Applications
reach it through `org.freedesktop.secrets`; the package supplies the D-Bus
activation alias and the hardened `oo7-daemon.service`. User deployment enables
that service for normal login and suppresses redundant GNOME Keyring autostart
entries. GNOME Keyring is not an installer dependency.

Managed greetd uses conventional PAM login and leaves the application keyring
locked until you unlock it. The oo7 PAM transport checks the listener's ownership
without authenticating it as the intended daemon. Foundation keeps the account
password within the login stack and leaves the keyring password independent.
[Upstream oo7 0.7.3 transport](https://github.com/linux-credentials/oo7/blob/0.7.3/pam/src/socket.rs)

The user deployment keeps a per-user activation descriptor pointing to the
package's `dbus-org.freedesktop.secrets.service` alias. This also replaces older
desktop-foundation activation files that selected GNOME Keyring. Missing GNOME
Keyring daemon service/socket masks are journaled for rollback; pre-existing
masks and an already enabled oo7 service remain owned by the user.

`scripts/system-setup install` updates Foundation-owned greetd and PAM files.
It preserves the original backups and refuses externally edited files. To protect
interrupted upgrades, it first installs a small guard that tells older managed
PAM templates to skip the password handoff.

`scripts/system-setup restore` restores the original greetd/PAM files.
`scripts/uninstall` restores user configuration and removes only owned links.
Both commands preserve stored keyrings.

Host-specific activation files may live under
`profiles/NAME/session/keyring/`; deployment uses those regular files only for the
selected profile and otherwise uses `session/keyring/`. Lucky38 preserves its
existing GNOME Keyring setup there. Fresh default installations retain oo7 and
its packaged `dbus-org.freedesktop.secrets.service` alias. Profile changes retarget
managed links through the existing ownership journal without rebasing originals.

Managed greetd uses regular PAM login after disk unlock. See [authentication](authentication.md).
