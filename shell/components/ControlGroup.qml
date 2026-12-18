import QtQuick
import QtQuick.Layouts
import "../theme"

// Tonal card with a shared quiet outline and 16px content inset.
Rectangle {
    id: root
    default property alias content: layout.data
    property bool flat: false
    property bool tonal: false
    property int inset: flat ? 0 : 16
    implicitHeight: layout.implicitHeight + 2 * inset
    implicitWidth: 240
    radius: tonal ? Material.shape.large : Material.shape.medium
    // Keep translucent tiles light at low alpha and dark enough for text when opaque.
    readonly property color tileColor: Qt.tint(Material.colors.surface_container_low, Qt.alpha(Material.colors.on_surface, Math.pow(1 - Theme.nestedOpacity, 4)))
    color: flat ? "transparent" : Qt.alpha(tonal ? tileColor : Material.colors.surface_container_low, Theme.nestedOpacity)
    border.width: flat ? 0 : 1
    border.color: tonal ? Qt.alpha(Material.colors.on_surface, 0.075) : Qt.alpha(Material.colors.primary, 0.65)
    Behavior on color {
        SurfaceColorAnimation {}
    }
    Behavior on border.color {
        SurfaceColorAnimation {}
    }
    SurfaceOutline {
        visible: !root.flat && !root.tonal
        cornerRadius: parent.radius
    }
    ColumnLayout {
        id: layout
        anchors.fill: parent
        anchors.margins: root.inset
        spacing: 8
    }
}
