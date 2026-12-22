import QtQuick
import QtQuick.Window
import QtTest
import Quickshell
import Quickshell.Io
import "shell/surfaces"

ShellRoot {
    id: fixture
    property int stage: 0
    property int failures: 0
    property bool enabled: true
    property bool concurrentSent: false
    property bool updateCacheChecked: false
    property bool editorChecked: false
    property bool rapidNavigationChecked: false
    Process {
        id: updateWriter
        command: ["/bin/sh", "-c", "cp \"$DF_MAINTENANCE_NEXT_REPORT\" \"$DF_MAINTENANCE_REPORT.pending\" && mv \"$DF_MAINTENANCE_REPORT.pending\" \"$DF_MAINTENANCE_REPORT\""]
    }
    property int count: 0
    property real velocity: 0
    function check(ok, why) {
        if (!ok) {
            failures++;
            console.error("CONTROL_FAIL " + why);
        }
    }
    function find(item, name) {
        if (item.objectName === name)
            return item;
        for (const child of item.children || []) {
            const found = find(child, name);
            if (found)
                return found;
        }
        return null;
    }
    readonly property var panel: loader.item
    LazyLoader {
        id: loader
        active: fixture.enabled
        ControlCenterFixture {
            recording: ({
                    prepared: true,
                    bufferSeconds: 300,
                    state: {
                        phase: "replay",
                        control_protocol: 2,
                        replay: true,
                        replay_status: "buffering"
                    }
                })
            width: 720
            height: 1000
            sidebarStyle: ({
                    width: 720,
                    padding: 12,
                    radius: 14,
                    opacity: 0.25,
                    openingMs: 240,
                    closingMs: 180
                })
            onDismissed: fixture.enabled = false
            TestCase {
                id: keys
                name: "ControlKeys"
                optional: true
                when: false
            }
            function testApplicationDrag(application) {
                keys.wait(50); // Allow the newly opened Audio page to lay out.
                fixture.check(application.width > 100, "application drag fixture has no usable width");
                keys.mousePress(application, application.width * .4, application.height / 2);
                fixture.check(application.pressed, "application slider did not retain initial press");
                const updated = JSON.parse(JSON.stringify(panel.stateData));
                updated.audio.applications[0].volume = 5;
                panel.stateData = updated;
                panel.syncApplications();
                fixture.check(find(panel.contentItem, "applicationVolume-100") === application, "audio readback recreated the held application slider");
                fixture.check(application.pressed, "audio readback cancelled the drag");
                const reordered = JSON.parse(JSON.stringify(updated));
                reordered.audio.applications.unshift({
                    id: 43,
                    serial: "101",
                    name: "Other player",
                    volume: 25
                });
                panel.stateData = reordered;
                panel.syncApplications();
                fixture.check(find(panel.contentItem, "applicationVolume-100") === application && application.pressed, "stream insertion replaced the held slider");
                const heldValue = application.value;
                fixture.check(heldValue !== 5, "audio readback replaced the held pointer value");
                keys.mouseMove(application, application.width * .7, application.height / 2, 20);
                fixture.check(application.value > heldValue, "held application slider stopped following the pointer");
                keys.mouseRelease(application, application.width * .7, application.height / 2);
                fixture.check(!application.pressed, "application slider did not release");
                panel.stateData = updated;
                panel.syncApplications();
            }
            function waitForMenu(choice) {
                keys.tryCompare(choice.popup, "visible", false, 1000);
            }
            function key(key, modifiers) {
                keys.keyClick(key, modifiers || Qt.NoModifier);
                waitForPage();
            }
            function waitForShade(value) {
                keys.tryVerify(() => panel.snapshot().edgeShade === value, 1000);
            }
            function waitForPage() {
                const ticking = test.running;
                test.stop();
                keys.tryVerify(() => !panel.snapshot().pageMoving, 1000);
                if (ticking)
                    test.start();
            }
            function interruptPage() {
                test.stop();
                panel.navigate("audio");
                keys.wait(20);
                fixture.check(panel.snapshot().requestedPage === "audio" && panel.page === "overview", "page replacement did not retain outgoing content");
                key(Qt.Key_Escape);
                fixture.check(panel.page === "overview" && !panel.closing, "Escape during page exit dismissed the sidebar");
                keys.wait(100);
                fixture.check(panel.page === "overview", "obsolete navigation committed after cancellation");
                test.start();
            }
        }
    }
    Timer {
        id: test
        interval: 30
        running: true
        repeat: true
        onTriggered: {
            if (fixture.stage === 0) {
                if (panel.snapshot().progress > 0 && panel.snapshot().progress < 1) {
                    fixture.check(panel.width === 720 && panel.height === 1000, "sidebar dimensions changed");
                    fixture.stage = 1;
                }
            } else if (fixture.stage === 1) {
                if (panel.snapshot().moving || !panel.stateData.audio)
                    return;
                if (!fixture.rapidNavigationChecked) {
                    fixture.rapidNavigationChecked = true;
                    panel.interruptPage();
                }
                const replayToggle = find(panel.contentItem, "replayToggle");
                const updateAction = find(panel.contentItem, "maintenanceHistory");
                if (replayToggle && updateAction) {
                    const save = find(panel.contentItem, "saveReplay");
                    const toggleX = replayToggle.mapToItem(panel.contentItem, 0, 0).x;
                    const saveRight = save.mapToItem(panel.contentItem, 0, 0).x + save.width;
                    fixture.check(toggleX > panel.width - 120, "replay toggle is not right-aligned");
                    fixture.check(toggleX >= saveRight && toggleX - saveRight <= 8, "save is not immediately left of the toggle");
                    const historyRight = updateAction.parent.mapToItem(panel.contentItem, updateAction.parent.width, 0).x;
                    fixture.check(Math.abs(historyRight - (panel.width - panel.sidebarStyle.padding - 16)) <= 1, "maintenance history is not aligned with the section inset");
                } else {
                    fixture.check(false, "sidebar actions missing");
                }
                const updateStatus = find(panel.contentItem, "maintenanceStatus");
                if (!updateStatus)
                    return;
                if (!fixture.updateCacheChecked) {
                    if (!updateStatus.text.startsWith("Optimized "))
                        return;
                    const updateDetails = find(panel.contentItem, "maintenanceHistory");
                    updateDetails.clicked();
                    const transaction = find(panel.contentItem, "maintenanceTransaction-df-1");
                    fixture.check(transaction?.visible, "maintenance history did not expand");
                    fixture.check(transaction?.children.some(item => item.text?.includes("repo-one · 1 → 2")), "maintenance package history missing");
                    updateDetails.clicked();
                    fixture.check(!find(panel.contentItem, "maintenanceHistoryReveal").expanded, "update details did not request collapse");
                    fixture.check(!find(panel.contentItem, "maintenanceHistoryReveal").children[0].enabled, "collapsing update details still accept input");
                    fixture.updateCacheChecked = true;
                    updateWriter.running = true;
                    return;
                }
                if (updateStatus.text !== "Manual intervention required")
                    return;
                if (!fixture.editorChecked) {
                    find(panel.contentItem, "saveReplay").clicked();
                    panel.waitForPage();
                    fixture.check(panel.page === "replay", "Save Replay did not open the editor");
                    fixture.editorChecked = true;
                    return;
                }
                if (panel.page === "replay") {
                    if (panel.busy)
                        return;
                    const editor = find(panel.contentItem, "replayEditor");
                    fixture.check(editor.session && editor.session.duration === 300, "editor did not load its protected source");
                    fixture.check(editor.endTime - editor.startTime === 47, "editor selection changed buffer duration");
                    find(panel.contentItem, "backAction").clicked();
                    panel.waitForPage();
                    fixture.check(find(panel.contentItem, "saveReplay").activeFocus, "return from editor did not restore Save focus");
                }
                fixture.check(!find(panel.contentItem, "cachyUpdateLaunch"), "legacy update action remains available");
                const savedState = panel.stateData;
                fixture.check(!panel.acceptSnapshot({
                    audio: {},
                    network: {}
                }, panel.requestRevision - 1), "obsolete snapshot accepted");
                fixture.check(panel.stateData === savedState, "obsolete snapshot changed state");
                find(panel.contentItem, "applicationsToggle").clicked();
                panel.waitForPage();
                fixture.check(panel.page === "audio", "application volumes did not open Audio settings");
                const application = find(panel.contentItem, "applicationVolume-100");
                fixture.check(!!application, "application slider is missing");
                if (application) {
                    test.stop();
                    panel.testApplicationDrag(application);
                    test.start();
                    application.value = 37;
                    application.moved();
                }
                find(panel.contentItem, "backAction").clicked();
                panel.waitForPage();
                fixture.check(find(panel.contentItem, "applicationsToggle").activeFocus, "return from Audio did not restore application volumes focus");
                panel.requestActivate();
                panel.navigate("audio");
                panel.waitForPage();
                find(panel.contentItem, "outputChoice").forceActiveFocus();
                fixture.check(find(panel.contentItem, "outputChoice").activeFocus, "output choice not focusable");
                const card = panel.contentItem.children.find(c => c.topRightRadius === 14);
                fixture.check(card && card.bottomRightRadius === 14 && card.topLeftRadius === panel.edgeRadius && card.bottomLeftRadius === panel.edgeRadius && Math.abs(card.color.a - .55) < .01, "mirrored glass/corners differ");
                panel.key(Qt.Key_Tab);
                fixture.check(panel.activeFocusItem.Accessible.name.indexOf("Volume") >= 0, "Tab misses output mute");
                panel.key(Qt.Key_Tab);
                const slider = find(panel.contentItem, "outputVolume");
                fixture.check(slider.activeFocus, "Tab misses output volume");
                panel.key(Qt.Key_Right);
                fixture.check(slider.value === 51, "volume does not update immediately");
                panel.key(Qt.Key_A);
                fixture.check(slider.value === 50, "A does not decrease volume immediately");
                panel.key(Qt.Key_D);
                fixture.check(slider.value === 51, "D does not increase volume immediately");
                panel.key(Qt.Key_W);
                fixture.check(find(panel.contentItem, "outputChoice").activeFocus, "W does not navigate upward from slider");
                panel.key(Qt.Key_S);
                fixture.check(slider.activeFocus, "S does not navigate down to slider");
                fixture.stage = 2;
            } else if (fixture.stage === 2) {
                if (panel.busy || panel.queue.length)
                    return;
                if (!fixture.concurrentSent) {
                    fixture.concurrentSent = true;
                    panel.enqueue(["wifi", "on"]);
                    panel.enqueue(["volume", "output", "52"]);
                    return;
                }
                panel.dismiss();
                fixture.stage = 3;
            } else if (fixture.stage === 3) {
                if (!panel || panel.snapshot().progress === 0) {
                    fixture.check(false, "exit finished too early");
                    fixture.stage = 7;
                    return;
                }
                fixture.check(panel.closing && panel.snapshot().moving, "exit has no animation");
                const motion = panel.contentItem; // Reverse the real production controller.
                panel.present();
                fixture.stage = 4;
            } else if (fixture.stage === 4) {
                if (panel.snapshot().moving)
                    return;
                fixture.check(!panel.closing && panel.snapshot().progress === 1, "reversal did not settle open");
                panel.navigate("overview");
                panel.waitForPage();
                fixture.stage = 8;
                captureDelay.restart();
            } else if (fixture.stage === 9) {
                fixture.stage = 5;
                const update = find(panel.contentItem, "maintenanceHistory");
                update.forceActiveFocus();
                fixture.check(update.activeFocus, "Maintenance history is not keyboard reachable");
                const details = find(panel.contentItem, "audioDetails");
                const mic = find(panel.contentItem, "inputDetails");
                const mute = find(panel.contentItem, "outputMute");
                const pos = item => item.mapToItem(panel.contentItem, item.width / 2, item.height / 2);
                fixture.check(panel.outputMute === mute && mute.visible && Math.abs(pos(mute).y - pos(details).y) < 1, "overview mute must share the device header");
                fixture.check(pos(mic).x > pos(details).x && Math.abs(pos(mic).y - pos(details).y) < 1, "wide overview must split the devices");
                fixture.check(pos(panel.outputVolume).y > pos(mute).y && panel.outputVolume.mapToItem(panel.contentItem, 0, 0).x < pos(mute).x && panel.outputVolume.width > 200, "slider spans the row below mute");
                fixture.check(pos(find(panel.contentItem, "networkToggle")).x > pos(find(panel.contentItem, "networkDetails")).x, "network switch belongs at the trailing edge");
                const output = {id: "DP-1", workspaceId: "1", geometry: {width: 2560, height: 1440}};
                const tile = {outputId: "DP-1", workspaceId: "1", state: {floating: false}, geometry: {width: 825, height: 1380}};
                fixture.check(!panel.hasTileGaps(output, []), "empty desktop keeps uniform glass");
                fixture.check(!panel.hasTileGaps(output, [tile]), "single window keeps uniform glass");
                const pair = [tile, Object.assign({}, tile)];
                fixture.check(panel.hasTileGaps(output, pair), "tiled workspace shades exposed gaps");
                fixture.check(!panel.hasTileGaps(output, [tile, Object.assign({}, tile, {workspaceId: "2"})]), "ignore other workspaces");
                fixture.check(!panel.hasTileGaps(output, [Object.assign({}, tile, {state: {floating: true}})]), "floating window alone leaves glass clear");
                fixture.check(!panel.hasTileGaps(output, [...pair, Object.assign({}, tile, {geometry: output.geometry})]), "fullscreen covers the gaps");
                panel.targetScreen = {name: "DP-1"};
                const desktop = {outputs: [Object.assign({name: "DP-1"}, output)], windows: pair, overviewOpen: false};
                panel.compositor = desktop;
                fixture.check(panel.shadeGaps, "tile shading follows the active output");
                panel.waitForShade(1);
                panel.compositor = Object.assign({}, desktop, {overviewOpen: true});
                fixture.check(panel.snapshot().edgeShade > 0, "overview entry must not snap the shade off");
                panel.waitForShade(0);
                fixture.check(!panel.shadeGaps && panel.visible && panel.snapshot().edgeShade === 0, "overview keeps Control Center without black edge shading");
                panel.compositor = desktop;
                fixture.check(panel.snapshot().edgeShade < 1, "overview exit must not snap the shade on");
                panel.waitForShade(1);
                fixture.check(panel.snapshot().edgeShade === 1, "shade returns after overview");
                panel.compositor = null;
                panel.targetScreen = null;
                const glass = panel.contentItem.children.find(c => c.topRightRadius === 14);
                fixture.check(glass.gradient.stops.length === 3 && Array.from(glass.gradient.stops).every(stop => Math.abs(stop.color.a - .55) < 0.01), "gradient must preserve configured glass opacity");
                details.forceActiveFocus();
                panel.key(Qt.Key_D);
                fixture.check(find(panel.contentItem, "inputMute").activeFocus, "D reaches microphone mute");
                panel.key(Qt.Key_D);
                fixture.check(find(panel.contentItem, "inputDetails").activeFocus, "D does not navigate across audio cards");
                panel.key(Qt.Key_A);
                fixture.check(find(panel.contentItem, "inputMute").activeFocus, "A reaches microphone mute");
                panel.key(Qt.Key_A);
                fixture.check(details.activeFocus, "A does not navigate back across audio cards");
                panel.key(Qt.Key_Return);
                fixture.check(panel.page === "audio", "Enter does not open audio details");
                panel.key(Qt.Key_Escape);
                fixture.check(panel.page === "overview" && details.activeFocus, "Back does not restore initiating focus");
                // Walk the overview focus chain, including both connectivity modules.
                let sawNetwork = false, sawMic = false;
                for (let i = 0; i < 30; i++) {
                    panel.key(Qt.Key_Tab);
                    const label = panel.activeFocusItem?.Accessible.name || "";
                    if (!sawNetwork && label.indexOf("Networking") >= 0)
                        panel.key(Qt.Key_Return);
                    sawNetwork = sawNetwork || label.indexOf("Networking") >= 0;
                    sawMic = sawMic || label.indexOf("Microphone") >= 0;
                }
                fixture.check(sawNetwork && sawMic, "keyboard cannot reach microphone/network controls");
                panel.navigate("audio");
                panel.waitForPage();
                const choice = find(panel.contentItem, "outputChoice");
                choice.forceActiveFocus();
                panel.key(Qt.Key_Space);
                fixture.check(choice.popup.visible, "keyboard cannot open device dropdown");
                panel.key(Qt.Key_Escape);
                panel.waitForMenu(choice);
                fixture.check(!choice.popup.visible && !panel.closing, "Escape does not close dropdown first");
                panel.key(Qt.Key_Space);
                panel.key(Qt.Key_S);
                panel.key(Qt.Key_Space);
                panel.waitForMenu(choice);
                fixture.check(!choice.popup.visible, "Enter does not accept the device choice");
                panel.key(Qt.Key_Escape);
                fixture.check(panel.page === "overview" && !panel.closing, "Escape does not return to overview");
                panel.key(Qt.Key_Escape);
            } else if (fixture.stage === 5) {
                if (panel)
                    return;
                fixture.stage = 6;
                idle.restart();
                test.stop();
            }
        }
    }
    Timer {
        id: captureDelay
        interval: 80
        onTriggered: {
            const directory = Quickshell.env("DF_CONTROL_CAPTURE");
            if (directory)
                panel.contentItem.grabToImage(result => {
                    result.saveToFile(directory);
                    fixture.stage = 9;
                });
            else
                fixture.stage = 9;
        }
    }
    Timer {
        id: idle
        interval: 2500
        onTriggered: {
            fixture.check(!fixture.panel, "closed surface remained resident");
            console.log("CONTROL_RESULT " + JSON.stringify({
                failures: fixture.failures
            }));
            Qt.quit();
        }
    }
    Timer {
        // Includes staged page handoffs plus the 2.5s post-close idle check.
        interval: 9000
        running: true
        onTriggered: {
            console.error("CONTROL_TIMEOUT stage=" + fixture.stage);
            Qt.quit();
        }
    }
}
