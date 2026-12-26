import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import QtQuick.Effects

Item {
    id: root
    property var settings: ({})
    property var authPalette: defaults.palette
    property var wallpaper: ({ kind: "solid", color: "#000000" })
    property string accountName: ""
    property string errorText: ""
    property bool perimeterFeedback: false
    property bool showPasswordField: !perimeterFeedback
    property int pulseDuration: 160
    function inputPulse(deleting: bool): void {
        pulse.flash(deleting ? "delete" : "on_surface");
    }
    property string prompt: "Password"
    property string hostname: ""
    property string batteryText: ""
    property string networkText: ""
    property string maintenanceText: ""
    property string sessionText: ""
    property bool rebootRecommended: false
    property bool busy: false
    property int clearEpoch: 0
    property int rejectionEpoch: 0
    onRejectionEpochChanged: if (rejectionEpoch > 0) {
        focusPassword();
        hold.stop();
        fade.stop();
        pulse.opacity = 0;
    }
    property bool active: true
    property bool finishing: false
    property int finishingDuration: animation.exit_ms
    property bool authenticationVisible: true
    property bool sleeping: false
    property bool autoSleep: false
    property bool showBackground: true
    property var users: []
    property var sessions: []
    property int userIndex: 0
    property int sessionIndex: 0
    property bool userSelection: false
    property bool sessionSelection: false
    property bool revealed: authenticationVisible
    property bool entered: false
    property bool pointerVisible: false
    property date now: new Date()
    readonly property var movement: Object.assign({}, defaults.movement, settings.movement ?? {})
    readonly property var appearance: Object.assign({}, defaults.appearance, settings.appearance ?? {})
    readonly property var information: Object.assign({}, defaults.information, settings.information ?? {})
    readonly property var animation: Object.assign({}, defaults.animation, settings.animation ?? {})
    readonly property var oled: Object.assign({}, defaults.oled, settings.oled ?? {})
    readonly property var behaviour: Object.assign({}, defaults.behaviour, settings.behaviour ?? {})
    readonly property var wallpaperSettings: Object.assign({}, defaults.wallpaper, settings.wallpaper ?? {})
    readonly property bool hasResponse: password.text.length > 0
    readonly property real fitScale: Math.max(0.01, Math.min(1, (width - 2 * movement.safe_margin - 16) / composition.width, (height - 2 * movement.safe_margin - 16) / Math.max(1, composition.height)))
    property bool presentationReady: true
    readonly property real presence: active && presentationReady && entered && !finishing ? 1 : 0
    readonly property real fieldProgress: revealed ? 1 : 0
    property real renderedPresence: 0
    property real renderedField: fieldProgress
    readonly property alias motion: wander
    readonly property alias glassFrame: composition
    signal submitted
    signal cancelled
    signal activity
    signal sleepRequested
    signal wakeRequested
    signal userSelected(int index)
    signal sessionSelected(int index)

    implicitWidth: 640
    implicitHeight: 480
    focus: true
    clip: true
    AuthDefaults { id: defaults }
    FontLoader { source: Qt.resolvedUrl("fonts/GoogleSansFlex.ttf") }
    function color(role: string): color { return authPalette[role] ?? defaults.palette[role]; }
    function takeResponse(): string {
        const response = password.text;
        password.clear();
        return response;
    }
    function focusPassword(): void {
        revealed = true;
        password.forceActiveFocus(Qt.OtherFocusReason);
    }
    function interacted(pointer: bool): void {
        if (sleeping) {
            sleeping = false;
            wakeRequested();
        }
        pointerVisible = pointer;
        cursorTimer.restart();
        restartSleep();
        if (behaviour.conceal_after_seconds > 0) concealTimer.restart();
        else concealTimer.stop();
        activity();
    }
    function restartSleep(): void {
        if (autoSleep && active && !sleeping && oled.display_sleep_seconds > 0) sleepTimer.restart();
        else sleepTimer.stop();
    }
    function reveal(initial: string): void {
        revealed = true;
        password.forceActiveFocus(Qt.OtherFocusReason);
        if (initial.length && !busy) {
            password.insert(password.cursorPosition, initial);
            if (perimeterFeedback) inputPulse(false);
        }
    }
    onAutoSleepChanged: restartSleep()
    onAuthenticationVisibleChanged: revealed = authenticationVisible
    onClearEpochChanged: password.clear()
    onBusyChanged: if (!busy && revealed) password.forceActiveFocus(Qt.OtherFocusReason)
    onErrorTextChanged: if (errorText.length) {
        reveal("");
        if (perimeterFeedback) pulse.flash("error");
    }
    onActiveChanged: {
        if (!active) password.clear();
        else restartSleep();
    }
    Component.onCompleted: {
        if (revealed) password.forceActiveFocus(Qt.OtherFocusReason);
        restartSleep();
    }
    // Let Qt upload the texture and render the effects behind black first.
    // Latch once so wallpaper changes never blank an active prompt.
    FrameAnimation {
        running: !root.entered && root.active && root.presentationReady
            && (!root.showBackground || background.ready)
        onTriggered: if (currentFrame >= 3) root.entered = true;
    }
    Timer {
        id: entryDeadline
        running: root.active && root.presentationReady && !root.entered
        interval: 1800
        onTriggered: root.entered = true
    }
    // Advance on presented scene ticks. A slow shader upload must not
    // consume the entire entrance while the display is still black.
    FrameAnimation {
        id: entrance
        property real progress: 0
        running: false
        onTriggered: {
            progress = Math.min(1, progress + Math.min(frameTime, 1 / 30) * 1000 / Math.max(1, root.animation.enter_ms));
            root.renderedPresence = (1 - Math.cos(Math.PI * progress)) / 2;
            if (progress >= 1) stop();
        }
    }
    NumberAnimation {
        id: sceneFade
        target: root
        property: "renderedPresence"
    }
    onPresenceChanged: {
        sceneFade.stop();
        entrance.stop();
        if (presence > 0 && animation.enter_ms > 0) {
            entrance.progress = Math.acos(1 - 2 * renderedPresence) / Math.PI;
            entrance.start();
            return;
        }
        sceneFade.duration = finishing ? finishingDuration : animation.enter_ms;
        sceneFade.easing.type = Easing.InOutSine;
        sceneFade.to = presence;
        sceneFade.start();
    }
    Behavior on renderedField {
        NumberAnimation {
            duration: root.animation.reveal_ms
            easing.type: Easing.InOutCubic
        }
    }
    onFieldProgressChanged: renderedField = fieldProgress
    Keys.priority: Keys.BeforeItem
    Keys.onPressed: event => {
        interacted(false);
        if (event.key === Qt.Key_Escape) {
            password.clear();
            cancelled();
            if (!authenticationVisible) {
                revealed = false;
                forceActiveFocus(Qt.OtherFocusReason);
            }
            event.accepted = true;
        } else if (!revealed && !busy) {
            if (event.text.length && !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier | Qt.MetaModifier)))
                reveal(event.text);
            else reveal("");
            event.accepted = true;
        }
    }
    AuthWallpaper {
        id: background
        anchors.fill: parent
        visible: root.showBackground
        wallpaper: root.wallpaper
        settings: root.wallpaperSettings
        brightnessLimit: root.oled.brightness_limit
        active: root.active
        sleeping: root.sleeping
    }
    MouseArea {
        id: pointerArea
        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.LeftButton | Qt.RightButton
        cursorShape: root.pointerVisible && root.renderedPresence >= 1 ? Qt.ArrowCursor : Qt.BlankCursor
        onPositionChanged: root.interacted(true)
        onPressed: { root.interacted(true); root.reveal(""); mouse.accepted = false; }
    }
    Text {
        z: 9
        visible: root.pointerVisible && pointerArea.containsMouse && root.renderedPresence < 1
        x: pointerArea.mouseX - 2
        y: pointerArea.mouseY - 4
        text: "↖"
        font.pixelSize: 22
        color: "white"
        style: Text.Outline
        styleColor: "black"
    }
    AuthWander {
        id: wander
        settings: root.movement
        active: root.active && !root.sleeping
        oledProtection: root.oled.enabled
        busy: root.busy || root.revealed
        viewportWidth: root.width
        viewportHeight: root.height
        contentWidth: composition.width * root.fitScale
        contentHeight: composition.height * root.fitScale
    }
    Rectangle {
        id: composition
        objectName: "authenticationComposition"
        x: wander.x - width / 2
        y: wander.y - height / 2
        width: Math.min(Math.max(200, root.appearance.field_width + 2 * root.appearance.frame_padding_x), Math.max(1, root.width - 32))
        height: compositionBody.implicitHeight + 2 * root.appearance.frame_padding_y
        radius: Math.min(width, height) * root.appearance.frame_roundness
        color: Qt.rgba(1, 1, 1, root.appearance.frame_opacity)
        border.width: root.appearance.frame_outline_width
        border.color: Qt.rgba(1, 1, 1, root.appearance.frame_outline_opacity)
        scale: root.fitScale
        transformOrigin: Item.Center
        visible: root.active && !root.sleeping
        Item {
            anchors.fill: parent
            z: -1
            visible: root.showBackground && root.wallpaperSettings.blur > 0
            readonly property point origin: {
                composition.x; composition.y; composition.scale;
                return composition.mapToItem(background, 0, 0);
            }
            ShaderEffectSource {
                id: glassCapture
                sourceItem: background
                sourceRect: Qt.rect(parent.origin.x, parent.origin.y,
                    composition.width * composition.scale, composition.height * composition.scale)
                textureSize: Qt.size(Math.max(1, composition.width / 2), Math.max(1, composition.height / 2))
                live: root.active && !root.sleeping
                visible: false
            }
            Rectangle {
                id: glassMask
                anchors.fill: parent
                radius: composition.radius
                color: "white"
                layer.enabled: true
                visible: false
            }
            MultiEffect {
                anchors.fill: parent
                source: glassCapture
                blurEnabled: true
                blurMax: Math.max(1, Math.min(64, root.wallpaperSettings.blur))
                blur: 1
                maskEnabled: true
                maskSource: glassMask
                autoPaddingEnabled: false
            }
        }
        Column {
            id: compositionBody
            anchors.centerIn: parent
            width: Math.max(1, parent.width - 2 * root.appearance.frame_padding_x)
            spacing: root.appearance.spacing
            Text {
                width: parent.width
                visible: root.information.clock
                text: Qt.formatDateTime(root.now, root.information.seconds ? "HH:mm:ss" : root.information.clock_format)
                horizontalAlignment: Text.AlignHCenter
                color: root.color("on_surface")
                font.family: root.appearance.font_family
                font.pixelSize: root.appearance.clock_size
                font.weight: root.appearance.font_weight
                renderType: Text.NativeRendering
                font.features: ({ "tnum": 1 })
            }
            Text {
                width: parent.width
                visible: root.information.date
                text: Qt.formatDateTime(root.now, root.information.date_format)
                horizontalAlignment: Text.AlignHCenter
                color: root.color("on_surface_variant")
                font.family: root.appearance.font_family
                font.pixelSize: root.appearance.date_size
            }
            Column {
                width: parent.width
                spacing: 6
                Repeater {
                    model: [root.information.username ? root.accountName : "", root.information.hostname ? root.hostname : "", root.information.battery ? root.batteryText : "", root.information.network ? root.networkText : "", root.information.maintenance ? root.maintenanceText : "", root.information.reboot && root.rebootRecommended ? "Reboot recommended" : "", root.information.session ? root.sessionText : ""].filter(value => value.length > 0)
                    Text {
                        required property string modelData
                        width: parent.width
                        text: modelData
                        textFormat: Text.PlainText
                        wrapMode: Text.Wrap
                        horizontalAlignment: Text.AlignHCenter
                        color: root.color("on_surface_variant")
                        font.family: root.appearance.font_family
                        font.pixelSize: root.appearance.field_size * 0.8
                    }
                }
            }
            Item {
                id: authentication
                width: parent.width
                height: authenticationBody.height
                opacity: root.authenticationVisible ? 1 : root.renderedField
                enabled: root.revealed && !root.busy
                clip: true
                Column {
                    id: authenticationBody
                    width: parent.width
                    spacing: root.appearance.spacing
                    Button {
                        width: parent.width
                        visible: root.userSelection && root.behaviour.allow_user_selection
                        text: root.users[root.userIndex]?.label ?? root.accountName
                        onClicked: { root.interacted(false); root.userSelected((root.userIndex + 1) % Math.max(1, root.users.length)); }
                        Accessible.name: "Account"
                    }
                    Button {
                        width: parent.width
                        visible: root.sessionSelection
                        text: root.sessions[root.sessionIndex]?.label ?? root.sessionText
                        onClicked: { root.interacted(false); root.sessionSelected((root.sessionIndex + 1) % Math.max(1, root.sessions.length)); }
                        Accessible.name: "Session"
                    }
                    Rectangle {
                        width: parent.width
                        opacity: root.showPasswordField ? 1 : 0
                        height: root.appearance.field_height
                        radius: root.appearance.radius
                        color: Qt.alpha(root.color("surface"), root.appearance.opacity)
                        border.width: password.activeFocus ? 1.5 : 1
                        border.color: Qt.alpha(root.color(password.activeFocus ? "primary" : "outline"), root.appearance.outline_opacity)
                        TextField {
                            id: password
                            objectName: "lockPassword"
                            transform: Translate { id: jiggleOffset }
                            SequentialAnimation {
                                id: typingJiggle
                                NumberAnimation { target: jiggleOffset; property: "x"; to: root.appearance.typing_jiggle; duration: 35; easing.type: Easing.OutQuad }
                                NumberAnimation { target: jiggleOffset; property: "x"; to: -root.appearance.typing_jiggle / 2; duration: 45; easing.type: Easing.InOutSine }
                                NumberAnimation { target: jiggleOffset; property: "x"; to: root.appearance.typing_jiggle / 5; duration: 40; easing.type: Easing.InOutSine }
                                NumberAnimation { target: jiggleOffset; property: "x"; to: 0; duration: 50; easing.type: Easing.OutCubic }
                            }
                            property bool deleting: false
                            onTextEdited: {
                                if (root.perimeterFeedback) root.inputPulse(deleting);
                                else typingJiggle.restart();
                            }
                            anchors.fill: parent
                            anchors.leftMargin: 16
                            anchors.rightMargin: 16
                            background: null
                            placeholderText: root.prompt
                            placeholderTextColor: root.color("on_surface_variant")
                            color: root.color("on_surface")
                            selectionColor: root.color("primary")
                            selectedTextColor: root.color("on_primary")
                            font.family: root.appearance.font_family
                            font.pixelSize: root.appearance.field_size
                            horizontalAlignment: TextInput.AlignHCenter
                            echoMode: TextInput.Password
                            passwordMaskDelay: 0
                            inputMethodHints: Qt.ImhSensitiveData | Qt.ImhNoPredictiveText | Qt.ImhHiddenText
                            maximumLength: 1024
                            HoverHandler { cursorShape: root.pointerVisible && root.renderedPresence >= 1 ? Qt.IBeamCursor : Qt.BlankCursor; onPointChanged: root.interacted(true) }
                            selectByMouse: root.showPasswordField
                            Accessible.name: root.prompt
                            Keys.onPressed: event => {
                                deleting = event.key === Qt.Key_Backspace || event.key === Qt.Key_Delete;
                                root.interacted(false);
                            }
                            Keys.onReturnPressed: if (!root.busy && text.length > 0) root.submitted()
                            Keys.onEnterPressed: if (!root.busy && text.length > 0) root.submitted()
                            Keys.onEscapePressed: {
                                clear(); root.cancelled();
                                if (!root.authenticationVisible) { root.revealed = false; root.forceActiveFocus(Qt.OtherFocusReason); }
                            }
                        }
                    }
                }
            }
            Text {
                width: parent.width
                objectName: "authenticationError"
                visible: root.errorText.length > 0 && !root.busy
                text: root.errorText
                textFormat: Text.PlainText
                wrapMode: Text.Wrap
                horizontalAlignment: Text.AlignHCenter
                color: root.color(root.errorText.length ? "error" : "on_surface_variant")
                font.family: root.appearance.font_family
                font.pixelSize: root.appearance.field_size * 0.8
                Accessible.role: root.errorText.length ? Accessible.AlertMessage : Accessible.StaticText
            }
        }
    }
    Canvas {
        id: pulse
        objectName: "lockPerimeter"
        parent: root.glassFrame
        anchors.fill: parent
        anchors.margins: -4
        z: 2
        property real position: 0
        property string role: "on_surface"
        readonly property color ink: role === "delete" ? "#ff424d" : root.color(role)
        readonly property real fraction: role === "error" ? 1 : role === "delete" ? 1/8 : 1/16
        visible: root.perimeterFeedback && opacity > 0
        opacity: 0
        function flash(nextRole: string): void {
            fade.stop();
            role = nextRole;
            position = (position + 0.15 + Math.random() * 0.7) % 1;
            opacity = 1;
            requestPaint();
            hold.restart();
        }
        Timer {
            id: hold
            interval: pulse.role === "error" ? 600 : pulse.role === "delete" ? 380 : 250
            onTriggered: fade.restart()
        }
        NumberAnimation {
            id: fade
            target: pulse
            property: "opacity"
            to: 0
            duration: root.pulseDuration
            easing.type: Easing.OutQuad
        }
        onPaint: {
            const ctx = getContext("2d");
            ctx.clearRect(0, 0, width, height);
            const w = width - 8, h = height - 8;
            const r = Math.min(root.glassFrame.radius, w / 2, h / 2);
            const x = w - 2*r, y = h - 2*r, arc = Math.PI*r/2;
            const length = 2*(x+y) + 4*arc;
            if (length <= 0) return;
            // Each half consists of a horizontal, two corners and a vertical.
            function point(distance) {
                let d = distance % length;
                const flip = d >= length/2;
                if (flip) d -= length/2;
                let a, b;
                if (d < x) { a = r+d; b = 0; }
                else if (d < x+arc) {
                    const t = (d-x)/r;
                    a = w-r+r*Math.sin(t); b = r-r*Math.cos(t);
                } else if (d < x+arc+y) { a = w; b = r+d-x-arc; }
                else {
                    const t = (d-x-arc-y)/r;
                    a = w-r+r*Math.cos(t); b = h-r+r*Math.sin(t);
                }
                return [4+(flip ? w-a : a), 4+(flip ? h-b : b)];
            }
            ctx.beginPath();
            ctx.strokeStyle = ink;
            ctx.lineWidth = role === "delete" ? 7 : 5;
            ctx.lineCap = "round";
            const span = length * fraction;
            for (let i = 0; i <= Math.ceil(span); ++i) {
                const p = point(position*length + Math.min(i, span));
                if (i === 0) ctx.moveTo(p[0],p[1]);
                else ctx.lineTo(p[0],p[1]);
            }
            ctx.stroke();
        }
    }
    // Fade the complete scene without ever making the secure window transparent.
    Rectangle {
        objectName: "authenticationFade"
        anchors.fill: parent
        z: 10
        color: "black"
        opacity: 1 - root.renderedPresence
        visible: opacity > 0
    }
    Timer {
        interval: 1000
        repeat: true
        running: root.active && !root.sleeping && (root.information.clock || root.information.date)
        onTriggered: root.now = new Date()
    }
    Timer {
        id: cursorTimer
        interval: root.oled.cursor_hide_ms
        onTriggered: root.pointerVisible = false
    }
    Timer {
        id: concealTimer
        interval: root.behaviour.conceal_after_seconds * 1000
        onTriggered: if (!root.authenticationVisible && !root.busy) {
            password.clear(); root.revealed = false; root.forceActiveFocus(Qt.OtherFocusReason);
        }
    }
    Timer {
        id: sleepTimer
        interval: Math.max(1, root.oled.display_sleep_seconds) * 1000
        running: root.autoSleep && root.active && !root.sleeping && root.oled.display_sleep_seconds > 0
        onTriggered: {
            password.clear();
            root.sleeping = true;
            root.sleepRequested();
        }
    }
}
