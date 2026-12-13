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
        ColumnLayout {
            Layout.fillWidth: true
            Layout.minimumWidth: 0
            spacing: 0
            Text {
                Layout.fillWidth: true
                text: "System Maintenance"
                textFormat: Text.PlainText
                elide: Text.ElideRight
                color: Material.colors.on_surface
                font.family: Theme.typography.family
                font.pixelSize: Material.type.bodyLarge
            }
            Text {
                objectName: "maintenanceStatus"
                Layout.fillWidth: true
                text: root.status
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                color: Material.colors.on_surface_variant
                font.family: Theme.typography.family
                font.pixelSize: Material.type.bodyMedium
            }
        }
        ControlAction {
            id: historyAction
            objectName: "maintenanceHistory"
            compact: true
            text: "History"
            Accessible.name: root.expanded ? "Hide maintenance history" : "Show maintenance history"
            Layout.preferredWidth: implicitWidth
            onClicked: root.expanded = !root.expanded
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
