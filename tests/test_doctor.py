from contextlib import redirect_stdout
import io
from pathlib import Path
import runpy
import sys
import unittest
import os
import tempfile
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / 'scripts'))
MODULE = runpy.run_path(str(ROOT / 'scripts/doctor'))


class PortalDiagnosis(unittest.TestCase):
    def test_standard_checks_mandatory_apps_without_legacy_optional_integrations(self):
        import application_roles
        import install_engine
        import theme_runtime

        def run(*arguments):
            self.assertNotIn('browser-theme', arguments)
            self.assertFalse(any('spotify-setup' in argument for argument in arguments))
            if 'NameHasOwner' in arguments: return 0, 'b true'
            if arguments[-1] == 'Collections': return 0, 'ao 0'
            if arguments[0] == 'fc-match': return 0, arguments[-1]
            if arguments[:2] == ('systemctl', 'is-enabled') and arguments[-1] == 'apparmor.service':
                return 1, 'disabled'
            if '--property=LoadState' in arguments: return 0, 'loaded'
            return 0, ''

        with tempfile.TemporaryDirectory() as temp:
            env = {'HOME': temp, 'XDG_CONFIG_HOME': temp + '/config', 'XDG_STATE_HOME': temp + '/state',
                   'XDG_DATA_HOME': temp + '/data'}
            output = io.StringIO()
            with patch.dict(os.environ, env), patch.object(sys, 'argv', ['doctor', '--standard', '--installation']), \
                    patch.dict(MODULE['main'].__globals__, {'run': run, 'keyring_mode': lambda: 'preserve'}), \
                    patch.object(application_roles, 'native', return_value={'files': {'package': 'thunar'}}), \
                    patch.object(application_roles, 'validate_role') as validate, \
                    patch.object(application_roles, 'check', return_value=[]) as check, \
                    patch.object(install_engine, 'app_modifications', side_effect=AssertionError('optional integrations are not mandatory')), \
                    patch.object(install_engine, 'deployment_conflicts', return_value=[]), \
                    patch.object(theme_runtime, 'current', return_value=None), \
                    patch('shutil.which', return_value='/fixture/tool'), redirect_stdout(output):
                MODULE['main']()
            self.assertEqual([call.args[0] for call in validate.call_args_list], ['ChatGPT', 'Vesktop'])
            check.assert_called_once_with(True)
            self.assertIn('WARN: apparmor enabled', output.getvalue())
            self.assertNotIn('Package nautilus', output.getvalue())
            self.assertIn('Package thunar', output.getvalue())

    def test_empty_instance_list_is_distinct_from_invalid_data(self):
        count = MODULE['shell_instance_count']
        self.assertEqual(count(''), 0)
        self.assertEqual(count('[]'), 0)
        self.assertEqual(count('No running instances for "/checkout with spaces/shell/shell.qml"\nUse --all to list all instances.\n'), 0)
        self.assertEqual(count('[{"pid":1}]'), 1)
        for reply in ['null', '{}', 'invalid']:
            with self.assertRaises(ValueError): count(reply)

    def test_command_failures_preserve_native_stderr(self):
        import subprocess
        with patch.dict(MODULE['run'].__globals__, {'subprocess': __import__('subprocess')}), patch('subprocess.run', return_value=subprocess.CompletedProcess([], 1, '', 'fixture failure')):
            self.assertEqual(MODULE['run']('fixture'), (1, 'fixture failure'))

    def test_unavailable_portal_actionable(self):
        def run(*args):
            if args[:3] == ('systemctl', '--user', 'is-active'):
                return (3, 'inactive') if args[-1] == 'xdg-desktop-portal.service' else (0, 'active')
            if args[:3] == ('hyprctl', '-j', 'devices'):
                return 0, '{"keyboards":[{"active_keymap":"Finnish"}]}'
            return 0, ''
        output = io.StringIO()
        with patch.dict(MODULE['main'].__globals__, {'run': run}), patch.dict('os.environ', {v: 'test' for v in ['WAYLAND_DISPLAY', 'HYPRLAND_INSTANCE_SIGNATURE', 'XDG_CURRENT_DESKTOP', 'XDG_RUNTIME_DIR']}, clear=True), redirect_stdout(output):
            self.assertTrue(MODULE['main']())
        self.assertIn('xdg-desktop-portal: inspect journalctl', output.getvalue())


    def test_missing_greetd_pam_is_actionable_without_traceback(self):
        output = io.StringIO()
        with patch.dict(MODULE['session_main'].__globals__, {'run': lambda *args: (0, '')}), patch.dict('os.environ', {'NIRI_SOCKET': 'fixture'}, clear=True), patch('pathlib.Path.read_text', side_effect=FileNotFoundError('fixture missing')), redirect_stdout(output):
            self.assertTrue(MODULE['session_main']())
        self.assertIn('greetd PAM configuration unreadable', output.getvalue())
