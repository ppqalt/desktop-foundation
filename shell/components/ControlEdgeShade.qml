pragma ComponentBehavior: Bound
import QtQuick

Rectangle {
    id: edgeShade
    required property bool horizontal
    required property color shade
    gradient: Gradient {
        orientation: edgeShade.horizontal ? Gradient.Horizontal : Gradient.Vertical
        GradientStop { position: 0; color: edgeShade.shade }
        GradientStop { position: 0.45; color: edgeShade.shade }
        GradientStop { position: 1; color: "transparent" }
    }
}
