pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import "../components"
import "../theme"

ColumnLayout {
    id: root
    property var controller: null
    property var draft: controller?.settings ?? null
    property bool previewActive: visible
    readonly property int offSeconds: draft?.general.display_off_seconds ?? 0
    readonly property int frameLimit: draft?.general.fps_limit ?? 0
    readonly property var offValues: [0, 300, 900].includes(offSeconds) ? [0, 300, 900] : [0, 300, 900, offSeconds]
    readonly property var frameValues: [0, 60, 120, 144].includes(frameLimit) ? [0, 60, 120, 144] : [0, 60, 120, 144, frameLimit]
    spacing: 8
    function preview(key, value): void {
        const next = JSON.parse(JSON.stringify(draft));
        const parts = key.split(".");
        next[parts[0]][parts[1]] = value;
        draft = next;
    }
    Connections {
        target: root.controller
        function onSettingsChanged(): void {
            root.draft = root.controller.settings;
        }
    }
    WidgetStatus {
        Layout.fillWidth: true
        visible: !!root.controller?.error
        message: root.controller?.error ?? ""
    }
    ControlChoice {
        Layout.fillWidth: true
        model: ["Matrix", "DVD Bounce"]
        currentIndex: root.draft?.general.selected === "dvd" ? 1 : 0
        enabled: root.draft !== null && !root.controller?.saving
        Accessible.name: "Screensaver"
        onActivated: index => {
            const value = index === 0 ? "matrix" : "dvd";
            root.preview("general.selected", value);
            root.controller?.save("general.selected", value);
        }
    }
    Loader {
        Layout.fillWidth: true
        Layout.preferredHeight: 210
        active: root.draft !== null && root.previewActive
        sourceComponent: SaverView {
            settings: root.draft
            previewScale: width / 2560
        }
    }
    RowLayout {
        Layout.fillWidth: true
        Text {
            Layout.fillWidth: true
            text: "Automatic"
            color: Material.colors.on_surface
            font.family: Theme.typography.family
            font.pixelSize: Material.type.bodyMedium
        }
        ControlSwitch {
            text: "Automatic screensaver"
            marked: root.draft?.general.enabled ?? false
            enabled: root.draft !== null && !root.controller?.saving
            onClicked: root.controller?.save("general.enabled", !root.draft.general.enabled)
        }
        ControlAction {
            text: "Start"
            compact: true
            enabled: root.draft !== null
            onClicked: root.controller?.start()
        }
    }
    Repeater {
        model: [
            {
                label: "Brightness",
                key: "general.brightness",
                low: 0.05,
                high: 1,
                step: 0.05
            },
            {
                label: "Speed",
                key: "general.speed",
                low: 0.1,
                high: 4,
                step: 0.1
            },
            {
                label: "Size",
                key: "general.size",
                low: 0.25,
                high: 4,
                step: 0.05
            },
            {
                label: "Idle minutes",
                key: "general.idle_seconds",
                low: 60,
                high: 1800,
                step: 60
            },
            {
                label: "Columns",
                key: "matrix.columns",
                low: 20,
                high: 240,
                step: 1
            },
            {
                label: "Trail length",
                key: "matrix.trail_length",
                low: 0.1,
                high: 2,
                step: 0.05
            },
            {
                label: "Glyph cycling",
                key: "matrix.glyph_cycle",
                low: 0,
                high: 1,
                step: 0.01
            },
            {
                label: "Bloom",
                key: "matrix.bloom",
                low: 0,
                high: 0.5,
                step: 0.01
            },
            {
                label: "Logo width",
                key: "dvd.width",
                low: 40,
                high: 800,
                step: 10
            },
            {
                label: "Bounce speed",
                key: "dvd.speed",
                low: 10,
                high: 1000,
                step: 10
            }
        ]
        ColumnLayout {
            id: row
            required property var modelData
            Layout.fillWidth: true
            visible: root.draft !== null && (!modelData.key.startsWith("matrix.") || root.draft.general.selected === "matrix") && (!modelData.key.startsWith("dvd.") || root.draft.general.selected === "dvd")
            spacing: 0
            RowLayout {
                Layout.fillWidth: true
                Text {
                    Layout.fillWidth: true
                    text: row.modelData.label
                    color: Material.colors.on_surface
                    font.family: Theme.typography.family
                    font.pixelSize: Material.type.bodyMedium
                }
                Text {
                    text: {
                        const parts = row.modelData.key.split(".");
                        const value = root.draft?.[parts[0]]?.[parts[1]] ?? 0;
                        return row.modelData.key === "general.idle_seconds" ? String(value / 60) : String(Math.round(value * 100) / 100);
                    }
                    color: Material.colors.on_surface_variant
                    font.family: Theme.typography.family
                    font.pixelSize: Material.type.labelSmall
                }
            }
            FoundationSlider {
                id: slider
                Layout.fillWidth: true
                from: row.modelData.low
                to: row.modelData.high
                stepSize: row.modelData.step
                enabled: root.draft !== null && !root.controller?.saving
                Accessible.name: row.modelData.label
                Binding {
                    target: slider
                    property: "value"
                    value: {
                        const parts = row.modelData.key.split(".");
                        return root.draft?.[parts[0]]?.[parts[1]] ?? row.modelData.low;
                    }
                    when: !slider.pressed
                }
                onPreviewRequested: nextValue => root.preview(row.modelData.key, nextValue)
                onCommitRequested: nextValue => root.controller?.save(row.modelData.key, nextValue)
            }
        }
    }
    ControlChoice {
        Layout.fillWidth: true
        model: root.offValues.map(v => v === 0 ? "Display off: never" : "Display off: after " + v + " seconds")
        currentIndex: root.offValues.indexOf(root.offSeconds)
        enabled: root.draft !== null && !root.controller?.saving
        Accessible.name: "Display power-off after screensaver"
        onActivated: index => root.controller?.save("general.display_off_seconds", root.offValues[index])
    }
    ControlChoice {
        Layout.fillWidth: true
        model: root.frameValues.map(v => v === 0 ? "Frame rate: monitor refresh" : "Frame rate: " + v)
        currentIndex: root.frameValues.indexOf(root.frameLimit)
        enabled: root.draft !== null && !root.controller?.saving
        Accessible.name: "Screensaver frame rate"
        onActivated: index => root.controller?.save("general.fps_limit", root.frameValues[index])
    }
}
