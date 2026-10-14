"""CLI integration with fake executables; never acts on the real desktop."""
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
import application_roles
BINARY = ROOT / 'native/foundation/target/debug/desktop-foundationctl'


class Backend(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(); self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / 'checkout'
        self.bin = self.base / 'bin'
        self.data = self.base / 'data'
        self.state = self.base / 'state'
        self.runtime = self.base / 'runtime'
        for path in [self.root / 'config', self.root / 'scripts', self.bin, self.data / 'applications', self.state, self.runtime]:
            path.mkdir(parents=True)
        self.env = dict(os.environ, PATH=str(self.bin) + os.pathsep + os.environ['PATH'],
                        HOME=str(self.base), XDG_DATA_HOME=str(self.data), XDG_DATA_DIRS='',
                        XDG_STATE_HOME=str(self.state), XDG_RUNTIME_DIR=str(self.runtime),
                        DF_FAKE_LOG=str(self.base / 'commands.jsonl'))
        self.roles = {}
        for name in ['terminal', 'browser', 'files', 'pdf', 'image', 'text', 'personalBrowser']:
            executable = 'df-test-' + name
            desktop = executable + '.desktop'
            self.fake(executable)
            (self.data / 'applications' / desktop).write_text('[Desktop Entry]\nType=Application\nName[fi]=Testi\nExec="' + str(self.bin / executable) + '" %U\n')
            self.roles[name] = dict(package='test-package', executable=executable, desktop=desktop, mimes=[])
        (self.root / 'config/application-roles.json').write_text(json.dumps(self.roles))
        self.fake('launch', directory=self.root / 'scripts')
        self.fake('session-exit', directory=self.root / 'scripts')

    def fake(self, name, body='pass', directory=None):
        file = (directory or self.bin) / name
        file.write_text('#!/usr/bin/env python3\nimport json,os,sys\nwith open(os.environ["DF_FAKE_LOG"], "a") as f: f.write(json.dumps(sys.argv) + "\\n")\n' + body + '\n')
        file.chmod(0o755)
        return file

    def invoke(self, *args, check=True):
        return subprocess.run([str(BINARY), '--root', str(self.root), *args], env=self.env,
                              capture_output=True, text=True, check=check, timeout=12)

    def calls(self):
        file = self.base / 'commands.jsonl'
        return [json.loads(line) for line in file.read_text().splitlines()] if file.exists() else []

    def volume_fakes(self, default='earbuds', sinks=None, extra_write=''):
        sinks = sinks or [('earbuds', False, 'running', [.8, .8])]
        graph = [{'id': 1, 'type': 'PipeWire:Interface:Metadata', 'metadata': [
            {'key': 'default.audio.sink', 'value': {'name': default}}]}]
        for index, (name, virtual, status, levels) in enumerate(sinks, 20):
            graph.append({'id': index, 'type': 'PipeWire:Interface:Node', 'info': {
                'state': status, 'props': {'node.name': name, 'object.serial': index + 1000,
                    'media.class': 'Audio/Sink', 'node.virtual': virtual},
                'params': {'Props': [{'channelVolumes': [level ** 3 for level in levels], 'mute': True}]}}})
        graph.append({'id': 0, 'type': 'PipeWire:Interface:Core', 'info': {'cookie': 1234}})
        path = self.base / 'audio-graph.json'
        path.write_text(json.dumps(graph))
        self.env['DF_FAKE_GRAPH'] = str(path)
        self.fake('pw-dump', 'print(open(os.environ["DF_FAKE_GRAPH"]).read())')
        self.fake('pactl', '''
path=os.environ['DF_FAKE_GRAPH']
with open(path) as source: graph=json.load(source)
sink=next(node for node in graph if node.get('info',{}).get('props',{}).get('node.name')==sys.argv[2])
sink['info']['params']['Props'][0]['channelVolumes']=[(float(arg.removesuffix('%'))/100)**3 for arg in sys.argv[3:]]
''' + extra_write + '''
with open(path,'w') as output: json.dump(graph,output)
''')
        self.fake('quickshell')
        self.fake('notify-send')
        return path

    def test_role_launch_matches_existing_validation_and_profile_selection(self):
        for personal in [False, True]:
            journal = self.state / 'desktop-foundation/application-roles.json'
            journal.parent.mkdir(exist_ok=True)
            journal.write_text(json.dumps({'profile': 'personal' if personal else 'core', 'entries': {}}))
            for name in ['terminal', 'browser', 'files']:
                with patch.dict(os.environ, self.env), patch.object(application_roles, 'ROOT', self.root):
                    role = application_roles.roles(personal)[name]
                    application_roles.validate_role(name, role)
                    expected = [str(self.root / 'scripts/launch'), role['executable']]
                    expected += {'files': [str(self.base)]}.get(name, [])
                self.assertEqual(json.loads(self.invoke('apps', 'launch', name, '--check').stdout), expected)
        self.assertEqual(self.calls(), [])

    def test_invalid_role_metadata_and_corrupt_profile_are_reported_before_execution(self):
        desktop = self.data / 'applications' / self.roles['browser']['desktop']
        desktop.write_text('[Desktop Entry]\nType=Application\nExec=sh -c browser\n')
        self.assertIn('differs', self.invoke('apps', 'launch', 'browser', check=False).stderr)
        journal = self.state / 'desktop-foundation/application-roles.json'
        journal.parent.mkdir(); journal.write_text('invalid')
        self.assertIn('Invalid state JSON', self.invoke('apps', 'launch', 'terminal', check=False).stderr)
        self.assertEqual(self.calls(), [])

    def test_registry_is_typed_and_power_plans_never_execute(self):
        self.fake('wpctl'); self.fake('systemctl')
        catalog = json.loads(self.invoke('actions', 'list').stdout)
        self.assertEqual(len(catalog), 9)
        self.assertTrue(all(action['available'] for action in catalog))
        self.assertEqual(next(a for a in catalog if a['id'] == 'power.reboot')['invocation_policy'], 'session-change')
        for action in ['suspend', 'reboot', 'poweroff', 'logout']:
            expected = [str(self.root / 'scripts/session-exit')] if action == 'logout' else ['systemctl', action]
            self.assertEqual(json.loads(self.invoke('power', '--check', action).stdout), expected)
            self.assertEqual(json.loads(self.invoke('actions', 'plan', 'power.' + action).stdout), expected)
        self.assertNotEqual(self.invoke('actions', 'invoke', 'power.reboot;touch', check=False).returncode, 0)
        self.assertEqual(self.calls(), [])

    def test_volume_native_osd_and_fallback_keep_steps_and_pinned_output(self):
        self.volume_fakes()
        self.invoke('volume', 'up')
        calls = self.calls()
        self.assertEqual([Path(call[0]).name for call in calls], ['pw-dump', 'pactl', 'pw-dump', 'quickshell'])
        self.assertEqual(calls[1][1:], ['set-sink-volume', 'earbuds', '83.000000%', '83.000000%'])
        self.assertEqual(calls[3][1:], ['ipc', '--path', str(self.root / 'shell'), 'call', 'foundation', 'showVolume', '83', 'true'])
        self.fake('quickshell', 'sys.exit(1)')
        self.invoke('volume', 'down')
        calls = self.calls()
        self.assertEqual(calls[-4][1:], ['set-sink-volume', 'earbuds', '80.000000%', '80.000000%'])
        self.assertEqual(calls[-1][1:], ['--app-name', 'desktop-foundation-volume', '--hint',
                                     'string:x-canonical-private-synchronous:desktop-foundation-volume',
                                     '--expire-time', '1500', 'Muted · 80%'])

    def test_volume_uses_playback_path_and_leaves_effects_default_untouched(self):
        path = self.volume_fakes('jamesdsp_sink', [
            ('jamesdsp_sink', True, 'running', [1, 1]),
            ('earbuds', False, 'running', [.98, .49])])
        self.invoke('volume', 'up')
        command = self.calls()[1]
        self.assertEqual(command[1:], ['set-sink-volume', 'earbuds', '100.000000%', '50.000000%'])
        graph = json.loads(path.read_text())
        self.assertEqual(graph[0]['metadata'][0]['value']['name'], 'jamesdsp_sink')
        self.assertEqual(graph[1]['info']['params']['Props'][0]['channelVolumes'], [1, 1])

    def test_volume_replaced_sink_never_shows_stale_osd_or_repeats_write(self):
        self.volume_fakes(extra_write="sink['info']['props']['object.serial']+=1")
        result = self.invoke('volume', 'up', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('changed during volume adjustment', result.stderr)
        self.assertEqual([Path(call[0]).name for call in self.calls()], ['pw-dump', 'pactl', 'pw-dump'])
        self.assertFalse((self.runtime / 'desktop-foundation-volume-revision').exists())

    def test_volume_service_restart_with_reused_serial_is_detected(self):
        self.volume_fakes(extra_write="graph[-1]['info']['cookie']+=1")
        result = self.invoke('volume', 'up', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('changed during volume adjustment', result.stderr)
        self.assertEqual(len(self.calls()), 3)

    def test_volume_concurrent_repeats_apply_every_step_and_show_final_value(self):
        from concurrent.futures import ThreadPoolExecutor
        path = self.volume_fakes(sinks=[('earbuds', False, 'running', [.4, .4])])
        self.fake('quickshell', 'import time; time.sleep(.08)')
        with ThreadPoolExecutor(max_workers=8) as pool:
            results = list(pool.map(lambda _: self.invoke('volume', 'up'), range(8)))
        self.assertTrue(all(result.returncode == 0 for result in results))
        graph = json.loads(path.read_text())
        self.assertAlmostEqual(graph[1]['info']['params']['Props'][0]['channelVolumes'][0] ** (1 / 3), .64)
        feedback = json.loads((self.runtime / 'desktop-foundation-volume-feedback.json').read_text())
        self.assertEqual(feedback, {'revision': 8, 'percent': 64, 'muted': True})
        osd = [call for call in self.calls() if Path(call[0]).name == 'quickshell']
        self.assertEqual(osd[-1][-2:], ['64', 'true'])

    def test_volume_unchanged_readback_is_not_success(self):
        self.volume_fakes(extra_write="sink['info']['params']['Props'][0]['channelVolumes']=[.8**3,.8**3]")
        result = self.invoke('volume', 'up', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('not reflected by the audio service', result.stderr)
        self.assertEqual(len(self.calls()), 3)

    def test_volume_ambiguous_effects_route_never_writes_a_random_sink(self):
        self.volume_fakes('jamesdsp_sink', [
            ('jamesdsp_sink', True, 'running', [1, 1]),
            ('earbuds', False, 'running', [.4, .4]),
            ('speakers', False, 'running', [.7, .7])])
        result = self.invoke('volume', 'down', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('ambiguous', result.stderr)
        self.assertEqual(len(self.calls()), 1)

    def test_volume_failure_does_not_show_stale_osd(self):
        self.fake('pw-dump', 'print("sink unavailable", file=sys.stderr); sys.exit(1)')
        self.fake('quickshell'); self.fake('notify-send')
        result = self.invoke('volume', 'up', check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn('sink unavailable', result.stderr)
        self.assertEqual(len(self.calls()), 1)

    def test_browser_launch_uses_native_new_window_without_an_explicit_url(self):
        self.invoke('apps', 'launch', 'browser')
        self.assertEqual(self.calls(), [[str(self.root / 'scripts/launch'), 'df-test-browser']])

    def test_non_utf8_command_is_reported_without_a_panic(self):
        result = subprocess.run([str(BINARY), b'\xff'], capture_output=True)
        self.assertEqual(result.returncode, 1)
        self.assertIn(b'valid UTF-8', result.stderr)
        self.assertNotIn(b'panicked', result.stderr)
