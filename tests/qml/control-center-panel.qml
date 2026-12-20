import QtQuick
import Quickshell
import "shell/surfaces"

// Resolve the real PanelWindow backend without creating a visible sidebar.
// Run via tests/test-control-center from a Wayland session.
ShellRoot {
    property Component productionPanel: Component {
        ControlCenter {
            sidebarStyle: ({})
        }
    }
    Component.onCompleted: Qt.callLater(() => Qt.quit())
}
