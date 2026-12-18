import QtQuick
import QtQuick.Controls
import "../theme"

// Keep the menu mapped through exit; Qt owns interruption/reopen and focus scope.
Popup {
    id: root
    property bool split: false
    property bool dismissing: false
    opacity: 0
    onAboutToShow: dismissing = false
    onAboutToHide: dismissing = true
    enter: Transition {
        SurfaceAnimation {
            property: "opacity"
            to: 1
            duration: Theme.timing.fast
        }
    }
    exit: Transition {
        SurfaceAnimation {
            property: "opacity"
            to: 0
            duration: Theme.timing.exit
        }
    }
    background: SurfaceCard {
        radius: root.split ? Material.shape.large : Material.shape.small
        border.color: Qt.alpha(Material.colors.primary, root.split ? 0.17 : 0.65)
        color: root.split ? Qt.alpha(Material.colors.surface_container, 0.88) : Theme.surface(Material.colors.surface_container)
    }
}
