import QtQuick

QtObject {
    id: root
    property var settings: ({})
    property bool active: true
    property bool automatic: true
    property bool busy: false
    property bool oledProtection: true
    property real viewportWidth: 0
    property real viewportHeight: 0
    property real contentWidth: 0
    property real contentHeight: 0
    property real seed: Math.random() * 10000
    property real elapsed: 0
    property real offsetX: 0
    property real offsetY: 0
    property real heading: seed % (2 * Math.PI)
    property real velocityX: 0
    property real velocityY: 0
    readonly property real margin: Math.max(0, settings.safe_margin ?? 24)
    readonly property real centreX: Math.max(contentWidth / 2 + margin, Math.min(viewportWidth - contentWidth / 2 - margin, viewportWidth * (settings.centre_x ?? 0.5)))
    readonly property real centreY: Math.max(contentHeight / 2 + margin, Math.min(viewportHeight - contentHeight / 2 - margin, viewportHeight * (settings.centre_y ?? 0.5)))
    readonly property real radiusX: Math.max(0, Math.min(viewportWidth * (settings.radius_x ?? 0.25), centreX - contentWidth / 2 - margin, viewportWidth - centreX - contentWidth / 2 - margin))
    readonly property real radiusY: Math.max(0, Math.min(viewportHeight * (settings.radius_y ?? 0.2), centreY - contentHeight / 2 - margin, viewportHeight - centreY - contentHeight / 2 - margin))
    readonly property real x: centreX + offsetX
    readonly property real y: centreY + offsetY
    readonly property bool moving: active && (oledProtection || settings.enabled !== false)
    function constrain(): void {
        if (radiusX <= 0) offsetX = 0;
        if (radiusY <= 0) offsetY = 0;
        const distance = Math.hypot(radiusX > 0 ? offsetX / radiusX : 0, radiusY > 0 ? offsetY / radiusY : 0);
        if (distance > 1) {
            offsetX /= distance;
            offsetY /= distance;
        }
    }
    function sample(seconds: real): void {
        if (!moving || !isFinite(seconds) || seconds <= 0) return;
        let remaining = Math.min(seconds, 0.1);
        const scale = Math.max(0.01, Math.min(viewportWidth / (settings.reference_width ?? 2560), viewportHeight / (settings.reference_height ?? 1440)));
        const mode = settings.mode ?? "wander";
        while (remaining > 0.000001) {
            const dt = Math.min(remaining, 1 / 240);
            remaining -= dt;
            elapsed += dt;
            const speed = Math.max(1, (settings.speed ?? 65) * scale * (busy ? Math.max(0.1, settings.busy_multiplier ?? 0.55) : 1)) * (1 + Math.max(0, Math.min(0.5, settings.speed_variation ?? 0.15)) * Math.sin(elapsed * 0.37 + seed));
            const nx = radiusX > 0 ? offsetX / radiusX : 0;
            const ny = radiusY > 0 ? offsetY / radiusY : 0;
            const distance = Math.hypot(nx, ny);
            let turn = Math.sin(elapsed * 0.41 + seed) * 0.58 + Math.sin(elapsed * 0.173 + seed * 0.37) * 0.42;
            if (mode === "orbit") {
                const angle = Math.atan2(ny, nx);
                turn = Math.atan2(Math.sin(angle + Math.PI / 2 - heading), Math.cos(angle + Math.PI / 2 - heading));
                turn += (distance - 0.65) * Math.sin(angle - heading) * 3;
            } else if (mode === "wave") {
                const angle = Math.atan2(Math.sin(elapsed * 0.25 + seed), Math.cos(elapsed * 0.13 + seed));
                turn = Math.atan2(Math.sin(angle - heading), Math.cos(angle - heading));
            }
            if (distance > 0.5 && mode !== "bounce") {
                const inward = Math.atan2(-ny / Math.max(1, radiusY), -nx / Math.max(1, radiusX));
                const difference = Math.atan2(Math.sin(inward - heading), Math.cos(inward - heading));
                turn += difference * Math.min(5, (distance - 0.5) * 12);
            }
            const maxTurn = Math.max(2.8, speed / Math.max(1, Math.min(radiusX, radiusY)) * 4);
            heading += Math.max(-maxTurn, Math.min(maxTurn, turn * (settings.steering ?? 0.7) * 2)) * dt / Math.max(0.2, settings.smoothness ?? 1.5);
            velocityX = Math.cos(heading) * speed;
            velocityY = Math.sin(heading) * speed;
            if (radiusX <= 0) velocityX = 0;
            if (radiusY <= 0) velocityY = 0;
            offsetX += velocityX * dt;
            offsetY += velocityY * dt;
            if (mode === "bounce" && Math.hypot(radiusX > 0 ? offsetX / radiusX : 0, radiusY > 0 ? offsetY / radiusY : 0) >= 1) {
                const normal = Math.atan2(offsetY / Math.max(1, radiusY * radiusY), offsetX / Math.max(1, radiusX * radiusX));
                heading = 2 * normal - heading + Math.PI;
            }
            constrain();
        }
    }
    onRadiusXChanged: constrain()
    onRadiusYChanged: constrain()
    property FrameAnimation frames: FrameAnimation {
        running: root.automatic && root.moving && root.viewportWidth > 0 && root.viewportHeight > 0
        onTriggered: root.sample(frameTime)
    }
}
