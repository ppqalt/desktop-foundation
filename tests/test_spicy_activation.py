"""Private compositor checks for managed bindings, strip and output refreshes."""
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest

from test_locking_qml import environment

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(os.environ.get('DF_RUN_SPICY_ACTIVATION_TESTS') == '1',
                     'explicit private compositor integration test')
class SpicyActivation(unittest.TestCase):
    def test_managed_minimize_shortcut_strip_and_coalesced_output_refresh(self):
        from PIL import Image
        for tool in ('weston', 'niri', 'quickshell'):
            self.assertIsNotNone(shutil.which(tool), tool)
        with tempfile.TemporaryDirectory(prefix='df-spicy-activation-') as temporary:
            base = Path(temporary)
            env = environment(base)
            env['DF_FOUNDATION_ROOT'] = str(base)
            children, streams = [], []

            def spawn(command, child_env, name):
                log = (base/(name+'.log')).open('w')
                streams.append(log)
                child = subprocess.Popen(command, env=child_env, stdout=log,
                                         stderr=subprocess.STDOUT, start_new_session=True)
                children.append(child)
                return child

            def wait(predicate, message, seconds=15):
                deadline = time.monotonic()+seconds
                while not predicate():
                    if time.monotonic() > deadline:
                        self.fail(message+'\n'+'\n'.join(p.read_text()[-5000:]
                                  for p in base.glob('*.log')))
                    time.sleep(.025)

            def command(arguments):
                return subprocess.check_output(['niri', 'msg', *arguments],
                                               env=env, text=True, timeout=5)

            def windows():
                return json.loads(command(['--json', 'windows']))

            def calls():
                path = base/'refresh-calls'
                return path.read_text().splitlines() if path.exists() else []

            try:
                rendered = subprocess.check_output([
                    str(ROOT/'native/foundation/target/debug/desktop-foundationctl'),
                    '--root', str(ROOT), 'render', 'niri', 'default'], env=env, text=True)
                self.assertRegex(rendered, r'Ctrl\+Shift\+F[\"]? repeat=false \{ minimize-window;')
                config = base/'niri.kdl'
                config.write_text(re.sub(r'^spawn-at-startup[^\n]*\n', '', rendered,
                                         flags=re.MULTILINE))
                spawn(['weston', '--backend=headless', '--renderer=pixman',
                       '--shell=kiosk-shell.so', '--no-config', '--socket=outer',
                       '--width=1280', '--height=800'], env, 'weston')
                wait(lambda: (base/'outer').exists(), 'Private Weston did not start')
                spawn(['niri', '--config', str(config)],
                      dict(env, WAYLAND_DISPLAY='outer'), 'niri')
                wait(lambda: any(base.glob('niri.*.sock')), 'Private Niri IPC missing')
                env['NIRI_SOCKET'] = str(next(base.glob('niri.*.sock')))
                wait(lambda: any(p for p in base.glob('wayland-*')
                                if not p.name.endswith('.lock')), 'Private Wayland missing')
                env.update(WAYLAND_DISPLAY=next(p.name for p in base.glob('wayland-*')
                                               if not p.name.endswith('.lock')),
                           QT_QPA_PLATFORM='wayland')
                (base/'shell').symlink_to(ROOT/'shell', target_is_directory=True)
                (base/'scripts').mkdir()
                worker = base/'scripts/foundation'
                worker.write_text('#!/bin/sh\necho refresh >> "$HOME/refresh-calls"\n'
                                  'test ! -e "$HOME/slow-refresh" || sleep .8\n')
                worker.chmod(0o700)
                (base/'shell.qml').write_text('''import QtQuick
import QtQuick.Window
import Quickshell
import Quickshell.Io
import "shell/adapters/niri"
ShellRoot {
 Adapter { id: adapter }
 Window { visible:true; width:640; height:360; title:"DF private minimize fixture"; color:"#00ff00" }
 IpcHandler { target:"activation"
  function topology(name:string):void { adapter.rawOutputs = {[name]: {name:name,logical:{}}}; }
  function ready():bool { return adapter.ready; }
 }
}''')
                spawn(['quickshell', '--path', str(base)], env, 'client')
                wait(lambda: any(w['title'] == 'DF private minimize fixture'
                                 for w in windows()), 'Private client missing')
                wait(lambda: len(calls()) >= 1, 'Initial output refresh was not dispatched')
                time.sleep(.2)
                before = len(calls())
                (base/'slow-refresh').touch()
                for name in ('first', 'second', 'last'):
                    subprocess.run(['quickshell', 'ipc', '--path', str(base), 'call',
                                    'activation', 'topology', name], env=env,
                                   check=True, capture_output=True, timeout=5)
                    time.sleep(.04)
                wait(lambda: len(calls()) == before+2,
                     'In-flight topology change did not receive a coalesced follow-up')
                time.sleep(1)
                self.assertEqual(len(calls()), before+2, 'Output refresh loop or duplicate request')
                window = next(w for w in windows() if w['title'] == 'DF private minimize fixture')
                self.assertFalse(window['is_minimized'])
                command(['action', 'focus-window', '--id', str(window['id'])])
                # zwp_virtual_keyboard forwards to clients, bypassing compositor
                # bindings. Exercise the configured action through real Niri IPC.
                command(['action', 'minimize-window'])
                wait(lambda: any(w['id'] == window['id'] and w['is_minimized']
                                 for w in windows()), 'Managed minimize action did not minimize the fixture')
                screenshot = base/'minimized.png'
                command(['action', 'screenshot-screen', '--show-pointer', 'false',
                         '--path', str(screenshot)])
                wait(screenshot.exists, 'Private strip screenshot missing')
                image = Image.open(screenshot).convert('RGB')
                green = sum(1 for r, g, b in image.get_flattened_data() if g > 180 and r < 50 and b < 50)
                self.assertGreater(green, 200, 'Minimized-window thumbnail did not render')
                self.assertLess(green, image.width*image.height*.1,
                                'Full window remained visible instead of the thumbnail')
                command(['action', 'unminimize-window', '--id', str(window['id'])])
                wait(lambda: any(w['id'] == window['id'] and not w['is_minimized']
                                 for w in windows()), 'Minimized fixture did not restore')
            finally:
                for child in reversed(children):
                    if child.poll() is None:
                        os.killpg(child.pid, signal.SIGTERM)
                        try:
                            child.wait(timeout=3)
                        except subprocess.TimeoutExpired:
                            os.killpg(child.pid, signal.SIGKILL)
                            child.wait(timeout=3)
                for stream in streams:
                    stream.close()
