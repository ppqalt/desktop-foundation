import QtQuick
import "auth"

Window {
    width: 1280
    height: 720
    visible: true
    color: "black"
    AuthScene {
        id: scene
        objectName: "scene"
        anchors.fill: parent
        authenticationVisible: false
        perimeterFeedback: true
        enabled: false
        settings: ({movement: {enabled: false}})
    }
}
