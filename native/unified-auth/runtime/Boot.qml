import QtQuick
import "auth"

Window {
    visibility: Window.FullScreen
    color: "black"
    AuthScene {
        objectName: "scene"
        anchors.fill: parent
        authenticationVisible: false
        perimeterFeedback: true
        enabled: false
    }
}
