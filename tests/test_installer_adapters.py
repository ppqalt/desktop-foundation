"""Installer adoption hooks use private paths and mocked session inspection."""
import importlib.machinery
import importlib.util
import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
import subprocess
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import session_units
import deploy

loader = importlib.machinery.SourceFileLoader('installer_adapter_doctor', str(ROOT / 'scripts/doctor'))
spec = importlib.util.spec_from_loader(loader.name, loader)
doctor = importlib.util.module_from_spec(spec)
loader.exec_module(doctor)


class InstallerAdapters(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.config, self.state, self.data = [self.base / p for p in ['config', 'state', 'data']]
        env = patch.dict(os.environ, {'HOME': str(self.base), 'XDG_CONFIG_HOME': str(self.config),
                                    'XDG_STATE_HOME': str(self.state), 'XDG_DATA_HOME': str(self.data)})
        env.start(); self.addCleanup(env.stop)

    def targets(self, **options):
        return session_units.targets(ROOT, self.config, self.state, self.data, **options)

    def test_preserve_keeps_existing_provider_descriptors_and_legacy_journal(self):
        sentinels = [
            self.config / 'autostart/gnome-keyring-secrets.desktop',
            self.config / 'systemd/user/gnome-keyring-daemon.service',
            self.data / 'dbus-1/services/org.freedesktop.secrets.service',
            self.state / 'manifest.json',
        ]
        for path in sentinels:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(json.dumps({'root': '/existing/owner', 'entries': []})
                            if path.name == 'manifest.json' else 'existing personal configuration\n')
        original = {p: p.read_bytes() for p in sentinels}
        paths = dict(self.targets(keyring='preserve'))
        for path, content in original.items():
            self.assertEqual(path.read_bytes(), content)
            self.assertNotIn(path, paths)
        self.assertNotIn(self.config / 'systemd/user/default.target.wants/oo7-daemon.service', paths)
        self.assertEqual(paths[self.config / 'desktop-foundation/keyring-provider.json'],
                         self.state / 'keyring-provider.json')
        self.assertEqual(json.loads((self.state / 'keyring-provider.json').read_text()),
                         {'version': 1, 'mode': 'preserve'})

    def test_dry_run_is_read_only_for_both_provider_policies(self):
        for mode in ['preserve', 'oo7']:
            self.targets(keyring=mode, write=False)
            self.assertEqual(list(self.base.iterdir()), [])

    def test_deploy_forwards_preserve_without_publishing_paths(self):
        with patch.multiple(deploy, CONFIG=self.config, STATE=self.state, DATA=self.data), \
                patch.object(sys, 'argv', ['deploy', 'install', '--dry-run', '--keyring', 'preserve']), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            deploy.main()
        self.assertIn('keyring-provider.json', output.getvalue())
        self.assertNotIn('gnome-keyring', output.getvalue())
        self.assertNotIn('org.freedesktop.secrets', output.getvalue())
        self.assertEqual(list(self.base.iterdir()), [])

    def test_structured_deploy_plan_is_read_only(self):
        with patch.multiple(deploy, CONFIG=self.config, STATE=self.state, DATA=self.data), \
                patch.object(sys, 'argv', ['deploy', 'install', '--dry-run', '--json', '--keyring', 'preserve']), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            deploy.main()
        paths = json.loads(output.getvalue())
        self.assertTrue(paths)
        self.assertTrue(all(set(item) == {'path', 'source'} for item in paths))
        self.assertTrue(all(Path(item['path']).is_absolute() for item in paths))
        self.assertEqual(list(self.base.iterdir()), [])

    def test_new_transaction_backup_names_do_not_reuse_retained_recovery_backups(self):
        self.state.mkdir(); self.config.mkdir()
        original = self.config / 'existing-config'; original.write_text('current user config')
        retained = self.state / 'backup-0'; retained.write_text('retained previous recovery')
        with patch.multiple(deploy, CONFIG=self.config, STATE=self.state, DATA=self.data), \
                patch.object(sys, 'argv', ['deploy', 'install', '--backup-prefix', 'transaction-new', '--keyring', 'preserve']), \
                patch.object(deploy, 'require_native_backends'), patch('theme_runtime.ensure'), \
                patch('local_ai_launcher.targets', return_value=[]), patch('session_units.targets', return_value=[]), \
                patch.object(deploy, 'common_targets', return_value=[(original, ROOT / 'shell')]), \
                patch.object(deploy.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)), \
                contextlib.redirect_stdout(io.StringIO()):
            deploy.main()
        entries = json.loads((self.state / 'manifest.json').read_text())['entries']
        entry = next(e for e in entries if e['path'] == str(original))
        self.assertIn('backup-transaction-new-', entry['backup'])
        self.assertEqual(Path(entry['backup']).read_text(), 'current user config')
        self.assertEqual(retained.read_text(), 'retained previous recovery')

    def test_engine_failure_retains_partial_manifest_and_original_backups(self):
        self.state.mkdir(); self.config.mkdir()
        backup = self.state / 'old-backup'; backup.write_text('original before Foundation')
        old = self.config / 'old-managed'; old.symlink_to('/existing/managed/source')
        journal = {'root': str(ROOT), 'entries': [{
            'path': str(old), 'source': '/existing/managed/source',
            'backup': str(backup), 'original': deploy.fingerprint(backup),
        }]}
        (self.state / 'manifest.json').write_text(json.dumps(journal))
        original_symlink = Path.symlink_to

        def failing_symlink(path, *args, **kwargs):
            if path.name == 'new-failure':
                raise OSError('isolated publication failure')
            return original_symlink(path, *args, **kwargs)

        with patch.multiple(deploy, CONFIG=self.config, STATE=self.state, DATA=self.data), \
                patch.object(sys, 'argv', ['deploy', 'install', '--no-auto-restore', '--keyring', 'preserve']), \
                patch.object(deploy, 'require_native_backends'), \
                patch('theme_runtime.ensure'), patch('local_ai_launcher.targets', return_value=[]), \
                patch('session_units.targets', return_value=[]), \
                patch.object(deploy, 'common_targets', return_value=[(self.config / 'new-failure', ROOT / 'shell')]), \
                patch.object(deploy.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)), \
                patch.object(Path, 'symlink_to', failing_symlink), \
                patch.object(deploy, 'restore', side_effect=AssertionError('must not restore pre-Foundation baseline')), \
                contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaisesRegex(OSError, 'isolated publication failure'):
                deploy.main()
        saved = json.loads((self.state / 'manifest.json').read_text())
        self.assertEqual(saved['entries'][0], journal['entries'][0])
        self.assertGreater(len(saved['entries']), 1)
        self.assertEqual(backup.read_text(), 'original before Foundation')
        self.assertEqual(old.readlink(), Path('/existing/managed/source'))
        self.assertTrue((self.config / 'niri/config.kdl').is_symlink())

    def test_legacy_oo7_targets_retained_and_policy_generation_is_idempotent(self):
        targets = dict(self.targets())
        self.assertIn(self.data / 'dbus-1/services/org.freedesktop.secrets.service', targets)
        self.assertEqual(targets[self.config / 'systemd/user/gnome-keyring-daemon.service'], Path('/dev/null'))
        policy = self.state / 'keyring-provider.json'
        stamp = policy.stat().st_mtime_ns
        self.assertEqual(targets, dict(self.targets()))
        self.assertEqual(stamp, policy.stat().st_mtime_ns)
        self.assertEqual(doctor.keyring_mode(), 'oo7')

    def test_invalid_provider_policy_fails_before_generation(self):
        with self.assertRaises(ValueError): self.targets(keyring='unknown')
        self.assertEqual(list(self.base.iterdir()), [])

    def policy(self, value):
        path = self.config / 'desktop-foundation/keyring-provider.json'
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(json.dumps(value))
        return path

    def test_doctor_policy_legacy_preserve_and_malformed_records(self):
        self.assertEqual(doctor.keyring_mode(), 'oo7')
        self.policy({'version': 1, 'mode': 'preserve'})
        self.assertEqual(doctor.keyring_mode(), 'preserve')
        for value in [{'version': True, 'mode': 'oo7'}, {'version': 1, 'mode': []},
                      {'version': 1, 'mode': 'oo7', 'extra': 1}]:
            self.policy(value)
            with self.assertRaises(ValueError): doctor.keyring_mode()
        path = self.policy({}); path.unlink(); path.symlink_to(self.state / 'absent.json')
        with self.assertRaises(ValueError): doctor.keyring_mode()

    def test_preserved_secret_service_check_never_requires_oo7_or_reads_secrets(self):
        with patch.object(doctor, 'run', side_effect=[(0, 'b true'), (0, 'ao 0')]) as run:
            reports = []
            doctor.check_keyring(lambda *args, **kwargs: reports.append((args, kwargs)),
                                 self.data, 'preserve')
        self.assertTrue(reports[0][0][0])
        self.assertEqual(len(run.call_args_list), 2)
        self.assertEqual(run.call_args_list[0].args[-3:],
                         ('NameHasOwner', 's', 'org.freedesktop.secrets'))
        self.assertEqual(run.call_args_list[1].args[-1], 'Collections')
        self.assertNotIn('systemctl', str(run.call_args_list))

    def test_missing_preserved_provider_warns_before_login_and_fails_live(self):
        with patch.object(doctor, 'run', return_value=(0, 'b false')) as run:
            for installation in [False, True]:
                reports = []
                doctor.check_keyring(lambda *args, **kwargs: reports.append((args, kwargs)),
                                     self.data, 'preserve', installation=installation)
                self.assertFalse(reports[0][0][0])
                self.assertEqual(reports[0][1]['warning'], installation)
        self.assertEqual(run.call_count, 2)

    def test_preserve_session_does_not_diagnose_an_oo7_competitor(self):
        self.policy({'version': 1, 'mode': 'preserve'})

        def query(*arguments):
            self.assertNotIn('oo7-daemon.service', arguments)
            self.assertNotIn('gnome-keyring-d', arguments)
            if arguments[0] == 'busctl':
                return 0, 'b true' if 'NameHasOwner' in arguments else 'ao 0'
            if arguments[0] == 'quickshell':
                if 'list' in arguments:
                    return 0, '[{}]'
                return 0, json.dumps({'ready': True, 'backend': 'niri', 'backendDiagnostics': {
                    'keyboardLayouts': {'names': ['Finnish']}, 'configFailed': False,
                }})
            if arguments[0] == 'gsettings':
                return 0, "'prefer-dark'"
            if arguments[0] == 'pgrep':
                return 0, '123'
            if '--property=FragmentPath' in arguments:
                return 0, str(self.config / 'systemd/user/desktop-foundation-wallpaper.service')
            if 'is-enabled' in arguments:
                return 0, 'enabled'
            if 'is-active' in arguments:
                return 0, 'active'
            return 0, ''

        with patch.dict(os.environ, {'NIRI_SOCKET': '/private/fixture.sock', 'WAYLAND_DISPLAY': 'fixture',
                                     'XDG_CURRENT_DESKTOP': 'niri', 'XDG_RUNTIME_DIR': str(self.base)}), \
                patch.object(doctor.shutil, 'which', return_value='/private/fake-tool'), \
                patch.object(doctor, 'run', side_effect=query), contextlib.redirect_stdout(io.StringIO()):
            self.assertFalse(doctor.session_main())


if __name__ == '__main__':
    unittest.main()
