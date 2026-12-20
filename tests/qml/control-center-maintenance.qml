import QtQuick
import QtTest
import Quickshell
import Quickshell.Io
import "shell/services"
import "shell/surfaces"

ShellRoot {
    id: fixture

    property int closed: 0

    SystemMaintenanceState {
        id: maintenance
    }

    Process {
        id: writer

        property string payload: ""

        command: ["/usr/bin/python3", "-c", "import os,pathlib,sys; p=pathlib.Path(sys.argv[1]); t=p.with_suffix('.pending'); data=sys.stdin.read(); t.write_text(data); p.unlink() if data == '__DELETE__' else os.replace(t,p)", Quickshell.env("DF_MAINTENANCE_REPORT")]
        onStarted: {
            write(payload);
            stdinEnabled = false;
        }
    }

    FileView {
        id: calls

        path: Quickshell.env("DF_CONTROL_CALLS")
        printErrors: false
        blockLoading: true
    }

    Component {
        id: panelComponent

        ControlCenterFixture {
            width: 720
            height: 1000
            maintenanceState: maintenance
            sidebarStyle: ({
                    "width": 720,
                    "padding": 12,
                    "radius": 14,
                    "opacity": 0.25,
                    "openingMs": 240,
                    "closingMs": 180
                })
            onDismissed: fixture.closed++
        }
    }

    TestCase {
        function publish(value) {
            writer.payload = typeof value === "string" ? value : JSON.stringify(value);
            writer.stdinEnabled = true;
            writer.running = true;
            tryCompare(writer, "running", false, 1500);
        }

        function closePanel(panel, count) {
            panel.dismiss();
            tryCompare(fixture, "closed", count, 1500);
            panel.destroy();
        }

        function test_observational_state_outlives_the_sidebar() {
            tryCompare(maintenance, "status", "Updated at 16:42 · 2 packages", 1500);
            const first = createTemporaryObject(panelComponent, null);
            const row = findChild(first.contentItem, "systemMaintenanceRow");
            compare(row.status, maintenance.status, "first frame uses the shell's latest report");
            verify(!first.contentReady);
            verify(!findChild(first.contentItem, "cachyUpdateShortcut"));
            verify(!findChild(first.contentItem, "cachyUpdateLaunch"));
            compare(row.heading, "System optimized");
            row.now = row.completed + 360;
            compare(row.subtitle, "Optimized 6 minutes ago");
            compare(row.relativeTime(60), "Optimized 1 minute ago");
            compare(row.relativeTime(3600), "Optimized 1 hour ago");
            compare(row.relativeTime(12), "Optimized just now");
            verify(!findChild(first.contentItem, "maintenanceAction").visible);
            const history = findChild(first.contentItem, "maintenanceHistory");
            verify(!findChild(first.contentItem, "maintenanceTransaction-df-1"), "collapsed history creates no transaction delegates");
            history.forceActiveFocus(Qt.TabFocusReason);
            keyClick(Qt.Key_Return);
            verify(row.expanded);
            const transaction = row.transactions[0];
            verify(row.title(transaction).includes("Completed"));
            verify(row.title(Object.assign({}, transaction, {
                source: "pacman",
                outcome: "completed"
            })).includes("Completed"));
            verify(row.title(Object.assign({}, transaction, {
                source: "pacman",
                outcome: "incomplete"
            })).includes("Incomplete"));
            const details = row.details(transaction);
            verify(details.includes("repo-one · 1 → 2"));
            verify(details.includes("repo-two · installed 2"));
            verify(details.includes("Orphans removed · unused-lib"));
            verify(!details.includes("Cache archives removed"));
            verify(!details.includes("Snapshot") && !details.includes("Boot archive"));
            verify(row.details({recovery: {snapshot: "root:973", verified: true, boot_tested: false}}) === "");
            verify(details.includes("Reboot recommended"));
            verify(!details.includes("Services restarted"), "older reports remain readable");
            const serviceDetails = row.details(Object.assign({}, transaction, {
                service_restarts: {
                    restarted: ["example.service"],
                    failed: { "failed.service": "Restart rejected" }
                }
            }));
            verify(serviceDetails.includes("Services restarted · example.service"));
            verify(serviceDetails.includes("Restart failed · failed.service · Restart rejected"));
            const liveReport = Object.assign({}, maintenance.report, { reboot_recommended: false });
            maintenance.accept(JSON.stringify(Object.assign({}, liveReport, { reboot_recommended: true })));
            compare(row.action, "Restart");
            maintenance.accept(JSON.stringify(Object.assign({}, liveReport, { phase: "failed" })));
            compare(row.action, "Resolve");
            maintenance.accept(JSON.stringify(Object.assign({}, liveReport, { phase: "deferred" })));
            compare(row.action, "Review");
            maintenance.accept(JSON.stringify(liveReport));
            compare(maintenance.report.reboot_recommended, false);
            verify(maintenance.report.history[0].reboot_recommended, "historical recommendation stays recorded after reboot");
            maintenance.accept(JSON.stringify(Object.assign({}, liveReport, { reboot_recommended: "yes" })));
            compare(maintenance.report, null, "invalid live recommendation is rejected");
            maintenance.accept(JSON.stringify(liveReport));
            keyClick(Qt.Key_Return);
            verify(!row.expanded);
            verify(!findChild(first.contentItem, "maintenanceHistoryReveal").children[0].enabled);
            tryVerify(() => {
                return !findChild(first.contentItem, "maintenanceTransaction-df-1");
            }, 1500);
            closePanel(first, 1);
            const report = JSON.parse(JSON.stringify(maintenance.report));
            report.history.push(Object.assign({}, transaction, {
                "id": "older",
                "started_at": transaction.started_at - 120,
                "finished_at": transaction.started_at - 60
            }));
            report.phase = "upgrading";
            report.message = "Installing package 4 of 12…";
            report.current = Object.assign({}, transaction, {
                "id": "active",
                "started_at": 1.73368e+09,
                "finished_at": null,
                "outcome": "running"
            });
            publish(report);
            tryCompare(maintenance, "status", report.message, 1500);
            const second = createTemporaryObject(panelComponent, null);
            const secondRow = findChild(second.contentItem, "systemMaintenanceRow");
            compare(secondRow.status, report.message, "closed-panel file changes precede reopening");
            compare(secondRow.transactions[0].id, "active");
            compare(secondRow.transactions.length, 1, "History shows only the latest transaction");
            compare(maintenance.report.history.length, 2, "presentation does not discard backend recovery records");
            compare(maintenance.report.history[0].id, "df-1");
            compare(maintenance.report.history[1].id, "older");
            verify(secondRow.title(secondRow.transactions[0]).includes("In progress"));
            secondRow.historyButton.clicked();
            tryVerify(() => {
                return !!findChild(second.contentItem, "maintenanceTransaction-active");
            }, 1500);
            verify(!findChild(second.contentItem, "maintenanceTransaction-df-1"), "previous update is replaced in History");
            verify(!findChild(second.contentItem, "maintenanceTransaction-older"));
            closePanel(second, 2);
            report.phase = "manual-intervention";
            report.message = "Manual intervention required";
            report.current = null;
            report.history = [Object.assign({}, transaction, {
                    "id": "failed",
                    "outcome": "failed",
                    "error": "Recovery snapshot unavailable",
                    "packages": [],
                    "recovery": null
                })];
            publish(report);
            tryCompare(maintenance, "status", report.message, 1500);
            const failed = createTemporaryObject(panelComponent, null);
            const failedRow = findChild(failed.contentItem, "systemMaintenanceRow");
            compare(failedRow.status, report.message);
            compare(failedRow.action, "Inspect");
            verify(failedRow.details(failedRow.transactions[0]).includes("Recovery snapshot unavailable"));
            closePanel(failed, 3);
            maintenance.reportFile.loadFailed(FileViewError.PermissionDenied);
            compare(maintenance.status, "Maintenance status unavailable", "unreadable report does not imply an unconfigured service");
            // Atomically replaced invalid data must not keep an old success.
            publish('{"schema":1');
            tryCompare(maintenance, "status", "Maintenance status unavailable", 1500);
            compare(maintenance.report, null);
            report.history[0].packages = "not an array";
            publish(report);
            tryCompare(maintenance, "report", null, 1500);
            report.history = [];
            publish("__DELETE__");
            tryCompare(maintenance, "status", "Not configured", 1500);
            report.phase = "idle";
            report.message = "Waiting for network…";
            publish(report);
            tryCompare(maintenance, "status", report.message, 1500);
            // Simulate a missed watch event when setup creates the parent.
            maintenance.reportFile.loadFailed(FileViewError.FileNotFound);
            compare(maintenance.status, "Not configured");
            const empty = createTemporaryObject(panelComponent, null);
            tryCompare(maintenance, "status", report.message, 1500);
            const emptyRow = findChild(empty.contentItem, "systemMaintenanceRow");
            emptyRow.historyButton.clicked();
            verify(findChild(empty.contentItem, "maintenanceEmptyHistory").visible);
            verify(emptyRow.historyButton.enabled);
            closePanel(empty, 4);
            calls.reload();
            verify(!calls.text().split("\n").some(line => {
                return /^(check-updates|cachy-update|maintenance)( |$)/.test(line);
            }), "maintenance presentation never issues system actions");
        }

        function cleanupTestCase() {
            console.log('CONTROL_RESULT {"failures":0}');
            Quickshell.quit();
        }

        name: "SystemMaintenance"
        when: true
    }
}
