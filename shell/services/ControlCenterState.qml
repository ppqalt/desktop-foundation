import QtQuick
import Quickshell
import Quickshell.Io
import "../components"

// Shell-owned read model; lazy views never own device subscriptions.
// Rust owns event filtering, current readback, reconnection and disk validation.
QtObject {
    id: root
    property bool live: false
    property bool initialized: false
    property bool stoppingWatch: false
    property var current: ({})
    property int audioEpoch: 0
    property string audioSession: ""
    property double audioRevision: -1
    property var volumePending: ({})
    property int networkEpoch: 0
    property var snapshot: ({})
    property int revision: 0
    property bool requested: false
    property string pending: ""
    property string inFlight: ""
    property string saved: ""
    property string failed: ""
    property string error: ""
    signal volumeFeedback(int level, bool muted)
    signal shortcutAction(string action)
    readonly property bool busy: reader.running || writer.running || pending !== ""
    property string backend: Quickshell.env("DF_FOUNDATION_ROOT") + "/native/foundation/target/release/desktop-foundationctl"
    Component.onCompleted: {
        initialized = true;
        if (live)
            startWatch();
    }
    onLiveChanged: {
        if (!initialized)
            return;
        reconnect.stop();
        if (live)
            startWatch();
        else {
            volumeFlush.stop();
            volumePending = ({});
            current = ({});
            if (watcher.running) {
                stoppingWatch = true;
                watcher.running = false;
            }
        }
    }
    function startWatch(): void {
        if (!live || watcher.running || stoppingWatch)
            return;
        watcher.stdinEnabled = true;
        watcher.running = true;
    }
    function send(value): void {
        if (watcher.running)
            watcher.write(JSON.stringify(value) + "\n");
    }
    function epochs(): var {
        return {
            audio_epoch: audioEpoch,
            network_epoch: networkEpoch
        };
    }
    function beginAction(domain): void {
        if (domain === "audio")
            audioEpoch++;
        else
            networkEpoch++;
        send(epochs());
    }
    function publish(value, persist = true): void {
        current = Object.assign({}, current, value);
        if (persist)
            remember(value);
    }
    function acceptAudioRevision(value): bool {
        if (value.audio_session && value.audio_session !== audioSession) {
            audioSession = value.audio_session;
            audioRevision = -1;
            volumePending = ({});
        }
        if (typeof value.audio_revision === "number") {
            if (value.audio_revision < audioRevision)
                return false;
            audioRevision = value.audio_revision;
        }
        return true;
    }
    function settlePendingVolume(audio): void {
        const show = Object.values(volumePending).some(value => value.show);
        volumePending = ({});
        volumeFlush.stop();
        if (show && audio?.available === true) {
            const output = (audio.outputs ?? []).find(value => value.name === audio.output);
            if (output)
                root.volumeFeedback(output.volume, output.muted);
        }
    }
    function queueVolume(value): void {
        const delta = value.audioVolume;
        if (value.audio_epoch !== audioEpoch || !Number.isInteger(delta.level) || delta.level < 0 || delta.level > 100 || typeof delta.muted !== "boolean")
            return;
        const key = delta.kind + ":" + delta.id;
        const previous = volumePending[key];
        volumePending[key] = Object.assign({}, delta, {show: delta.show === true || previous?.show === true});
        if (!volumeFlush.running)
            volumeFlush.start();
    }
    property Timer volumeFlush: Timer {
        interval: 16
        onTriggered: root.flushVolumes()
    }
    function flushVolumes(): void {
        const pending = volumePending;
        volumePending = ({});
        const audio = current.audio?.available === true ? Object.assign({}, current.audio) : null;
        let changed = false;
        for (const key of Object.keys(pending)) {
            const delta = pending[key];
            if (audio) {
                const field = delta.kind === "output" ? "outputs" : delta.kind === "input" ? "inputs" : "applications";
                const rows = audio[field] ?? [];
                const index = rows.findIndex(row => delta.kind === "application" ? row.id === delta.id && row.serial === delta.serial : row.name === delta.name);
                if (index >= 0 && (rows[index].volume !== delta.level || rows[index].muted !== delta.muted)) {
                    const next = rows.slice();
                    next[index] = Object.assign({}, rows[index], {volume: delta.level, muted: delta.muted});
                    audio[field] = next;
                    changed = true;
                }
            }
            if (delta.show && delta.kind === "output")
                root.volumeFeedback(delta.level, delta.muted);
        }
        if (changed)
            publish({audio: audio}, false);
    }
    function confirm(value): void {
        const next = {};
        if (value.audio && acceptAudioRevision(value)) {
            settlePendingVolume(value.audio);
            audioEpoch++;
            next.audio = value.audio;
        }
        if (value.network) {
            networkEpoch++;
            next.network = value.network;
        }
        send(epochs());
        publish(next, !!next.network);
    }
    function refreshLive(): void {
        send({
            refresh: "all"
        });
        if (!watcher.running)
            startWatch();
    }
    function accept(line): void {
        try {
            const value = JSON.parse(line);
            if (typeof value.shortcutAction === "string") {
                root.shortcutAction(value.shortcutAction);
                return;
            }
            if (!live || stoppingWatch)
                return;
            if ((value.audio || value.audioVolume) && !acceptAudioRevision(value))
                return;
            if (value.audioVolume) {
                queueVolume(value);
                return;
            }
            if (value.volumeFeedback) {
                const feedback = value.volumeFeedback;
                if (Number.isInteger(feedback.level) && feedback.level >= 0 && feedback.level <= 100 && typeof feedback.muted === "boolean")
                    root.volumeFeedback(feedback.level, feedback.muted);
                return;
            }
            const next = {};
            if (value.audio && value.audio_epoch === audioEpoch) {
                settlePendingVolume(value.audio);
                next.audio = value.audio;
            }
            if (value.network && value.network_epoch === networkEpoch)
                next.network = value.network;
            if (Object.keys(next).length)
                publish(next);
        } catch (e) {
            console.warn("Invalid Control Center event:", String(e));
        }
    }
    property Timer reconnect: Timer {
        interval: 1000
        onTriggered: root.startWatch()
    }
    property Process watcher: Process {
        command: [root.backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "control-center", "watch"]
        onStarted: root.send(root.epochs())
        stdout: SplitParser {
            splitMarker: "\n"
            onRead: data => root.accept(data)
        }
        stderr: StdioCollector {}
        onExited: {
            root.audioEpoch++;
            root.networkEpoch++;
            if (root.stoppingWatch || !root.live) {
                root.stoppingWatch = false;
                root.startWatch();
                return;
            }
            root.current = {
                audio: {
                    available: false,
                    error: "Event connection unavailable"
                },
                network: {
                    available: false,
                    error: "Event connection unavailable"
                }
            };
            if (root.live)
                root.reconnect.restart();
        }
    }
    function restore(): void {
        if (requested || Object.keys(snapshot).length)
            return;
        requested = true;
        reader.revision = revision;
        reader.running = true;
    }
    function remember(value): void {
        const next = Object.assign({}, snapshot);
        let usable = false;
        for (const key of ["audio", "network"]) {
            if (value[key]?.available === true) {
                next[key] = value[key];
                usable = true;
            }
        }
        if (!usable)
            return;
        revision++;
        snapshot = next;
        pending = JSON.stringify(next);
        if (!flush.running)
            flush.start();
    }
    // Bound burst writes without delaying confirmed UI state or restarting a
    // trailing-edge timer forever during a continuous volume drag.
    property Timer flush: Timer {
        interval: 250
        onTriggered: root.pump()
    }
    function pump(): void {
        if (writer.running || !pending)
            return;
        const payload = pending;
        pending = "";
        if (payload === saved || payload === failed)
            return;
        inFlight = payload;
        writer.stdinEnabled = true;
        writer.running = true;
    }
    property ControlRequest reader: ControlRequest {
        property int revision: 0
        command: [root.backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "control-center", "snapshot-cache", "read"]
        onFinished: code => {
            if (code === 0 && response.snapshot && typeof response.snapshot === "object" && !Array.isArray(response.snapshot)) {
                const next = Object.assign({}, root.snapshot);
                let added = false;
                for (const key of ["audio", "network"]) {
                    if (!next[key] && response.snapshot[key]?.available === true) {
                        next[key] = response.snapshot[key];
                        added = true;
                    }
                }
                if (revision === root.revision) {
                    root.snapshot = next;
                    root.saved = JSON.stringify(next);
                } else if (added) {
                    // A fresh audio result must not discard the last network
                    // observation merely because the cache read finished later.
                    root.snapshot = next;
                    root.pending = JSON.stringify(next);
                    root.pump();
                }
            }
        }
    }
    property Process writer: Process {
        command: [root.backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "control-center", "snapshot-cache", "write"]
        onStarted: {
            write(root.inFlight);
            stdinEnabled = false;
        }
        stdout: StdioCollector {}
        stderr: StdioCollector {
            onStreamFinished: root.error = text.trim().slice(0, 4096)
        }
        onExited: code => {
            if (code === 0) {
                root.saved = root.inFlight;
                root.failed = "";
                root.error = "";
            } else {
                root.failed = root.inFlight;
                console.warn("Could not remember Control Center state:", root.error);
            }
            if (root.pending && !root.flush.running)
                root.flush.start();
        }
    }
}
