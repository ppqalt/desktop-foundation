"""Screensaver configuration and actual shader pixels on an isolated compositor."""
import json
import os
from pathlib import Path
import shutil
import signal
import shlex
import subprocess
import tempfile
import time
import unittest
from test_locking_qml import environment

ROOT = Path(__file__).resolve().parents[1]


class Screensaver(unittest.TestCase):
    def test_precise_bounces_survive_missed_frames(self):
        code = (ROOT/'shell/screensavers/Motion.js').read_text() + '''
const assert = require('assert');
assert.deepStrictEqual(reflect(0, 100, 1, 100), {position:100,collisions:1});
assert.deepStrictEqual(reflect(0, 100, 2, 100), {position:0,collisions:2});
assert.deepStrictEqual(reflect(0, 100, 10.25, 100), {position:25,collisions:10});
assert.deepStrictEqual(reflect(0, 100, 1, 0), {position:0,collisions:0});
for(let i=0;i<10000;i++) {
 const p=dvd(i/17,2560,1440,220,110,180,43);
 assert(p.x>=0 && p.x<=2340 && p.y>=0 && p.y<=1330);
}
// Both axes reach a real corner simultaneously with no snapping tolerance.
assert.strictEqual(reflect(0, 100, 1, 100).position, 100);
assert.strictEqual(reflect(0, 50, 1, 50).position, 50);
'''
        subprocess.run(['node', '-e', code], check=True, capture_output=True, timeout=5)

    def test_settings_roundtrip_and_invalid_write_is_unchanged(self):
        binary = ROOT/'native/foundation/target/debug/desktop-foundationctl'
        self.assertTrue(binary.exists(), 'Build the debug backend before this suite')
        with tempfile.TemporaryDirectory(prefix='df-saver-config-') as tmp:
            env = dict(os.environ, XDG_CONFIG_HOME=tmp)
            def run(*args):
                return subprocess.run([str(binary), '--root', str(ROOT), 'screensaver', *args], env=env, capture_output=True, text=True, timeout=5)
            self.assertEqual(run('set', 'general.selected', 'dvd').returncode, 0)
            self.assertEqual(run('set', 'matrix.bloom', '0.1').returncode, 0)
            path = Path(tmp)/'desktop-foundation/screensaver.toml'
            before = path.read_bytes()
            self.assertNotEqual(run('set', 'matrix.brightness', '20').returncode, 0)
            self.assertEqual(path.read_bytes(), before)
            value = json.loads(run('settings').stdout)['settings']
            self.assertEqual(value['general']['selected'], 'dvd')
            self.assertEqual(value['matrix']['bloom'], 0.1)
            self.assertEqual(value['general']['idle_seconds'], 120)

    def test_legacy_controls_migrate_without_losing_values(self):
        binary=ROOT/'native/foundation/target/debug/desktop-foundationctl'
        with tempfile.TemporaryDirectory(prefix='df-saver-migrate-') as tmp:
            directory=Path(tmp)/'desktop-foundation';directory.mkdir()
            path=directory/'screensaver.toml'
            old='[general]\nbrightness=1\nspeed=0.6\nsize=1.15\nfps_limit=280\n[dvd]\nspeed=250\n'
            path.write_text(old)
            env=dict(os.environ,XDG_CONFIG_HOME=tmp)
            command=[str(binary),'--root',str(ROOT),'screensaver']
            subprocess.run(command+['migrate'],env=env,check=True,capture_output=True,timeout=5)
            self.assertEqual((directory/'screensaver.toml.before-independent-controls').read_text(),old)
            first=path.read_bytes()
            subprocess.run(command+['migrate'],env=env,check=True,capture_output=True,timeout=5)
            self.assertEqual(path.read_bytes(),first)
            value=json.loads(subprocess.check_output(command+['settings'],env=env,text=True))['settings']
            self.assertAlmostEqual(value['matrix']['speed'],0.6)
            self.assertAlmostEqual(value['dvd']['speed'],150)
            self.assertEqual(value['dvd']['fps_limit'],280)
            subprocess.run(command+['set','matrix.brightness','0.5'],env=env,check=True,capture_output=True,timeout=5)
            value=json.loads(subprocess.check_output(command+['settings'],env=env,text=True))['settings']
            self.assertEqual(value['matrix']['brightness'],0.5)
            self.assertEqual(value['dvd']['brightness'],1)

    def test_legacy_layering_and_new_speed_set(self):
        binary=ROOT/'native/foundation/target/debug/desktop-foundationctl'
        for reverse in (False, True):
            with tempfile.TemporaryDirectory(prefix='df-saver-layer-') as tmp:
                directory=Path(tmp)/'desktop-foundation';(directory/'screensaver.d').mkdir(parents=True)
                a='[dvd]\nspeed=300.0\n';b='[general]\nspeed=2.0\n'
                (directory/'screensaver.d/10-old.toml').write_text(b if reverse else a)
                (directory/'screensaver.toml').write_text(a if reverse else b)
                env=dict(os.environ,XDG_CONFIG_HOME=tmp)
                cmd=[str(binary),'--root',str(ROOT),'screensaver']
                def settings(): return json.loads(subprocess.check_output(cmd+['settings'],env=env,text=True))['settings']
                self.assertEqual(settings()['dvd']['speed'],600)
                subprocess.run(cmd+['set','dvd.speed','180'],env=env,check=True,capture_output=True,timeout=5)
                self.assertEqual(settings()['dvd']['speed'],180)
                self.assertEqual(settings()['matrix']['speed'],2)

    def test_steam_identity_is_bounded_and_does_not_return_environment(self):
        binary = ROOT/'native/foundation/target/debug/desktop-foundationctl'
        env = dict(os.environ, SteamAppId='730', SteamGameId='730', DF_PRIVATE_TEST_SECRET='must-not-leak')
        child = subprocess.Popen(['/bin/sleep', '10'], env=env)
        try:
            result = subprocess.run([str(binary), '--root', str(ROOT), 'screensaver', 'games', str(child.pid)], capture_output=True, text=True, timeout=5)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(json.loads(result.stdout), {'pids': [child.pid]})
            self.assertNotIn('must-not-leak', result.stdout+result.stderr)
            result = subprocess.run([str(binary), '--root', str(ROOT), 'screensaver', 'games', '../environ'], capture_output=True, text=True, timeout=5)
            self.assertNotEqual(result.returncode, 0)
        finally:
            child.terminate()
            child.wait(timeout=3)

    @unittest.skipUnless(os.environ.get('DF_RUN_SCREENSAVER_GPU_TESTS') == '1', 'explicit isolated GPU compositor test')
    def test_real_shader_pixels_and_shared_settings(self):
        from PIL import Image
        for tool in ('weston', 'niri', 'quickshell'):
            self.assertIsNotNone(shutil.which(tool), tool)
        with tempfile.TemporaryDirectory(prefix='df-saver-gpu-') as tmp:
            base = Path(tmp)
            env = environment(base)
            env.update(QT_QPA_PLATFORM='wayland', QSG_RHI_BACKEND='opengl')
            children, logs = [], []
            def spawn(command, child_env, name):
                log = open(base/(name+'.log'), 'w')
                logs.append(log)
                child = subprocess.Popen(command, env=child_env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
                children.append(child)
                return child
            def wait(condition, timeout=15):
                deadline = time.monotonic()+timeout
                while not condition():
                    if time.monotonic()>deadline:
                        self.fail('Private rendering timeout\n'+'\n'.join(p.read_text()[-5000:] for p in base.glob('*.log')))
                    time.sleep(.025)
            for name in ('screensavers', 'components', 'theme', 'assets', 'services'):
                (base/name).symlink_to(ROOT/'shell'/name, target_is_directory=True)
            config = json.loads(subprocess.check_output([str(ROOT/'native/foundation/target/debug/desktop-foundationctl'), '--root', str(ROOT), 'screensaver', 'settings'], env=dict(env, XDG_CONFIG_HOME=str(base/'config')), text=True))['settings']
            (base/'shell.qml').write_text('''import QtQuick
import QtQuick.Window
import Quickshell
import "screensavers"
ShellRoot {
 Window { id:w; visible:true; width:640; height:360
  SaverView { id:view; anchors.fill:parent; running:false; elapsed:35; settings: '''+json.dumps(config)+''' }
  Timer { interval:700; running:true
   onTriggered:view.grabToImage(result=>{result.saveToFile("'''+str(base)+'''/matrix.png"); const s=JSON.parse(JSON.stringify(view.settings));s.general.selected="dvd";view.settings=s;second.start();})
  }
  Timer { id:second;interval:700
   onTriggered:view.grabToImage(result=>{result.saveToFile("'''+str(base)+'''/dvd.png");console.log("DF_SAVER_GPU_PASS");Qt.quit();})
  }
 }
}''')
            try:
                spawn(['weston','--backend=headless','--renderer=pixman','--shell=kiosk-shell.so','--no-config','--socket=outer','--width=1280','--height=800'], env, 'weston')
                wait(lambda:(base/'outer').exists())
                (base/'niri.kdl').write_text('hotkey-overlay { skip-at-startup; }\n')
                spawn(['niri','--config',str(base/'niri.kdl')],dict(env,WAYLAND_DISPLAY='outer'),'niri')
                wait(lambda:any(p for p in base.glob('wayland-*') if not p.name.endswith('.lock')))
                socket=next(p for p in base.glob('wayland-*') if not p.name.endswith('.lock'))
                app=spawn(['quickshell','--no-color','--path',str(base)],dict(env,WAYLAND_DISPLAY=socket.name),'shader')
                wait(lambda:app.poll() is not None)
                log=(base/'shader.log').read_text()
                self.assertEqual(app.returncode,0,log)
                self.assertIn('DF_SAVER_GPU_PASS',log)
                self.assertNotRegex(log,r'Error:|Failed to|failed to|ReferenceError|TypeError')
                for name in ('matrix','dvd'):
                    image=Image.open(base/(name+'.png')).convert('RGB')
                    black=sum(count for count, c in image.getcolors(image.width*image.height) if c==(0,0,0))
                    self.assertGreater(black, image.width*image.height*.3, name)
                    self.assertLess(black, image.width*image.height*.99, name+' must render real content')
                    image.save('/tmp/df-screensaver-'+name+'.png')
                wrapper = base/'test-backend'
                wrapper.write_text('#!/bin/sh\nif [ "$1 $2" = "screensaver session" ]; then printf \'%s\\n\' \'{"locked":false}\'; exit 0; fi\nexec '+shlex.quote(str(ROOT/'native/foundation/target/debug/desktop-foundationctl'))+' --root '+shlex.quote(str(ROOT))+' "$@"\n')
                wrapper.chmod(0o700)
                env['DF_SAVER_TEST_BACKEND'] = str(wrapper)
                (base/'shell.qml').write_text((ROOT/'tests/qml/screensaver-state.qml').read_text())
                app=spawn(['quickshell','--no-color','--path',str(base)],dict(env,WAYLAND_DISPLAY=socket.name),'policy')
                wait(lambda:app.poll() is not None)
                log=(base/'policy.log').read_text()
                self.assertEqual(app.returncode,0,log)
                self.assertIn('DF_SAVER_STATE_PASS',log)
                self.assertNotRegex(log,r'FAIL!|ERROR|ReferenceError|TypeError')
                for action in ('key','click'):
                    (base/'shell.qml').write_text('''import QtQuick
import QtTest
import Quickshell
import "screensavers"
ShellRoot {
 SaverWindows { id:saver; settings: '''+json.dumps(config)+'''
  onDismissed: { console.log("DF_SAVER_DISMISS_PASS");done.start(); }
  onFailed: reason => { console.error(reason);Qt.exit(1); }
 }
 Timer { id:done; interval:150; onTriggered:Qt.quit(); }
 TestCase { id:driver; when:false; function test_wait() {} }
 Timer { interval:700; running:true
  onTriggered: {
   const outputs=saver.windows;
   if (!outputs || outputs.length!==Quickshell.screens.length) { console.error("Missing output surfaces");Qt.exit(1);return; }
   const item=outputs[0].contentItem;
   driver.parent=item;
   driver.mouseMove(item,20,20);
   driver.mouseMove(item,30,30);
   driver.wait(30);
   console.log("DF_SAVER_MOTION_RETAINED");
   '''+('driver.keyClick(Qt.Key_Escape);' if action=='key' else 'driver.mouseClick(item,10,10);')+'''
  }
 }
 Timer { interval:2500; running:true; onTriggered: {console.error("Dismissal timeout");Qt.exit(1);} }
}''')
                    app=spawn(['quickshell','--no-color','--path',str(base)],dict(env,WAYLAND_DISPLAY=socket.name),'dismiss-'+action)
                    wait(lambda:app.poll() is not None)
                    log=(base/('dismiss-'+action+'.log')).read_text()
                    self.assertEqual(app.returncode,0,log)
                    self.assertIn('DF_SAVER_DISMISS_PASS',log)
                    self.assertIn('DF_SAVER_MOTION_RETAINED',log)
                    self.assertNotRegex(log,r'ERROR|ReferenceError|TypeError')


            finally:
                for child in reversed(children):
                    if child.poll() is None:
                        os.killpg(child.pid,signal.SIGTERM)
                        try: child.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            os.killpg(child.pid,signal.SIGKILL)
                            child.wait(timeout=3)
                for log in logs: log.close()
