// SPDX-License-Identifier: 0BSD
#include <QOpenGLContext>
#include <QOpenGLFramebufferObject>
#include <QOpenGLFunctions>
#include <QQmlEngine>
#include <QQmlExtensionPlugin>
#include <QQuickFramebufferObject>
#include <QQuickOpenGLUtils>
#include <QUrl>
#include <QDebug>
#include <QByteArray>
#include <mpv/client.h>
#include <mpv/render_gl.h>
#include <atomic>
#include <condition_variable>
#include <cmath>
#include <deque>
#include <memory>
#include <mutex>
#include <thread>

class Updates final : public QObject {
    Q_OBJECT
public:
    using QObject::QObject;
    void request() { emit frameRequested(); }
    void changed() { emit stateChanged(); }
    void rendered() { emit frameRendered(); }
signals:
    void frameRequested();
    void stateChanged();
    void frameRendered();
};

// The worker owns playback control; Qt's render thread owns only mpv_render_*.
class Playback final {
public:
    struct Change { QByteArray name; QByteArray value; };
    explicit Playback(std::shared_ptr<Updates> updates): updates(std::move(updates)), worker([this] { run(); }) {}
    ~Playback() {
        { std::lock_guard lock(mutex); stopping = true; }
        wake.notify_one();
        worker.join();
    }
    void change(QByteArray name, QByteArray value) {
        { std::lock_guard lock(mutex); changes.push_back({std::move(name), std::move(value)}); }
        wake.notify_one();
    }
    QString error() { std::lock_guard lock(mutex); return failure; }
    void fail(QString text) {
        { std::lock_guard lock(mutex); failure = std::move(text); }
        updates->changed();
    }
    std::atomic<mpv_handle *> handle{nullptr};
    std::atomic<bool> loaded{false};
    std::atomic<bool> rendererReady{false};
    void renderingAvailable() { rendererReady.store(true); eventReady(this); }
    std::shared_ptr<Updates> updates;
private:
    static void eventReady(void *opaque) {
        auto *self = static_cast<Playback *>(opaque);
        { std::lock_guard lock(self->mutex); self->eventPending.store(true); }
        self->wake.notify_one();
    }
    void run() {
        mpv_handle *core = mpv_create();
        if (!core) { fail(QStringLiteral("Video playback unavailable")); return; }
        for (const auto &option : {Change{"config", "no"}, {"terminal", "no"}, {"audio", "no"},
                 {"load-scripts", "no"}, {"ytdl", "no"}, {"access-references", "no"},
                 {"input-default-bindings", "no"}, {"input-vo-keyboard", "no"},
                 {"input-terminal", "no"}, {"osc", "no"}, {"osd-level", "0"},
                 {"loop-file", "inf"}, {"vo", "libmpv"}, {"hwdec", "auto-safe"},
                 {"pause", "yes"}}) {
            mpv_set_option_string(core, option.name.constData(), option.value.constData());
        }
        if (mpv_initialize(core) < 0) {
            mpv_terminate_destroy(core);
            fail(QStringLiteral("Video playback initialization failed"));
            return;
        }
        mpv_set_wakeup_callback(core, eventReady, this);
        handle.store(core);
        updates->request();
        for (;;) {
            std::deque<Change> pending;
            {
                std::unique_lock lock(mutex);
                wake.wait(lock, [this] { return stopping || (!changes.empty() && rendererReady.load()) || eventPending.load(); });
                eventPending.store(false);
                if (stopping) break;
                if (rendererReady.load()) pending.swap(changes);
            }
            for (const auto &change : pending) {
                if (change.name == "source") {
                    loaded.store(false);
                    if (change.value.isEmpty()) {
                        const char *args[] = {"stop", nullptr};
                        mpv_command_async(core, 0, args);
                    } else {
                        const char *args[] = {"loadfile", change.value.constData(), "replace", nullptr};
                        mpv_command_async(core, 0, args);
                    }
                } else {
                    const char *value = change.value.constData();
                    mpv_set_property_async(core, 0, change.name.constData(), MPV_FORMAT_STRING, &value);
                }
            }
            for (;;) {
                mpv_event *event = mpv_wait_event(core, 0);
                if (event->event_id == MPV_EVENT_NONE) break;
                if (event->event_id == MPV_EVENT_FILE_LOADED) {
                    loaded.store(true);
                    { std::lock_guard lock(mutex); failure.clear(); }
                    updates->changed();
                } else if (event->event_id == MPV_EVENT_END_FILE) {
                    const auto *ended = static_cast<mpv_event_end_file *>(event->data);
                    if (ended->reason == MPV_END_FILE_REASON_ERROR) {
                        loaded.store(false);
                        fail(QStringLiteral("Video could not be decoded"));
                    }
                } else if (event->event_id == MPV_EVENT_COMMAND_REPLY && event->error < 0) {
                    loaded.store(false);
                    fail(QStringLiteral("Video playback command failed"));
                }
            }
        }
        handle.store(nullptr);
        mpv_set_wakeup_callback(core, nullptr, nullptr);
        mpv_terminate_destroy(core);
    }
    std::mutex mutex;
    std::condition_variable wake;
    std::deque<Change> changes;
    QString failure;
    std::atomic<bool> eventPending{false};
    bool stopping = false;
    std::thread worker;
};

class MpvWallpaper : public QQuickFramebufferObject {
    Q_OBJECT
    Q_PROPERTY(QUrl source READ source WRITE setSource NOTIFY sourceChanged)
    Q_PROPERTY(bool playing READ playing WRITE setPlaying NOTIFY playingChanged)
    Q_PROPERTY(bool hardwareDecode READ hardwareDecode WRITE setHardwareDecode NOTIFY hardwareDecodeChanged)
    Q_PROPERTY(double speed READ speed WRITE setSpeed NOTIFY speedChanged)
    Q_PROPERTY(QString fillMode READ fillMode WRITE setFillMode NOTIFY fillModeChanged)
    Q_PROPERTY(bool ready READ ready NOTIFY readyChanged)
    Q_PROPERTY(QString error READ error NOTIFY errorChanged)
public:
    explicit MpvWallpaper(QQuickItem *parent = nullptr): QQuickFramebufferObject(parent),
        relay(std::shared_ptr<Updates>(new Updates, [](Updates *object) { object->deleteLater(); })),
        playback(std::make_shared<Playback>(relay)) {
        connect(relay.get(), &Updates::frameRequested, this, &MpvWallpaper::update, Qt::QueuedConnection);
        connect(relay.get(), &Updates::stateChanged, this, [this] {
            const QString current = policyFailure.isEmpty() ? playback->error() : policyFailure;
            if (failure != current) { failure = current; emit errorChanged(); }
            if (!playback->loaded.load() && isReady) { isReady = false; emit readyChanged(); }
            update();
        }, Qt::QueuedConnection);
    }
    QUrl source() const { return url; }
    bool playing() const { return isPlaying; }
    bool hardwareDecode() const { return useHardware; }
    double speed() const { return rate; }
    QString fillMode() const { return mode; }
    bool ready() const { return isReady; }
    QString error() const { return failure; }
    void setSource(const QUrl &value) {
        if (url == value) return;
        url = value;
        renderedFrames = 0;
        playback->loaded.store(false);
        isReady = false;
        emit readyChanged();
        if (!value.isEmpty() && (!value.isLocalFile() || !value.query().isEmpty() || !value.fragment().isEmpty())) {
            policyFailure = QStringLiteral("Authentication wallpaper must be a local file");
            failure = policyFailure;
            emit errorChanged();
            playback->change("source", "");
        } else {
            policyFailure.clear(); failure.clear(); emit errorChanged();
            playback->change("source", value.toLocalFile().toUtf8());
        }
        emit sourceChanged();
        update();
    }
    void setPlaying(bool value) {
        if (isPlaying == value) return;
        isPlaying = value;
        playback->change("pause", value ? "no" : "yes");
        emit playingChanged();
    }
    void setHardwareDecode(bool value) {
        if (useHardware == value) return;
        useHardware = value;
        playback->change("hwdec", value ? "auto-safe" : "no");
        emit hardwareDecodeChanged();
    }
    void setSpeed(double value) {
        if (!std::isfinite(value) || value < 0.1 || value > 4 || rate == value) return;
        rate = value;
        playback->change("speed", QByteArray::number(value));
        emit speedChanged();
    }
    void setFillMode(const QString &value) {
        if ((value != "fit" && value != "fill" && value != "stretch") || mode == value) return;
        mode = value;
        playback->change("keepaspect", value == "stretch" ? "no" : "yes");
        playback->change("panscan", value == "fill" ? "1.0" : "0.0");
        emit fillModeChanged();
    }
    Renderer *createRenderer() const override;
    std::shared_ptr<Playback> player() const { return playback; }
    void frameReady() {
        if (!isReady && playback->loaded.load() && failure.isEmpty()) {
            if (isPlaying && ++renderedFrames < 3) return;
            isReady = true;
            const QByteArray stage = qgetenv("DF_AUTH_STAGE");
            if (stage == "login" || stage == "lock")
                qInfo().noquote() << "DF_AUTH_EVENT event=wallpaper_frame_rendered stage=" + stage;
            emit readyChanged();
        }
    }
signals:
    void sourceChanged();
    void playingChanged();
    void hardwareDecodeChanged();
    void speedChanged();
    void fillModeChanged();
    void readyChanged();
    void errorChanged();
private:
    std::shared_ptr<Updates> relay;
    std::shared_ptr<Playback> playback;
    QUrl url;
    bool isPlaying = false;
    bool useHardware = true;
    unsigned renderedFrames = 0;
    bool isReady = false;
    double rate = 1;
    QString mode = QStringLiteral("fit");
    QString failure;
    QString policyFailure;
};

class VideoRenderer final : public QQuickFramebufferObject::Renderer {
public:
    ~VideoRenderer() override {
        if (context) {
            mpv_render_context_set_update_callback(context, nullptr, nullptr);
            mpv_render_context_free(context);
        }
    }
    void synchronize(QQuickFramebufferObject *item) override {
        auto *video = static_cast<MpvWallpaper *>(item);
        playback = video->player();
        if (!connected) {
            QObject::connect(playback->updates.get(), &Updates::frameRendered, video, &MpvWallpaper::frameReady, Qt::QueuedConnection);
            connected = true;
        }
    }
    void render() override {
        if (!playback) return;
        auto *gl = QOpenGLContext::currentContext();
        if (!gl) { playback->fail(QStringLiteral("Video requires the authentication OpenGL renderer")); return; }
        if (!context && !failed && playback->handle.load()) {
            mpv_opengl_init_params glInit{[](void *, const char *name) -> void * {
                return reinterpret_cast<void *>(QOpenGLContext::currentContext()->getProcAddress(name));
            }, nullptr};
            int advanced = 1;
            mpv_render_param init[] = {
                {MPV_RENDER_PARAM_API_TYPE, const_cast<char *>(MPV_RENDER_API_TYPE_OPENGL)},
                {MPV_RENDER_PARAM_OPENGL_INIT_PARAMS, &glInit},
                {MPV_RENDER_PARAM_ADVANCED_CONTROL, &advanced},
                {MPV_RENDER_PARAM_INVALID, nullptr}
            };
            const int result = mpv_render_context_create(&context, playback->handle.load(), init);
            if (result < 0) {
                failed = true;
                playback->fail(QStringLiteral("GPU video rendering unavailable"));
            } else {
                playback->renderingAvailable();
                mpv_render_context_set_update_callback(context, [](void *opaque) { static_cast<Updates *>(opaque)->request(); }, playback->updates.get());
            }
        }
        gl->functions()->glClearColor(0, 0, 0, 1);
        gl->functions()->glClear(GL_COLOR_BUFFER_BIT);
        if (context) {
            const uint64_t updates = mpv_render_context_update(context);
            const QSize size = framebufferObject()->size();
            mpv_opengl_fbo target{static_cast<int>(framebufferObject()->handle()), size.width(), size.height(), 0};
            int flip = 0;
            int block = 0;
            mpv_render_param params[] = {
                {MPV_RENDER_PARAM_OPENGL_FBO, &target}, {MPV_RENDER_PARAM_FLIP_Y, &flip},
                {MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, &block}, {MPV_RENDER_PARAM_INVALID, nullptr}
            };
            if (mpv_render_context_render(context, params) < 0) {
                playback->fail(QStringLiteral("GPU video rendering failed"));
            } else if (playback->loaded.load() && (updates & MPV_RENDER_UPDATE_FRAME)) {
                playback->updates->rendered();
            }
        }
        QQuickOpenGLUtils::resetOpenGLState();
    }
private:
    std::shared_ptr<Playback> playback;
    mpv_render_context *context = nullptr;
    bool failed = false;
    bool connected = false;
};
QQuickFramebufferObject::Renderer *MpvWallpaper::createRenderer() const { return new VideoRenderer; }

class FoundationAuthPlugin final : public QQmlExtensionPlugin {
    Q_OBJECT
    Q_PLUGIN_METADATA(IID QQmlExtensionInterface_iid)
public:
    void registerTypes(const char *uri) override {
        if (QString::fromLatin1(qVersion()) != QString::fromLatin1(QT_VERSION_STR)) {
            qWarning("Foundation.Auth was built against a different Qt version; rebuild scripts/build-auth-wallpaper");
            qmlRegisterTypeNotAvailable(uri, 1, 0, "MpvWallpaper", QStringLiteral("Authentication video plugin requires a Qt-matching rebuild"));
            return;
        }
        qmlRegisterType<MpvWallpaper>(uri, 1, 0, "MpvWallpaper");
    }
};
#include "wallpaper.moc"
