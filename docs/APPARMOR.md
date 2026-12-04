# AppArmor

Conventional-kernel installation installs AppArmor and enables `apparmor.service`. Kernel
activation and profile loading are separate requirements. Check both after reboot:

```sh
cat /sys/module/apparmor/parameters/enabled
systemctl is-active apparmor.service
sudo aa-status
scripts/doctor
```

The kernel activation file must report `Y`.

## EAC policy

The EAC kernel intentionally excludes AppArmor from its required LSM list.
Installation preserves that upstream policy and does not enable AppArmor for it.
Doctor checks this distinction without claiming full EAC readiness; use
[boot integration verification](secure-boot.md) for that. Do not append AppArmor
to EAC entries or apply legacy GRUB cleanup while running EAC.

## Automatic setup

When kernel activation is needed, the installer first runs a read-only check,
before native installation authentication, component builds or desktop deployment
(the shell entry point may first bootstrap/build the installer CLI):

```sh
scripts/apparmor-setup check
```

It detects kernel capability, bootloader integration and installed kernel LSM
metadata. The installer repeats the check with administrator access to inspect
the mounted boot filesystem before deployment. Unsupported boot setups stop early with guidance;
they are never silently converted or treated as successful activation. If
AppArmor is already enabled, the installer leaves the boot setup alone.

After that check, the installer calls:

```sh
sudo scripts/apparmor-setup install
```

### Limine

The installer checks the mounted ESP and identifies the local OS's generated
Linux entries. It compares Limine's configured arguments with the installed
entries and checks the active entry against the running root and encryption
arguments. It adds AppArmor to each installed conventional kernel's LSM policy
and retains the other arguments.

The installer updates the command-line fields in the current menu and records
per-entry settings in a managed block in `/etc/default/limine`. Limine can reuse
those settings when its package hooks regenerate entries. The update retains
the existing kernel and initramfs files, snapshot and foreign OS entries, and EFI
boot order. It uses Limine's native enrollment helper when config enrollment is
enabled. Supported entries have an explicit Linux kernel and initramfs. Custom
or UKI-only entries require their own signing and boot configuration workflow.

### GRUB

The helper writes the owned `/etc/default/grub.d/60-desktop-foundation.cfg`
drop-in and regenerates `/boot/grub/grub.cfg`. Its activation arguments apply to
normal and recovery entries.

### Kernel metadata and restore

Matching headers, `/boot/config-<release>`, or the running kernel's
`/proc/config.gz` provide the LSM defaults. The helper checks AppArmor support
and rejects conflicting security policies before writing.

Backups and ownership metadata are stored root-only under
`/var/lib/desktop-foundation/apparmor`. Restore with:

```sh
sudo scripts/apparmor-setup restore
```

On Limine, restore removes the managed block and restores the affected command
lines while retaining current kernel and initramfs paths. On GRUB, restore
recovers the original drop-in and regenerates the menu. Reboot to apply restored
arguments. Service enablement has a separate lifecycle. Use `sudo systemctl disable
apparmor.service` when removing AppArmor entirely.

For other bootloaders, use the base installation's kernel-command-line or UKI
tools to activate AppArmor and retain the other required LSMs.

The optional [clean-boot setup](boot-optimization.md) has a separate journal
and also provisions AppArmor. Distribution profiles remain managed by their
packages.
