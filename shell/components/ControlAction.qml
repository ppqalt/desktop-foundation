import QtQuick
import "../theme"

ControlButton {
    id: root
    property bool heading: false
    property bool roundIcon: false
    property bool tonalIcon: false
    property string detail: ""
    property string badge: ""
    property string symbol: ""
    property bool marked: false
    property bool compact: false
    property bool toggle: false
    property bool iconOnly: false
    property bool destructive: false
    readonly property bool centeredLabel: compact && !symbol && !badge && !detail
    // Compact = M3 small button, 40dp visual in a 48dp input target.
    // Otherwise use M3 one/two-line list items, 56/72dp.
    readonly property real labelHeight: compact ? Material.type.labelLine : Material.type.bodyLargeLine
    readonly property real textHeight: labelHeight + (detail ? Material.type.bodyMediumLine : 0)
    // Include the real label metrics and the control style's content padding.
    readonly property real minimumContentWidth: iconOnly ? Material.control.target : Math.ceil(actionLabel.implicitWidth) + 40 + (symbol ? 28 : 0) + badgeLabel.implicitWidth + leftPadding + rightPadding
    implicitHeight: iconOnly ? Material.control.target : Math.max(compact ? Material.control.target : detail ? Material.control.listTwoLine : Material.control.listOneLine, textHeight + (compact ? 16 : 24))
    implicitWidth: compact ? iconOnly ? Material.control.target : Math.max(Material.control.compactButtonWidth, Material.effectiveTextScale > 1 ? Math.ceil(actionLabel.implicitWidth) + 48 + (symbol ? 28 : 0) + badgeLabel.implicitWidth : 0) : Material.control.listWidth
    Accessible.name: text + (detail ? ", " + detail : "") + (badge ? ", " + badge : "")
    Accessible.role: toggle ? Accessible.CheckBox : Accessible.Button
    Accessible.checkable: toggle
    Accessible.checked: toggle && marked
    readonly property color ink: !enabled ? Material.colors.on_surface : tonalIcon ? Material.colors.on_surface : roundIcon ? marked ? Material.colors.on_error_container : Material.colors.primary : destructive ? marked ? Material.colors.on_error : Material.colors.on_error_container : compact ? marked ? Material.colors.on_primary : toggle ? Material.colors.on_surface_variant : Material.colors.on_secondary_container : marked ? Material.colors.on_secondary_container : Material.colors.on_surface
    background: Item {
        Rectangle {
            id: fill
            anchors.fill: parent
            anchors.topMargin: root.roundIcon ? 2 : root.compact ? 4 : 0
            anchors.bottomMargin: root.roundIcon ? 2 : root.compact ? 4 : 0
            anchors.leftMargin: root.roundIcon ? 2 : 0
            anchors.rightMargin: root.roundIcon ? 2 : 0
            radius: root.roundIcon ? height / 2 : Math.max(0, corner.value)
            color: !root.enabled ? Material.colors.on_surface : root.roundIcon ? root.marked ? Material.colors.error_container : Qt.alpha(Material.colors.primary, 0.12) : root.destructive ? root.marked ? Material.colors.error : Material.colors.error_container : root.tonalIcon ? "transparent" : root.compact ? root.marked ? Material.colors.primary : root.toggle ? Material.colors.surface_container : Material.colors.secondary_container : root.marked ? Material.colors.secondary_container : "transparent"
            opacity: root.enabled ? 1 : Material.state.disabledContainer
            SpringValue {
                id: corner
                targetValue: root.compact ? root.down ? 8 : root.toggle && root.marked ? 12 : fill.height / 2 : 12
            }
            Behavior on color {
                SurfaceColorAnimation {}
            }
            StateLayer {
                cornerRadius: fill.radius
                color: root.ink
                pressed: root.down
                focused: root.visualFocus
                hovered: root.hovered
            }
        }
        SurfaceOutline {
            anchors.fill: fill
            cornerRadius: fill.radius
            glowStyle: Material.outlineGlow.control
            glowColor: root.destructive ? Material.colors.error : root.marked ? Material.colors.primary : Material.colors.secondary
            hovered: root.hovered
            visible: root.compact && root.enabled && !root.roundIcon
        }
        FocusIndicator {
            anchors.fill: fill
            cornerRadius: fill.radius
            visible: root.visualFocus
        }
    }
    contentItem: Item {
        opacity: root.enabled ? 1 : Material.state.disabledContent
        Rectangle {
            visible: root.tonalIcon
            anchors.centerIn: glyph
            width: 44
            height: width
            radius: width / 2
            color: Qt.alpha(Material.colors.primary, 0.12)
        }
        ControlIcon {
            id: glyph
            anchors.left: parent.left
            anchors.leftMargin: root.iconOnly ? (parent.width - width) / 2 : 16
            anchors.verticalCenter: parent.verticalCenter
            name: root.symbol
            width: root.compact && !root.iconOnly ? 20 : 24
            height: width
            color: root.tonalIcon ? Material.colors.primary : root.ink
            visible: root.symbol !== ""
        }
        Column {
            visible: !root.iconOnly
            anchors.left: parent.left
            anchors.leftMargin: root.symbol ? root.compact ? 44 : root.tonalIcon ? 64 : 56 : 16
            anchors.right: root.centeredLabel ? parent.right : badgeLabel.left
            anchors.rightMargin: root.centeredLabel ? 16 : 8
            anchors.verticalCenter: parent.verticalCenter
            Text {
                id: actionLabel
                width: parent.width
                text: root.text
                horizontalAlignment: root.centeredLabel ? Text.AlignHCenter : Text.AlignLeft
                textFormat: Text.PlainText
                color: root.ink
                elide: Text.ElideRight
                font.family: Theme.typography.family
                font.pixelSize: root.compact ? Material.type.labelLarge : Material.type.bodyLarge
                font.weight: root.heading ? Font.DemiBold : root.compact ? Font.Medium : Font.Normal
                font.letterSpacing: root.compact ? 0.1 : 0.5
                lineHeightMode: Text.FixedHeight
                lineHeight: root.compact ? Material.type.labelLine : Material.type.bodyLargeLine
            }
            Text {
                width: parent.width
                visible: root.detail !== ""
                text: root.detail
                textFormat: Text.PlainText
                color: Material.colors.on_surface_variant
                elide: Text.ElideRight
                font.family: Theme.typography.family
                font.pixelSize: Material.type.bodyMedium
                font.letterSpacing: 0.25
                lineHeightMode: Text.FixedHeight
                lineHeight: Material.type.bodyMediumLine
            }
        }
        Text {
            id: badgeLabel
            anchors.right: parent.right
            anchors.rightMargin: 16
            anchors.verticalCenter: parent.verticalCenter
            text: root.badge
            textFormat: Text.PlainText
            color: root.ink
            font.family: Theme.typography.family
            font.pixelSize: Material.type.labelLarge
        }
    }
}
