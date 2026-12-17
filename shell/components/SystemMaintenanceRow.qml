pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Layouts
import "../theme"

ColumnLayout {
    id: root
    objectName: "systemMaintenanceRow"
    required property var maintenanceState
    property bool expanded: false
    readonly property string status: maintenanceState?.status || "Maintenance status unavailable"
    readonly property var transactions: {
        const report = maintenanceState?.report;
        const history = (report?.history ?? []).filter(item => item.id !== report?.current?.id);
        if (report?.current)
            history.unshift(report.current);
        return history.sort((a, b) => b.started_at - a.started_at).slice(0, 1);
    }
    signal restartRequested()
    readonly property var report: maintenanceState?.report
    readonly property string phase: report?.phase ?? ""
    readonly property bool working: ["downloading", "upgrading", "cleanup"].includes(phase)
    readonly property bool failed: ["failed", "interrupted"].includes(phase)
    readonly property bool recovery: ["manual-intervention", "recovery"].includes(phase)
    readonly property bool restart: !working && !failed && !recovery && report?.reboot_recommended === true
    readonly property bool healthy: phase === "success" && !restart
    readonly property string heading: recovery ? "Recovery required" : failed ? "Maintenance failed"
        : working ? "Optimizing system" : restart ? "Restart recommended"
        : healthy ? "System optimized" : phase === "deferred" ? "Maintenance deferred" : "System Maintenance"
    readonly property string action: recovery ? "Inspect" : failed ? "Resolve" : restart ? "Restart"
        : phase === "deferred" || maintenanceState?.error ? "Review" : ""
    readonly property real completed: (report?.history ?? []).reduce((last, item) =>
        item.source === "df" && ["success", "completed"].includes(item.outcome)
        ? Math.max(last, item.finished_at ?? 0) : last, 0)
    property real now: Date.now() / 1000
    onVisibleChanged: if (visible) now = Date.now() / 1000
    Timer {
        interval: 30000
        running: root.visible && root.healthy && root.completed > 0
        repeat: true
        onTriggered: root.now = Date.now() / 1000
    }
    function relativeTime(seconds): string {
        if (seconds < 60) return "Optimized just now";
        const unit = seconds < 3600 ? "minute" : seconds < 86400 ? "hour" : "day";
        const count = Math.floor(seconds / (unit === "minute" ? 60 : unit === "hour" ? 3600 : 86400));
        return "Optimized " + count + " " + unit + (count === 1 ? "" : "s") + " ago";
    }
    readonly property string subtitle: healthy && completed > 0 ? relativeTime(now - completed) : status
    readonly property alias historyButton: historyAction
    spacing: 0
    Layout.maximumWidth: Infinity
    function timestamp(seconds): string {
        return seconds > 0 ? Qt.formatDateTime(new Date(seconds * 1000), "d MMM HH:mm") : "Unknown time";
    }
    function duration(transaction): string {
        if (!transaction.finished_at)
            return "In progress";
        const seconds = Math.max(0, transaction.finished_at - transaction.started_at);
        return seconds < 60 ? seconds + " s" : Math.floor(seconds / 60) + " min " + seconds % 60 + " s";
    }
    function title(transaction): string {
        const outcome = {
            success: "Completed",
            completed: "Completed",
            incomplete: "Incomplete",
            "reviewed-incomplete": "Reviewed incomplete transaction",
            failed: "Failed",
            partial: "Partially completed",
            deferred: "Deferred",
            interrupted: "Interrupted",
            "manual-intervention": "Manual intervention required"
        }[transaction.outcome] || "In progress";
        return timestamp(transaction.started_at) + " · " + outcome + " · " + duration(transaction) + (transaction.source === "pacman" ? " · Pacman" : "");
    }
    function details(transaction): string {
        const lines = (transaction.packages ?? []).map(item => item.old_version == null ? item.name + " · installed " + item.new_version : item.new_version == null ? item.name + " · removed " + item.old_version : item.name + " · " + item.old_version + " → " + item.new_version);
        if (transaction.removed_orphans?.length)
            lines.push("Orphans removed · " + transaction.removed_orphans.join(", "));
        if (transaction.cache_bytes_reclaimed > 0)
            lines.push("Cache archives removed · " + (transaction.cache_bytes_reclaimed / (1024 * 1024)).toFixed(1) + " MiB");
        if (transaction.service_restarts?.restarted?.length)
            lines.push("Services restarted · " + transaction.service_restarts.restarted.join(", "));
        const failures = transaction.service_restarts?.failed ?? {};
        for (const service of Object.keys(failures).sort())
            lines.push("Restart failed · " + service + " · " + failures[service]);
        if (transaction.recovery)
            lines.push("Snapshot " + transaction.recovery.snapshot + " · " + (transaction.recovery.verified ? "Boot archive verified" : "Recovery unverified"));
        if (transaction.recovery?.boot_tested === false)
            lines.push("Boot recovery untested");
        if (transaction.reboot_recommended)
            lines.push("Reboot recommended");
        if (transaction.error)
            lines.push(transaction.error);
        return lines.join("\n");
    }
    RowLayout {
        Layout.fillWidth: true
        spacing: 12
        ControlButton {
            id: historyAction
            objectName: "maintenanceHistory"
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            implicitHeight: Math.max(Material.control.target, implicitContentHeight)
            Accessible.name: root.heading + ", " + root.subtitle + (root.expanded ? ", Hide history" : ", Show history")
            onClicked: root.expanded = !root.expanded
            background: FocusIndicator {
                visible: historyAction.visualFocus
                cornerRadius: 10
            }
            contentItem: ColumnLayout {
                spacing: 0
                Text {
                    Layout.fillWidth: true
                    text: root.heading
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    color: Material.colors.on_surface
                    font.family: Theme.typography.family
                    font.pixelSize: Material.type.bodyLarge
                    font.weight: Font.DemiBold
                }
                Text {
                    objectName: "maintenanceStatus"
                    Layout.fillWidth: true
                    text: root.subtitle
                    textFormat: Text.PlainText
                    wrapMode: Text.Wrap
                    color: Material.colors.on_surface_variant
                    font.family: Theme.typography.family
                    font.pixelSize: Material.type.bodyMedium
                }
            }
        }
        ControlAction {
            objectName: "maintenanceAction"
            visible: root.action !== ""
            compact: true
            text: root.action
            onClicked: {
                if (root.restart) root.restartRequested();
                else root.expanded = !root.expanded;
            }
        }
    }
    ContentReveal {
        id: historyReveal
        objectName: "maintenanceHistoryReveal"
        Layout.fillWidth: true
        expanded: root.expanded
        ColumnLayout {
            width: parent.width
            spacing: 12
            Text {
                objectName: "maintenanceEmptyHistory"
                Layout.fillWidth: true
                visible: root.transactions.length === 0
                text: "No maintenance history"
                textFormat: Text.PlainText
                color: Material.colors.on_surface_variant
                font.family: Theme.typography.family
                font.pixelSize: Material.type.bodyMedium
            }
            Repeater {
                model: historyReveal.visible ? root.transactions : []
                ColumnLayout {
                    id: transactionDelegate
                    required property var modelData
                    objectName: "maintenanceTransaction-" + modelData.id
                    Layout.fillWidth: true
                    Layout.minimumWidth: 0
                    spacing: 4
                    Text {
                        Layout.fillWidth: true
                        text: root.title(transactionDelegate.modelData)
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        color: Material.colors.on_surface
                        font.family: Theme.typography.family
                        font.pixelSize: Material.type.labelLarge
                    }
                    Text {
                        Layout.fillWidth: true
                        text: root.details(transactionDelegate.modelData)
                        textFormat: Text.PlainText
                        visible: text.length > 0
                        wrapMode: Text.WrapAnywhere
                        color: Material.colors.on_surface_variant
                        font.family: Theme.typography.family
                        font.pixelSize: Material.type.bodyMedium
                    }
                }
            }
        }
    }
}
