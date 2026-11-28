pragma ComponentBehavior: Bound
import QtQuick
import Quickshell
import Quickshell.Wayland

Scope {
    id: root
    required property var settings
    property bool renderActive: true
    readonly property var windows: outputVariants.instances
    signal failed(string reason)
    signal dismissed
    Variants {
        id: outputVariants
        objectName: "screensaverOutputs"
        model: Quickshell.screens
        PanelWindow {
            id: output
            required property var modelData
            screen: modelData
            anchors {
                top: true
                bottom: true
                left: true
                right: true
            }
            color: "#000000"
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.namespace: "desktop-foundation-screensaver"
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.Exclusive
            SaverView {
                anchors.fill: parent
                settings: root.settings
                running: root.renderActive
                onFailed: reason => root.failed(reason)
                seed: output.screen.name.split("").reduce((sum, c) => (sum * 31 + c.charCodeAt(0)) % 1000, 0)
            }
            FocusScope {
                anchors.fill: parent
                focus: true
                Keys.onPressed: event => {
                    event.accepted = true;
                    if (!event.isAutoRepeat)
                        root.dismissed();
                }
                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: false
                    acceptedButtons: Qt.AllButtons
                    cursorShape: Qt.BlankCursor
                    onPressed: root.dismissed()
                    onWheel: wheel => wheel.accepted = true
                }
            }
        }
    }
}
