import QtQuick

QtObject {
    readonly property var movement: ({ enabled: true, mode: "wander", speed: 65, reference_width: 2560, reference_height: 1440, radius_x: 0.25, radius_y: 0.20, centre_x: 0.5, centre_y: 0.5, speed_variation: 0.15, steering: 0.7, smoothness: 1.5, busy_multiplier: 0.55, safe_margin: 24 })
    readonly property var appearance: ({ font_family: "Google Sans Flex", clock_size: 88, date_size: 20, field_size: 18, font_weight: 400, field_width: 340, field_height: 52, spacing: 16, radius: 18, opacity: 0.25, outline_opacity: 0.3, frame_padding_x: 72, frame_padding_y: 56, frame_roundness: 0.5, frame_opacity: 0.035, frame_outline_width: 1.5, frame_outline_opacity: 0.5, typing_jiggle: 2 })
    readonly property var information: ({ clock: true, date: true, clock_format: "HH:mm", date_format: "dddd, d MMMM", seconds: false, username: false, hostname: false, battery: false, network: false, maintenance: false, reboot: false, session: false })
    readonly property var animation: ({ enter_ms: 800, exit_ms: 650, reveal_ms: 400, wallpaper_ms: 500, easing: "expressive", scale: 0.78 })
    readonly property var oled: ({ enabled: true, brightness_limit: 0.8, display_sleep_seconds: 300, cursor_hide_ms: 1000 })
    readonly property var behaviour: ({ reveal_on_interaction: true, conceal_after_seconds: 30, show_authentication: true, allow_user_selection: true })
    readonly property var wallpaper: ({ source: "solid", path: "", fallback: "", brightness: 0.65, saturation: 1, contrast: 1, blur: 12, background_blur: 0, opacity: 1, playback_speed: 1, scaling: "fill", hardware_decode: true, muted: true })
    readonly property var palette: ({ primary: "#a9c7ff", on_primary: "#002f64", surface: "#111318", on_surface: "#e2e2e9", on_surface_variant: "#c3c6d0", outline: "#8d919b", error: "#ffb4ab" })
}
