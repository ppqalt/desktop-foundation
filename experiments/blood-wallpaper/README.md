# Blood wallpaper classifier trial

Build with Blood 0.0.26 from this directory:

```sh
blood build -o "$HOME/.local/bin/df-blood-wallpaper"
```

Set `DF_BLOOD_WALLPAPER_CLASSIFIER` to the helper's absolute path in the
environment of `desktop-foundationctl wallpaper start`. This selects Blood
for session wallpaper startup. The Rust classifier handles missing or
unusable helpers, non-UTF-8 paths, and helper timeouts. Omit the variable to
use Rust directly.

To opt the picker and both wallpaper services in together, put the helper's
absolute path on one line in
`${XDG_CONFIG_HOME:-$HOME/.config}/desktop-foundation/blood-wallpaper-helper`.
The environment variable takes precedence for integration tests and individual
processes. Remove the setting to return to the Rust paths on the next launch.
