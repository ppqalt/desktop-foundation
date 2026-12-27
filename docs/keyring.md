# Keyring

Desktop-foundation uses the packaged `oo7` Secret Service provider. Applications
reach it through `org.freedesktop.secrets`; the package supplies the D-Bus
activation alias and the hardened `oo7-daemon.service`. User deployment enables
that service for normal login and suppresses redundant GNOME Keyring autostart
entries. The CachyOS `gcr` package provides the graphical password prompt.
A pre-existing user-selected Secret Service activation descriptor and login
integration remain user-owned.

Managed greetd uses conventional PAM login. When the selected Secret Service
provider is GNOME Keyring, optional PAM authentication and session hooks unlock
its login collection using the account password. A keyring with a different
password still needs its own unlock prompt. With oo7 or an external provider,
Foundation leaves the application keyring locked until you unlock it. The oo7 PAM transport checks the listener's ownership
without authenticating it as the intended daemon. Foundation keeps the account
password within the login stack and leaves the keyring password independent.
[Upstream oo7 0.7.3 transport](https://github.com/linux-credentials/oo7/blob/0.7.3/pam/src/socket.rs)

The user deployment keeps a per-user activation descriptor pointing to the
package's `dbus-org.freedesktop.secrets.service` alias. This also replaces older
desktop-foundation activation files that selected GNOME Keyring. Missing GNOME
Keyring daemon service/socket masks are journaled for rollback; pre-existing
masks and an already enabled oo7 service remain owned by the user.

`scripts/system-setup install --profile NAME` updates Foundation-owned greetd
and PAM files. It detects the invoking desktop account's selected Secret Service
activation descriptor, then falls back to the selected profile. GNOME Keyring
hooks are installed only for that provider; oo7 never receives the account
password. The separate `greetd-greeter` PAM stack retains normal account/session
policy without starting a keyring for the greeter account. Exact manually added
optional GNOME Keyring hooks on the previous managed template are adopted
without changing the original rollback backup. Other external PAM changes still
stop installation.
It preserves the original backups and refuses externally edited files. To protect
interrupted upgrades, it first installs a small guard that tells older managed
PAM templates to skip the password handoff.

For an existing greetd installation, run
`sudo scripts/system-setup keyring --profile NAME` to reconcile only the user and
greeter PAM stacks. This mode preserves other PAM rules and the existing greetd
configuration, does not install the oo7 helper, and does not enable or restart
services. `sudo scripts/system-setup restore-keyring` restores just those PAM
files from the same journal.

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

## Initialize or unlock

Open a terminal from the Niri desktop and run:

```sh
scripts/foundation keyring unlock
scripts/foundation keyring status
```

On first use, enter a strong, nonempty keyring password in the graphical dialog.
oo7 persists the encrypted Login collection when the first application saves a
credential. On later logins, enter that same keyring password. The terminal
command checks that GCR can start, bounds the wait and checks that the default
collection unlocked. Applications can also request the same dialog through
Secret Service. Reopen an application after a failed or cancelled unlock.

oo7 0.7.3 can return an expired prompt after a dismissal. It removes the
exported D-Bus object but keeps returning its path for later unlock requests.
This failure is independent of the password. DF identifies it in graphical
sessions. On CachyOS, the installer and updater build and install a pinned
backport for packaged oo7 0.7.3. The distribution's systemd unit still owns
the daemon lifecycle and sandbox. The backport takes effect the next time the
service starts. Other oo7 versions use their distribution executable. Stored
collections, provider activation and the PAM stack are untouched.
[oo7 prompt fix](https://github.com/linux-credentials/oo7/commit/0a15171f36a8ee72c5366a84127ccc9f188ef2b9)

To remove the backport, remove `desktop-foundation-oo7-prompt-fix` with
pacman. The stock daemon will run again on its next start.

## Repair an existing installation

On CachyOS, the `gcr` package supplies the graphical SystemPrompter that oo7
uses. Install it via the normal installer or install just that dependency with
`sudo pacman -S --needed gcr`. If you ran experimental foreground oo7 daemons,
close the applications using the keyring, then stop those experiment instances
from the terminals that started them. Start the regular user service with
`systemctl --user start oo7-daemon.service` and run the unlock command above.
Use the original keyring password. A login password can differ from it. Avoid
passing either password on the command line.

If the original keyring password is unavailable, the old credentials will
remain encrypted. To use a fresh encrypted Login collection while keeping the
old file available for future recovery, close the applications that use it, then
run the following as your regular user:

```sh
systemctl --user mask --runtime --now oo7-daemon.service
scripts/foundation keyring preserve-locked-login
systemctl --user unmask --runtime oo7-daemon.service
systemctl --user start oo7-daemon.service
scripts/foundation keyring unlock
```

The recovery command preserves the current v1 Login file byte-for-byte as
`keyrings/recovery/login.keyring` under the same XDG data directory. oo7's
discovery skips this subdirectory, so locked items from the archive cannot
intercept an application's search in the new session. The command refuses to
overwrite an archive or touch a legacy Login file.

Recovering archived entries still requires the original keyring password.
You can inspect their labels with
`oo7-cli list --keyring PATH_TO_ARCHIVE --secret -` and enter the original
keyring password at the prompt. An application may need a new sign-in if its
profile used a key from the archived collection. The procedure leaves
application profiles in place. If preserving the Login file fails, unmask and
start oo7 before trying to unlock the original collection.

## Optional encrypted startup unlock

For an existing oo7 v1 Login collection with a **separate keyring password**,
run `./scripts/foundation keyring enroll` once from the checkout as the desktop
user. This is optional on new installations and after updates. Never enroll
a disk or account password. Programs running under your account can recover
the user credential. Anyone able to start your user manager may get an
unlocked keyring without entering the keyring password again.

The command sends terminal input directly to systemd-creds through a pipe.
It verifies the encrypted credential on a private copy of Login with a
separate D-Bus session, then installs it without overwriting existing files.
The packaged oo7 service imports it on the next start. This does not change
PAM, the login policy, disk encryption or the password of the collection.

After your next login, run `./scripts/foundation keyring status` to verify
automatic unlock. The
[oo7 prompt fix](#initialize-or-unlock) handles a dismissed dialog. Enrolling
a credential does not require removing the compatibility package.

To revoke enrollment before changing the keyring password, remove only the
credential you enrolled at
`${XDG_CONFIG_HOME:-$HOME/.config}/credstore.encrypted/oo7.keyring-encryption-password`.
The change applies on the next daemon start. A stale credential can prevent
oo7 from starting. Keep the original keyring and its password.

### Unified boot enrollment

`df-auth deploy` manages its own random Login password. Skip manual enrollment
for that workflow. It preserves the original encrypted collection, enables
automatic user-session unlock on ordinary boots too, and keeps a recovery
record protected by the original password. Keep that password available.
See [trial setup and recovery](../native/unified-auth/README.md#login-recovery)
before changing or removing a managed credential.

## Regression check

After building the debug backend, run
`tests/test-keyring-enrollment /usr/bin/electron43` with the installed Electron
path. This uses disposable data and a transient systemd user service to check
wrong passwords, overwrite protection, Secret Service and Electron decryption
after restarting oo7 with an encrypted credential.


On a test system with oo7, gcr, libsecret, Xvfb, xdotool and Electron, build the
backend and run `tests/test-keyring-runtime --electron /usr/bin/electron`. The
test uses a private D-Bus server, display and XDG directories. It checks encrypted
first use, unlock after daemon restart, preservation after a wrong password and
Electron safeStorage using libsecret.

Run `tests/test-keyring-runtime --prompt-lifecycle-only` for the headless
prompt check. It uses a private D-Bus session, dismisses a prompt and checks
that a second request gets a usable prompt. The check exposes the bug on
stock oo7 0.7.3. Use `--daemon /absolute/path/to/oo7-daemon` to validate an
updated package or upstream build with the same fixture.
Add `--check-prompt-retry` to the graphical test to dismiss a GCR dialog
and retry without restarting the daemon.
