import QtQuick
import Quickshell
import Quickshell.Io
import Quickshell.Wayland
import Quickshell.Services.Pam
import "components"
import "theme"

ShellRoot {
    id: root
    property string failure: ""
    property var responseSource: null
    property int clearEpoch: 0
    property int rejectionEpoch: 0
    property bool confirmed: false
    property bool authenticated: false
    property bool finishing: false
    property bool sleeping: false
    property bool desiredSleep: false
    property int displaySleepSeconds: 300
    property int exitDuration: 420
    property bool desktopReveal: false
    // Stage an ordinary black layer behind the secure surface. Never use
    // its readiness or animation state to decide whether to unlock.
    LockFade {
        id: desktopFade
        onRevealFinished: if (root.authenticated) Qt.quit()
    }
    function activity(): void {
        if (root.sleeping || root.desiredSleep) requestPower(false);
        if (root.displaySleepSeconds > 0) displaySleep.restart();
    }
    function requestPower(off): void {
        root.desiredSleep = off;
        if (!power.running && root.sleeping !== off) {
            power.requestedSleep = off;
            power.running = true;
        }
    }
    Process {
        id: power
        property bool requestedSleep: false
        command: [Quickshell.env("DF_FOUNDATION_ROOT") + "/scripts/foundation", "authentication-ui", "power", requestedSleep ? "off" : "on"]
        onExited: exitCode => {
            if (exitCode === 0) root.sleeping = requestedSleep;
            if (exitCode === 0 && root.sleeping !== root.desiredSleep)
                Qt.callLater(() => root.requestPower(root.desiredSleep));
        }
    }
    Timer {
        id: displaySleep
        interval: Math.max(1, root.displaySleepSeconds) * 1000
        running: sessionLock.secure && root.displaySleepSeconds > 0 && !root.sleeping
        onTriggered: root.requestPower(true)
    }
    Component.onCompleted: Quickshell.watchFiles = false
    function submit(source): void {
        if (root.finishing) return;
        root.failure = "";
        root.responseSource = source;
        if (auth.responseRequired) {
            auth.respond(source.takeResponse());
        } else if (!auth.active) {
            if (!auth.start()) { root.failure = "Authentication unavailable"; Qt.exit(1); }
        }
    }
    IpcHandler {
        target: "sessionLock"
        function ensureLocked(): string {
            // Lock-only IPC: a repeated shortcut can cancel dismissal but can
            // never authenticate or release the compositor lock.
            // The first acknowledgement follows systemd readiness. Keep any
            // input already received while the initial fade was running.
            if (sessionLock.secure && !root.confirmed && !auth.active && !root.finishing) {
                root.confirmed = true;
                return "secure";
            }
            finish.stop(); quitLater.stop(); desktopFade.cancelReveal();
            auth.abort();
            root.clearEpoch++;
            root.responseSource = null;
            root.failure = "";
            root.finishing = false;
            root.activity();
            root.authenticated = false;
            sessionLock.locked = true;
            return sessionLock.secure ? "secure" : "pending";
        }
    }
    PamContext {
        id: auth
        config: "desktop-foundation-lock"
        configDirectory: "/etc/pam.d"
        // The current process account is used; no username comes from IPC/input.
        onPamMessage: {
            if (responseRequired && root.responseSource?.hasResponse) {
                respond(root.responseSource.takeResponse());
            }
        }
        onError: error => {
            // Configuration/helper failure is not a bad password. Leave the
            // compositor locked and let the supervisor start stock swaylock.
            Qt.exit(1);
        }
        onCompleted: result => {
            root.clearEpoch++;
            root.responseSource = null;
            if (result === PamResult.Success && sessionLock.secure) {
                root.authenticated = true;
                if (root.desktopReveal) desktopFade.prepareReveal();
                root.finishing = true;
                finish.start();
            } else if (result === PamResult.Failed || result === PamResult.MaxTries) {
                root.rejectionEpoch++;
            } else {
                root.failure = "Authentication unavailable";
            }
        }
    }
    WlSessionLock {
        id: sessionLock
        locked: true
        onSecureChanged: if (secure) {
            console.log("DF_LOCK_SECURE");
            if (root.authenticated && root.finishing) finish.restart();
        }
        WlSessionLockSurface {
            id: surface
            color: "black"
            // Bound the wait for configuration. A failed reader must never
            // leave an otherwise functioning locker permanently black.
            Timer { id: settingsDeadline; interval: 350; running: true }
            property var snapshot: ({})
            property var sourcePaths: []
            Process {
                id: settingsReader
                command: [Quickshell.env("DF_FOUNDATION_ROOT") + "/scripts/foundation", "authentication-ui", "snapshot", "--stage", "lock", "--output", surface.screen?.name ?? ""]
                running: true
                stdout: StdioCollector {
                    onStreamFinished: {
                        try {
                            const value = JSON.parse(text);
                            if (value.schema !== 1 || !value.settings || !value.palette || !value.wallpaper) return;
                            surface.snapshot = value;
                            surface.sourcePaths = value.sources ?? [];
                            root.displaySleepSeconds = value.settings.oled?.display_sleep_seconds ?? 300;
                            root.desktopReveal = value.settings.animation?.desktop_reveal ?? false;
                            root.exitDuration = value.settings.animation?.exit_ms ?? 420;
                        } catch (_) { }
                    }
                }
            }
            Timer {
                id: settingsReload
                interval: 100
                onTriggered: if (!settingsReader.running) settingsReader.running = true
            }
            Instantiator {
                model: surface.sourcePaths
                FileView {
                    required property string modelData
                    path: modelData
                    watchChanges: true
                    blockLoading: false
                    printErrors: false
                    onFileChanged: settingsReload.restart()
                }
            }
            LockContent {
                id: content
                anchors.fill: parent
                settings: surface.snapshot.settings ?? ({})
                wallpaper: surface.snapshot.wallpaper ?? ({ kind: "solid", color: "#000000" })
                authPalette: surface.snapshot.palette ?? ({ primary: Material.colors.primary, on_primary: Material.colors.on_primary, surface: Material.colors.surface, on_surface: Material.colors.on_surface, on_surface_variant: Material.colors.on_surface_variant, outline: Material.colors.outline, error: Material.colors.error })
                authenticationVisible: true
                finishing: root.finishing
                finishingDuration: root.exitDuration
                sleeping: root.sleeping
                active: surface.visible
                presentationReady: sessionLock.secure && (surface.snapshot.schema === 1 || !settingsDeadline.running)
                accountName: Quickshell.env("USER")
                errorText: root.failure
                busy: root.finishing || (auth.active && !auth.responseRequired)
                clearEpoch: root.clearEpoch
                rejectionEpoch: root.rejectionEpoch
                prompt: auth.responseRequired && auth.responseVisible ? "Response" : "Password"
                onActivity: root.activity()
                Component.onDestruction: if (root.responseSource === content) {
                    auth.abort(); root.responseSource = null; root.clearEpoch++;
                }
                onSubmitted: root.submit(content)
                onCancelled: {
                    auth.abort();
                    root.failure = "";
                    root.clearEpoch++;
                }
                onBusyChanged: if (!busy && revealed) focusPassword()
            }
        }
    }
    Timer {
        id: finish
        interval: root.exitDuration
        onTriggered: {
            // No close/IPC/timer can reach this branch without PAM success.
            if (!root.authenticated || !sessionLock.secure) return;
            console.log("DF_LOCK_AUTHENTICATED");
            sessionLock.locked = false;
            // Safety timeout if the display stops delivering frames after unlock.
            quitLater.interval = desktopFade.prepared ? 3500 : 100;
            desktopFade.revealDesktop();
            quitLater.start();
        }
    }
    Timer { id: quitLater; interval: 100; onTriggered: Qt.quit() }
}
