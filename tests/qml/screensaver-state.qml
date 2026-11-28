import QtQuick
import QtQuick.Window
import QtTest
import Quickshell
import "services"
import "screensavers"

ShellRoot {
    QtObject {
        id: fakeCompositor
        property bool ready: true
        property var rawWindows: []
        property var rawWorkspaces: [
            {
                id: 1,
                is_active: true
            }
        ]
    }
    ScreensaverState {
        id: state
        compositor: fakeCompositor
        backend: Quickshell.env("DF_SAVER_TEST_BACKEND")
        mediaPlayers: []
    }
    Window {
        id: window
        width: 720
        height: 700
        visible: true
        TestCase {
            name: "ScreensaverPolicy"
            when: window.visible
            function initTestCase() {
                tryVerify(() => state.settings !== null, 5000);
                state.idle.timeout = 0.05;
            }
            function test_idle_music_video_pause_game_and_manual() {
                tryVerify(() => state.active, 3000);
                state.idle.enabled = false;
                verify(state.active, "Leaving idle due to pointer movement must not dismiss an active saver");
                state.idle.enabled = true;
                state.mediaPlayers = [
                    {
                        isPlaying: true,
                        dbusName: "org.mpris.MediaPlayer2.spotify",
                        identity: "Spotify",
                        metadata: {
                            "xesam:url": "spotify:track:example"
                        }
                    }
                ];
                verify(state.active, "Music must not suppress activation");
                state.mediaPlayers = [
                    {
                        isPlaying: true,
                        dbusName: "org.mpris.MediaPlayer2.vlc",
                        identity: "VLC",
                        metadata: {
                            "xesam:url": "file:///private/video.mkv"
                        }
                    }
                ];
                verify(state.active, "New background activity must not dismiss an already active saver");
                state.dismiss();
                wait(100);
                verify(!state.active, "Playing video must suppress new activation");
                state.mediaPlayers = [
                    {
                        isPlaying: false,
                        dbusName: "org.mpris.MediaPlayer2.vlc",
                        identity: "VLC",
                        metadata: {
                            "xesam:url": "file:///private/video.mkv"
                        }
                    }
                ];
                tryVerify(() => state.active, 3000, "Paused video must allow activation");
                fakeCompositor.rawWindows = [
                    {
                        workspace_id: 1,
                        app_id: "steam_app_730",
                        pid: null
                    }
                ];
                verify(state.active, "A new visible process must not unmap the active saver");
                state.dismiss();
                wait(100);
                verify(!state.active, "Game pause menus still inhibit new activation");
                state.start();
                tryVerify(() => state.active, 3000, "Manual start is explicit");
                state.dismiss();
                verify(!state.active, "Dismissal must persist until new activity");
                state.captureActive = true;
                fakeCompositor.rawWindows = [];
                verify(!state.active, "Ordinary recording must inhibit");
                state.captureActive = false;
                tryVerify(() => state.active, 3000);
            }
            function cleanupTestCase() {
                console.log("DF_SAVER_STATE_PASS");
                Quickshell.quit();
            }
        }
    }
}
