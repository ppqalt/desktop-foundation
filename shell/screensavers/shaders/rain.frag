#version 440
// Classic column rain equations from Rezmason/matrix, MIT, (c) 2018 Rezmason.
// Evaluate once per glyph, not millions of times per output frame.
layout(location = 0) in vec2 qt_TexCoord0;
layout(location = 0) out vec4 fragColor;
layout(std140, binding = 0) uniform buf {
    mat4 qt_Matrix;
    float qt_Opacity;
    vec2 gridSize;
    float elapsed;
    float speed;
    float trailLength;
    float glyphCycle;
    float seed;
};
const float PI=3.14159265359;
float randomFloat(vec2 p) { return fract(sin(mod(dot(p,vec2(12.9898,78.233)),PI))*43758.5453); }
float wobble(float x) { return x+.3*sin(1.41421356237*x)+.2*sin(2.2360679775*x); }
float rain(float t,vec2 p) {
    float offset=randomFloat(vec2(p.x+seed,0.))*1000.;
    float velocity=randomFloat(vec2(p.x+seed+.1,0.))*.5+.5;
    return 1.-fract(wobble((p.y*.01+offset+t*.3*velocity)/trailLength));
}
void main() {
    vec2 cell=vec2(floor(qt_TexCoord0.x*gridSize.x),floor((1.-qt_TexCoord0.y)*gridSize.y));
    float t=elapsed*speed;
    float level=rain(t,cell);
    bool cursor=level>rain(t,cell+vec2(0.,-1.));
    // Deterministic time-based symbol changes avoid frame-rate-dependent speed.
    float phase=floor(t*glyphCycle*60.+randomFloat(cell+seed)*57.);
    float symbol=floor(randomFloat(cell+vec2(seed,phase))*57.);
    fragColor=vec4(level,cursor?1.:0.,symbol/63.,1.)*qt_Opacity;
}
