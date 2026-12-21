#ifndef MEADOW_GRASS_BAKE
#define MEADOW_GRASS_BAKE 0
#endif
#ifndef MEADOW_GRASS_DRAW
#define MEADOW_GRASS_DRAW 0
#endif
#ifndef MEADOW_GRASS_CARD_BAKE
#define MEADOW_GRASS_CARD_BAKE 0
#endif
#ifndef MEADOW_GRASS_CARD_DRAW
#define MEADOW_GRASS_CARD_DRAW 0
#endif
#if MEADOW_GRASS_DRAW || MEADOW_GRASS_CARD_DRAW
layout(location = 0) in vec2 aV;
layout(location = 1) in vec4 aTf0;
layout(location = 2) in vec4 aTf1;
layout(location = 3) in vec4 aTf2;
layout(location = 4) in vec4 aTf3;
layout(location = 5) in vec4 aTf4;
layout(location = 6) in vec4 aTf5;
layout(location = 7) in vec4 aTf6;
#if MEADOW_GRASS_CARD_DRAW
layout(location = 8) in vec4 aTf7;
layout(location = 9) in vec4 aTf8;
#endif
#else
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
#endif
