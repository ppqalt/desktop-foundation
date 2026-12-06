import QtQuick
import Quickshell.Io

// Warm native surfaces receive commands directly. The finite helper remains
// only for initial startup/recovery; never retry a toggle with an unknown result.
QtObject {
    id: root
    required property list<string> commandPrefix
    property string toggleAction: "toggle"
    property string socketPath: ""
    property list<string> queue: []
    property string inFlight: ""
    property int epoch: 0
    property bool sending: false
    property bool sent: false
    readonly property bool busy: worker.running || sending || queue.length > 0
    signal failed(string message)
    function send(action: string): void {
        let next = queue.slice();
        if (action === "close")
            next = [action];
        else if (action === "toggle" && next[next.length - 1] === "toggle")
            next.pop();
        else
            next.push(action);
        queue = next;
        pump();
    }
    function pump(): void {
        if (worker.running || sending || !queue.length)
            return;
        inFlight = queue[0];
        queue = queue.slice(1);
        if (!socketPath) {
            fallback();
            return;
        }
        epoch++;
        sent = false;
        sending = true;
        deadline.restart();
        transport.connected = true;
    }
    function fallback(): void {
        sending = false;
        deadline.stop();
        transport.connected = false;
        worker.command = commandPrefix.concat([inFlight === "toggle" ? toggleAction : inFlight]);
        worker.running = true;
    }
    function finish(message = ""): void {
        sending = false;
        deadline.stop();
        transport.connected = false;
        if (message)
            failed(message);
        Qt.callLater(root.pump);
    }
    function disconnected(requestEpoch = epoch): void {
        if (!sending || requestEpoch !== epoch)
            return;
        if (!sent)
            fallback();
        else
            finish("Sidebar connection closed before acknowledgement; action was not retried.");
    }
    property Timer deadline: Timer {
        interval: 1000
        onTriggered: root.disconnected()
    }
    property Socket transport: Socket {
        path: root.socketPath
        onConnectedChanged: {
            if (connected && root.sending) {
                root.sent = true;
                write(JSON.stringify(root.inFlight) + "\n");
                flush();
            } else if (!connected && root.sending) {
                const epoch = root.epoch;
                Qt.callLater(() => root.disconnected(epoch));
            }
        }
        onError: {
            if (root.sending) {
                const epoch = root.epoch;
                Qt.callLater(() => root.disconnected(epoch));
            }
        }
        parser: SplitParser {
            splitMarker: "\n"
            onRead: data => {
                if (!root.sending)
                    return;
                try {
                    const value = JSON.parse(data);
                    root.finish(value.ok === true ? "" : "Sidebar rejected the request.");
                } catch (error) {
                    root.finish("Invalid sidebar acknowledgement.");
                }
            }
        }
    }
    property ControlRequest worker: ControlRequest {
        expectJson: false
        onFinished: code => {
            if (code !== 0)
                root.failed(failure);
            Qt.callLater(root.pump);
        }
    }
}
