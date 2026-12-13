# Authentication wallpaper renderer

`Foundation.Auth 1.0` provides `MpvWallpaper`, a Qt Quick item that renders libmpv
into its own scene-graph texture. It creates no playback window, socket server or
second wallpaper surface. It is render glue only; Rust owns authentication
configuration, installation and lifecycle, and PAM owns authorization.

The item exposes local-file `source`, `playing`, `hardwareDecode`, `speed` and
`fillMode` (`fit` or `fill`). `ready` becomes true only after a loaded video frame
has rendered. `error` reports a presentation failure so the QML scene can keep
its static fallback. Audio, user mpv configuration/scripts, external references,
input handling and on-screen controls are disabled. Hardware decoding uses
mpv's `auto-safe`, with software fallback; setting `hardwareDecode` false uses
`no` instead. Playback is infinitely looped.

The enclosing authentication process must select the Qt Quick OpenGL backend
with `QSG_RHI_BACKEND=opengl` before Qt starts. This does not change Niri's
renderer. Playback control is event driven on one native worker. Qt's render
thread owns only the libmpv render API, and it never waits for a target frame
time. File loading waits for successful render-context creation. The callback
relay remains alive through render-context teardown, and Qt discards queued
notifications after the receiving item is destroyed.

Build using `scripts/build-auth-wallpaper`. Dependencies are CMake, a C++17
compiler, Qt6 Quick/QML/OpenGL development files and libmpv. The import root is
`native/auth-wallpaper/build/qml`. Rebuild after Qt changes; the plugin rejects
a different Qt runtime version rather than loading an incompatible item.

Run `python native/auth-wallpaper/tests/run.py` after building. It uses a private
headless Weston/llvmpipe compositor, FFmpeg and Pillow to verify different decoded
frames, correct top/bottom orientation, stable frames while paused, resume, unload, local-file enforcement and
normal teardown. It never uses the running desktop's Wayland socket.
