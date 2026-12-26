# Authentication and locking

By default Foundation uses the existing text-based systemd/cryptsetup prompt for LUKS2 and
an independent, on-demand Quickshell session-lock configuration for the desktop.
An explicit [unified boot trial](../native/unified-auth/README.md#deploy-and-remove-a-trial)
adds a separate graphical Limine entry. Normal installation and updates
leave the trial inactive.

## Encrypted boot

On ordinary entries disk unlock and the desktop login are separate. Managed greetd uses the regular
PAM greeter, including after LUKS2 unlock. A mounted encrypted root and its
current configuration cannot prove that the running boot required a passphrase.

The installer leaves crypttab, the initramfs and keyslots in place. Older
authentication journals still support restoring Foundation-owned files and
any crypttab changes made by earlier versions. Existing display managers and
`--no-greeter` installations receive locker integration only.

## Desktop lock

Super+L calls `scripts/lock-screen lock`; Super+Right still focuses right.
A 260 ms desktop fade runs concurrently with the independent lock request
when the desktop shell is available. It cannot accept input or confirm a lock
and expires after 600 ms even if the locker fails. The secure surface starts
black, then fades in over 520 ms after compositor confirmation and settings
load (bounded to 350 ms). The locker checks Quickshell compatibility directly
instead of starting another QML scene first.
The user service runs only while locked. `shell/lock.qml` runs independently of
the ordinary shell, disables file reloads, and uses `WlSessionLock` rather than
an overlay. Niri's `secure` acknowledgement is required before service readiness.
Every output receives an opaque lock surface, including newly connected outputs.
Only successful PAM authentication for the current process account can unlock.
PAM uses `/etc/pam.d/desktop-foundation-lock` and the distribution's `system-auth`
policy. Passwords stay masked, are cleared after submission/cancellation/result,
and are never sent through command lines, IPC, environment variables or logs.

Login and lock both show the masked password bar and outline feedback. Set
`show_authentication = false` under `[login.behaviour]` or `[lock.behaviour]`
to use only the outline on that screen.
Typing lights a short random stretch of the clock
outline. Deletion flashes a wider, brighter red segment. A rejected password clears silently on login and unlock.
In outline-only mode, the masked input stays focused without showing a box or character count.
Account selection and additional login prompts remain visible.

The shared `LockContent.qml` is also used in the gallery; its sample action cannot
unlock a real session. Semantic colors, Google Sans Flex, shared input/button
components and reduced-motion timing are reused. The entire scene fades to black after success.
The covering lock surface remains opaque until the protocol unlock.

The default `desktop_reveal = true` in `[lock.animation]` stages a black
layer behind the lock after PAM succeeds. On unlock it holds black for 75 ms
and fades the entire screen evenly back to the desktop
over 500 ms. Slow frames extend the fade. The desktop receives input during this visual
transition. Reduced motion skips the reveal. Set the option to false to
return directly to the desktop. This setting does not affect greetd.

Crashes or failed startup switch to stock swaylock using a real ready-fd, not a
process-start assumption. Niri keeps an abandoned lock covered while replacement
starts. If recovery itself fails, the compositor remains locked; switching VT and
logging in conventionally is the recovery path. Never terminate Niri to recover
unsaved applications. Ordinary shell reloads do not own the locker.

## Idle and suspend

User overrides belong in
`~/.config/desktop-foundation/session-security.toml`:

```toml
idle_lock_seconds = 0 # disabled; otherwise 30..86400
```

Restart `desktop-foundation-lock-events.service` after changing this setting.
A single event-driven swayidle instance receives logind lock requests and optional
idle notifications; it does not poll or render a background lock UI.

The system's sleep target requires a bounded, one-shot lock check. It finds actual
local managed Niri sessions, including greetd sessions initially classified as tty,
and starts a freshly confirmed locker before sleep proceeds. Failure denies the
sleep transaction. This also covers suspend requested outside DF's power menu.
The compositor lock remains held through suspend/resume and output reconfiguration.
The check runs only for sleep, with no additional boot service or idle daemon.
Forced firmware/root-level sleep and compositor/driver failures are outside this
user-session guarantee.

## Native login transition

Login and lock inherit the same 520 ms entrance and 420 ms exit from
`[shared.animation]`. Stage and monitor overrides remain available.
After fading to black, the greeter holds for 90 ms before launching the
session. Compositor startup adds time to this pause. A zero exit duration
also skips the pause. Where Niri supports it, DF sets an 800 ms startup fade
for static and video wallpaper layers to match the desktop reveal on unlock.
With niri-foundation 26.04-17 the desktop starts mpvpaper directly. Its
first three subsequent surface commits gate the fade, bounded by the map
animation duration. This is a playback proxy, not a physical scanout check.
The desktop pointer follows wallpaper opacity during startup, with a ten-second
fallback if the wallpaper never maps. The greeter waits for rendered video
updates or its existing readiness deadline. The managed greetd service routes
kernel console messages to VT12 while running and restores normal routing on
stop. The kernel journal remains available throughout.
Login starts a new session, so applications can appear independently. To disable
that fade for a particular layer, set `map-fade-ms 0` in a matching layer rule.
Niri's global animation disable also skips it. The optional login clock uses
its normal shell animation after the wallpaper layer appears, with a fallback
deadline for wallpapers that are disabled or unavailable.

For a physical comparison, collect these reports on a baseline login and on
the first fresh login with the candidate. Keep the output mode, wallpaper,
and login method the same.

```sh
./scripts/foundation authentication-ui timeline
./scripts/doctor --startup
```

The authentication timeline separates the greeter fade, teardown, compositor
initialization, and first DRM page flip. The startup report separates shell
logging setup from QML loading. A missing event appears as a null duration.
A first page flip establishes presentation timing, while wallpaper visibility,
the shell reveal, and the absence of a distracting flash need visual checks.

## Installation, recovery and validation

`authentication-setup install` installs reviewed native helper/PAM/unit assets,
preserves originals and hashes in
`/var/lib/desktop-foundation/authentication/manifest.json`, and retains support
for older encrypted boot journals. It leaves the active display manager running.
User lock/event units use the normal deployment journal. `--no-packages` and
dry-run skip privileged provisioning.

If the saved installation selected greetd and it still owns login, `df-update`
installs missing native greeter assets and refreshes previously installed
assets. It authenticates in the update terminal and leaves the active login
session running. Older updaters may need a second run to pick up this setup.
Package-enabled installs and updates check Quickshell against the installed Qt.
On a confirmed mismatch with packaged Quickshell 0.3.2, DF builds the pinned
source as the desktop user. Accept the makepkg dependency and installation
prompts in the terminal. The package keeps the installed distribution release
so the next routine upgrade does not immediately replace the local rebuild.
Newer packages can still supersede it. Other incompatible versions require
a matching distribution build or an updated recipe.

The build checks compatibility before installation. DF then runs the offscreen
wallpaper module probe. Run `df-update --local` after an incompatible system
upgrade. No package build runs from the login screen.
A Quickshell and Qt build mismatch still selects the console greeter until the
graphical runtime passes validation. A saved choice to use another display
manager, or an explicit presentation restore, stays in effect.

`sudo ./scripts/authentication-setup restore` restores owned privileged files,
checks retained backups and refuses unrelated modifications. It preserves explicit
administrator edits to authentication.toml. Restore authentication before reversing
Plymouth cleanup. If a legacy restore requires an initramfs rebuild and it fails, rerun restore to finish it.

Portable tests cover conventional login validation, lock-service readback, installer
routing and masked keyboard interaction. Explicit nested tests use private headless
Weston/Niri, synthetic PAM allow/deny policies and stock swaylock to verify protocol
acquisition, denied/successful authentication and replacement after a killed locker.
They do not use a real account password or the host desktop. GitHub's dedicated
Arch job requires these tools instead of silently skipping those lock tests.
Physical encrypted boot, real-password unlock, multiple physical displays and real
suspend/resume remain hardware acceptance checks; fixture results do not prove them.

References: [Quickshell session lock](https://quickshell.org/docs/v0.3.2/types/Quickshell.Wayland/WlSessionLock/),
[PAM interface](https://quickshell.org/docs/v0.3.2/types/Quickshell.Services.Pam/PamContext/),
[Niri recovery](https://niri-wm.github.io/niri/FAQ.html#how-do-i-recover-from-a-dead-screen-locker-from-a-red-screen),
[greetd initial sessions](https://man.archlinux.org/man/greetd.5.en),
[crypttab caching](https://www.freedesktop.org/software/systemd/man/latest/crypttab.html).
