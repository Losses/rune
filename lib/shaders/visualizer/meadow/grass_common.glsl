layout(location = 0) in vec2 aV;
layout(location = 1) in float aBl;
layout(location = 2) in vec2 aCell;
uniform int uGMask;
uniform float uGCell;
uniform vec4 uGRing;
uniform vec2 uGDen;
uniform float uGR;
uniform float uGId;
uniform float uGPer;
float wantD(float d){ return 88.0 / (1.0 + d * d / 115.0); }
void hideV();
