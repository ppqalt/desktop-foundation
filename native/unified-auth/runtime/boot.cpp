#include "../src/boot_input.hpp"
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QFutureWatcher>
#include <QtConcurrentRun>
#include <sys/prctl.h>
#include <unistd.h>
#include <memory>
#include <termios.h>
#include <linux/kd.h>
#include <sys/ioctl.h>

extern "C" bool df_trial_ready();
extern "C" int df_trial_submit(unsigned char *, size_t);

int main(int argc, char **argv) {
    if (argc != 1 || getuid() || geteuid() || !df_trial_ready() ||
        prctl(PR_SET_DUMPABLE, 0) || sodium_init() < 0) return 1;
    // Never collect via evdev while the VT can also echo or queue input.
    int mode = 0;
    if (ioctl(STDIN_FILENO, KDGKBMODE, &mode) ||
        ioctl(STDIN_FILENO, KDSKBMODE, K_OFF)) return 1;
    struct Restore {
        int saved;
        ~Restore() { tcflush(STDIN_FILENO, TCIFLUSH); ioctl(STDIN_FILENO, KDSKBMODE, saved); }
    } restore{mode};
    qputenv("QT_QPA_PLATFORM", "linuxfb");
    qputenv("QT_QPA_FB_DRM", "1");
    qputenv("QT_QUICK_BACKEND", "software");
    qputenv("QML_DISABLE_DISK_CACHE", "1");
    QGuiApplication app(argc, argv);
    QQmlApplicationEngine engine;
    engine.load(QUrl("file:///usr/lib/df-unified/Boot.qml"));
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().value(0));
    if (!window) return 1;
    auto *scene = window->findChild<QObject *>("scene");
    if (!scene) return 1;
    QFutureWatcher<int> watcher;
    int attempts = 0;
    QObject::connect(&watcher, &QFutureWatcher<int>::finished, window, [&] {
        int result = watcher.result();
        if (result == 0) {
            scene->setProperty("finishing", true);
            QTimer::singleShot(450, &app, &QCoreApplication::quit);
        } else if (result == 1 && ++attempts < 3) {
            scene->setProperty("busy", false);
            scene->setProperty("errorText", "Incorrect password");
        } else {
            app.exit(1);
        }
    });
    BootInput input(*window, *scene, [&](std::string_view value) {
        scene->setProperty("errorText", "");
        auto data = std::shared_ptr<unsigned char>(
            static_cast<unsigned char *>(sodium_malloc(value.size())), sodium_free);
        if (!data || sodium_mlock(data.get(), value.size()) != 0) return app.exit(1);
        memcpy(data.get(), value.data(), value.size());
        watcher.setFuture(QtConcurrent::run([data, n = value.size()] {
            int rc = df_trial_submit(data.get(), n);
            sodium_memzero(data.get(), n);
            return rc;
        }));
    });
    if (!input.ready()) return 1;
    return app.exec();
}
