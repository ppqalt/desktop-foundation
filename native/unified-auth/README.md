# Unified authentication trial

Unified boot is an explicit experiment. The installer and updater deliver
the code without activating the trial. A normal boot retains separate prompts.
Never give the fixture real credentials. It supplies its own disposable data.

## Reproduce

On Linux with Rust, libsodium, cryptsetup, Bubblewrap, a C compiler, Linux-PAM,
Python, OpenSSL, D-Bus, libsecret and oo7 installed, run as an ordinary user
with unprivileged user namespaces enabled.

```sh
cd native/unified-auth
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
tests/isolated
```

The integration test creates an unmounted 32 MiB LUKS2 image, a separate recovery
slot, a temporary password database, and a private Secret Service. It verifies
that the recovery passphrase works for its own slot but fails the enrolled slot
check. The same fixture input then passes cryptsetup's keyslot check and
pam_unix authentication and account checks inside Bubblewrap. An independent
oo7 password unlocks an existing fixture collection on a fresh session bus.
The final assertion reads an item stored before the daemon restart.

## Credential boundaries

The account and disk share a passphrase in the fixture. The keyring must have
a distinct password. A random salt, Argon2id (128 MiB, three passes), a random
nonce and libsodium secretbox protect the keyring password. Only that password
is passed to the test daemon through a child pipe. The account password never
goes to oo7. The envelope is an offline password verifier and must remain
private on encrypted storage. The isolated test persists and reopens the encrypted record in a disposable directory.
The enrollment library requires a trusted private directory per account, procfs
and O_TMPFILE support. It refuses to overwrite a record. The caller must verify
credentials and the storage location before enrollment. Trial deployment rotates Login on first enrollment.

The boot library allocations for secret material use dedicated locked, non-dumpable,
wipe-on-fork pages. These protections do not cover PAM, cryptsetup, oo7,
external buffers or kernel pipes. The ticket is consumed on the first attempt.
An expiry worker drops the pending password after 90 seconds of boot time,
including suspend. It checks the kernel suspend-success counter at most
250 ms apart while scheduled. Missing or unreadable counters fail closed.
Dropping the pending ticket cancels and joins the worker. A callback already
borrowing the password prevents erasure until it returns, so the caller must
bound PAM execution. Results that cross the deadline or a detected suspend
are rejected. This does not yet detect every hibernation or restore path.

## Production boundary

The fixture now reads the live kernel boot ID and the temporary LUKS2 UUID
at issuance and consumption. It supplies the fixture UID, enrolled slot and
verification callbacks. They
are not evidence of a real encrypted boot. Do not expose them as IPC inputs.
A production caller must establish the interactive origin of the successful
root unlock and bind the actual boot ID, volume UUID, keyslot and enrolled
UID before any attempt. A mounted root or the last cached kernel password
alone cannot do that. Recovery, resume, logout, alternative unlock methods
and failed checks must retain normal interactive login.

## Private boot image staging

Run `df-auth verify` as the desktop user. The additional runtime checks build
the release boot executable, test the packaged scene and verify the trial
generators in isolated namespaces. The real systemd credential test uses
disposable data. It does not exercise a live user-manager restart.

On an Arch installation with mkinitcpio, systemd, sd-encrypt, a directly
mapped LUKS2 root and the managed DF greetd stack, `df-auth prepare SLOT`
stages a separate image for the running kernel. SLOT is a numeric keyslot
index. Staging cannot tell whether that slot accepts the account password.
Do not use a recovery-only slot. The command keeps post hooks disabled and
writes only private build outputs. It includes the existing boot hooks,
KMS, the shared AuthScene, Qt software rendering and an independent VT
restore helper. The NVIDIA branch requires matching nvidia, nvidia_modeset
and nvidia_drm kernel modules. Multiple connected DRM cards, unsupported
keymaps and missing graphics can result in a text prompt.

The output directory contains trial.img, an overlay archive, a system tree
and SHA256SUMS. The image check extracts trial.img, resolves the renderer's
libraries and runs its own cryptsetup generator with a simulated trial
command line. The selected cryptsetup unit wants the renderer and waits for
it. A failure leaves the ordinary systemd attach command in place. Staging outputs are user-owned. Deploy only from a trusted local checkout.
Deployment rebuilds in a new directory, checks the build manifest, and
compares the privileged copies against the digest supplied before installation.
These checks detect changed bytes. They do not authenticate the checkout.

Only a trial with `df.unified=trial` and matching private policies on both
sides of switch-root can issue and claim a ticket. The account name is a
public hint to the existing greeter. A root-only kernel key protects the
one-use encrypted record in /run. The PAM provider supplies an authentication
token and always returns PAM_IGNORE. Distribution login and account checks
remain mandatory. The system generator scopes the PAM file to greetd and
refuses a modified stack. Regular boot has no trial mount.

A separate optional root enrollment record belongs at
`/var/lib/desktop-foundation/unified/UID/keyring.df` on encrypted storage.
The session hook needs that record to provide an expiring encrypted oo7
credential before the user manager starts. The user generator never replaces
an existing runtime credential. A missing envelope, a running user manager
or an unusable credential can still require manual keyring unlock. The
existing user-managed keyring enrollment is a different mechanism.

## Deploy and remove a trial

Use a normal, working boot with separate recovery media available. Check
that an independent ordinary boot entry and conventional login work first.
The commands below run in an interactive desktop terminal. An update
refreshes the tools. It never writes a new trial or rotates credentials.

```sh
df-update --local
df-auth verify
df-auth deploy
```

Deployment supports a directly mapped LUKS2 root, the managed DF greetd
stack on tty1, a nonempty encrypted oo7 v1 Login collection, and an unsealed Limine
menu on the active EFI partition at /boot. It refuses to modify an enrolled
configuration or an existing trial. It checks menu compatibility before asking for the recovery passphrase. A single
keyslot is detected automatically. With multiple slots use
`df-auth deploy SLOT` with the known account slot. Never guess a slot or
change a recovery password to make this work.

First enrollment can use an existing Login password identical to the disk
and account password. DF generates a new 256-bit random Login password
using oo7 and re-encrypts a private copy. It compares all decrypted labels,
attributes and values before activation. Empty collections cannot verify
a password. Existing unmanaged credentials are preserved and block migration.

**Session access** — deployment also enables automatic unlock on conventional
boots. The user manager imports a persistent systemd-encrypted credential.
Processes running as the user can recover the random key, even outside the
trial. Disk and account passwords never go into that credential. Removing
the trial preserves this arrangement and any items added since migration.
Keep the home directory and recovery archive on encrypted storage.

1. Authenticate sudo locally. The check inspects the active mapping, EFI
   identity and boot hashes. Enter a working conventional LUKS passphrase
   for the read-only recovery check. This does not open another mapping.
2. DF builds a separate image for the running kernel. After the build,
   enter the original Login password. Only a five-minute encrypted copy
   of the generated password goes to the privileged publisher. On a
   subsequent deployment DF validates and reuses the managed credential.
3. Enter the password already shared by the selected disk slot and the
   desktop account. DF checks the same input against cryptsetup and greetd
   PAM without opening a session. It creates a new encrypted envelope on
   the encrypted root. No password, keyslot or collection is reset.
4. DF publishes the trial before activating the keyring. DF keeps a private copy of the old menu, installs
   a separate kernel and initramfs under /boot/df-unified, and creates
   **Desktop Foundation unified authentication (trial)**. With remembered
   selection disabled it appends the entry, keeping the old menu as the
   exact prefix. With `remember_last_entry: yes` it leaves the menu untouched
   and puts a separate packaged Limine loader and menu in that directory.
   Use the firmware's **Boot from EFI file** option to open
   `\df-unified\BOOTX64.EFI` in that case. No EFI variables are written
   by the installer. Firmware without a file chooser may not expose the
   separate trial. Verify the success message before testing.
5. DF briefly stops packaged oo7, checks for concurrent changes, saves the
   encrypted original and recovery record, installs the credential and
   replaces Login. It restarts oo7 and checks the default collection. Wait
   for **DF Login verified**. On activation failure DF attempts to remove
   the trial and restore the original if the candidate is unchanged.

### Login recovery

Keep `${XDG_DATA_HOME:-$HOME/.local/share}/df-login-recovery` private.
It contains the encrypted original and a recovery record encrypted using
the original Login password. If the user credential goes missing, run
`df-auth recover-keyring` and enter that original password. DF checks the
recovered key against the current collection before reinstalling the user
credential. It never restores an old collection over newer items. Existing
credentials block recovery. Preserve a damaged credential separately first.
Account password changes do not rotate the random key. Remove and redeploy
the trial after changing the shared account and disk password. Always
keep a working conventional boot and recovery passphrase.

`tests/migration` exercises the migration against disposable collections
with stubbed host service controls and publisher, followed by a real
packaged oo7 read/write test in a transient user unit.


### One-time boot

For a separate trial loader, run `df-auth boot-once` from the conventional
desktop with efibootmgr installed. Wait for confirmation and restart normally.
Press Enter on the trial menu. The command creates a dedicated EFI option
outside BootOrder and schedules it using BootNext. DF uses a full UEFI
device path and replaces its own older HD-only option on retry. The trial
kernel must still match an installed kernel even on a different fallback boot. It refuses to overwrite
another pending boot. Use `df-auth cancel-boot` before restarting to cancel.
The option remains available for reuse until `df-auth remove`. Neither
command restarts the machine. Firmware support varies.

If firmware hides unordered entries, run `df-auth show-trial` on a conventional
boot. This explicitly appends the private loader to BootOrder after all current
entries. It remains a fallback until removed. Restart and select **DF unified
trial** in the firmware boot menu (F8 on ASUS). From a conventional boot,
`df-auth hide-trial` restores the saved order. External edits stop automatic
restoration. Neither command changes the Limine configuration.

For an appended entry, select the trial manually for one boot. Confirm the shared scene appears,
the account is correct, and `df-auth status` reports the handoff marker
and an unlocked keyring. The marker alone does not establish a successful
unlock. Test actual Secret Service access, then sign out and verify that
the ordinary login prompt returns. Check the conventional boot entry
separately. If the screen fails, wait for the text fallback or select a
working original entry. Do not select the trial after a kernel upgrade
without rebuilding it.

From a conventional boot, run `df-auth remove` before rebuilding the trial.
Removal checks ownership, the backup and installed file digests. It checks the current menu before restoring an appended entry. A separate trial never rewrites the main menu. External changes stop removal for review. The normal keyring and
keyslots remain unchanged. No deployment command triggers a reboot.

## Before a bare-metal trial

Build the read-only inspector with `cargo build --locked --bin boot-check`.
Run `target/debug/boot-check` from this directory with read access to /boot.
It checks Linux entries in /boot/limine.conf including indented submenus. It accepts boot():/ paths and guid()/uuid() references matching the /boot PARTUUID. It checks
hashes, using BLAKE2b or BLAKE3. It reports skipped entries by reason without printing boot arguments.
A passing inspection requires the running kernel and a second distinct installed kernel with matching ordinary entries. Different
entries may share the same initramfs or the same broken PAM files.

Keep the known working entry and default boot selection unchanged. An isolated
trial requires a separate initramfs and separate login configuration. First
verify that the ordinary boot path and a recovery login work without the trial
files. Neither the text greeter nor swaylock can repair an initramfs failure.
Keep recovery media available and verify a recovery credential locally. Do not
send a password, recovery key, or full boot configuration in chat.

For each installed kernel with a pkgbase file, the inspector looks for exactly
one verified Linux entry outside menus named Snapshots titled with that package name and compares its kernel
digest to the installed vmlinuz. Custom titles or duplicate verified titles can
leave a match unresolved. This check does not validate the root command line,
initramfs contents, or recovery login.
Image match counts also compare verified kernel digests independently of titles. Only menus named Snapshots are classified as snapshot trees. Other naming conventions may mix historical and ordinary entries.

## Isolated PAM process

The fixture uses authenticate_helper with a trusted absolute command and an
empty environment. The helper receives one password over stdin through EOF.
The parent releases the credential lock before waiting and checks the ticket
deadline and suspend counter while polling. A ten-second deadline limits
the wait for the direct child. Spawn, kernel stalls, termination and reaping
are not hard real-time bounded. The helper must control its descendants.
The fixture uses a disposable PID namespace and Bubblewrap's die-with-parent.
Only a trusted caller may select the command. A zero exit status is meaningful
only for the intended helper. No IPC service accepts commands or tickets.
This exercises a child process on the same root, not a switch-root transition.

## Packaged oo7 integration test

Run `tests/isolated --systemd` from a regular account with a running systemd
user manager and systemd-creds support. Both modes copy DF's greetd PAM
template into a private root, substitute a fixture system-local-login stack,
and exercise authentication, account checks, credential establishment,
session open/close and cleanup. Denial at either account or session must
prevent success. The test driver does not run greetd or launch a real desktop.

The systemd mode encrypts the independent fixture password for the current
UID with a 60-second import deadline. A transient service loads that encrypted
credential and runs packaged oo7 without --login on a private session bus.
The test checks the bus owner PID, reads a pre-existing item, writes another
and reads it back. The normal user unit is never stopped or reconfigured.
The test does not establish restart ordering or live session integration.
Import expiry does not revoke a credential after a service has loaded it.

## Disposable encrypted-root boots

Run `tests/boot` as an ordinary user on CachyOS with QEMU system x86,
the running kernel and its modules, Arch mkinitcpio busybox, gcc, PAM,
cryptsetup, e2fsprogs, kmod, cpio, gzip and zstd. Set QEMU to a local
qemu-system-x86_64 executable or wrapper if needed. This uses software
emulation, serial output and no attached disks or network. Never install
the generated initramfs or the guest example on a host.

Each boot creates a fresh ext4 filesystem in the guest on an in-memory
LUKS2 loop device. The guest uses public test passwords and inexpensive
fixture key derivation. It moves the root mount, changes root, rechecks
boot and volume identity, then invokes a separate PAM process. The second
boot rejects the recovery passphrase for slot zero, opens slot one and
runs PAM with a separately supplied fixture password. The ordinary boot
keeps the ticket inside the same test PID 1 across the transition.

This tests kernel mount transitions, not systemd reexecution, Limine, an
existing installation, graphical password input or a real recovery login.
The guest cannot establish the safety of a production boot change. The
oo7 service test runs separately.

## Shared scene boot experiment

Run `tests/scene/check` with Qt 6 Quick, a C++20 compiler, pkg-config, Bubblewrap and Python Pillow.
It packages the existing login/lock AuthScene and Google Sans Flex from the
checkout, renders two offscreen frames in a private filesystem, and checks
for bright content and red feedback after a simulated deletion.

Use `tests/boot --scene` for the two disposable boots with the same QML.
The guest checks capture before opening the volume. A failed renderer must
not decide whether decryption proceeds. The harness still requires successful
capture to pass. No keyboard input, live greeter, real password, display
takeover or video wallpaper is involved. Offscreen software rendering does
not establish full visual parity. This bundle is only for the test guest.

QEMU TCG on the test host faulted on a masked AVX2 read at a page boundary
in Qt's software painter. The same masked read failed in a standalone guest
without Qt. The --scene fixture uses generic x86-64 Qt from Arch extra and
disables Qt's AVX2 dispatch in the guest only. A v3 Qt build requires AVX2
and cannot simply disable it. The native pixel check retains the host Qt.

The guest build checks Qt versions and package SHA-256 digests against the
local pacman database. It reads qt6-base, qt6-declarative and qt6-svg from
DF_QT_PACKAGE_DIR (default /var/cache/pacman/pkg) or downloads missing archives
from the Arch mirror over HTTPS. No packages are installed. Each boot must
complete three consecutive scene processes. Any failure ends the render loop
and fails the test after the guest continues to its independent login path.

The scene probe uses BootInput to intercept synthetic key events at the
dedicated window before QML sees them. Its test receiver compares disposable
input only. This is not a real password prompt. The native buffer requires
locked memory, clears after 30 seconds idle, and erases input on cancel,
focus loss, hiding, submission or destruction. Qt event text and input
drivers are outside this buffer's protection. Physical keyboard layout,
composition, trusted display ownership and LUKS2 delivery still need testing.
The probe build requires libsodium development files.

## Boot input and display preparation

The native scene test requires Qt Concurrent, libcryptsetup and cryptsetup.
It creates a temporary LUKS2 image and checks a synthetic UTF-8 input after
editing. The async worker checks the configured UUID and keyslot. The test
passes an empty mapping name to libcryptsetup so it verifies the passphrase
without activating a mapper. The private namespace has no host block devices.
Device-mapper discovery warnings can occur there. The activation branch still
needs validation and must only receive policy from the trusted boot path.
The probe contains scripted input and must never be used as a login prompt.

The bundle now includes Qt's linuxfb plugin. Run tests/display for synthetic
connector checks and src/boot-display for read-only KMS configuration output.
The selector uses connected outputs independent of vendor and refuses
ambiguous multi-GPU setups. The staged boot supervisor supplies that JSON
via QT_QPA_KMS_CONFIG, selects QT_QPA_PLATFORM=linuxfb, QT_QPA_FB_DRM=1 and
QT_QUICK_BACKEND=software, and keeps the normal text recovery path on failure. During diagnostics no live
DRM takeover or keyboard grab occurs. The plugin and connector tests alone
do not validate a physical GPU, early kernel drivers or multi-screen layout.

## Installed diagnostics

The shared DF deployment installs df-auth alongside df-update. Use
`df-auth status` for current display manager and connector discovery.
`df-auth verify` runs the connector fixtures, Qt pixel and LUKS2 checks,
then the disposable authentication chain with the packaged oo7 daemon.
The last test consumes a synthetic response from a separate offscreen
AuthScene process through a private pipe. Only the hardcoded fixture
response is permitted in that test. This is not a production handoff.
These diagnostics do not enroll credentials, modify PAM, change boot
configuration or activate unified login. Use a regular desktop account.
