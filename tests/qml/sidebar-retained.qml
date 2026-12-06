import QtQuick
import QtTest
import Quickshell
import Quickshell.Io
import "shell/surfaces"
import "shell/theme"

ShellRoot {
    id: fixture

    property int closed: 0

    QtObject {
        id: state

        property bool live: true
        property var current: ({
            "audio": {
                "available": true,
                "applications": [],
                "output": "out",
                "outputs": [{
                    "name": "out",
                    "volume": 42,
                    "muted": false
                }],
                "inputs": []
            },
            "network": {
                "available": true,
                "enabled": true,
                "wifi": false,
                "devices": [],
                "connections": []
            }
        })
        property var snapshot: current

        function restore() {
        }

        function refreshLive() {
        }

        function remember(value) {
        }

    }

    ControlCenterFixture {
        id: panel

        width: 720
        height: 1000
        autoPresent: false
        retainWhileHidden: true
        rememberedState: state
        sidebarStyle: ({
            "width": 720,
            "padding": 12,
            "radius": 14,
            "opacity": 0.75,
            "openingMs": 240,
            "closingMs": 180
        })
        onDismissed: fixture.closed++
    }

    TestCase {
        function test_retained_open_close_reversal_and_hidden_state() {
            tryCompare(Theme.motionPreference, "running", false, 1500);
            Theme.reducedMotion = false;
            compare(panel.sidebarBlur.intersection, Intersection.Intersect);
            compare(panel.sidebarInput.intersection, Intersection.Intersect);
            verify(panel.parked);
            verify(panel.closing);
            verify(!panel.visible);
            compare(panel.snapshot().animationState, "closed");
            compare(panel.snapshot().blurWidth, 0);
            compare(panel.snapshot().inputWidth, 0);
            verify(!panel.snapshot().polling);
            const identity = panel;
            for (let cycle = 0; cycle < 3; cycle++) {
                panel.present();
                compare(panel.output.volume, 42);
                compare(panel, identity);
                compare(panel.snapshot().progress, 0);
                tryVerify(() => {
                    return panel.snapshot().progress > 0 && panel.snapshot().progress < 1;
                }, 200);
                verify(panel.snapshot().blurWidth > 0);
                const width = panel.width;
                panel.dismiss();
                compare(panel.width, width);
                compare(panel.snapshot().inputWidth, 0);
                const before = panel.snapshot().progress;
                panel.present();
                compare(panel.snapshot().progress, before);
                tryVerify(() => {
                    return panel.contentReady && !panel.snapshot().moving;
                }, 1000);
                compare(panel.snapshot().progress, 1);
                panel.dismiss();
                tryVerify(() => {
                    return panel.parked;
                }, 1000);
                verify(!panel.visible);
                compare(panel.snapshot().animationState, "closed");
                compare(panel.snapshot().blurWidth, 0);
                compare(panel.snapshot().inputWidth, 0);
                verify(!panel.snapshot().polling);
            }
            state.current = Object.assign({
            }, state.current, {
                "audio": {
                    "available": true,
                    "applications": [],
                    "output": "out",
                    "outputs": [{
                        "name": "out",
                        "volume": 17,
                        "muted": false
                    }],
                    "inputs": []
                }
            });
            wait(30);
            compare(panel.output.volume, 42);
            panel.present();
            compare(panel.output.volume, 17);
            panel.dismiss();
            tryVerify(() => panel.parked, 1000);
            for (let count = 0; count < 20; count++) {
                panel.present();
                wait(3);
                panel.dismiss();
                wait(3);
            }
            panel.present();
            tryVerify(() => {
                return panel.contentReady && panel.snapshot().progress === 1;
            }, 1500);
            panel.dismiss();
            tryVerify(() => {
                return panel.parked;
            }, 1000);
            console.log('CONTROL_RESULT {"failures":0}');
        }

        function cleanupTestCase() {
            Qt.quit();
        }

        name: "RetainedSidebar"
        when: true
    }

}
