pragma ComponentBehavior: Bound
import QtQuick
import "Motion.js" as Motion

// Shared production renderer: settings previews and all outputs use this item.
Rectangle {
    id: root
    color: "#000000"
    clip: true
    property var settings: ({
            general: {
                selected: "matrix",
                brightness: 0.8,
                speed: 1,
                size: 1,
                fps_limit: 0
            },
            matrix: {
                columns: 80,
                trail_length: 0.75,
                glyph_cycle: 0.03,
                bloom: 0.15
            },
            dvd: {
                width: 220,
                speed: 180
            }
        })
    property bool running: visible
    property real seed: 0
    signal failed(string reason)
    property real elapsed: 0
    property real previewScale: 1
    readonly property bool matrixSelected: settings.general.selected === "matrix"
    FrameAnimation {
        running: root.running && root.visible && root.settings.general.fps_limit === 0
        onTriggered: root.elapsed += frameTime
    }
    Timer {
        id: cappedClock
        property double previous: 0
        interval: Math.max(1, Math.round(1000 / Math.max(1, root.settings.general.fps_limit)))
        running: root.running && root.visible && root.settings.general.fps_limit > 0
        repeat: true
        onRunningChanged: previous = Date.now()
        onTriggered: {
            const now = Date.now();
            root.elapsed += Math.max(0, (now - previous) / 1000);
            previous = now;
        }
    }
    Image {
        id: glyphAtlas
        visible: false
        source: "../assets/screensavers/matrixcode_msdf.png"
        smooth: true
    }
    ShaderEffect {
        id: simulation
        visible: false
        width: Math.max(1, Math.round(root.settings.matrix.columns / root.settings.general.size))
        height: Math.max(1, Math.round(width * root.height / Math.max(1, root.width)))
        property vector2d gridSize: Qt.vector2d(width, height)
        property real elapsed: root.elapsed
        property real speed: root.settings.general.speed
        property real trailLength: root.settings.matrix.trail_length
        property real glyphCycle: root.settings.matrix.glyph_cycle
        property real seed: root.seed
        onStatusChanged: {
            if (status === ShaderEffect.Error)
                root.failed(log);
        }
        fragmentShader: Qt.resolvedUrl("shaders/rain.frag.qsb")
    }
    ShaderEffectSource {
        id: rainTexture
        sourceItem: simulation
        textureSize: Qt.size(simulation.width, simulation.height)
        hideSource: true
        live: root.matrixSelected && root.running && root.visible
        smooth: false
        visible: false
    }
    ShaderEffect {
        anchors.fill: parent
        visible: root.matrixSelected
        property var atlas: glyphAtlas
        property var rainState: rainTexture
        property vector2d dimensions: Qt.vector2d(width, height)
        property real elapsed: root.elapsed
        property real columns: simulation.width
        property real brightness: root.settings.general.brightness
        property real speed: root.settings.general.speed
        property real trailLength: root.settings.matrix.trail_length
        property real glyphCycle: root.settings.matrix.glyph_cycle
        property real bloom: root.settings.matrix.bloom
        property real seed: root.seed
        onStatusChanged: {
            if (status === ShaderEffect.Error)
                root.failed(log);
        }
        fragmentShader: Qt.resolvedUrl("shaders/matrix.frag.qsb")
    }
    QtObject {
        id: dvdTint
        property color selected: dvd.bounceColors[dvd.motion.collisions % dvd.bounceColors.length]
    }
    Item {
        id: dvd
        visible: !root.matrixSelected
        width: Math.min(root.width * 0.75, root.settings.dvd.width * root.settings.general.size * root.previewScale)
        height: Math.min(root.height * 0.75, width / 2)
        readonly property var motion: Motion.dvd(root.elapsed, root.width, root.height, width, height, root.settings.dvd.speed * root.settings.general.speed * root.previewScale, root.seed)
        x: motion.x
        y: motion.y
        readonly property var bounceColors: ["#ff1644", "#00ff56", "#168cff", "#ffed00", "#ff16e8", "#00f5ff", "#ff8000"]
        Image {
            id: logo
            anchors.fill: parent
            source: "../assets/screensavers/dvd.svg"
            sourceSize.width: Math.ceil(width * (Screen.devicePixelRatio || 1))
            sourceSize.height: Math.ceil(height * (Screen.devicePixelRatio || 1))
            visible: false
        }
        ShaderEffect {
            anchors.fill: parent
            property var source: logo
            property color tint: {
                const c = dvdTint.selected;
                return Qt.rgba(c.r * root.settings.general.brightness, c.g * root.settings.general.brightness, c.b * root.settings.general.brightness, 1);
            }
            onStatusChanged: {
                if (status === ShaderEffect.Error)
                    root.failed(log);
            }
            fragmentShader: Qt.resolvedUrl("shaders/tint.frag.qsb")
        }
    }
}
