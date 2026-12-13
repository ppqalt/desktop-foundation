import QtQuick
import Quickshell
import Foundation.Auth

ShellRoot {
    MpvWallpaper { visible: false }
    Timer {
        interval: 20
        running: true
        onTriggered: { console.log("DF_AUTH_RUNTIME_READY"); Qt.quit(); }
    }
}
