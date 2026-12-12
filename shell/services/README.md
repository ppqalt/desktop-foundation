# Shell services

`Applications.qml` adapts Quickshell's desktop-entry watcher and parsed launch
commands. `ClipboardHistory` reads the Rust backend's watched history index.
Bluetooth state belongs to its popup. Menu loaders release these objects after
the closing animation.

`SystemMaintenanceState.qml` watches the privileged system maintenance report for
the shell lifetime. It owns no processes or timers and cannot request package
operations. Control Center reads that projection, so opening the sidebar does not
fetch maintenance status. Missing reports show **Not configured**; unreadable or
invalid reports clear historical success and show an unavailable status.
