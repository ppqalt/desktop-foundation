import QtQuick
import "../theme"

Rectangle {
    id: root
    objectName: "focusIndicator"
    property real cornerRadius: Material.shape.medium
    anchors.fill: parent
    anchors.margins: -3
    radius: cornerRadius + 3
    color: "transparent"
    border.width: 3
    border.color: Material.colors.primary
    SurfaceOutline {
        cornerRadius: root.radius
        glowStyle: Material.outlineGlow.control
        focused: true
    }
    // Caller controls visibility; this decoration never owns input or focus.
}
