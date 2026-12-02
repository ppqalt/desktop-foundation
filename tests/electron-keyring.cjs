const {app, safeStorage} = require("electron");
const fs = require("node:fs");
const assert = require("node:assert/strict");

app.whenReady().then(() => {
    const backend = safeStorage.getSelectedStorageBackend();
    assert.equal(backend, "gnome_libsecret");
    assert.equal(safeStorage.isEncryptionAvailable(), true);
    const value = "desktop-foundation-electron-fixture";
    const path = process.env.DF_FIXTURE_CIPHERTEXT;
    if (process.env.DF_FIXTURE_PHASE === "write") {
        fs.writeFileSync(path, safeStorage.encryptString(value));
    } else {
        assert.equal(safeStorage.decryptString(fs.readFileSync(path)), value);
    }
    console.log(backend);
    app.exit(0);
}).catch(error => {
    console.error(error);
    app.exit(1);
});
