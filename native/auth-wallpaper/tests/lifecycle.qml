import QtQuick
import QtQuick.Window
import Foundation.Auth 1.0
Window {
    id: root
    visible: true
    width: 320
    height: 180
    property int step: 0
    property bool decoded: false
    property string prefix: Qt.application.arguments[Qt.application.arguments.length - 1]
    function capture(name) { video.grabToImage(result => { if (!result.saveToFile(prefix + name + ".png")) Qt.exit(5); }); }
    MpvWallpaper {
        id: video
        anchors.fill: parent
        playing: true
        hardwareDecode: false
        fillMode: "fill"
        source: Qt.application.arguments[Qt.application.arguments.length - 2]
        onReadyChanged: if (ready) root.decoded = true
        onErrorChanged: if (error.length && root.step < 5) { console.error(error); Qt.exit(2); }
    }
    Timer {
        interval: 600
        running: true
        repeat: true
        onTriggered: {
            if (root.step === 0 && !root.decoded) return;
            if (root.step === 0) root.capture("playing-a");
            if (root.step === 1) { root.capture("playing-b"); video.playing = false; }
            if (root.step === 2) root.capture("paused-a");
            if (root.step === 3) { root.capture("paused-b"); video.speed = 1.25; video.playing = true; }
            if (root.step === 4) video.source = "";
            if (root.step === 5) video.source = "https://example.com/forbidden.mp4";
            if (root.step === 6) {
                if (video.ready || video.error.length === 0) Qt.exit(3);
                else Qt.quit();
            }
            root.step++;
        }
    }
    Timer { interval: 10000; running: true; onTriggered: Qt.exit(4) }
}
