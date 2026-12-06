import QtQuick
import "../theme"

// Thin transparent bands keep the glow outside the edge without an offscreen pass.
Item {
    id: root
    property real cornerRadius: Material.shape.extraLarge
    property bool hovered: pointerHover.hovered
    property bool focused: false
    property var glowStyle: Material.outlineGlow.surface
    property color glowColor: Material.colors.primary
    anchors.fill: parent
    opacity: !enabled ? 0 : focused ? glowStyle.focus : hovered ? glowStyle.hover : glowStyle.idle
    Behavior on opacity {
        SurfaceAnimation {
            duration: Material.motion.fastEffects
        }
    }
    HoverHandler {
        id: pointerHover
    }
    Repeater {
        model: root.glowStyle.bands
        Rectangle {
            required property int index
            required property real modelData
            anchors.fill: parent
            anchors.margins: -(index + 1)
            radius: root.cornerRadius + index + 1
            color: "transparent"
            border.width: 1
            border.color: Qt.alpha(root.glowColor, modelData)
        }
    }
}
