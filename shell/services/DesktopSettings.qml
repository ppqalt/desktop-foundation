pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import "../components"

// One bounded startup read; reloadConfiguration reloads this with the shell.
QtObject {
    id: root
    property var settings: ({
            media: {
                home_player: "spotify"
            },
            screen_corners: {
                enabled: true,
                radius: 28,
                cover_fullscreen: true
            }
        })
    readonly property string error: request.phase === "error" ? request.failure : ""
    property bool refreshPending: false

    function refresh(): void {
        if (request.running) {
            refreshPending = true;
            return;
        }
        refreshPending = false;
        request.running = true;
    }

    function drainRefresh(): void {
        if (refreshPending)
            refresh();
    }
    property ControlRequest request: ControlRequest {
        command: [Quickshell.env("DF_FOUNDATION_ROOT") + "/scripts/foundation", "config", "desktop"]
        running: true
        onFinished: code => {
            if (code === 0)
                root.settings = response.settings;
            else
                console.warn("Desktop settings: " + failure);
            if (root.refreshPending)
                Qt.callLater(root.drainRefresh);
        }
    }
}
