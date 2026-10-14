"""Compatibility adapters are read-only or delegate to the shared Rust engine."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
import install_engine as installer
import deploy


class InstallerCompatibility(unittest.TestCase):
    def test_default_install_delegates_without_selecting_optional_modules(self):
        with patch.object(installer.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run:
            self.assertEqual(installer.main([]), 0)
        run.assert_called_once_with([str(ROOT / 'scripts/universal-install')], check=False)

    def test_install_options_forward_unchanged(self):
        options = ['update', '--no-packages', '--no-greeter', '--dry-run', '--json']
        with patch.object(installer.subprocess, 'run', return_value=subprocess.CompletedProcess([], 7)) as run:
            self.assertEqual(installer.main(options), 7)
        run.assert_called_once_with([str(ROOT / 'scripts/universal-install'), *options], check=False)

    def test_check_forwards_to_read_only_engine_operation(self):
        with patch.object(installer.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0)) as run:
            installer.main(['check'])
        self.assertEqual(run.call_args.args[0], [str(ROOT / 'scripts/universal-install'), 'check'])

    def test_addon_configuration_user_override_is_read_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / 'repo'
            (root / 'config').mkdir(parents=True)
            base = root / 'config/app-mods.json'
            base.write_text('{"spicetify":{"enabled":true},"geode":{"enabled":true}}')
            user = Path(directory) / 'config'
            (user / 'desktop-foundation').mkdir(parents=True)
            override = user / 'desktop-foundation/app-mods.json'
            override.write_text('{"geode":{"enabled":false}}')
            before = (base.read_bytes(), override.read_bytes())
            with patch.object(installer, 'ROOT', root), patch.dict(os.environ, {'XDG_CONFIG_HOME': str(user)}):
                self.assertEqual(installer.app_modifications(), ['spicetify'])
            self.assertEqual((base.read_bytes(), override.read_bytes()), before)

    def test_addon_configuration_rejects_malformed_and_unbounded_values(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'config').mkdir()
            path = root / 'config/app-mods.json'
            for value in ['[]', '{"steam":{"enabled":true}}', '{"geode":{"enabled":1}}',
                          '{"geode":{"enabled":true,"unknown":false}}', ' ' * (16 * 1024 + 1)]:
                with self.subTest(value=value[:60]):
                    path.write_text(value)
                    with patch.object(installer, 'ROOT', root), patch.dict(os.environ, {'XDG_CONFIG_HOME': str(root / 'user')}):
                        with self.assertRaises(ValueError):
                            installer.app_modifications()

    def test_broken_addon_override_is_not_silently_ignored(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / 'config').mkdir()
            (root / 'config/app-mods.json').write_text('{}')
            user = root / 'user/desktop-foundation'
            user.mkdir(parents=True)
            (user / 'app-mods.json').symlink_to(user / 'missing.json')
            with patch.object(installer, 'ROOT', root), patch.dict(os.environ, {'XDG_CONFIG_HOME': str(user.parent)}):
                with self.assertRaises(ValueError):
                    installer.app_modifications()

    def test_missing_deployment_journal_reads_roles_only(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(deploy, 'STATE', Path(directory)), patch.object(installer, 'ownership_conflicts', return_value=['role conflict']) as roles:
            self.assertEqual(installer.deployment_conflicts(), ['role conflict'])
            roles.assert_called_once_with()
            self.assertEqual(list(Path(directory).iterdir()), [])

    def test_foreign_deployment_owner_is_reported_without_restoration(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            journal = state / 'manifest.json'
            journal.write_text(json.dumps({'root': '/foreign/checkout', 'entries': []}))
            before = journal.read_bytes()
            with patch.object(deploy, 'STATE', state), patch.object(installer, 'ownership_conflicts') as roles:
                conflicts = installer.deployment_conflicts()
            self.assertIn('recorded checkout', conflicts[0])
            roles.assert_not_called()
            self.assertEqual(journal.read_bytes(), before)

    def test_changed_paths_and_role_ownership_are_reported(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            journal = state / 'manifest.json'
            journal.write_text(json.dumps({'root': str(ROOT), 'entries': [{'path': '/fixture/managed'}]}))
            before = journal.read_bytes()
            with patch.object(deploy, 'STATE', state), patch.object(deploy, 'owned', return_value=False), patch.object(installer, 'ownership_conflicts', return_value=['role']):
                self.assertEqual(installer.deployment_conflicts(), ['/fixture/managed', 'role'])
            self.assertEqual(journal.read_bytes(), before)

    def test_broken_journal_produces_diagnostic_without_modification(self):
        with tempfile.TemporaryDirectory() as directory:
            state = Path(directory)
            journal = state / 'manifest.json'
            journal.write_text('{incomplete')
            with patch.object(deploy, 'STATE', state):
                conflicts = installer.deployment_conflicts()
            self.assertIn('could not be inspected', conflicts[0])
            self.assertEqual(journal.read_text(), '{incomplete')
