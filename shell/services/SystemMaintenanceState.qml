import QtQuick
import Quickshell
import Quickshell.Io

// Shell-owned, read-only projection of the privileged one-shot's report.
QtObject {
    id: root
    property bool enabled: true
    property var report: null
    property string error: ""
    readonly property string reportPath: Quickshell.env("DF_MAINTENANCE_REPORT") || "/var/lib/desktop-foundation/maintenance/report.json"
    readonly property string status: error || report?.message || "Not yet checked"
    readonly property var history: report?.history ?? []
    function transactionValid(value): bool {
        if (!value || typeof value !== "object" || typeof value.id !== "string" || typeof value.outcome !== "string" || !["df", "pacman"].includes(value.source))
            return false;
        if (typeof value.started_at !== "number" || !Number.isFinite(value.started_at) || value.started_at < 0 || (value.finished_at != null && (typeof value.finished_at !== "number" || !Number.isFinite(value.finished_at) || value.finished_at < value.started_at)))
            return false;
        if (!Array.isArray(value.packages) || !value.packages.every(item => item && typeof item.name === "string" && (item.old_version == null || typeof item.old_version === "string") && (item.new_version == null || typeof item.new_version === "string")))
            return false;
        if (!Array.isArray(value.removed_orphans) || !value.removed_orphans.every(item => typeof item === "string") || typeof value.cache_bytes_reclaimed !== "number" || !Number.isFinite(value.cache_bytes_reclaimed) || value.cache_bytes_reclaimed < 0)
            return false;
        if (value.recovery != null && (typeof value.recovery.snapshot !== "string" || typeof value.recovery.verified !== "boolean"))
            return false;
        return typeof value.reboot_recommended === "boolean" && (value.error == null || typeof value.error === "string");
    }
    function accept(source): void {
        try {
            if (source.length > 16 * 1024 * 1024)
                throw new Error("report exceeds size limit");
            const value = JSON.parse(source);
            if (value.schema !== 1 || typeof value.message !== "string" || !Array.isArray(value.history) || value.history.length > 100 || !value.history.every(root.transactionValid) || (value.current != null && !root.transactionValid(value.current)) || !["idle", "deferred", "recovery", "downloading", "upgrading", "cleanup", "success", "failed", "manual-intervention", "interrupted"].includes(value.phase))
                throw new Error("invalid maintenance report");
            root.report = value;
            root.error = "";
        } catch (e) {
            root.report = null;
            root.error = "Maintenance status unavailable";
        }
    }
    property FileView reportFile: FileView {
        path: root.enabled ? root.reportPath : ""
        blockLoading: false
        watchChanges: true
        printErrors: false
        onFileChanged: reload()
        onLoaded: root.accept(text())
        onLoadFailed: error => {
            root.report = null;
            root.error = !root.enabled ? "" : error === FileViewError.FileNotFound ? "Not configured" : "Maintenance status unavailable";
        }
    }
}
