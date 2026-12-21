import QtQuick
import QtQuick.Effects

Item {
    id: root
    property var wallpaper: ({ kind: "solid", color: "#000000" })
    property var settings: ({})
    property bool active: true
    property bool sleeping: false
    property real brightnessLimit: 0.8
    readonly property bool video: wallpaper.kind === "video" && (wallpaper.url ?? "").length > 0
    readonly property bool ready: video
        ? (videoLoader.item?.ready ?? false) || still.status === Image.Ready
            || videoLoader.status === Loader.Error || (videoLoader.item?.error ?? "").length > 0
        : still.status !== Image.Loading
    readonly property bool playing: active && !sleeping && video
    Rectangle { anchors.fill: parent; color: root.wallpaper.color ?? "#000000" }
    Item {
        id: source
        anchors.fill: parent
        visible: false
        Loader {
            id: videoLoader
            anchors.fill: parent
            active: root.video
            source: active ? Qt.resolvedUrl("MpvSurface.qml") : ""
            onLoaded: {
                item.source = Qt.binding(() => root.wallpaper.url ?? "");
                item.playing = Qt.binding(() => root.playing);
                item.hardwareDecode = Qt.binding(() => root.settings.hardware_decode ?? true);
                item.speed = Qt.binding(() => root.settings.playback_speed ?? 1);
                item.fillMode = Qt.binding(() => root.settings.scaling ?? "fill");
            }
        }
        Image {
            id: still
            anchors.fill: parent
            source: root.video ? (root.wallpaper.fallback_url ?? "") : (root.wallpaper.url ?? "")
            visible: !root.video || !videoLoader.item || !videoLoader.item.ready || videoLoader.item.error.length > 0
            asynchronous: true
            cache: true
            fillMode: root.settings.scaling === "fit" ? Image.PreserveAspectFit
                : root.settings.scaling === "stretch" ? Image.Stretch : Image.PreserveAspectCrop
        }
        Rectangle {
            anchors.fill: parent
            visible: root.wallpaper.kind === "procedural"
            color: "#000000"
            Rectangle {
                width: Math.max(parent.width, parent.height) * 0.65
                height: width
                radius: width / 2
                color: "#173a50"
                opacity: 0.55
                x: parent.width * 0.5 - width / 2 + Math.sin(atmosphere.phase * 0.41) * parent.width * 0.3
                y: parent.height * 0.5 - height / 2 + Math.cos(atmosphere.phase * 0.27) * parent.height * 0.25
            }
        }
    }
    QtObject {
        id: atmosphere
        property real phase: 0
        property FrameAnimation frames: FrameAnimation {
            running: root.active && !root.sleeping && root.wallpaper.kind === "procedural"
            onTriggered: atmosphere.phase += Math.min(frameTime, 0.1)
        }
    }
    MultiEffect {
        anchors.fill: parent
        source: source
        blurEnabled: (root.settings.background_blur ?? 0) > 0
        blurMax: Math.max(1, Math.min(64, root.settings.background_blur ?? 0))
        blur: 1
        saturation: Math.max(-1, Math.min(1, (root.settings.saturation ?? 1) - 1))
        contrast: Math.max(-1, Math.min(1, (root.settings.contrast ?? 1) - 1))
        opacity: Math.max(0, Math.min(1, root.settings.opacity ?? 1))
    }
    Rectangle {
        anchors.fill: parent
        color: "#000000"
        opacity: 1 - Math.max(0, Math.min(root.brightnessLimit, root.settings.brightness ?? 0.65))
    }
}
