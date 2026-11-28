#version 440
// Classic rain equations and MSDF sampling ported from Rezmason/matrix (MIT).
// Copyright (c) 2018 Rezmason. See shell/assets/screensavers/MATRIX-LICENSE.
layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;
layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    vec2 dimensions;
    float elapsed;
    float columns;
    float brightness;
    float speed;
    float trailLength;
    float glyphCycle;
    float bloom;
    float seed;
};
layout(binding = 1) uniform sampler2D atlas;
layout(binding = 2) uniform sampler2D rainState;
float median3(vec3 v) { return max(min(v.r,v.g),min(max(v.r,v.g),v.b)); }
void main() {
    float rows=columns*dimensions.y/max(dimensions.x,1.);
    vec2 grid=qt_TexCoord0*vec2(columns,rows);
    vec4 state=texture(rainState,(floor(grid)+.5)/vec2(columns,rows));
    float level=state.r;
    bool cursor=state.g>.5;
    float symbol=floor(state.b*63.+.5);
    vec2 tile=vec2(mod(symbol,8.),7.-floor(symbol/8.));
    vec2 uv=(tile+fract(grid))/8.;
    vec2 pixelRange=vec2(4./512.)/max(fwidth(uv),vec2(.000001));
    float range=max(.5*(pixelRange.x+pixelRange.y),1.);
    float distance=median3(texture(atlas,uv).rgb)-.5;
    float glyph=clamp(range*distance+.5,0.,1.);
    // Restrained local MSDF glow leaves the untouched background exactly black.
    float glow=exp(-max(-distance,0.)*range*.8)*bloom*step(-.15,distance);
    float value=max(0.,level*1.1-.5);
    vec3 green=vec3(.04,1.,.12)*value;
    vec3 head=vec3(.75,1.,.46)*min(value*2.,1.);
    vec3 color=(cursor?head:green)*clamp(glyph+glow,0.,1.)*brightness;
    fragColor=vec4(color,1.)*qt_Opacity;
}
