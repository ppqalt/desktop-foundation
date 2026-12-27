pragma Singleton
import QtQuick
import Quickshell
import Quickshell.Io

QtObject {
    id: root
    property bool reducedMotion: Quickshell.env("DF_REDUCED_MOTION") === "1"
    property bool oled: false
    property real surfaceOpacity: 0.50
    property real nestedOpacity: 0.04
    function surface(color): color { return Qt.alpha(color, surfaceOpacity); }
    function refreshMotionPreference(): void {
        if (!motionPreference.running)
            motionPreference.running = true;
    }
    property Process motionPreference: Process {
        command: [Quickshell.env("DF_FOUNDATION_ROOT") + "/scripts/foundation", "ui-preferences"]
        stdout: StdioCollector {
            onStreamFinished: {
                try {
                    const preferences = JSON.parse(text);
                    if (typeof preferences.oled === "boolean")
                        root.oled = preferences.oled;
                    if (typeof preferences.surfaceOpacity === "number")
                        root.surfaceOpacity = preferences.surfaceOpacity;
                    if (typeof preferences.nestedOpacity === "number")
                        root.nestedOpacity = preferences.nestedOpacity;
                    const value = preferences.reducedMotion;
                    if (typeof value === "boolean")
                        root.reducedMotion = value;
                } catch (_) {}
            }
        }
    }
    Component.onCompleted: refreshMotionPreference()
    property var generated: ({})
    property var paletteFile: FileView {
        path: (Quickshell.env("XDG_STATE_HOME") || Quickshell.env("HOME") + "/.local/state") + "/desktop-foundation/theme/current/shell-palette.json"
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: {
            try {
                root.generated = JSON.parse(text());
            } catch (e) {}
        }
    }
    function reload(): void {
        paletteFile.reload();
    }
    readonly property real panelMinimumOpacity: 0.55
    readonly property real panelBorderOpacity: 0.24
    function panelGlass(color, opacity): color {
        return Qt.alpha(color, Math.max(panelMinimumOpacity, opacity));
    }
    // Shared graphite/glass surface language for launcher and clipboard.
    readonly property var spacing: ({
            small: 6,
            medium: 12,
            large: 24
        })
    readonly property var radii: ({
            small: 8,
            medium: 12,
            surface: 24
        })
    readonly property var typography: ({
            family: "Google Sans Flex",
            mono: "Google Sans Code",
            small: 11,
            body: 14,
            heading: 22
        })
    readonly property var timing: ({
            activation: reducedMotion ? 0 : 90,
            pageExit: reducedMotion ? 0 : 65,
            fast: reducedMotion ? 0 : 100,
            normal: reducedMotion ? 0 : 160,
            exit: reducedMotion ? 0 : 120,
            compositor: reducedMotion ? 0 : 300
        })
    readonly property int easing: Easing.OutCubic
    readonly property var opacity: ({
            disabled: 0.45,
            background: surfaceOpacity
        })
    readonly property var dimensions: ({
            probeWidth: 440,
            probeHeight: 100,
            launcherWidth: 640,
            deviceMenuWidth: 480,
            rowHeight: 62
        })
    readonly property var fallback: ({
            background: "#ed171b22",
            elevated: "#222832",
            foreground: "#eef1f6",
            muted: "#939eae",
            subtle: "#616e80",
            border: "#38414e",
            accent: "#b8ceee",
            selected: "#293649",
            selectionBorder: "#485a73",
            iconTile: "#172029",
            hover: "#222b38",
            error: "#f1a5a5",
            scrim: "#50080b10"
        })
    readonly property var colors: {
        const mapped = Object.assign({}, fallback, generated);
        mapped.background = surface(oled ? "#000000" : (generated.background ?? "#171b22"));
        if (oled)
            mapped.elevated = "#000000";
        return mapped;
    }
    readonly property color testBackground: "#202020"
    readonly property color testForeground: "#eeeeee"
}
