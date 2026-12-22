"""Drive the production greeter against a private, framed greetd protocol peer.

No real account, PAM policy, display-manager service or host surface is used.
"""
import json
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import tempfile
import threading
import time
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]


@unittest.skipUnless(os.environ.get('DF_RUN_NESTED_LOCK_TESTS') == '1',
                     'explicit private compositor integration test')
class GreetdIntegration(unittest.TestCase):
    def run_greeter(self, mode):
        for tool in ('weston', 'niri', 'quickshell'):
            self.assertIsNotNone(shutil.which(tool), tool)
        with tempfile.TemporaryDirectory(prefix='df-greetd-') as name:
            base = Path(name)
            env = {k: v for k, v in os.environ.items() if k not in
                   ('DISPLAY', 'WAYLAND_DISPLAY', 'NIRI_SOCKET', 'DBUS_SESSION_BUS_ADDRESS')}
            env.update(HOME=name, XDG_RUNTIME_DIR=name, XDG_CONFIG_HOME=name,
                       QT_QPA_PLATFORM='wayland', QT_QPA_PLATFORMTHEME='basic',
                       LIBGL_ALWAYS_SOFTWARE='1',
                       __EGL_VENDOR_LIBRARY_FILENAMES='/usr/share/glvnd/egl_vendor.d/50_mesa.json',
                       DF_AUTH_ASSETS=name, GREETD_SOCK=str(base/'greetd.sock'),
                       QML_IMPORT_PATH=str(ROOT/'native/auth-wallpaper/build/qml'))
            (base/'auth').symlink_to(ROOT/'shell/auth', target_is_directory=True)
            configured = tomllib.loads((ROOT/'config/authentication-ui.toml').read_text())
            animation = configured['shared']['animation'] | configured.get('login', {}).get('animation', {})
            (base/'settings.json').write_text(json.dumps({
                'schema': 1, 'stage': 'login', 'settings': {
                    'animation': animation,
                    'movement': {'enabled': True}},
                'wallpaper': {'kind': 'solid', 'color': '#000000'}}))
            (base/'accounts.json').write_text('[{"name":"fixture","label":"Fixture"}]')
            source = (ROOT/'shell/greet.qml').read_text()
            source = source.replace('import QtQuick\n', 'import QtQuick\nimport QtTest\n', 1)
            source = source.replace('    property var presentation:', '''    property var testScene: null
    property int testAttempts: 0
    TestCase { id: driver; name: "GreetdKeyboard"; optional: true; when: false }
    Timer { interval: 100; running: true; repeat: true
        onTriggered: {
            if (root.testScene && root.account.length && root.phase === "idle" && root.testAttempts < 3) {
                const field = driver.findChild(root.testScene, "lockPassword");
                if (!field) throw new Error("Missing password field");
                if (root.rejectionEpoch && (root.testScene.errorText || field.text || root.testScene.busy || driver.findChild(root.testScene, "lockPerimeter").visible))
                    throw new Error("Password retry was not silent and ready");
                field.text = "fixture-response";
                root.testAttempts++;
                root.submit(root.testScene);
            }
        }
    }
    Timer { interval: 10000; running: true; onTriggered: Qt.exit(7) }
    property var presentation:''', 1)
            source = source.replace('                onSubmitted: root.submit(scene)',
                                    '                Component.onCompleted: root.testScene = scene\n                onSubmitted: root.submit(scene)')
            (base/'greet.qml').write_text(source)
            server = socket.socket(socket.AF_UNIX)
            server.bind(str(base/'greetd.sock'))
            server.listen(1)
            server.settimeout(10)
            records = []
            errors = []

            def peer():
                try:
                    connection, _ = server.accept()
                    connection.settimeout(10)
                    attempts = 0
                    launches = 0
                    def exact(size):
                        data = b''
                        while len(data) < size:
                            chunk = connection.recv(size-len(data))
                            if not chunk:
                                return None
                            data += chunk
                        return data
                    with connection:
                        if mode == 'eof':
                            return
                        while True:
                            header = exact(4)
                            if header is None:
                                return
                            request = json.loads(exact(struct.unpack('<I', header)[0]))
                            records.append(request['type'])
                            if request['type'] == 'create_session':
                                self.assertEqual(request['username'], 'fixture')
                                attempts += 1
                                response = {'type':'auth_message', 'auth_message_type':'secret', 'auth_message':'Password:'}
                            elif request['type'] == 'post_auth_message_response':
                                self.assertEqual(request['response'], 'fixture-response')
                                response = {'type':'success'}
                                if mode == 'auth-retry' and attempts == 1:
                                    response = {'type':'error', 'error_type':'auth_error', 'description':'Denied'}
                            elif request['type'] == 'start_session':
                                elapsed = time.monotonic() - auth_ready
                                print(f"GREETER_LAUNCH_WAIT mode={mode} elapsed_ms={elapsed * 1000:.0f}")
                                self.assertGreaterEqual(elapsed, (animation['exit_ms'] - 35) / 1000)
                                self.assertLess(elapsed, (animation['exit_ms'] + 350) / 1000)
                                self.assertEqual(request['cmd'], ['/usr/bin/niri-session'])
                                self.assertEqual(request['env'], [])
                                launches += 1
                                response = {'type':'success'}
                                if mode == 'launch-retry' and launches == 1:
                                    response = {'type':'error', 'error_type':'error', 'description':'Launch failed'}
                            elif request['type'] == 'cancel_session':
                                # Quickshell cancels the terminated PAM conversation.
                                continue
                            else:
                                raise AssertionError(request['type'])
                            encoded = json.dumps(response).encode()
                            if request['type'] == 'post_auth_message_response' and response['type'] == 'success':
                                auth_ready = time.monotonic()
                            connection.sendall(struct.pack('<I', len(encoded))+encoded)
                            if request['type'] == 'start_session' and response['type'] == 'success':
                                # greetd closes its socket immediately after successful handoff.
                                return
                except Exception as error:
                    errors.append(error)

            thread = threading.Thread(target=peer, daemon=True)
            thread.start()
            children = []
            streams = []
            def spawn(arguments, environment, filename):
                stream = (base/filename).open('w'); streams.append(stream)
                process = subprocess.Popen(arguments, env=environment, stdout=stream, stderr=subprocess.STDOUT,
                                           start_new_session=True)
                children.append(process)
                return process
            def wait_for(condition):
                deadline = time.monotonic()+8
                while not condition():
                    if time.monotonic()>deadline:
                        raise AssertionError('\n'.join(p.read_text() for p in base.glob('*.log')))
                    time.sleep(.025)
            try:
                spawn(['weston','--backend=headless','--renderer=pixman','--shell=kiosk-shell.so',
                       '--no-config','--socket=outer','--width=1280','--height=800'], env, 'weston.log')
                wait_for(lambda: (base/'outer').exists())
                (base/'niri.kdl').write_text('hotkey-overlay { skip-at-startup; }\n')
                spawn(['niri','--config',str(base/'niri.kdl')], dict(env,WAYLAND_DISPLAY='outer'), 'niri.log')
                wait_for(lambda: any(p for p in base.glob('wayland-*') if not p.name.endswith('.lock')))
                display = next(p.name for p in base.glob('wayland-*') if not p.name.endswith('.lock'))
                process = spawn(['quickshell','--no-color','--path',str(base/'greet.qml')],
                                dict(env, WAYLAND_DISPLAY=display), 'greeter.log')
                process.wait(timeout=12)
                thread.join(timeout=2)
                if errors:
                    raise errors[0]
                logs = (base/'greeter.log').read_text()
                if mode == 'eof':
                    self.assertNotEqual(process.returncode, 0, logs)
                    self.assertNotIn('DF_GREETER_LAUNCHED', logs)
                else:
                    self.assertEqual(process.returncode, 0, logs)
                    self.assertIn('DF_GREETER_LAUNCHED', logs)
                    self.assertIn('start_session', records)
                    if mode == 'auth-retry':
                        self.assertEqual(records.count('create_session'), 2, records)
                    if mode == 'launch-retry':
                        self.assertEqual(records.count('start_session'), 2, records)
                self.assertNotIn('fixture-response', logs)
                self.assertNotIn('Error:', logs)
            finally:
                server.close()
                for process in reversed(children):
                    if process.poll() is None:
                        process.terminate()
                        try: process.wait(timeout=4)
                        except subprocess.TimeoutExpired: process.kill(); process.wait()
                for stream in streams: stream.close()

    def test_authentication_failure_retry_and_success(self): self.run_greeter('auth-retry')
    def test_session_launch_failure_allows_retry(self): self.run_greeter('launch-retry')
    def test_connection_loss_fails_to_conventional_fallback(self): self.run_greeter('eof')
