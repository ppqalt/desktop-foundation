import importlib.machinery
import importlib.util
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
loader = importlib.machinery.SourceFileLoader('boot_optimize', str(ROOT / 'scripts/boot-optimize'))
spec = importlib.util.spec_from_loader(loader.name, loader)
module = importlib.util.module_from_spec(spec)
loader.exec_module(module)


class BootOptimizationTests(unittest.TestCase):
    def test_hidden_limine_menu_preserves_entries_and_defaults(self):
        entries = '/+CachyOS\r\n//Linux\r\n    cmdline: quiet rw\r\n//Snapshots\r\n'
        before = '# boot\r\nTIMEOUT: 5\r\nquiet: no\r\nremember_last_entry: yes\r\n'
        old, new, rest = module.limine_header(before + entries)
        self.assertEqual((old, rest), (before, entries))
        self.assertEqual(new, 'timeout: 1\r\nquiet: yes\r\n# boot\r\nremember_last_entry: yes\r\n')
        self.assertEqual(module.limine_header(new + rest), (new, new, entries))

    def test_hidden_limine_menu_refuses_ambiguous_config(self):
        for menu in ('timeout: 5', 'quiet: no\nquiet: yes\n/Linux',
                     '/Linux\n timeout: 0', '/Linux\n path: boot():/df-unified/image'):
            with self.assertRaises(ValueError):
                module.limine_header(menu)

    def test_quiet_restore_keeps_new_snapshots(self):
        with patch.object(sys, 'path', [str(ROOT / 'scripts'), *sys.path]):
            import apparmor_limine as boot
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            menu = base / 'limine.conf'
            original = 'timeout: 4\nremember_last_entry: yes\n/Linux\n'
            menu.write_text(original)
            with (patch.object(module, 'STATE', base / 'state'),
                  patch.object(boot, 'BOOT_LOCK', base / 'lock'),
                  patch.object(boot, 'DEFAULTS', base / 'defaults'),
                  patch.object(boot, 'discover', return_value=(menu, 'uuid', False)),
                  patch.object(boot, 'machine_id', return_value='machine'),
                  patch.object(boot, 'running_loader', return_value='Limine 12.11.1'),
                  patch.object(boot, 'safe_parents'),
                  patch.object(boot, 'protected', side_effect=lambda path: path.stat()),
                  patch.object(boot, 'atomic', side_effect=lambda path, text, *args: path.write_text(text))):
                module.quiet_limine('limine-update')
                module.quiet_limine('limine-update')
                self.assertTrue(menu.read_text().startswith('timeout: 1\nquiet: yes\n'))
                menu.write_text(menu.read_text() + '/Snapshots\n//New\n')
                module.quiet_limine('limine-restore')
                module.quiet_limine('limine-update')
                self.assertEqual(menu.read_text(), original + '/Snapshots\n//New\n')
                self.assertFalse((base / 'limine-quiet.json').exists())

    def test_full_timer_override_preserves_calendar_and_persistence(self):
        before = '[Unit]\nWants=network-online.target\nAfter=network-online.target\n[Timer]\nOnCalendar=daily\nRandomizedOffsetSec=10d\nPersistent=true\n[Install]\nWantedBy=timers.target\n'
        after = module.mirror_timer(before)
        self.assertNotIn('network-online.target', after)
        self.assertIn(before.split('[Timer]', 1)[1], after)
        with self.assertRaises(ValueError):
            module.mirror_timer(before.replace('Wants=network-online.target', 'Wants=another.target'))
    def test_timeout_preserves_unrelated_policy(self):
        before = 'GRUB_TIMEOUT=\'5\'\nGRUB_DEFAULT=0\nGRUB_CMDLINE_LINUX="apparmor=1 console=tty8"\n'
        after = module.replace_timeout(before)
        self.assertEqual(after, before.replace("GRUB_TIMEOUT='5'", 'GRUB_TIMEOUT=1'))
        with self.assertRaises(ValueError):
            module.replace_timeout('GRUB_DEFAULT=0\n')

    def test_menu_rejects_lost_os_security_or_fallback(self):
        records = ('menuentry \'CachyOS\' {\nlinux /vmlinuz apparmor=1 console=tty8\n'
                   'initrd /fallback.img\n}\nmenuentry \'X-01\' {\nchainloader /external.efi\n}\n')
        before = 'set timeout=3\nset timeout_style=menu\n' + records
        after = before.replace('timeout=3', 'timeout=1')
        module.validate_menu(before, after)
        for damaged in (after.replace('apparmor=1 ', ''), after.replace('initrd /fallback.img\n', ''),
                        after.replace("menuentry 'X-01' {\n", ''), after.replace('timeout=1', 'timeout=0.25')):
            with self.assertRaises(ValueError):
                module.validate_menu(before, damaged)

    def test_failed_candidate_restores_files_and_removes_new_mask(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            base, grub, wine, state = [root / name for name in ('grub-default', 'grub.cfg', 'wine.conf', 'state')]
            base.write_text('GRUB_TIMEOUT=3\n')
            grub.write_text("set timeout=3\nmenuentry 'Recovery' {\ninitrd /fallback.img\n}\n")
            original = grub.read_text()

            def command(*args):
                if args[0] == 'grub-mkconfig':
                    Path(args[-1]).write_text('set timeout=1\nset timeout_style=menu\n')
                return ''

            with patch.object(module, 'STATE', state), patch.object(module, 'JOURNAL', state / 'manifest.json'), \
                    patch.object(module, 'GRUB', grub), patch.object(module, 'WINE', wine), \
                    patch.object(module, 'plan', return_value={base: 'GRUB_TIMEOUT=1\n', wine: None}), \
                    patch.object(module, 'run', side_effect=command), patch.object(module.os, 'geteuid', return_value=0), \
                    patch.object(sys, 'argv', ['boot-optimize', 'install']):
                with self.assertRaisesRegex(ValueError, 'lost/changed'):
                    module.main()
            self.assertEqual(base.read_text(), 'GRUB_TIMEOUT=3\n')
            self.assertEqual(grub.read_text(), original)
            self.assertFalse(wine.is_symlink())
            self.assertFalse(state.exists())
