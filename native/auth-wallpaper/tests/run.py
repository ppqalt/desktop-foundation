#!/usr/bin/env python3
"""Exercise the compiled QML plugin on a private GPU-backed Wayland surface."""
from pathlib import Path
import os
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
with tempfile.TemporaryDirectory(prefix='df-auth-mpv-') as name:
    base = Path(name)
    fixture = base/'fixture.mp4'
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-f', 'lavfi',
                    '-i', 'testsrc2=size=128x72:rate=30,drawbox=x=0:y=0:w=128:h=12:color=yellow:t=fill,drawbox=x=0:y=60:w=128:h=12:color=red:t=fill', '-t', '1', '-c:v',
                    'libx264', '-pix_fmt', 'yuv420p', '-y', str(fixture)], check=True)
    env = dict(os.environ, XDG_RUNTIME_DIR=name, WAYLAND_DISPLAY='auth-test',
               QT_QPA_PLATFORM='wayland', QT_QPA_PLATFORMTHEME='basic', QSG_RHI_BACKEND='opengl',
               LIBGL_ALWAYS_SOFTWARE='1',
               __EGL_VENDOR_LIBRARY_FILENAMES='/usr/share/glvnd/egl_vendor.d/50_mesa.json')
    env.pop('DISPLAY', None)
    env.pop('NIRI_SOCKET', None)
    with (base/'weston.log').open('w') as stream:
        compositor = subprocess.Popen(['weston', '--backend=headless', '--renderer=gl',
                                      '--shell=kiosk-shell.so', '--no-config',
                                      '--socket=auth-test', '--width=640', '--height=480'],
                                     env=env, stdout=stream, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 8
            while not (base/'auth-test').exists():
                if compositor.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError((base/'weston.log').read_text())
                time.sleep(.025)
            result = subprocess.run(['/usr/lib/qt6/bin/qml', '--verbose', '-I', str(ROOT/'native/auth-wallpaper/build/qml'),
                                     str(Path(__file__).with_name('lifecycle.qml')), '--',
                                     fixture.as_uri(), str(base/'frame-')], env=env, capture_output=True,
                                    text=True, timeout=15)
            print('status', result.returncode, result.stdout + result.stderr)
            if result.returncode:
                raise SystemExit(result.returncode)
            from PIL import Image, ImageChops
            frames = {name: Image.open(base/('frame-'+name+'.png')).convert('RGB')
                      for name in ('playing-a', 'playing-b', 'paused-a', 'paused-b')}
            assert ImageChops.difference(frames['playing-a'], frames['playing-b']).getbbox(), 'Video did not advance'
            assert not ImageChops.difference(frames['paused-a'], frames['paused-b']).getbbox(), 'Paused video advanced'
            assert max(high for low, high in frames['playing-a'].getextrema()) > 40, 'Video rendered black'
            width, height = frames['playing-a'].size
            top = frames['playing-a'].getpixel((width//2, height//20))
            bottom = frames['playing-a'].getpixel((width//2, height*19//20))
            assert top[0] > 150 and top[1] > 150 and top[2] < 100, 'Top orientation marker inverted'
            assert bottom[0] > 150 and bottom[1] < 100 and bottom[2] < 100, f'Bottom orientation marker inverted: {top=} {bottom=}'
            print('DF_MPV_LIFECYCLE_PASS actual video frames, pause/resume, unload, local-file policy and clean exit')
        finally:
            compositor.terminate()
            compositor.wait(timeout=5)
