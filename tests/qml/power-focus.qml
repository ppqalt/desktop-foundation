import QtQuick
import QtQuick.Window
import QtTest
import Quickshell
import "shell/surfaces"

ShellRoot {
    id: fixture
    property int stage: 0
    property int failures: 0
    property bool saved: false
    property bool confirmationSaved: false
    property bool shown: false
    property var entranceSamples: []
    property var lifecycle: ({
            powerEnabled: true
        })
    function check(condition, detail) {
        if (!condition) {
            failures++;
            console.error("POWER_FAIL " + detail);
        }
    }
    function find(node, name) {
        if (node.objectName === name)
            return node;
        for (const child of node.children || []) {
            const found = find(child, name);
            if (found)
                return found;
        }
        return null;
    }
    PowerFixture {
        id: power
        width: 900
        height: 760
        visible: false
        lifecycle: fixture.lifecycle
        TestCase {
            id: keyboard
            name: "PowerInput"
            optional: true
            when: false
        }
    }
    // Rendering another window must not consume Power's entrance while its
    // own platform surface has yet to become visible.
    Window {
        width: 80
        height: 80
        visible: true
        Rectangle {
            anchors.fill: parent
            color: "black"
        }
        FrameAnimation {
            running: !fixture.shown
        }
    }
    Connections {
        target: power
        function onFrameSwapped() {
            if (fixture.stage !== 0 || !fixture.shown)
                return;
            const card = power.motionItem;
            fixture.entranceSamples.push({
                opacity: card.opacity,
                scale: card.scale
            });
        }
    }
    Timer {
        interval: 250
        running: true
        onTriggered: {
            const card = power.motionItem;
            fixture.check(!power.entered && card.opacity === 0 && card.scale === 0.97, "Hidden surface consumed the entrance before its own first frame");
            fixture.shown = true;
            power.visible = true;
            power.requestActivate();
        }
    }
    Timer {
        interval: 200
        running: true
        repeat: true
        onTriggered: {
            if (!fixture.shown)
                return;
            const card = power.motionItem;
            if (fixture.stage === 0) {
                if (!power.entered || card.opacity !== 1 || card.scale !== 1)
                    return;
                power.requestActivate();
                fixture.check(card && card.width === 560, "Power does not share the standard card width");
                fixture.check(card && card.opacity === 1 && card.scale === 1, "Entrance did not finish");
                fixture.check(card.geometryMotionEnabled, "Confirmation motion is disabled after entrance");
                fixture.check(fixture.entranceSamples.length > 2, "Entrance had no rendered intermediate frames");
                fixture.check(fixture.entranceSamples[0].opacity < 1 && fixture.entranceSamples[0].scale < 1, "First rendered frame appeared at the final opacity/scale");
                fixture.check(fixture.entranceSamples.some(sample => sample.opacity > 0 && sample.opacity < 1 && sample.scale > 0.97 && sample.scale < 1), "Rendered frames did not include the shared fade and scale transition");
                console.log("POWER_ENTRANCE " + JSON.stringify(fixture.entranceSamples));
                const row = find(card, "power-action-suspend");
                fixture.check(row && row.height === 72, "Power rows do not share the standard rhythm");
            } else if (fixture.stage === 1) {
                fixture.check(card.activeFocus, "Power has no actual Qt input focus");
                keyboard.keyClick(Qt.Key_Tab);
                fixture.check(power.selected === 1, "Tab does not reach the second action");
                keyboard.keyClick(Qt.Key_Tab, Qt.ShiftModifier);
                fixture.check(power.selected === 0, "Shift+Tab does not return to the first action");
                keyboard.keyClick(Qt.Key_End);
                fixture.check(power.selected === 3, "End does not reach the last action");
                keyboard.keyClick(Qt.Key_Home);
                keyboard.keyClick(Qt.Key_Down);
                fixture.check(power.selected === 1, "Arrow navigation is lost");
            } else if (fixture.stage === 2) {
                const directory = Quickshell.env("DF_QOL_PREVIEW_DIR");
                if (directory && !fixture.saved) {
                    fixture.saved = true;
                    card.grabToImage(result => result.saveToFile(directory + "/power.png"));
                    return;
                }
                keyboard.keyClick(Qt.Key_Space);
                fixture.check(!power.busy && power.armed === 1, "First click executed rather than confirming");
            } else if (fixture.stage === 3) {
                if (Math.abs(card.width - card.height) >= 1 || Math.abs(card.radius * 2 - card.width) >= 1)
                    return;
                const directory = Quickshell.env("DF_QOL_PREVIEW_DIR");
                if (directory && !fixture.confirmationSaved) {
                    fixture.confirmationSaved = true;
                    card.grabToImage(result => result.saveToFile(directory + "/power-confirmation.png"));
                    return;
                }
                const icon = find(card, "power-action-logout");
                fixture.check(icon && icon.visible, "Confirmation lost the selected action");
                fixture.check(Math.abs(card.width - card.height) < 1 && Math.abs(card.radius * 2 - card.width) < 1, "Power confirmation is not circular");
                keyboard.keyClick(Qt.Key_Escape);
                fixture.check(power.armed === -1 && !power.closing, "Escape did not cancel confirmation");
                keyboard.keyClick(Qt.Key_Space);
                keyboard.keyClick(Qt.Key_Space);
                fixture.check(power.busy, "Space did not invoke the inert worker");
                keyboard.keyClick(Qt.Key_Down);
                fixture.check(power.selected === 1, "Pending action did not block a second action");
                keyboard.keyClick(Qt.Key_Escape);
                fixture.check(power.closing && power.busy, "A pending session action blocked Escape");
            } else if (fixture.stage === 4) {
                fixture.check(fixture.lifecycle.powerEnabled && power.busy, "Closing disposed the pending session action");
                power.present();
                fixture.check(!power.closing, "Reopen waited for the pending session action");
            } else if (fixture.stage === 5) {
                if (power.busy)
                    return;
                fixture.check(power.error === "Isolated action error", "Action failure is not visible");
                fixture.check(fixture.lifecycle.powerEnabled, "Failed action closed the surface");
                fixture.check(power.armed === -1, "Failed action did not return to the choices");
                keyboard.keyClick(Qt.Key_Escape);
                fixture.check(power.closing && fixture.lifecycle.powerEnabled, "Escape bypasses the shared exit animation");
                fixture.check(!card.geometryMotionEnabled, "Card geometry can still animate during exit");
                keyboard.keyClick(Qt.Key_Return);
            } else if (fixture.stage === 6) {
                fixture.check(!fixture.lifecycle.powerEnabled, "Exit animation did not close the surface");
                // Re-present the offscreen host to check dismissal by clicking outside.
                power.present();
                fixture.lifecycle.powerEnabled = true;
                card.forceActiveFocus();
            } else if (fixture.stage === 7) {
                keyboard.mouseClick(power.contentItem, 5, 5, Qt.LeftButton);
                fixture.check(power.closing && fixture.lifecycle.powerEnabled, "Outside click lost the animated close action");
            } else if (fixture.stage === 8) {
                fixture.check(!fixture.lifecycle.powerEnabled, "Mouse exit did not complete");
                console.log("POWER_RESULT " + JSON.stringify({
                    failures: fixture.failures
                }));
                Qt.quit();
            }
            fixture.stage++;
        }
    }
    Timer {
        interval: 5000
        running: true
        onTriggered: {
            console.error("POWER_FAIL fixture timed out");
            Qt.quit();
        }
    }
}
