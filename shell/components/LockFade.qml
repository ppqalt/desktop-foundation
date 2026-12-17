pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Wayland
import "../theme"

// This desktop layer never handles input or signals lock readiness. Expire
// independently even when the locker or its supervisor fails to start.
Scope {
    id: root
    readonly property bool running: expiry.running
    function begin(): void {
        if (!Theme.reducedMotion && !expiry.running) expiry.start();
    }
    Timer { id: expiry; interval: 600 }
    Variants {
        model: expiry.running ? Quickshell.screens : []
        PanelWindow {
            required property var modelData
            screen: modelData
            anchors { top: true; bottom: true; left: true; right: true }
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.namespace: "desktop-foundation-lock-fade"
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.None
            mask: Region {}
            color: "transparent"
            Rectangle {
                anchors.fill: parent
                color: "black"
                NumberAnimation on opacity {
                    from: 0
                    to: 1
                    duration: 260
                    easing.type: Easing.InOutSine
                }
            }
        }
    }
}
