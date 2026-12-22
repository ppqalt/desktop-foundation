import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.Services.Greetd
import "auth"

ShellRoot {
    id: root
    property var presentation: ({})
    Timer { id: settingsDeadline; interval: 1200; running: true }
    property var accountList: []
    property int accountIndex: 0
    property string phase: "idle"
    property string failure: ""
    property bool responseRequired: false
    property var submittingScene: null
    property int clearEpoch: 0
    property int rejectionEpoch: 0
    property bool finishing: false
    function finishingDuration(outputName) {
        const view = presentation.outputs?.[outputName] ?? presentation;
        return view.settings?.animation?.exit_ms ?? 420;
    }
    readonly property int launchFadeDuration: Quickshell.screens.reduce(
        (longest, screen) => Math.max(longest, finishingDuration(screen.name)), 0
    )
    readonly property string account: accountList[accountIndex]?.name ?? ""
    Component.onCompleted: Quickshell.watchFiles = false
    FileView {
        id: presentationFile
        path: Quickshell.env("DF_AUTH_ASSETS") + "/settings.json"
        blockLoading: false
        onLoaded: {
            try {
                const value = JSON.parse(text());
                if (value.schema === 1 && value.stage === "login") root.presentation = value;
            } catch (_) { root.failure = "Login presentation unavailable"; }
        }
    }
    FileView {
        path: Quickshell.env("DF_AUTH_ASSETS") + "/accounts.json"
        blockLoading: false
        onLoaded: {
            try {
                const value = JSON.parse(text());
                if (Array.isArray(value) && value.length > 0) root.accountList = value;
            } catch (_) { root.failure = "Login account unavailable"; }
        }
    }
    // Only initiate the existing greetd conversation. PAM still owns all checks.
    property bool trialPending: (Quickshell.env("DF_TRIAL_ACCOUNT") ?? "").length > 0
    function tryTrial(): void {
        if (!trialPending || !Greetd.available || !accountList.length) return;
        trialPending = false;
        const index = accountList.findIndex(entry => entry.name === Quickshell.env("DF_TRIAL_ACCOUNT"));
        if (index < 0 || phase !== "idle") return;
        accountIndex = index;
        submit(null);
    }
    onAccountListChanged: Qt.callLater(tryTrial)
    function clear(): void {
        root.clearEpoch++;
        root.submittingScene = null;
        root.responseRequired = false;
    }
    function fail(rejected = false) {
        launchDelay.stop();
        root.finishing = false;
        root.clear();
        root.phase = "idle";
        root.failure = rejected ? "" : "Login service unavailable";
        if (rejected) root.rejectionEpoch++;
        Greetd.cancelSession();
    }
    function submit(scene): void {
        trialPending = false;
        if (phase === "launching" || finishing || !Greetd.available || account.length === 0) return;
        if (phase === "authenticating" && !responseRequired) return;
        root.failure = "";
        root.submittingScene = scene;
        if (phase === "idle") {
            root.phase = "authenticating";
            Greetd.createSession(account);
        } else if (responseRequired) {
            root.responseRequired = false;
            Greetd.respond(scene.takeResponse());
            root.submittingScene = null;
        }
    }
    Connections {
        target: Greetd
        function onAuthMessage(message, error, required, echoResponse) {
            if (root.phase !== "authenticating") return;
            if (required) {
                // Every PAM response remains masked, including multi-factor prompts.
                root.responseRequired = true;
                if (root.submittingScene?.hasResponse) {
                    const scene = root.submittingScene;
                    root.submittingScene = null;
                    root.responseRequired = false;
                    Greetd.respond(scene.takeResponse());
                }
            }
        }
        function onAuthFailure(message) { root.fail(true); }
        function onError(error) {
            if (error === "Login service disconnected") { Qt.exit(1); return; }
            root.fail();
        }
        function onReadyToLaunch() {
            console.log("DF_AUTH_EVENT event=authentication_ready");
            root.clear();
            root.phase = "launching";
            root.finishing = true;
            launchDelay.restart();
        }
        function onLaunched() {
            console.log("DF_AUTH_EVENT event=session_launch_accepted");
            console.log("DF_GREETER_LAUNCHED"); Qt.quit();
        }
    }
    Timer {
        id: launchDelay
        interval: root.launchFadeDuration > 0 ? root.launchFadeDuration + 90 : 0
        onTriggered: {
            if (Greetd.state === GreetdState.ReadyToLaunch)
                {
                    console.log("DF_AUTH_EVENT event=session_launch_requested");
                    Greetd.launch(["/usr/bin/niri-session"], [], false);
                }
            else { root.finishing = false; root.fail(); }
        }
    }
    Variants {
        model: Quickshell.screens
        PanelWindow {
            id: output
            required property var modelData
            readonly property var effectiveView: root.presentation.outputs?.[modelData.name] ?? root.presentation
            screen: modelData
            anchors { top: true; bottom: true; left: true; right: true }
            color: "#000000"
            exclusionMode: ExclusionMode.Ignore
            WlrLayershell.layer: WlrLayer.Overlay
            WlrLayershell.keyboardFocus: WlrKeyboardFocus.Exclusive
            AuthScene {
                id: scene
                presentationReady: root.presentation.schema === 1 || !settingsDeadline.running
                anchors.fill: parent
                settings: output.effectiveView.settings ?? ({})
                authPalette: output.effectiveView.palette ?? defaults.palette
                wallpaper: output.effectiveView.wallpaper ?? ({kind:"solid", color:"#000000"})
                accountName: root.account
                users: root.accountList
                userIndex: root.accountIndex
                userSelection: root.accountList.length > 1
                authenticationVisible: true
                perimeterFeedback: !root.responseRequired
                showPasswordField: root.responseRequired || (output.effectiveView.settings?.behaviour?.show_authentication ?? true)
                errorText: !Greetd.available ? "Login service unavailable" : root.failure
                busy: root.phase !== "idle" && !root.responseRequired
                clearEpoch: root.clearEpoch
                rejectionEpoch: root.rejectionEpoch
                finishing: root.finishing
                finishingDuration: root.finishingDuration(output.modelData.name)
                Component.onDestruction: if (root.submittingScene === scene) {
                    Greetd.cancelSession(); root.clear(); root.phase = "idle";
                }
                onSubmitted: root.submit(scene)
                onCancelled: {
                    if (root.phase !== "launching") {
                        Greetd.cancelSession(); root.clear(); root.phase = "idle"; root.failure = "";
                    }
                }
                onUserSelected: index => {
                    if (root.phase !== "launching") {
                        Greetd.cancelSession(); root.clear(); root.phase = "idle";
                        root.accountIndex = index; root.failure = "";
                    }
                }
            }
            AuthDefaults { id: defaults }
        }
    }
}
