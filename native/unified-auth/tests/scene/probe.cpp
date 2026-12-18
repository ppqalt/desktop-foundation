#include "../../src/boot_input.hpp"
#include "../../src/boot_volume.hpp"
#include <QGuiApplication>
#include <QQmlApplicationEngine>
#include <QQuickWindow>
#include <QTimer>
#include <unistd.h>

int main(int argc, char **argv) {
    QGuiApplication app(argc, argv);
    QQmlApplicationEngine engine;
    engine.load(QUrl("file:///scene/Probe.qml"));
    auto *window = qobject_cast<QQuickWindow *>(engine.rootObjects().value(0));
    if (!window) return 1;
    auto *scene = window->findChild<QObject *>("scene");
    if (!scene) return 2;
    QFutureWatcher<int> check;
    const auto uuid = qgetenv("DF_FIXTURE_UUID").toStdString();
    if (!uuid.empty()) {
        if (BootVolume{"/disk", "different", 0, {}}.unlock("ä") != -ENODEV ||
            BootVolume{"/disk", uuid, 1, {}}.unlock("ä") >= 0 ||
            BootVolume{"/disk", uuid, 0, {}}.unlock("wrong") >= 0) return 12;
    }
    // Fixture only. The caller captures the synthetic response through a pipe.
    const bool chain = qEnvironmentVariableIsSet("DF_TEST_CHAIN");
    int submissions = 0;
    BootInput input(*window, *scene, [&](std::string_view value) {
        if (chain) {
            if (value != "fixture-pass" || write(STDOUT_FILENO, value.data(), value.size()) != static_cast<ssize_t>(value.size()))
                return QCoreApplication::exit(12);
            ++submissions;
        } else {
            submissions += value == "ä" ? 1 : 100;
        }
        if (!uuid.empty()) check.setFuture(submitVolume({"/disk", uuid, 0, {}}, value));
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
        press(0, chain ? "fixture-pass" : "ä");
        press(0, "ö");
        press(Qt::Key_Backspace);
        if (scene->property("hasResponse").toBool()) return QCoreApplication::exit(7);
        QTimer::singleShot(110, window, [&, window, scene] {
            press(Qt::Key_Return);
            press(Qt::Key_Return);
            if (submissions != 1 || !scene->property("busy").toBool())
                return QCoreApplication::exit(8);
            if (!window->grabWindow().save("/tmp/delete.png")) return QCoreApplication::exit(4);
            auto finish = [&, scene] {
                if (!uuid.empty() && check.result() != 0) return QCoreApplication::exit(11);
                scene->setProperty("busy", false);
                press(Qt::Key_Return);
                QCoreApplication::exit(submissions == 1 ? 0 : 10);
            };
            if (uuid.empty()) return finish();
            if (check.isFinished()) finish();
            else QObject::connect(&check, &QFutureWatcher<int>::finished, window, finish);
        });
    });
    return app.exec();
}
