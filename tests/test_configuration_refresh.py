"""Real finite configuration reads under overlapping reload requests."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from test_locking_qml import environment

ROOT = Path(__file__).resolve().parents[1]


class ConfigurationRefresh(unittest.TestCase):
    @unittest.skipUnless(shutil.which('quickshell'), 'Quickshell host is required')
    def test_reload_during_initial_read_runs_one_followup(self):
        self.check_overlap(False)

    @unittest.skipUnless(shutil.which('quickshell'), 'Quickshell host is required')
    def test_failed_followup_keeps_settings_without_retry_loop(self):
        self.check_overlap(True)

    def check_overlap(self, fail):
        with tempfile.TemporaryDirectory(prefix='df-refresh-') as tmp:
            base = Path(tmp)
            for name in ('services', 'components'):
                (base/name).symlink_to(ROOT/'shell'/name, target_is_directory=True)
            (base/'scripts').mkdir()
            worker = base/'scripts/foundation'
            worker.write_text('''#!/usr/bin/python3
import json, os, time
from pathlib import Path
p=Path(os.environ['DF_REFRESH_CALLS'])
n=int(p.read_text())+1 if p.exists() else 1
p.write_text(str(n))
time.sleep(.15)
if n>1 and os.environ.get('DF_REFRESH_FAIL')=='1':
 print('fixture configuration error',file=__import__('sys').stderr)
 raise SystemExit(1)
print(json.dumps({'settings':{'media':{'home_player':'spotify'},'screen_corners':{'enabled':True,'radius':n*10,'cover_fullscreen':True}}}))
''')
            worker.chmod(0o700)
            (base/'shell.qml').write_text('''import QtQuick
import Quickshell
import "services"
ShellRoot {
 DesktopSettings { id:settings }
 Timer { interval:30; running:true; onTriggered: {settings.refresh();settings.refresh();settings.refresh();} }
 Timer { interval:650; running:true; onTriggered: {
  const expected='''+('10' if fail else '20')+''';
  if(settings.settings.screen_corners.radius!==expected) {
   console.error("REFRESH_FAIL expected latest validated radius",expected,"got",settings.settings.screen_corners.radius);Qt.exit(1);return;
  }
  if('''+('true' if fail else 'false')+''' && !settings.error) {console.error("REFRESH_FAIL missing failure readback");Qt.exit(1);return;}
  console.log("DF_REFRESH_PASS");Qt.quit();
 } }
}''')
            env = environment(base)
            env.update(QT_QPA_PLATFORM='offscreen', QT_QUICK_BACKEND='software',
                       DF_FOUNDATION_ROOT=str(base), DF_REFRESH_CALLS=str(base/'calls'),
                       DF_REFRESH_FAIL='1' if fail else '0')
            result = subprocess.run(['quickshell','--no-color','--path',str(base)],env=env,text=True,capture_output=True,timeout=5)
            log = result.stdout+result.stderr
            self.assertEqual(result.returncode,0,log)
            self.assertIn('DF_REFRESH_PASS',log)
            self.assertEqual((base/'calls').read_text(),'2','Refreshes must coalesce into one follow-up read')
