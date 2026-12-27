import QtQuick
import "../theme"

Rectangle {
    id: root
    property bool panelStyle: false
    radius: panelStyle ? Material.shape.medium : Material.shape.extraLarge
    color: panelStyle ? Theme.panelGlass(Material.colors.surface, Theme.surfaceOpacity)
        : Theme.surface(Material.colors.surface_container_low)
    border.width: 1
    border.color: Qt.alpha(Material.colors.primary, panelStyle ? Theme.panelBorderOpacity : 0.65)
    Behavior on color {
        SurfaceColorAnimation {}
    }
    Behavior on border.color {
        SurfaceColorAnimation {}
    }
    SurfaceOutline {
        visible: !root.panelStyle
        cornerRadius: parent.radius
    }
}
