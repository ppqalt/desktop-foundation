pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Wayland
import "../theme"

// This desktop layer never handles input or signals lock readiness. Expire
// independently even when the locker or its supervisor fails to start.
Scope {
    id: root
    signal revealFinished()
    property bool prepared: false
    property real cover: 1
    readonly property bool running: expiry.running || prepared
    function prepareReveal(): void {
        if (Theme.reducedMotion) return;
        reveal.stop();
        cover = 1;
        prepared = true;
    }
    function revealDesktop(): void {
        if (prepared) reveal.restart();
    }
    function cancelReveal(): void {
        reveal.stop();
        prepared = false;
    }
    FrameAnimation {
        id: reveal
        property real elapsedMs: 0
        onRunningChanged: if (running) elapsedMs = 0
        onTriggered: {
            // Let the desktop resume behind black. A delayed frame should
            // lengthen the transition instead of skipping part of the fade.
            elapsedMs += Math.min(frameTime * 1000, 20);
            const progress = Math.max(0, Math.min(1, (elapsedMs - 150) / 1000));
            root.cover = (1 + Math.cos(Math.PI * progress)) / 2;
            if (progress >= 1) {
                stop();
                root.prepared = false;
                root.revealFinished();
            }
        }
    }
    function begin(): void {
        if (!Theme.reducedMotion && !expiry.running) expiry.start();
    }
    Timer { id: expiry; interval: 600 }
    Variants {
        model: root.running ? Quickshell.screens : []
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
                opacity: root.prepared ? root.cover : dim
                property real dim: 0
                NumberAnimation on dim {
                    from: 0
                    to: 1
                    duration: 260
                    easing.type: Easing.InOutSine
                }
            }
        }
    }
}
