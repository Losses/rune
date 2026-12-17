#ifndef MEADOW_GRASS_CARD
#define MEADOW_GRASS_CARD 1
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#ifndef MEADOW_GRASS_BAKE
#define MEADOW_GRASS_BAKE 0
#endif
#ifndef MEADOW_GRASS_CARD_BAKE
#define MEADOW_GRASS_CARD_BAKE 0
#endif
#if MEADOW_GRASS_BAKE || MEADOW_GRASS_CARD_BAKE
out vec4 oCol;
void main(){
  oCol = vec4(0.0);
}
#else
in vec3 vC;
in float vE;
#if MEADOW_GRASS_CARD
in vec2 vUV;
#if !MEADOW_T0
flat in float vS;
flat in float vPx;
in vec4 vFA;
in vec3 vFB;
#else
flat in float vS;
flat in float vPx;
#endif
uniform float uGPer;
#endif
out vec4 oCol;
void main(){
#if MEADOW_GRASS_CARD && MEADOW_T0
  float u = vUV.x * uGPer, v = vUV.y;
  float i = floor(u);
  float r1 = h2(vec2(i, vS * 311.0));
  float hg = 0.5 + 0.5 * r1;
  if (v > hg) discard;
  float t = v / hg;
  float r2 = fract(r1 * 17.31);
  float x = i + 0.5 + (r2 - 0.5) * 0.5 + (r1 - 0.5) * 0.6 * t * t;
  float hw = max(0.48 * (1.0 - t * t * 0.8), vPx * 0.6);
  if (abs(u - x) >= hw) discard;
  oCol = outc(vC * (0.88 + 0.24 * r2), vE);
#elif MEADOW_GRASS_CARD
  float tone = 1.0;
  vec3 col = vC;
  float u = vUV.x * uGPer, v = vUV.y;
  float i0 = floor(u);
  bool hit = false;
  for (int d = -1; d <= 1; d++){
    float i = i0 + float(d);
    if (i < 0.0 || i >= uGPer) continue;
    float r1 = h2(vec2(i, vS * 311.0));
    float hg = 0.5 + 0.5 * r1;
    if (v > hg) continue;
    float t = v / hg;
    float r2 = h2(vec2(i + 17.0, vS * 311.0));
    float x = i + 0.5 + (r2 - 0.5) * 0.7 + (r1 - 0.5) * 1.4 * t * t;
    float hw = max(0.48 * (1.0 - t * t * 0.85), vPx * 0.55);
#if !MEADOW_T0
    if (vFA.a > 0.0 && t > 0.8){
      float r3 = h2(vec2(i + 41.0, vS * 311.0));
      if (r3 < vFA.a){
        vec2 q = vec2((u - x) / 0.9, (t - 0.9) * hg * 6.0);
        if (dot(q, q) < 1.0){ hit = true; col = fract(r3 * 37.0) < 0.85 ? vFA.rgb : vFB; break; }
      }
    }
#endif
    if (abs(u - x) < hw){ hit = true; tone = 0.88 + 0.24 * r2; break; }
  }
  if (!hit) discard;
  oCol = outc(col * tone, vE);
#else
  oCol = outc(vC, vE);
#endif
}
#endif
