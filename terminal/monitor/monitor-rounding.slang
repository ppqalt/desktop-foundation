#language slang 2026

import kitty_custom_shader_types;

static const float RADIUS = 14.0;
static const float EDGE_RADIUS = 28.0;
static const float BORDER_WIDTH = 1.0;
static const float BORDER_R = 0.0;
static const float BORDER_G = 0.0;
static const float BORDER_B = 0.0;

// Mirror the inward panel radius and the physical-screen edge radius.
public float4 fragment_main(float4 color, KittyTextures t, KittyCustomShaderData d) {
    float2 size = float2(d.viewport_size_pixels);
    float radius = min(t.pos.x < 0.5 ? RADIUS : EDGE_RADIUS, min(size.x, size.y) * 0.5);
    float2 position = t.pos * size - size * 0.5;
    float2 q = abs(position) - (size * 0.5 - radius);
    float distance = length(max(q, float2(0.0))) + min(max(q.x, q.y), 0.0) - radius;
    float outline = 1.0 - smoothstep(BORDER_WIDTH - 0.5, BORDER_WIDTH + 0.5, -distance);
    // Match the Control Center's translucent border over the panel.
    float border_alpha = outline * 0.24;
    float combined_alpha = border_alpha + color.a * (1.0 - border_alpha);
    if (combined_alpha > 0.0) {
        color.rgb = lerp(color.rgb, float3(BORDER_R, BORDER_G, BORDER_B), border_alpha / combined_alpha);
    }
    color.a = combined_alpha;
    color.a *= 1.0 - smoothstep(-0.5, 0.5, distance);
    return color;
}
