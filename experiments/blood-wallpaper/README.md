# Blood wallpaper backend

Build with Blood 0.0.26 from this directory.

```sh
mkdir -p "$HOME/.local/bin"
blood build -o "$HOME/.local/bin/df-blood-wallpaper"
```

To select Blood for the picker and both wallpaper services, put the helper's
absolute path on one line in
`${XDG_CONFIG_HOME:-$HOME/.config}/desktop-foundation/blood-wallpaper-helper`.
The setting is read on each invocation. Remove it to use the Rust backend on
the next invocation. `DF_BLOOD_WALLPAPER_CLASSIFIER` overrides the file for
isolated tests and individual processes.

Blood discovers wallpaper files, probes media, prepares previews and video
posters through FFmpeg, plans stale thumbnail cleanup, stages wallpaper copies
using reflinks where supported, and checks replacement coverage and video
progress. Desktop Foundation validates paths, publishes revisions atomically,
and manages service startup, failure cleanup, and rollback. Playback uses
mpvpaper or swaybg with native Niri presentation.

After a wallpaper start, look for `DF_WALLPAPER_POLICY backend=blood` in the
user journal for `desktop-foundation-wallpaper.service` or
`desktop-foundation-wallpaper-alt.service`.
