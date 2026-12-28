pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import Quickshell
import "../theme"

ColumnLayout {
    id: root
    required property string backend
    property bool active: true
    property bool collapsible: false
    property bool expanded: false
    readonly property bool opened: !collapsible || expanded
    readonly property bool ready: active && opened
    property int firstVisible: 0
    property int lastVisible: 0
    property var entries: []
    property string currentPath: ""
    property string requestedPath: ""
    property bool clearing: false
    readonly property string selectedPath: requestedPath === "" ? currentPath : (clearing ? "" : requestedPath)
    readonly property bool busy: apply.running
    readonly property bool loading: inventory.running
    property bool initialized: false
    property var viewport: null
    readonly property int columnCount: 4
    property var pendingUrls: ({})
    property var previewUrls: ({})
    property var previewFailures: ({})
    property var previewPaths: []
    signal started
    signal failed(string message)
    signal settled
    spacing: 12
    Component.onCompleted: {
        initialized = true;
        refresh();
    }
    onActiveChanged: {
        if (!active)
            expanded = false;
    }
    onReadyChanged: {
        if (!initialized)
            return;
        if (ready)
            refresh();
        else {
            inventory.running = false;
            previewRequest.running = false;
            previewTimer.stop();
        }
    }
    function firstTile(): Item {
        return tiles.itemAt(0);
    }

    function refresh(): void {
        if (ready && !inventory.running && !busy)
            inventory.running = true;
    }
    function schedulePreviews(): void {
        if (ready && !previewTimer.running)
            previewTimer.start();
    }
    function loadVisiblePreview(): void {
        if (!ready || previewRequest.running || !entries.length)
            return;
        const tileHeight = ((grid.width - grid.spacing * (root.columnCount - 1)) / root.columnCount) * 0.6;
        const rowHeight = tileHeight + grid.spacing;
        const offset = viewport ? grid.mapToItem(viewport, 0, 0).y : 0;
        const first = !collapsible && viewport ? Math.max(0, Math.floor((-offset) / rowHeight) - 1) * root.columnCount : 0;
        const last = !collapsible && viewport ? Math.min(entries.length, (Math.ceil((viewport.height - offset) / rowHeight) + 1) * root.columnCount) : entries.length;
        firstVisible = first;
        lastVisible = last;
        const paths = [];
        const selected = entries.find(entry => entry.path === selectedPath);
        if (selected && !previewUrls[selected.path] && !previewFailures[selected.path])
            paths.push(selected.path);
        for (let i = first; i < last && paths.length < 4; ++i) {
            const path = entries[i].path;
            if (!previewUrls[path] && !previewFailures[path] && !paths.includes(path))
                paths.push(path);
        }
        if (paths.length) {
            previewPaths = paths;
            previewRequest.command = [backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "wallpapers", "preview-batch"].concat(paths);
            previewRequest.running = true;
        }
    }
    Timer {
        id: previewTimer
        interval: root.collapsible ? 1 : 35
        onTriggered: root.loadVisiblePreview()
    }
    Connections {
        target: root.viewport
        function onContentYChanged(): void {
            root.schedulePreviews();
        }
        function onHeightChanged(): void {
            root.schedulePreviews();
        }
    }
    ControlRequest {
        id: previewRequest
        onFinished: code => {
            if (!root.ready)
                return;
            const results = code === 0 && Array.isArray(response.previews) ? response.previews : [];
            const urls = Object.assign({}, root.previewUrls);
            const failures = Object.assign({}, root.previewFailures);
            for (const path of root.previewPaths) {
                const result = results.find(item => item.path === path);
                if (result?.url)
                    urls[path] = result.url;
                else
                    failures[path] = true;
            }
            root.previewUrls = urls;
            root.previewFailures = failures;
            root.schedulePreviews();
        }
    }
    function choose(entry): void {
        if (!ready || busy)
            return;
        clearing = entry.path === currentPath;
        requestedPath = entry.path;
        root.started();
        const command = [backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "theme-runtime"];
        apply.command = command.concat(clearing ? ["wallpaper-clear"] : ["wallpaper", entry.path]);
        apply.running = true;
    }
    ControlRequest {
        id: inventory
        command: [root.backend, "--root", Quickshell.env("DF_FOUNDATION_ROOT"), "wallpapers", "list"]
        onFinished: code => {
            if (!root.ready)
                return;
            if (code === 0 && Array.isArray(response.images)) {
                root.entries = response.images;
                root.currentPath = response.current || "";
                // Keep warm previews visible while the backend checks its file cache.
                const warm = {};
                const cached = {};
                for (const entry of root.entries) {
                    const url = root.previewUrls[entry.path] || root.pendingUrls[entry.path];
                    if (entry.previewUrl)
                        cached[entry.path] = entry.previewUrl;
                    else if (url)
                        warm[entry.path] = url;
                }
                root.pendingUrls = warm;
                root.previewUrls = cached;
                root.previewFailures = ({});
                root.schedulePreviews();
            } else
                root.failed(failure || "Could not read wallpapers.");
        }
    }
    ControlRequest {
        id: apply
        expectJson: false
        onFinished: code => {
            if (code === 0)
                root.currentPath = root.clearing ? "" : root.requestedPath;
            else
                root.failed(failure || "Could not apply wallpaper.");
            root.requestedPath = "";
            root.settled();
        }
    }
    ControlButton {
        id: header
        objectName: "wallpaper-disclosure"
        Layout.fillWidth: true
        implicitHeight: root.collapsible ? 40 : label.implicitHeight
        enabled: root.collapsible
        Accessible.name: "Wallpapers"
        Accessible.expandable: root.collapsible
        Accessible.expanded: root.opened
        onClicked: root.expanded = !root.expanded
        background: Rectangle {
            radius: Material.shape.medium
            color: "transparent"
            border.width: header.visualFocus ? 2 : 0
            border.color: Material.colors.primary
        }
        contentItem: Item {
            Text {
                id: label
                anchors.verticalCenter: parent.verticalCenter
                text: "Wallpapers"
                font.weight: Font.DemiBold
                color: Material.colors.on_surface
                font.family: Theme.typography.family
                font.pixelSize: Material.type.titleMedium
            }
            Text {
                visible: root.collapsible
                anchors.right: parent.right
                anchors.rightMargin: 12
                anchors.verticalCenter: parent.verticalCenter
                text: "›"
                font.pixelSize: 22
                color: Material.colors.on_surface
                rotation: root.opened ? 90 : 0
                Behavior on rotation { NumberAnimation { duration: Material.motion.fastEffects } }
            }
        }
    }
    Item {
        id: reveal
        Layout.fillWidth: true
        property real progress: root.opened ? 1 : 0
        Behavior on progress { NumberAnimation { duration: Material.motion.fastEffects; easing.type: Easing.OutCubic } }
        implicitHeight: grid.implicitHeight * progress
        visible: progress > 0
        clip: progress < 1
        opacity: progress
        Grid {
            id: grid
            width: parent.width
            onWidthChanged: root.schedulePreviews()
            onYChanged: root.schedulePreviews()
            columns: root.columnCount
            spacing: 12
            Repeater {
                id: tiles
                model: reveal.visible ? root.entries : []
                delegate: ControlButton {
                    id: tile
                    required property var modelData
                    required property int index
                    objectName: "wallpaper-" + index
                    width: (grid.width - grid.spacing * (root.columnCount - 1)) / root.columnCount
                    height: width * 0.6
                    enabled: root.ready && !root.busy
                    readonly property bool selected: root.selectedPath === modelData.path
                    readonly property bool nearViewport: root.collapsible || (index >= root.firstVisible && index < root.lastVisible)
                    Accessible.name: modelData.name
                    Accessible.role: Accessible.CheckBox
                    Accessible.checkable: true
                    Accessible.checked: selected
                    onClicked: root.choose(modelData)
                    Keys.onPressed: event => {
                        if (tile.activateKey(event))
                            return;
                        if (event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier))
                            return;
                        const direction = Material.direction(event.key);
                        if (direction) {
                            const next = index + direction[0] + direction[1] * root.columnCount;
                            if (next >= 0 && next < tiles.count && (!direction[0] || Math.floor(next / root.columnCount) === Math.floor(index / root.columnCount)))
                                tiles.itemAt(next).forceActiveFocus(Qt.TabFocusReason);
                            else if (direction[1] < 0 && index < root.columnCount)
                                Material.moveFocus(tile, 0, -1);
                            event.accepted = true;
                        }
                    }
                    background: Rectangle {
                        radius: Material.shape.medium
                        color: Material.colors.surface_container_high
                    }
                    contentItem: Item {
                        id: preview
                        Image {
                            id: image
                            anchors.fill: parent
                            source: tile.nearViewport && !root.previewFailures[tile.modelData.path] ? root.previewUrls[tile.modelData.path] || root.pendingUrls[tile.modelData.path] || "" : ""
                            cache: true
                            opacity: status === Image.Ready ? 1 : 0
                            Behavior on opacity { NumberAnimation { duration: Material.motion.fastEffects } }
                            sourceSize.width: Math.ceil(tile.width * (Screen.devicePixelRatio || 1))
                            sourceSize.height: Math.ceil(tile.height * (Screen.devicePixelRatio || 1))
                            fillMode: Image.PreserveAspectCrop
                            asynchronous: true
                        }
                        Text {
                            anchors.centerIn: parent
                            width: parent.width - 24
                            visible: image.status === Image.Error || !!root.previewFailures[tile.modelData.path]
                            text: tile.modelData.name
                            textFormat: Text.PlainText
                            elide: Text.ElideRight
                            color: Material.colors.on_surface
                            font.family: Theme.typography.family
                            font.pixelSize: Material.type.bodyMedium
                        }
                        StateLayer {
                            color: Material.colors.primary
                            pressed: tile.down
                            hovered: tile.hovered
                        }
                    }
                    Rectangle {
                        anchors.fill: parent
                        anchors.margins: tile.visualFocus ? -3 : 0
                        radius: Material.shape.medium + (tile.visualFocus ? 3 : 0)
                        color: "transparent"
                        border.width: tile.visualFocus ? 3 : tile.selected ? 2 : 0
                        border.color: Material.colors.primary
                    }
                    Rectangle {
                        anchors.right: parent.right
                        anchors.top: parent.top
                        anchors.margins: 8
                        width: 28
                        height: 28
                        radius: 14
                        visible: tile.selected
                        color: Material.colors.primary
                        ControlIcon {
                            anchors.centerIn: parent
                            width: 20
                            height: 20
                            name: "check"
                            color: Material.colors.on_primary
                        }
                    }
                    Text {
                        anchors.centerIn: parent
                        visible: root.busy && root.requestedPath === tile.modelData.path
                        text: root.clearing ? "Clearing…" : "Applying…"
                        color: Material.colors.on_primary_container
                        font.family: Theme.typography.family
                        font.pixelSize: Material.type.labelLarge
                        Rectangle {
                            anchors.fill: parent
                            anchors.margins: -8
                            z: -1
                            radius: 12
                            color: Material.colors.primary_container
                        }
                    }
                    ToolTip {
                        visible: tile.hovered
                        delay: 600
                        text: tile.modelData.name
                        padding: 8
                        background: Rectangle {
                            radius: Material.shape.small
                            color: Material.colors.surface_container_high
                        }
                        contentItem: Text {
                            text: tile.modelData.name
                            textFormat: Text.PlainText
                            color: Material.colors.on_surface
                            font.family: Theme.typography.family
                            font.pixelSize: Material.type.bodyMedium
                        }
                    }
                }
            }
        }
    }
    Text {
        visible: root.ready && !root.loading && root.entries.length === 0
        text: "No wallpapers"
        color: Material.colors.on_surface_variant
        font.family: Theme.typography.family
        font.pixelSize: Material.type.bodyMedium
    }
}
