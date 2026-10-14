"""Root-helper policy tests use an isolated filesystem and mocked system calls."""
from pathlib import Path
import runpy
import subprocess
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
MODULE = runpy.run_path(str(ROOT / 'scripts/system-setup'))


class SystemInstallerPolicy(unittest.TestCase):
    def test_preserved_provider_never_replaces_pam_or_installs_oo7_helper(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            system = base / 'system'
            state = base / 'journal'
            state.mkdir()

            def path(value):
                value = Path(value)
                return system / str(value).lstrip('/') if str(value).startswith(('/etc/', '/usr/', '/var/')) else value

            files = {'/etc/greetd/config.toml': b'old greeter config',
                     '/etc/pam.d/greetd': b'custom credential PAM',
                     MODULE['HELPER']: b'preexisting helper',
                     '/usr/share/wayland-sessions/niri.desktop': b'[Desktop Entry]'}
            for name, content in files.items():
                target = path(name)
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)

            def atomic(target, content, mode):
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(content)
                target.chmod(mode)

            result = subprocess.CompletedProcess([], 0, 'kind = "matrix"', '')
            with patch.dict(MODULE['perform'].__globals__, {'STATE': state, 'Path': path,
                            'secure_parents': lambda target: None, 'atomic': atomic}), \
                    patch.object(MODULE['subprocess'], 'run', return_value=result) as run:
                MODULE['perform']('install', 'preserve')
            self.assertEqual(path('/etc/pam.d/greetd').read_bytes(), b'custom credential PAM')
            self.assertEqual(path(MODULE['HELPER']).read_bytes(), b'preexisting helper')
            self.assertEqual(path('/etc/greetd/config.toml').read_bytes(), (ROOT / 'session/greetd/config.toml').read_bytes())
            self.assertTrue((state / 'manifest.json').is_file())
            self.assertEqual(run.call_args_list[0].args[0], ['pacman', '-T', 'greetd', 'greetd-tuigreet', 'niri'])
            self.assertFalse(any('restart' in call.args[0] or 'oo7' in call.args[0] for call in run.call_args_list))
