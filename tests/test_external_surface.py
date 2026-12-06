"""Warm sidebar transport, parity coalescing and ambiguous-outcome recovery."""
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]


class ExternalSurface(unittest.TestCase):
    def test_direct_transport_and_no_retry_after_unknown_outcome(self):
        if not shutil.which('quickshell'):
            self.skipTest('Quickshell not installed')
        with tempfile.TemporaryDirectory(prefix='df-external-surface-') as temporary:
            base = Path(temporary)
            (base/'shell').symlink_to(ROOT/'shell', target_is_directory=True)
            server = socket.socket(socket.AF_UNIX)
            path = base/'control.sock'
            server.bind(str(path)); server.listen(); server.settimeout(.1)
            stopped = threading.Event()
            packets = []

            def serve():
                while not stopped.is_set():
                    try:
                        client, _ = server.accept()
                    except socket.timeout:
                        continue
                    except OSError:
                        return
                    with client:
                        try:
                            action = json.loads(client.makefile('r').readline())
                            packets.append(action)
                            if action != 'uncertain':
                                client.sendall(b'{"ok":true}\n')
                        except (OSError, ValueError):
                            pass
            thread = threading.Thread(target=serve)
            thread.start()
            fallback = base/'fallback'
            fallback.write_text('#!/bin/sh\necho fallback >> "$HOME/fallback-calls"\n')
            fallback.chmod(0o700)
            (base/'shell.qml').write_text('''import QtQuick
import QtTest
import Quickshell
import "shell/components"
ShellRoot {
 id: root
 property int errors:0
 ExternalSurface { id: transport; commandPrefix:[Quickshell.env("HOME")+"/fallback"]; socketPath:Quickshell.env("HOME")+"/control.sock"; onFailed:root.errors++; }
 TestCase { name:"DirectSidebarTransport"; when:true
  function test_warm_toggle_parity_and_ambiguous_result() {
   transport.send("toggle");tryVerify(()=>!transport.busy,1500);compare(root.errors,0);
   for(let i=0;i<101;i++)transport.send("toggle");
   tryVerify(()=>!transport.busy,1500);compare(root.errors,0);
   transport.send("close");tryVerify(()=>!transport.busy,1500);
   transport.send("uncertain");tryVerify(()=>!transport.busy,1500);compare(root.errors,1);
   transport.socketPath=Quickshell.env("HOME")+"/missing.sock";
   transport.send("toggle");tryVerify(()=>!transport.busy,1500);
   console.log("EXTERNAL_SURFACE_OK");
  }
  function cleanupTestCase(){Qt.quit();}
 }
}''')
            env = {k:v for k,v in os.environ.items() if k not in ('DISPLAY','WAYLAND_DISPLAY','NIRI_SOCKET','DBUS_SESSION_BUS_ADDRESS')}
            env.update(HOME=str(base),XDG_RUNTIME_DIR=str(base),XDG_STATE_HOME=str(base/'state'),QT_QPA_PLATFORM='offscreen',QT_QUICK_BACKEND='software',QT_QPA_PLATFORMTHEME='basic')
            try:
                result = subprocess.run(['quickshell','--path',str(base)],env=env,capture_output=True,text=True,timeout=12)
                log = result.stdout+result.stderr
                self.assertEqual(result.returncode,0,log)
                self.assertIn('EXTERNAL_SURFACE_OK',log)
                for error in ('FAIL!', 'TypeError', 'ReferenceError', 'Failed to load'):
                    self.assertNotIn(error,log)
                self.assertEqual(packets,['toggle','toggle','close','uncertain'])
                self.assertEqual((base/'fallback-calls').read_text().splitlines(),['fallback'])
            finally:
                stopped.set(); server.close(); thread.join(timeout=2)
