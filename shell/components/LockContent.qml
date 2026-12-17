import QtQuick
import "../auth"
import "../theme"

AuthScene {
    id: root
    palette: ({ primary: Material.colors.primary, on_primary: Material.colors.on_primary, surface: Material.colors.surface, on_surface: Material.colors.on_surface, on_surface_variant: Material.colors.on_surface_variant, outline: Material.colors.outline, error: Material.colors.error })
    perimeterFeedback: !authenticationVisible && prompt === "Password"
    onInputPulse: deleting => pulse.flash(deleting ? "primary" : "on_surface")
    onErrorTextChanged: if (errorText.length && perimeterFeedback) pulse.flash("error")

    Canvas {
        id: pulse
        objectName: "lockPerimeter"
        parent: root.glassFrame
        anchors.fill: parent
        anchors.margins: -4
        z: 2
        property real position: 0
        property string role: ""
        visible: root.perimeterFeedback && opacity > 0
        opacity: 0
        function flash(nextRole: string): void {
            fade.stop();
            role = nextRole;
            position = (position + 0.15 + Math.random() * 0.7) % 1;
            opacity = 1;
            requestPaint();
            hold.restart();
        }
        Timer {
            id: hold
            interval: pulse.role === "error" ? 600 : 250
            onTriggered: fade.restart()
        }
        NumberAnimation {
            id: fade
            target: pulse
            property: "opacity"
            to: 0
            duration: Theme.timing.normal
            easing.type: Easing.OutQuad
        }
        onPaint: {
            const ctx = getContext("2d");
            ctx.clearRect(0, 0, width, height);
            const w = width - 8, h = height - 8;
            const r = Math.min(root.glassFrame.radius, w / 2, h / 2);
            const x = w - 2*r, y = h - 2*r, arc = Math.PI*r/2;
            const length = 2*(x+y) + 4*arc;
            if (length <= 0) return;
            // Each half consists of a horizontal, two corners and a vertical.
            function point(distance) {
                let d = distance % length;
                const flip = d >= length/2;
                if (flip) d -= length/2;
                let a, b;
                if (d < x) { a = r+d; b = 0; }
                else if (d < x+arc) {
                    const t = (d-x)/r;
                    a = w-r+r*Math.sin(t); b = r-r*Math.cos(t);
                } else if (d < x+arc+y) { a = w; b = r+d-x-arc; }
                else {
                    const t = (d-x-arc-y)/r;
                    a = w-r+r*Math.cos(t); b = h-r+r*Math.sin(t);
                }
                return [4+(flip ? w-a : a), 4+(flip ? h-b : b)];
            }
            ctx.beginPath();
            ctx.strokeStyle = root.color(role);
            ctx.lineWidth = 5;
            ctx.lineCap = "round";
            const span = role === "error" ? length : length/16;
            for (let i = 0; i <= Math.ceil(span); ++i) {
                const p = point(position*length + Math.min(i, span));
                if (i === 0) ctx.moveTo(p[0],p[1]);
                else ctx.lineTo(p[0],p[1]);
            }
            ctx.stroke();
        }
    }
}
