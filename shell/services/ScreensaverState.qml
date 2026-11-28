pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Wayland
import "../components"

QtObject {
    id: root
    property string backend: Quickshell.env("DF_FOUNDATION_ROOT") + "/scripts/foundation"
    required property var compositor
    required property var mediaPlayers
    property bool captureActive: false
    property var settings: null
    property string error: ""
    property bool manual: false
    property bool lockChecked: false
    property bool sessionLocked: true
    property bool dismissedUntilActivity: false
    property var gamePids: []
    property string checkedPids: ""
    readonly property var visibleWindows: (compositor?.rawWindows ?? []).filter(w => (compositor?.rawWorkspaces ?? []).some(s => s.id === w.workspace_id && s.is_active))
    readonly property string visiblePids: visibleWindows.map(w => w.pid).filter(p => p > 0).join(",")
    readonly property bool gameVisible: visibleWindows.some(w => /^steam_app_\d+$/.test(w.app_id ?? "") || (w.app_id ?? "").toLowerCase() === "gamescope" || gamePids.includes(w.pid) || (settings?.general.exclude_apps ?? "").split(",").map(s => s.trim()).filter(Boolean).includes(w.app_id))
    // Native inhibitors handle browser video. Audio-only MPRIS sessions must not
    // be guessed to be video from their client name (VLC and browsers do both).
    readonly property bool videoPlaying: mediaPlayers.some(p => p.isPlaying && /\.(mp4|mkv|webm|mov|avi|m4v|mpeg|mpg)(?:[?#]|$)/i.test(p.metadata?.["xesam:url"] ?? ""))
    readonly property bool active: settings !== null && lockChecked && !sessionLocked && !dismissedUntilActivity && (manual || (settings.general.enabled && compositor?.ready && idle.isIdle && visiblePids === checkedPids && !gameVisible && !videoPlaying && !captureActive))
    onVisiblePidsChanged: gameCheck.restart()
    function refresh(): void {
        if (!read.running)
            read.running = true;
    }
    function start(): void {
        if (settings) {
            dismissedUntilActivity = false;
            manual = true;
            checkLock();
        }
    }
    function checkLock(): void {
        lockChecked = false;
        if (!lockCheck.running)
            lockCheck.running = true;
    }
    property ControlRequest lockCheck: ControlRequest {
        command: [root.backend, "screensaver", "session"]
        onFinished: code => {
            root.sessionLocked = code !== 0 || response.locked !== false;
            root.lockChecked = true;
            if (code !== 0)
                root.error = failure;
        }
    }
    function dismiss(): void {
        manual = false;
        dismissedUntilActivity = true;
    }
    function save(key, value): void {
        if (write.running)
            return;
        write.command = [root.backend, "screensaver", "set", key, String(value)];
        write.running = true;
    }
    property ControlRequest read: ControlRequest {
        command: [root.backend, "screensaver", "settings"]
        running: true
        onFinished: code => {
            if (code === 0) {
                root.settings = response.settings;
                root.error = "";
            } else
                root.error = failure;
        }
    }
    property ControlRequest write: ControlRequest {
        onFinished: code => {
            if (code === 0) {
                root.settings = response.settings;
                root.error = "";
            } else
                root.error = failure;
        }
    }
    readonly property bool saving: write.running
    property IdleMonitor inputActivity: IdleMonitor {
        enabled: true
        timeout: 0.01
        respectInhibitors: false
        onIsIdleChanged: {
            if (!isIdle && root.active)
                root.dismiss();
        }
    }
    property IdleMonitor idle: IdleMonitor {
        enabled: root.settings !== null
        timeout: root.settings?.general.idle_seconds ?? 120
        respectInhibitors: true
        onIsIdleChanged: {
            if (isIdle)
                root.checkLock();
            else {
                root.lockChecked = false;
                root.manual = false;
                root.dismissedUntilActivity = false;
            }
        }
    }
    property Timer gameCheck: Timer {
        interval: 100
        onTriggered: {
            if (root.games.running) {
                restart();
                return;
            }
            const pids = root.visiblePids.split(",").filter(Boolean).slice(0, 128);
            root.games.command = [root.backend, "screensaver", "games", ...pids];
            root.games.generation = root.visiblePids;
            root.games.running = true;
        }
    }
    property ControlRequest games: ControlRequest {
        property string generation: ""
        onFinished: code => {
            if (generation === root.visiblePids) {
                if (code === 0) {
                    root.gamePids = response.pids;
                    root.checkedPids = generation;
                } else
                    root.error = failure;
            } else
                root.gameCheck.restart();
        }
    }
    property Timer displayOff: Timer {
        interval: Math.max(1, root.settings?.general.display_off_seconds ?? 0) * 1000
        running: root.active && (root.settings?.general.display_off_seconds ?? 0) > 0
        onTriggered: {
            root.power.command = [root.backend, "screensaver", "displays", "off"];
            root.power.running = true;
        }
    }
    property bool poweredOff: false
    onActiveChanged: {
        if (!active && poweredOff && !root.power.running) {
            root.power.command = [root.backend, "screensaver", "displays", "on"];
            root.power.running = true;
        }
    }
    property ControlRequest power: ControlRequest {
        onFinished: code => {
            if (code !== 0)
                root.error = failure;
            else
                root.poweredOff = command[command.length - 1] === "off";
            if (code === 0 && root.poweredOff && !root.active) {
                command = [root.backend, "screensaver", "displays", "on"];
                running = true;
            }
        }
    }
}
