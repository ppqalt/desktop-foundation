#pragma once
#include <QKeyEvent>
#include <QTimer>
#include <QWindow>
#include <functional>
#include <sodium.h>
#include <string_view>

// For the dedicated boot window only. The receiver must consume the bytes
// synchronously and never retain the view. Qt owns temporary event text.
class BootInput final : public QObject {
    static constexpr int capacity = 4096;
    char *bytes = nullptr;
    int used = 0;
    QTimer expiry;
    QObject &scene;
    std::function<void(std::string_view)> submit;

    void clear() {
        expiry.stop();
        if (bytes) sodium_memzero(bytes, capacity);
        used = 0;
    }

    bool eventFilter(QObject *, QEvent *event) override {
        switch (event->type()) {
        case QEvent::FocusOut:
        case QEvent::Hide:
            clear();
            return false;
        case QEvent::ShortcutOverride:
            event->accept();
            return true;
        case QEvent::InputMethod:
        case QEvent::KeyRelease:
            return true;
        case QEvent::KeyPress:
            break;
        default:
            return false;
        }
        auto &key = *static_cast<QKeyEvent *>(event);
        if (!bytes || scene.property("busy").toBool()) return true;
        const bool deleting = key.key() == Qt::Key_Backspace || key.key() == Qt::Key_Delete;
        if (key.key() == Qt::Key_Escape) {
            clear();
            return true;
        }
        if (key.key() == Qt::Key_Return || key.key() == Qt::Key_Enter) {
            if (used && !key.isAutoRepeat()) {
                scene.setProperty("busy", true);
                submit({bytes, static_cast<size_t>(used)});
                clear();
            }
            return true;
        }
        if (deleting) {
            if (!used) return true;
            int start = used - 1;
            while (start && (bytes[start] & 0xc0) == 0x80) --start;
            sodium_memzero(bytes + start, used - start);
            used = start;
        } else {
            if (key.modifiers() & Qt::MetaModifier) return true;
            auto text = key.text().toUtf8();
            if (text.isEmpty()) return true;
            bool valid = text.size() <= capacity - used;
            for (unsigned char c : text) valid &= c >= 32 && c != 127;
            if (valid) {
                memcpy(bytes + used, text.constData(), text.size());
                used += text.size();
            }
            sodium_memzero(text.data(), text.size());
            if (!valid) return true;
        }
        if (used) expiry.start();
        else expiry.stop();
        QMetaObject::invokeMethod(&scene, "inputPulse", Q_ARG(bool, deleting));
        return true;
    }

public:
    BootInput(QWindow &window, QObject &scene, std::function<void(std::string_view)> receiver)
        : scene(scene), submit(std::move(receiver)) {
        expiry.setInterval(30000);
        expiry.setSingleShot(true);
        connect(&expiry, &QTimer::timeout, this, &BootInput::clear);
        window.installEventFilter(this);
        if (sodium_init() < 0) return;
        bytes = static_cast<char *>(sodium_allocarray(capacity, 1));
        if (bytes && sodium_mlock(bytes, capacity) != 0) {
            sodium_free(bytes);
            bytes = nullptr;
        }
        clear();
    }
    bool ready() const { return bytes != nullptr; }
    ~BootInput() override {
        clear();
        if (bytes) sodium_free(bytes);
    }
};
