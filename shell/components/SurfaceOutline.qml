import QtQuick
import "../theme"

// Thin transparent bands keep the glow outside the edge without an offscreen pass.
Item {
    id: root
    property real cornerRadius: Material.shape.extraLarge
    property bool hovered: pointerHover.hovered
    property bool focused: false
    anchors.fill: parent
    opacity: !enabled ? 0 : focused ? Material.outlineGlow.focus : hovered ? Material.outlineGlow.hover : Material.outlineGlow.idle
    Behavior on opacity {
        SurfaceAnimation {
            duration: Material.motion.fastEffects
        }
    }
    HoverHandler {
        id: pointerHover
    }
    Repeater {
        model: Material.outlineGlow.bands
        Rectangle {
            required property int index
            required property real modelData
            anchors.fill: parent
            anchors.margins: -(index + 1)
            radius: root.cornerRadius + index + 1
            color: "transparent"
            border.width: 1
            border.color: Qt.alpha(Material.colors.primary, modelData)
        }
    }
}
