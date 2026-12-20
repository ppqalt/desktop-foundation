import QtQuick
import QtQuick.Layouts
import "../theme"

ControlAction {
    required property ControlVolumeRow level
    Layout.preferredWidth: Material.control.target
    enabled: level.enabled
    compact: true
    roundIcon: true
    iconOnly: true
    toggle: true
    marked: level.muted
    symbol: marked ? level.mutedSymbol : level.muteSymbol
    text: marked ? "Unmute" : "Mute"
    Accessible.name: level.muteAccessibleLabel + " mute"
    onClicked: level.muteRequested()
}
