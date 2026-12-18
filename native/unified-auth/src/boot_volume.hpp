#pragma once
#include <QtConcurrentRun>
#include <QFutureWatcher>
#include <libcryptsetup.h>
#include <sodium.h>
#include <memory>
#include <string>
#include <string_view>

// Only the trusted boot coordinator supplies this policy, never QML.
struct BootVolume {
    std::string device;
    std::string uuid;
    int slot;
    std::string mapping; // empty for an unprivileged passphrase check

    int unlock(std::string_view input) const {
        if (uuid.empty() || slot < 0 || slot >= 32 || input.empty() ||
            mapping.find('/') != std::string::npos) return -EINVAL;
        crypt_device *raw = nullptr;
        int rc = crypt_init(&raw, device.c_str());
        if (rc < 0) return rc;
        std::unique_ptr<crypt_device, decltype(&crypt_free)> cd(raw, crypt_free);
        rc = crypt_load(raw, CRYPT_LUKS2, nullptr);
        if (rc < 0) return rc;
        const char *actual = crypt_get_uuid(raw);
        if (!actual || uuid != actual) return -ENODEV;
        return crypt_activate_by_passphrase(raw, mapping.empty() ? nullptr : mapping.c_str(),
                                            slot, input.data(), input.size(), 0);
    }
};

// Own the input independently of the Qt event. Never block the rendering thread.
inline QFuture<int> submitVolume(BootVolume volume, std::string_view input) {
    if (input.empty() || input.size() > 4096 || sodium_init() < 0)
        return QtFuture::makeReadyValueFuture(-EINVAL);
    auto secret = std::shared_ptr<char>(static_cast<char *>(sodium_malloc(input.size())), sodium_free);
    if (!secret || sodium_mlock(secret.get(), input.size()) != 0)
        return QtFuture::makeReadyValueFuture(-ENOMEM);
    memcpy(secret.get(), input.data(), input.size());
    return QtConcurrent::run([volume = std::move(volume), secret, n = input.size()] {
        int result = volume.unlock({secret.get(), n});
        sodium_memzero(secret.get(), n);
        return result;
    });
}
