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
    readonly property int blackHoldMs: 150
    readonly property int revealMs: 650
    readonly property real initialSpread: 0.16
    readonly property real acceleration: 1.45
    readonly property real centerCover: cover * cover
    readonly property real rimCover: cover * (2 - cover)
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
            const progress = Math.max(0, Math.min(1, (elapsedMs - root.blackHoldMs) / root.revealMs));
            root.cover = (1 + Math.cos(Math.PI * Math.pow(progress, root.acceleration))) / 2;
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
            // The opaque ends extend past the output. Scale a fixed feathered
            // gradient about the midline so the stops never move within it.
            Rectangle {
                id: revealMask
                anchors.centerIn: parent
                width: parent.width
                height: parent.height / root.initialSpread
                visible: root.prepared
                opacity: root.rimCover
                transform: Scale {
                    origin.y: revealMask.height / 2
                    yScale: 1 - (1 - root.initialSpread) * root.cover
                }
                gradient: Gradient {
                    GradientStop { position: 0; color: "black" }
                    GradientStop { position: 0.5 - 0.5 * root.initialSpread; color: "black" }
                    GradientStop { position: 0.5 - 0.375 * root.initialSpread; color: "#da000000" }
                    GradientStop { position: 0.5 - 0.25 * root.initialSpread; color: "#80000000" }
                    GradientStop { position: 0.5 - 0.125 * root.initialSpread; color: "#25000000" }
                    GradientStop { position: 0.5; color: "transparent" }
                    GradientStop { position: 0.5 + 0.125 * root.initialSpread; color: "#25000000" }
                    GradientStop { position: 0.5 + 0.25 * root.initialSpread; color: "#80000000" }
                    GradientStop { position: 0.5 + 0.375 * root.initialSpread; color: "#da000000" }
                    GradientStop { position: 0.5 + 0.5 * root.initialSpread; color: "black" }
                    GradientStop { position: 1; color: "black" }
                }
            }
            // Leave a faint central shadow late in the reveal. Peak alpha is 6%.
            Rectangle {
                anchors.fill: parent
                visible: root.prepared
                opacity: 0.405 * root.cover * (1 - root.cover) * (1 - root.cover)
                gradient: Gradient {
                    orientation: Gradient.Horizontal
                    GradientStop { position: 0.15; color: "transparent" }
                    GradientStop { position: 0.33; color: "#70000000" }
                    GradientStop { position: 0.5; color: "black" }
                    GradientStop { position: 0.67; color: "#70000000" }
                    GradientStop { position: 0.85; color: "transparent" }
                }
            }
            Rectangle {
                anchors.fill: parent
                color: "black"
                opacity: root.prepared ? root.centerCover : dim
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
