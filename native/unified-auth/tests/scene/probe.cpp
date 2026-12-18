#include "../../src/boot_input.hpp"
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QTimer>

int main(int argc, char **argv) {
    QGuiApplication app(argc, argv);
    QQmlApplicationEngine engine;
    engine.load(QUrl("file:///scene/Probe.qml"));
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().value(0));
    if (!window) return 1;
    auto *scene = window->findChild<QObject *>("scene");
    if (!scene) return 2;
    int submissions = 0;
    BootInput input(*window, *scene, [&](std::string_view value) {
        submissions += value == "ä" ? 1 : 100;
    });
    if (!input.ready()) return 5;
    auto press = [window](int key, QString text = {}) {
        QKeyEvent event(QEvent::KeyPress, key, Qt::NoModifier, text);
        QCoreApplication::sendEvent(window, &event);
    };
    QTimer::singleShot(2000, window, [&, scene, window] {
        press(Qt::Key_Backspace);
        press(Qt::Key_Return);
        if (submissions || scene->property("busy").toBool()) return QCoreApplication::exit(6);
        if (scene->property("presence").toDouble() != 1 ||
            !window->grabWindow().save("/tmp/idle.png"))
            return QCoreApplication::exit(3);
        press(Qt::Key_B, "b");
        QFocusEvent lostFocus(QEvent::FocusOut);
        QCoreApplication::sendEvent(window, &lostFocus);
        press(Qt::Key_Return);
        if (submissions) return QCoreApplication::exit(9);
        press(Qt::Key_A, "a");
        press(Qt::Key_Escape);
        press(0, "ä");
        press(0, "ö");
        press(Qt::Key_Backspace);
        if (scene->property("hasResponse").toBool()) return QCoreApplication::exit(7);
        QTimer::singleShot(110, window, [&, window, scene] {
            press(Qt::Key_Return);
            press(Qt::Key_Return);
            if (submissions != 1 || !scene->property("busy").toBool())
                return QCoreApplication::exit(8);
            scene->setProperty("busy", false);
            press(Qt::Key_Return);
            if (submissions != 1) return QCoreApplication::exit(10);
            QCoreApplication::exit(window->grabWindow().save("/tmp/delete.png") ? 0 : 4);
        });
    });
    return app.exec();
}
