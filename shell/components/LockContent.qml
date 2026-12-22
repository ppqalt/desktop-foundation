import QtQuick
import "../auth"
import "../theme"

AuthScene {
    id: root
    authPalette: ({ primary: Material.colors.primary, on_primary: Material.colors.on_primary, surface: Material.colors.surface, on_surface: Material.colors.on_surface, on_surface_variant: Material.colors.on_surface_variant, outline: Material.colors.outline, error: Material.colors.error })
    perimeterFeedback: prompt === "Password"
    showPasswordField: !perimeterFeedback || (settings?.behaviour?.show_authentication ?? true)
}
