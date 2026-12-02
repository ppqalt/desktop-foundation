"""Limine configurations and native tool responses in an isolated fixture."""
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
import apparmor_limine as limine


MACHINE = 'ab' * 16
LSMS = 'landlock,lockdown,yama,integrity,apparmor,bpf'
KERNEL_LSMS = {'linux-cachyos': LSMS, 'linux-cachyos-lts': 'landlock,yama,apparmor,bpf'}
ROOT = 'rw rootflags=subvol=/@ rd.luks.uuid=111 luks.options=discard root=/dev/mapper/encrypted'
NORMAL = 'quiet ' + ROOT + ' acpi_osi="Windows 2020"'
LTS = ROOT + ' lsm=landlock,lockdown,yama,bpf quiet'
FALLBACK = ROOT + ' loglevel=5'
EAC = ROOT + ' lsm=landlock,lockdown,yama,bpf'
SNAPSHOT = 'ro rootflags=subvol=/@/.snapshots/42/snapshot rd.luks.uuid=111 root=/dev/mapper/encrypted'


def entry(name, options, depth='//'):
    return (f'{depth}{name}\n  comment: kernel-id={name}\n  protocol: linux\n'
            '  path: boot():/fixture/vmlinuz#hash\n  module_path: boot():/fixture/initramfs#hash\n'
            f'  cmdline: {options}\n')


MENU = ('timeout: 5\n/CachyOS\n  comment: machine-id=' + MACHINE + ' order-priority=50\n'
        + entry('linux-cachyos', NORMAL) + entry('linux-cachyos-lts', LTS)
        + entry('linux-cachyos-lts-fallback', FALLBACK) + entry('linux-cachyos-eac', EAC)
        + '//Snapshots\n' + entry('linux-cachyos', SNAPSHOT, '///')
        + '/Other OS\n' + entry('linux-cachyos', 'root=UUID=foreign', '//'))


class LimineAppArmor(unittest.TestCase):
    def plan(self, menu=MENU, running=NORMAL, native=None):
        options = {'linux-cachyos': NORMAL + ' initrd=/amd-ucode.img', 'linux-cachyos-lts': LTS,
                   'linux-cachyos-lts-fallback': FALLBACK}
        with patch.object(limine, 'native_cmdline', side_effect=(native or options).__getitem__):
            return limine.plan_install(menu, MACHINE, KERNEL_LSMS, 'linux-cachyos', running)

    def test_loader_identity_remains_readable_with_a_root_only_esp(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(limine, 'BLI', Path(tmp)):
            var = Path(tmp) / ('LoaderInfo-' + limine.BLI_GUID)
            var.write_bytes(bytes(4) + 'Limine 12.11.1\0'.encode('utf-16-le'))
            self.assertEqual(limine.running_loader(), 'Limine 12.11.1')

    def test_refuses_a_mounted_esp_other_than_the_one_that_started_limine(self):
        with patch.object(limine, 'ENTRY_TOOL', __file__), \
                patch.object(limine, 'settings', return_value={'ESP_PATH': '/boot'}), \
                patch.object(limine, 'loader_value', return_value='active-partition'), \
                patch.object(limine, 'optional', side_effect=['/boot', 'vfat A1B2-C3D4 wrong-partition']):
            with self.assertRaisesRegex(RuntimeError, 'partition that started Limine'):
                limine.discover()

    def test_updates_only_apparmor_options_in_owned_regular_and_fallback_entries(self):
        updated, block, originals, replacements, overrides = self.plan()
        self.assertIn(entry('linux-cachyos-eac', EAC), updated)
        self.assertIn(entry('linux-cachyos', SNAPSHOT, '///'), updated)
        self.assertIn('/Other OS\n' + entry('linux-cachyos', 'root=UUID=foreign', '//'), updated)
        self.assertEqual(MENU.count('module_path:'), updated.count('module_path:'))
        self.assertEqual(limine.root_options(NORMAL), limine.root_options(replacements['linux-cachyos']))
        self.assertIn(' lsm=landlock,lockdown,yama,apparmor,bpf ', replacements['linux-cachyos-lts'])
        self.assertIn(' lsm=landlock,yama,apparmor,bpf ', replacements['linux-cachyos-lts-fallback'])
        self.assertIn(' acpi_osi="Windows 2020" ', replacements['linux-cachyos'])
        self.assertIn('initrd=/amd-ucode.img', overrides['linux-cachyos'])
        self.assertIn('KERNEL_CMDLINE[linux-cachyos-lts-fallback]', block)
        with patch.object(limine, 'native_cmdline', side_effect=overrides.__getitem__):
            repeated, _, _, _, second = limine.plan_install(
                updated, MACHINE, KERNEL_LSMS, 'linux-cachyos', NORMAL)
        self.assertEqual(repeated, updated)
        self.assertEqual(second, {})
        upgraded = updated.replace('vmlinuz#hash', 'vmlinuz#upgrade')
        self.assertEqual(limine.plan_restore(upgraded, MACHINE, originals, replacements),
                         MENU.replace('vmlinuz#hash', 'vmlinuz#upgrade'))

    def test_cachyos_installer_marks_the_os_above_the_first_heading(self):
        menu = MENU.replace('/CachyOS\n  comment: machine-id=' + MACHINE + ' order-priority=50\n',
                            'comment: machine-id=' + MACHINE + '\n/+CachyOS\n')
        updated, _, originals, replacements, _ = self.plan(menu)
        self.assertIn('comment: machine-id=' + MACHINE + '\n/+CachyOS\n', updated)
        self.assertIn(entry('linux-cachyos', SNAPSHOT, '///'), updated)
        self.assertIn('/Other OS\n' + entry('linux-cachyos', 'root=UUID=foreign', '//'), updated)
        self.assertEqual(len(replacements), 3)
        self.assertEqual(limine.plan_restore(updated, MACHINE, originals, replacements), menu)

    def test_global_identity_cannot_claim_an_explicitly_foreign_first_entry(self):
        menu = MENU.replace('/CachyOS\n  comment: machine-id=' + MACHINE + ' order-priority=50\n',
                            'comment: machine-id=' + MACHINE + '\n/+Foreign\n'
                            '  comment: machine-id=' + 'cd' * 16 + '\n')
        with self.assertRaisesRegex(ValueError, 'Cannot identify the installed OS menu'):
            self.plan(menu)

    def test_refuses_missing_encryption_and_root_even_if_source_matches_menu(self):
        for lost in ('rd.luks.uuid=111 ', 'rootflags=subvol=/@ ', 'root=/dev/mapper/encrypted '):
            modified = NORMAL.replace(lost, '')
            with self.subTest(lost=lost), self.assertRaisesRegex(ValueError, 'running root or encryption'):
                self.plan(MENU.replace(NORMAL, modified), native={'linux-cachyos': modified})

    def test_rejects_source_that_would_drop_recovery_initrd_args(self):
        with self.assertRaisesRegex(ValueError, 'differ from the installed entry'):
            self.plan(native={'linux-cachyos': NORMAL, 'linux-cachyos-lts': LTS,
                              'linux-cachyos-lts-fallback': 'loglevel=5'})

    def test_preserves_current_security_policy_or_refuses_conflicts(self):
        for options in ('apparmor=0', 'lsm=selinux,bpf', 'security=selinux', 'lsm=yama lsm=bpf'):
            with self.subTest(options=options), self.assertRaises(ValueError):
                limine.enable(f'{NORMAL} {options}', LSMS)

    def test_persistent_readback_failure_restores_defaults_and_leaves_boot_menu_intact(self):
        updated, block, _, _, overrides = self.plan()
        with tempfile.TemporaryDirectory() as tmp:
            defaults, menu, journal = (Path(tmp) / name for name in ('defaults', 'limine.conf', 'journal'))
            defaults.write_text('configured')
            menu.write_text(MENU)
            pending = {'before': ['configured', MENU], 'after': ['configured' + block, updated],
                       'verify': overrides, 'keep': {'installed': True}}
            journal.write_text(json.dumps(pending))

            def publish(path, text):
                path.write_text(text)

            with patch.object(limine, 'DEFAULTS', defaults), \
                    patch.object(limine, 'read_config', side_effect=lambda path, **_: path.read_text()), \
                    patch.object(limine, 'publish', side_effect=publish), \
                    patch.object(limine, 'native_cmdline', return_value='apparmor=1'), \
                    patch.object(limine, 'command') as command:
                with self.assertRaisesRegex(ValueError, 'complete command line'):
                    limine.finish(journal, pending, menu, False)
            command.assert_not_called()
            self.assertEqual(defaults.read_text(), 'configured')
            self.assertEqual(menu.read_text(), MENU)
            self.assertEqual(json.loads(journal.read_text()), pending)

    def test_interrupted_defaults_write_can_pass_preflight_and_resume(self):
        updated, block, originals, replacements, overrides = self.plan()
        with tempfile.TemporaryDirectory() as tmp:
            state = Path(tmp)
            defaults, menu, journal = (state / name for name in ('defaults', 'limine.conf', 'limine.json'))
            defaults.write_text('configured' + block)
            menu.write_text(MENU)
            identity = [str(menu), MACHINE, 'A1B2-C3D4']
            record = {'version': 1, 'identity': identity, 'block': block,
                      'originals': originals, 'replacements': replacements}
            pending = {'action': 'install', 'before': ['configured', MENU],
                       'after': ['configured' + block, updated], 'verify': overrides, 'keep': record}
            journal.write_text(json.dumps({'version': 1, 'identity': identity, 'pending': pending}))

            def atomic(path, content, mode=0o600):
                path.write_text(content)

            with patch.object(limine, 'DEFAULTS', defaults), \
                    patch.object(limine, 'BOOT_LOCK', state / 'lock'), \
                    patch.object(limine.os, 'geteuid', return_value=0), \
                    patch.object(limine, 'protected', side_effect=lambda path, *_: path.stat()), \
                    patch.object(limine, 'safe_parents'), \
                    patch.object(limine, 'atomic', side_effect=atomic), \
                    patch.object(limine, 'discover', return_value=(menu, identity[2], False)), \
                    patch.object(limine, 'machine_id', return_value=MACHINE), \
                    patch.object(limine, 'native_cmdline', side_effect=overrides.__getitem__), \
                    patch.object(limine, 'installation_plan', side_effect=AssertionError('pending transition')):
                limine.check(state, KERNEL_LSMS)
                self.assertEqual(menu.read_text(), MENU)
                limine.manage('install', state, KERNEL_LSMS)
            self.assertEqual(menu.read_text(), updated)
            self.assertEqual(json.loads(journal.read_text()), record)
