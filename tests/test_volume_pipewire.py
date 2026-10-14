"""Real PipeWire/Pulse volume ABI in a private synthetic graph, never live audio.

The fixture loads only explicit null sinks. It cannot discover ALSA/BlueZ devices,
connect to the session bus, invoke a live Quickshell, or use inherited audio sockets.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
BINARY = ROOT / 'native/foundation/target/debug/desktop-foundationctl'
TOOLS = ['pipewire', 'pactl', 'pw-dump', 'pw-metadata']

CONFIG = '''
context.properties = {
    core.daemon = true
    core.name = foundation-volume-test
    support.dbus = false
}
context.spa-libs = {
    audio.convert.* = audioconvert/libspa-audioconvert
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-spa-node-factory }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-access }
    { name = libpipewire-module-adapter }
    { name = libpipewire-module-link-factory }
    { name = libpipewire-module-protocol-pulse
      args = { server.address = [ "unix:PULSE_SOCKET" ] } }
]
context.objects = [
    { factory = metadata args = { metadata.name = default } }
    { factory = adapter args = {
        factory.name = support.null-audio-sink
        node.name = foundation-test-output
        node.virtual = false
        media.class = "Audio/Sink"
        audio.position = [ FL FR ]
    } }
    { factory = adapter args = {
        factory.name = support.null-audio-sink
        node.name = foundation-test-effects
        node.virtual = true
        monitor.channel-volumes = false
        media.class = "Audio/Sink"
        audio.position = [ FL FR ]
    } }
]
'''


@unittest.skipUnless(all(shutil.which(tool) for tool in TOOLS),
                     'isolated volume fixture requires PipeWire/Pulse tools')
class IsolatedPipewireVolume(unittest.TestCase):
    def test_real_perceptual_gain_balance_cap_mute_and_effects_default(self):
        self.assertTrue(BINARY.is_file(), 'build the Rust debug backend before running checks')
        with tempfile.TemporaryDirectory(prefix='foundation-volume-pipewire-') as directory:
            base = Path(directory)
            base.chmod(0o700)
            env = dict(os.environ)
            for name in list(env):
                if name.startswith(('PIPEWIRE_', 'PULSE_', 'SPA_')):
                    env.pop(name)
            for variable in ['HOME', 'XDG_RUNTIME_DIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME',
                             'XDG_STATE_HOME', 'XDG_DATA_HOME']:
                path = base / variable.lower()
                path.mkdir(mode=0o700)
                env[variable] = str(path)
            runtime = Path(env['XDG_RUNTIME_DIR'])
            pulse = runtime / 'pulse'
            pulse.mkdir(mode=0o700)
            fake_bin = base / 'bin'
            fake_bin.mkdir()
            osd = base / 'osd.jsonl'
            fake = fake_bin / 'quickshell'
            fake.write_text('#!' + sys.executable + '\nimport json,os,sys\n'
                            'with open(os.environ["DF_TEST_VOLUME_OSD"],"a") as output: '
                            'output.write(json.dumps(sys.argv[1:])+"\\n")\n')
            fake.chmod(0o700)
            env.update(PIPEWIRE_RUNTIME_DIR=str(runtime), PIPEWIRE_REMOTE='foundation-volume-test',
                       PULSE_RUNTIME_PATH=str(pulse), PULSE_SERVER='unix:' + str(pulse / 'native'),
                       DBUS_SESSION_BUS_ADDRESS='unix:path=' + str(base / 'absent-user-bus'),
                       DBUS_SYSTEM_BUS_ADDRESS='unix:path=' + str(base / 'absent-system-bus'),
                       DF_TEST_VOLUME_OSD=str(osd), PATH=str(fake_bin) + os.pathsep + os.environ['PATH'])
            config = base / 'foundation-volume.conf'
            config.write_text(CONFIG.replace('PULSE_SOCKET', str(pulse / 'native')))
            with (base / 'server.log').open('w') as log:
                server = subprocess.Popen(['pipewire', '-c', str(config)], env=env,
                                          stdin=subprocess.DEVNULL, stdout=log, stderr=log)
                try:
                    deadline = time.monotonic() + 3
                    while not (pulse / 'native').exists():
                        self.assertIsNone(server.poll(), (base / 'server.log').read_text())
                        self.assertLess(time.monotonic(), deadline, 'private audio socket did not start')
                        time.sleep(.01)

                    def command(*args):
                        result = subprocess.run(args, env=env, capture_output=True, text=True, timeout=5)
                        self.assertEqual(result.returncode, 0, result.stderr + result.stdout)
                        return result.stdout

                    def default(name):
                        command('pw-metadata', '-n', 'default', '0', 'default.audio.sink',
                                json.dumps({'name': name}), 'Spa:String:JSON')

                    def output():
                        graph = json.loads(command('pw-dump'))
                        return next(node for node in graph if node.get('info', {}).get('props', {})
                                    .get('node.name') == 'foundation-test-output')

                    default('foundation-test-output')
                    command('pactl', 'set-sink-volume', 'foundation-test-output', '50%', '25%')
                    command(str(BINARY), '--root', str(ROOT), 'volume', 'up')
                    props = output()['info']['params']['Props'][0]
                    self.assertAlmostEqual(props['channelVolumes'][0], .53 ** 3, delta=.00002)
                    self.assertAlmostEqual(props['channelVolumes'][1], .265 ** 3, delta=.00002)

                    default('foundation-test-effects')
                    command(str(BINARY), '--root', str(ROOT), 'volume', 'up')
                    report = json.loads(command(str(BINARY), '--root', str(ROOT), 'volume', 'diagnose'))
                    self.assertEqual(report['default_sink'], 'foundation-test-effects')
                    self.assertEqual(report['selected_sink'], 'foundation-test-output')
                    self.assertFalse(report['audible_loudness_verified'])
                    effects = next(sink for sink in report['sinks'] if sink['virtual'])
                    self.assertEqual(effects['volume']['percent'], 100)

                    command('pactl', 'set-sink-volume', 'foundation-test-output', '98%', '49%')
                    command(str(BINARY), '--root', str(ROOT), 'volume', 'up')
                    props = output()['info']['params']['Props'][0]
                    self.assertAlmostEqual(props['channelVolumes'][0], 1, delta=.00002)
                    self.assertAlmostEqual(props['channelVolumes'][1], .5 ** 3, delta=.00002)
                    command('pactl', 'set-sink-mute', 'foundation-test-output', '1')
                    command(str(BINARY), '--root', str(ROOT), 'volume', 'down')
                    self.assertTrue(output()['info']['params']['Props'][0]['mute'])
                    calls = [json.loads(line) for line in osd.read_text().splitlines()]
                    self.assertEqual([call[-2:] for call in calls],
                                     [['53', 'false'], ['56', 'false'], ['100', 'false'], ['97', 'true']])
                finally:
                    server.terminate()
                    try:
                        server.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait(timeout=3)
