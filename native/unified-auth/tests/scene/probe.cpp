#include <execinfo.h>
#include <csignal>
#include <unistd.h>
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QTimer>

int main(int argc, char **argv) {
    signal(SIGSEGV, [](int) { void *frames[24]; int n = backtrace(frames,24); backtrace_symbols_fd(frames,n,2); _exit(139); });
    QGuiApplication app(argc, argv);
    QQmlApplicationEngine engine;
    engine.load(QUrl("file:///scene/Probe.qml"));
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().value(0));
    if (!window) return 1;
    auto *scene = window->findChild<QObject *>("scene");
    if (!scene) return 2;
    QTimer::singleShot(2000, window, [=] {
        if (scene->property("presence").toDouble() != 1 ||
            !window->grabWindow().save("/tmp/idle.png") ||
            !QMetaObject::invokeMethod(scene, "inputPulse", Q_ARG(bool, true)))
            return QCoreApplication::exit(3);
        QTimer::singleShot(110, window, [=] {
            QCoreApplication::exit(window->grabWindow().save("/tmp/delete.png") ? 0 : 4);
        });
    });
    return app.exec();
}
