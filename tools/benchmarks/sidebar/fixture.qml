import QtQuick
import QtQuick.Window
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import "shell/surfaces"

ShellRoot {
    id: root

    property var panel: null
    property int trial: 0
    property int count: Number(Quickshell.env("DF_BENCH_COUNT") || "20")
    property bool retain: Quickshell.env("DF_BENCH_RETAIN") === "1"
    property double requested: 0
    property double lastSwap: 0
    property bool measuring: false
    property var samples: []
    property var record: ({
    })
    property var snapshot: ({
        "audio": {
            "available": true,
            "applications": [],
            "output": "out",
            "input": "mic",
            "outputs": [{
                "name": "out",
                "description": "Speakers",
                "volume": 50,
                "muted": false
            }],
            "inputs": [{
                "name": "mic",
                "description": "Microphone",
                "volume": 50,
                "muted": false
            }]
        },
        "network": {
            "available": true,
            "enabled": true,
            "wifi": false,
            "devices": [{
                "kind": "ethernet",
                "state": "connected",
                "name": "eth0"
            }],
            "connections": []
        }
    })

    function next() {
        if (trial >= count) {
            console.log("SIDEBAR_DONE");
            Qt.quit();
            return ;
        }
        requested = Date.now();
        lastSwap = 0;
        samples = [];
        record = {
            "trial": trial++,
            "cold": panel === null,
            "frames": 0
        };
        measuring = true;
        if (!panel)
            panel = factory.createObject(root);
        else
            panel.present();
        deadline.restart();
    }

    Component.onCompleted: {
        Quickshell.watchFiles = false;
        interval.start();
    }

    QtObject {
        id: state

        property bool live: true
        property var current: root.snapshot
        property var snapshot: root.snapshot

        function restore() {
        }

        function refreshLive() {
        }

        function remember(v) {
        }

    }

    Component {
        id: factory

        ControlCenter {
            WlrLayershell.namespace: "desktop-foundation:control-center"
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            sidebarStyle: ({
                "width": 720,
                "padding": 12,
                "radius": 14,
                "opacity": 0.5,
                "openingMs": 240,
                "closingMs": 180
            })
            rememberedState: state
            targetScreen: Quickshell.screens[0]
            onDismissed: {
                root.measuring = false;
                if (!root.retain) {
                    root.panel.destroy();
                    root.panel = null;
                }
                interval.restart();
            }

            mask: Region {
            }

        }

    }

    Connections {
        function onFrameSwapped() {
            if (!root.measuring || !root.panel)
                return ;

            const now = Date.now(), s = root.panel.snapshot();
            if (s.progress > 0) {
                if (root.record.firstMs === undefined)
                    root.record.firstMs = now - root.requested;

                if (root.lastSwap)
                    root.samples.push(now - root.lastSwap);

                root.lastSwap = now;
                root.record.frames++;
            }
            if (s.progress === 1 && !s.moving && !s.closing) {
                root.record.totalMs = now - root.requested;
                root.record.frameMs = root.samples;
                console.log("SIDEBAR_SAMPLE " + JSON.stringify(root.record));
                root.measuring = false;
                deadline.stop();
                closing.restart();
            }
        }

        target: root.panel ? root.panel.contentItem.Window.window : null
    }

    Timer {
        id: interval

        interval: 100
        onTriggered: root.next()
    }

    Timer {
        id: closing

        interval: 25
        onTriggered: root.panel.dismiss()
    }

    Timer {
        id: deadline

        interval: 3000
        onTriggered: {
            console.error("SIDEBAR_ERROR " + JSON.stringify(root.record));
            Qt.quit();
        }
    }

}
