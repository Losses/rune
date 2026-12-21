#ifndef MEADOW_GRASS_CARD
#define MEADOW_GRASS_CARD 1
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#if MEADOW_GRASS_BAKE
out vec4 tf0;
out vec4 tf1;
out vec4 tf2;
out vec4 tf3;
out vec4 tf4;
out vec4 tf5;
void hideV(){
  gl_Position = vec4(0.0);
  tf0 = vec4(0.0);
  tf1 = vec4(0.0);
  tf2 = vec4(0.0);
  tf3 = vec4(0.0);
  tf4 = vec4(0.0);
  tf5 = vec4(0.0);
}
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGRing.w){ hideV(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 31u + uint(bi)) * 8u + uint(uGId) * 0x9e3779b9u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < (dist > 14.0 ? 0.2 * dist : -2.0)){ hideV(); return; }
  float wr = smoothstep(uGRing.x - uGRing.z, uGRing.x, dist) * (1.0 - smoothstep(uGRing.y - uGRing.z, uGRing.y, dist));
  float perC = uGCell * uGCell / uGPer;
  float wantFull = wantD(dist);
  float ed = 1.0 - smoothstep(0.55, 0.9, dot(rx, fw) / max(dist, 0.01));
  float want = wantFull * uGDen.x * (1.0 - uGDen.y * ed * step(3.0, dist));
  float nC = min(wr * want * perC, uGRing.w);
  float grw = clamp((nC - float(bi) - h.z) * 3.0, 0.0, 1.0);
  if (grw <= 0.0){ hideV(); return; }
  transAt(w);
  vec3 z3 = zw(rx.y);
  float gy = groundH(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  if (pool > 0.3 || waterLFast(w) > gy - 0.03 || (bare > 0.5 && hb.x < 0.9)){ hideV(); return; }
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float fade = 1.0 - smoothstep(uGR * 0.72, uGR, dist);
  float tall = 0.7 + 0.45 * sn(w * 0.125) + 0.2 * sn(w * 0.5);
  float H = P(0, z3).a * 1.1 * tall * (0.45 + 0.8 * hb.y) * (0.4 + 0.6 * fade) * (1.0 - 0.7 * snow) * (1.0 - 0.6 * bare) * (0.25 + 0.75 * grw);
  if (H < 0.02){ hideV(); return; }
  float wvWind;
  vec2 L = grassLeanW(w, rx, dist, wvWind);
  float ang = hb.z * TAU;
  vec2 own = vec2(cos(ang), sin(ang));
  float fl = sin(uTime * (1.7 + 2.3 * hb.x) + hb.y * 40.0);
  L += own * (0.12 + 0.25 * h.w) + vec2(-own.y, own.x) * fl * 0.06 * (0.6 + 0.4 * uGust.w);
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.35);
  vec2 toC = -rx / max(dist, 0.01);
  vec2 side = normalize(mix(vec2(-own.y, own.x), vec2(-toC.y, toC.x), 0.6) + vec2(1e-4, 0.0));
  float pxw = dist * uPxAng;
  float wv = waveIn(dist);
  bool flower = h.w < wv * 0.08 * step(snow, 0.5);
  float sh = mix(1.0, shadowAt(w), 0.85);
  vec3 n = normalize(vec3(dir.x * phi * 0.6 + toC.x * 0.3, 1.0, dir.y * phi * 0.6 + toC.y * 0.3));
  vec3 gbRgb = P(0, z3).rgb;
  vec3 gtRgb = P(1, z3).rgb;
  float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
  vec3 tip = mix(gtRgb, gtRgb * vec3(1.12, 1.06, 0.78), smoothstep(0.45, 0.8, pt) * 0.6);
  float scaleH = 0.92 + 0.16 * hb.y;
  vec3 baseA = gbRgb * 0.75 + tip * 0.1;
  vec3 alb0 = flower
    ? (fract(hb.x * 13.7) < 0.5 ? P(14, z3).rgb : P(15, z3).rgb)
    : mix(baseA, tip, 0.25) * scaleH;
  vec3 albDelta = flower ? vec3(0.0) : (tip - baseA) * 0.75 * scaleH;
  vec3 litMul = lit(vec3(1.0), n, sh);
  float tr = pow(max(dot(normalize(vec3(rx.x, 0.3, rx.y)), uSunDir), 0.0), 2.0);
  float eCoeff = P(18, z3).y * (0.5 + 0.4 * uBeat.x + 0.8 * kickRing(dist));
  float eFlower = flower && wv > 0.0 ? wv * 0.25 : 0.0;
  float beatK = hb.z > 0.92 ? uBeat.y * 0.15 : 0.0;
  float trK = 0.35 * tr * sh;
  vec3 rel0 = vec3(rx.x, gy - uCamY, rx.y);
  vec3 fc = fogC(rel0);
  float ff = fogF(rel0);
  vec3 f0, f5, f1;
  if (flower){
    vec3 baseC = alb0 * litMul + (eFlower > 0.0 ? alb0 * eFlower : vec3(0.0));
    vec3 linC = alb0 * (uSunCol * trK) + gtRgb * beatK;
    vec3 quadC = gtRgb * eCoeff;
    f0 = mix(baseC, fc, ff);
    f5 = mix(baseC + linC * 0.5 + quadC * 0.25, fc, ff);
    f1 = mix(baseC + linC + quadC, fc, ff);
  } else {
    float wxK = 1.0 - 0.3 * uWx.x;
    float snowK = snow * 0.75;
    float wvK = wvWind * 0.22;
    vec3 alb0w = alb0 * wxK;
    vec3 alb5w = mix(alb0 + albDelta * 0.5, vec3(0.88, 0.92, 1.0), snowK * 0.5) * (wxK * (1.0 + wvK * 0.5));
    vec3 alb1w = mix(alb0 + albDelta, vec3(0.88, 0.92, 1.0), snowK) * (wxK * (1.0 + wvK));
    f0 = mix(alb0w * litMul, fc, ff);
    f5 = mix(alb5w * (litMul + uSunCol * (trK * 0.5)) + gtRgb * (beatK * 0.5 + eCoeff * 0.25), fc, ff);
    f1 = mix(alb1w * (litMul + uSunCol * trK) + gtRgb * (beatK + eCoeff), fc, ff);
  }
  vec3 c0 = f0;
  vec3 c1 = -3.0 * f0 + 4.0 * f5 - f1;
  vec3 c2 = 2.0 * f0 - 4.0 * f5 + 2.0 * f1;
  gl_Position = vec4(0.0);
  tf0 = vec4(rel0, flower ? -H : H);
  tf1 = vec4(dir, side);
  tf2 = vec4(phi, pxw, eCoeff, eFlower);
  tf3 = vec4(c0, 0.0);
  tf4 = vec4(c1, 0.0);
  tf5 = vec4(c2, 0.0);
}
#elif MEADOW_GRASS_DRAW
out vec3 vC;
out float vE;
void main(){
  if (aTf0.w == 0.0){
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    vC = vec3(0.0);
    vE = 0.0;
    return;
  }
  bool flower = aTf0.w < 0.0;
  float H = abs(aTf0.w);
  vec2 dir = aTf1.xy;
  vec2 side = aTf1.zw;
  float phi = aTf2.x;
  float pxw = aTf2.y;
  float lvl = aV.y;
  vec3 rel;
  if (flower){
    vec2 tipP = arc(phi, 1.0) * H * 1.08;
    float hw = max(0.05, pxw * 1.2);
    float yy = tipP.y - lvl * hw * 1.6;
    float ww = hw * (1.0 - lvl);
    rel = vec3(aTf0.x + side.x * aV.x * ww + dir.x * tipP.x, aTf0.y + yy, aTf0.z + side.y * aV.x * ww + dir.y * tipP.x);
  } else {
    vec2 a = arc(phi, lvl) * H;
    float W = max(0.045, pxw * 0.9) * (1.0 - lvl * lvl * 0.85);
    rel = vec3(aTf0.x + side.x * aV.x * W + dir.x * a.x, aTf0.y + a.y, aTf0.z + side.y * aV.x * W + dir.y * a.x);
  }
  vC = aTf3.rgb + lvl * (aTf4.rgb + lvl * aTf5.rgb);
  vE = max(aTf2.z * lvl * lvl, aTf2.w);
  gl_Position = uVP * vec4(rel, 1.0);
}
#elif MEADOW_GRASS_CARD_BAKE
out vec4 tf0;
out vec4 tf1;
out vec4 tf2;
out vec4 tf3;
out vec4 tf4;
out vec4 tf5;
out vec4 tf6;
out vec4 tf7;
out vec4 tf8;
void hideV(){
  gl_Position = vec4(0.0);
  tf0 = vec4(0.0);
  tf1 = vec4(0.0);
  tf2 = vec4(0.0);
  tf3 = vec4(0.0);
  tf4 = vec4(0.0);
  tf5 = vec4(0.0);
  tf6 = vec4(0.0);
  tf7 = vec4(0.0);
  tf8 = vec4(0.0);
}
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGRing.w){ hideV(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 31u + uint(bi)) * 8u + uint(uGId) * 0x9e3779b9u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < (dist > 14.0 ? 0.2 * dist : -2.0)){ hideV(); return; }
  float wr = smoothstep(uGRing.x - uGRing.z, uGRing.x, dist) * (1.0 - smoothstep(uGRing.y - uGRing.z, uGRing.y, dist));
  float have = uGRing.w * uGPer / (uGCell * uGCell);
  float perC = uGCell * uGCell / uGPer;
  float wantFull = wantD(dist);
  float ed = 1.0 - smoothstep(0.55, 0.9, dot(rx, fw) / max(dist, 0.01));
  float want = wantFull * uGDen.x * (1.0 - uGDen.y * ed * step(3.0, dist));
  float nC = min(wr * want * perC, uGRing.w);
  float grw = clamp((nC - float(bi) - h.z) * 3.0, 0.0, 1.0);
  if (grw <= 0.0){ hideV(); return; }
  float widen = clamp(sqrt(wantFull / min(want, have)), 1.0, 2.5);
  transAt(w);
  vec3 z3 = zw(rx.y);
  float gy = groundH(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  if (pool > 0.3 || waterLFast(w) > gy - 0.03 || (bare > 0.5 && hb.x < 0.9)){ hideV(); return; }
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float fade = 1.0 - smoothstep(uGR * 0.72, uGR, dist);
  float tall = 0.7 + 0.45 * sn(w * 0.125) + 0.2 * sn(w * 0.5);
  float H = P(0, z3).a * 1.1 * tall * (0.45 + 0.8 * hb.y) * (0.4 + 0.6 * fade) * (1.0 - 0.7 * snow) * (1.0 - 0.6 * bare) * (0.25 + 0.75 * grw);
  if (H < 0.02){ hideV(); return; }
  float wvWind;
  vec2 L = grassLeanW(w, rx, dist, wvWind);
  float ang = hb.z * TAU;
  vec2 own = vec2(cos(ang), sin(ang));
  float fl = sin(uTime * (1.7 + 2.3 * hb.x) + hb.y * 40.0);
  L += own * 0.08 + vec2(-own.y, own.x) * fl * 0.06 * (0.6 + 0.4 * uGust.w);
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.0);
  vec2 toC = -rx / max(dist, 0.01);
  vec2 side = normalize(mix(vec2(-own.y, own.x), vec2(-toC.y, toC.x), 0.85) + vec2(1e-4, 0.0));
  float W = uGCell * 0.5 * widen;
  float px = (dist * uPxAng) / (uGCell * widen) * uGPer;
  float sh = mix(1.0, shadowAt(w), 0.85);
  vec3 n = normalize(vec3(dir.x * phi * 0.6 + toC.x * 0.3, 1.0, dir.y * phi * 0.6 + toC.y * 0.3));
  vec3 gbRgb = P(0, z3).rgb;
  vec3 gtRgb = P(1, z3).rgb;
  float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
  vec3 tip = mix(gtRgb, gtRgb * vec3(1.12, 1.06, 0.78), smoothstep(0.45, 0.8, pt) * 0.6);
  float scaleH = 0.92 + 0.16 * hb.y;
  vec3 baseA = gbRgb * 0.75 + tip * 0.1;
  vec3 alb0 = mix(baseA, tip, 0.25) * scaleH;
  vec3 albDelta = (tip - baseA) * 0.75 * scaleH;
  vec3 litMul = lit(vec3(1.0), n, sh);
  float tr = pow(max(dot(normalize(vec3(rx.x, 0.3, rx.y)), uSunDir), 0.0), 2.0);
  float eCoeff = P(18, z3).y * (0.5 + 0.4 * uBeat.x + 0.8 * kickRing(dist));
  vec2 ffld = flowerField(w, z3);
  int spA = flSpecies(z3, hb.y, int(ffld.y + 0.5) & 7);
  int spB = flSpecies(z3, hb.y, int(hb.x * 7.99));
  float fshare = clamp(ffld.x * 8.0 / max(want, 1.0), 0.0, 0.6) * smoothstep(uGR * 0.3, uGR * 0.42, dist);
  float fmask = fshare * (snow > 0.6 && spA != 20 && spA != 38 && spA != 65 && spA != 66 ? 0.0 : 1.0);
  vec3 lbase = uAmbSky + uSunCol * max(uSunDir.y, 0.0) * sh;
  gl_Position = vec4(0.0);
  tf0 = vec4(rx.x, gy - uCamY, rx.y, H);
  tf1 = vec4(dir, side * W);
  tf2 = vec4(phi, hb.x, px, snow * 0.75);
  tf3 = vec4(alb0, eCoeff);
  tf4 = vec4(albDelta, wvWind * 0.22);
  tf5 = vec4(litMul, 0.35 * tr * sh);
  tf6 = vec4(gtRgb, hb.z > 0.92 ? uBeat.y * 0.15 : 0.0);
  tf7 = vec4(flA(spA).rgb * lbase, fmask);
  tf8 = vec4(flA(spB).rgb * lbase, 0.0);
}
#elif MEADOW_GRASS_CARD_DRAW
out vec3 vC;
out float vE;
out vec2 vUV;
flat out float vS;
flat out float vPx;
out vec4 vFA;
out vec3 vFB;
void main(){
  if (aTf0.w <= 0.0){
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    vC = vec3(0.0);
    vE = 0.0;
    vUV = vec2(0.0);
    vS = 0.0;
    vPx = 0.0;
    vFA = vec4(0.0);
    vFB = vec3(0.0);
    return;
  }
  float H = aTf0.w;
  vec2 dir = aTf1.xy;
  vec2 sideW = aTf1.zw;
  float phi = aTf2.x;
  float lvl = aV.y;
  vec2 a = arc(phi, lvl) * H;
  vec3 rel = vec3(aTf0.x + sideW.x * aV.x + dir.x * a.x, aTf0.y + a.y, aTf0.z + sideW.y * aV.x + dir.y * a.x);
  vec3 alb = mix(aTf3.rgb + aTf4.rgb * lvl, vec3(0.88, 0.92, 1.0), aTf2.w * lvl);
  alb *= (1.0 - 0.3 * uWx.x) * (1.0 + aTf4.w * lvl);
  vec3 c = alb * (aTf5.rgb + uSunCol * (aTf5.w * lvl));
  c += aTf6.rgb * (aTf6.w * lvl);
  float e = aTf3.w * lvl * lvl;
  c += aTf6.rgb * e;
  vec3 fc = fogC(rel);
  float ff = fogF(rel);
  vC = mix(c, fc, ff);
  vE = e;
  vUV = vec2(aV.x * 0.5 + 0.5, lvl);
  vS = aTf2.y;
  vPx = aTf2.z;
  vFA = vec4(mix(aTf7.rgb, fc, ff), aTf7.a);
  vFB = mix(aTf8.rgb, fc, ff);
  gl_Position = uVP * vec4(rel, 1.0);
}
#else
out vec3 vC;
out float vE;
#if MEADOW_GRASS_CARD
out vec2 vUV;
#if !MEADOW_T0
flat out float vS;
flat out float vPx;
out vec4 vFA;
out vec3 vFB;
void hideV(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vC = vec3(0.0); vE = 0.0; vUV = vec2(0.0); vS = 0.0; vPx = 0.0; vFA = vec4(0.0); vFB = vec3(0.0); }
#else
flat out float vS;
flat out float vPx;
void hideV(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vC = vec3(0.0); vE = 0.0; vUV = vec2(0.0); vS = 0.0; vPx = 0.0; }
#endif
#else
void hideV(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vC = vec3(0.0); vE = 0.0; }
#endif
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGRing.w){ hideV(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 31u + uint(bi)) * 8u + uint(uGId) * 0x9e3779b9u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < (dist > 14.0 ? 0.2 * dist : -2.0)){ hideV(); return; }
  float wr = smoothstep(uGRing.x - uGRing.z, uGRing.x, dist) * (1.0 - smoothstep(uGRing.y - uGRing.z, uGRing.y, dist));
  float have = uGRing.w * uGPer / (uGCell * uGCell);
  float perC = uGCell * uGCell / uGPer;
  float wantFull = wantD(dist);
  float ed = 1.0 - smoothstep(0.55, 0.9, dot(rx, fw) / max(dist, 0.01));
  float want = wantFull * uGDen.x * (1.0 - uGDen.y * ed * step(3.0, dist));
  float nC = min(wr * want * perC, uGRing.w);
  float grw = clamp((nC - float(bi) - h.z) * 3.0, 0.0, 1.0);
  if (grw <= 0.0){ hideV(); return; }
  float widen = clamp(sqrt(wantFull / min(want, have)), 1.0, 2.5);
  transAt(w);
  vec3 z3 = zw(rx.y);
#if MEADOW_T0
  float gy = groundHFast(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  if (pool > 0.3 || waterLFast(w) > gy - 0.03 || (bare > 0.5 && hb.x < 0.9)){ hideV(); return; }
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float fade = 1.0 - smoothstep(uGR * 0.72, uGR, dist);
  vec4 p0 = P(0, z3);
  float H = p0.a * 1.1 * (0.5 + 0.85 * hb.y) * (0.4 + 0.6 * fade) * (1.0 - 0.7 * snow) * (1.0 - 0.6 * bare) * (0.25 + 0.75 * grw);
  if (H < 0.02){ hideV(); return; }
  float lvl = aV.y;
  vec3 rel;
  {
    float ang = hb.z * TAU;
    vec2 own = vec2(cos(ang), sin(ang));
    vec2 L = uGust.xy * 0.35 + own * 0.08;
    float ll = length(L);
    vec2 dir = L / max(ll, 1e-4);
    float phi = min(ll * 1.6, 1.0);
    vec2 toC = -rx / max(dist, 0.01);
    vec2 side = normalize(mix(vec2(-own.y, own.x), vec2(-toC.y, toC.x), 0.85) + vec2(1e-4, 0.0));
    vec2 a = vec2(0.5 * phi * lvl * lvl, lvl) * H;
    float W = uGCell * 0.5 * widen;
    rel = vec3(rx.x + side.x * aV.x * W + dir.x * a.x, gy - uCamY + a.y, rx.y + side.y * aV.x * W + dir.y * a.x);
  }
  gl_Position = uVP * vec4(rel, 1.0);
  vUV = vec2(aV.x * 0.5 + 0.5, lvl);
  vS = hb.x;
  vPx = (dist * uPxAng) / (uGCell * widen) * uGPer;
  vec3 gtRgb = P(1, z3).rgb;
  vec3 alb = mix(p0.rgb * 0.78 + gtRgb * 0.1, gtRgb, 0.25 + 0.75 * lvl) * (0.92 + 0.16 * hb.y);
  alb = mix(alb, vec3(0.88, 0.92, 1.0), snow * lvl * 0.75);
  alb *= 1.0 - 0.3 * uWx.x;
  vec3 c = alb * (mix(uAmbGnd, uAmbSky, 0.85) + uSunCol * max(uSunDir.y, 0.0) * 0.95);
  float e = P(18, z3).y * lvl * lvl * (0.5 + 0.4 * uBeat.x);
  c += gtRgb * e;
  vC = fogit(c, rel);
  vE = e;
}
#else
  float gy = groundH(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  if (pool > 0.3 || waterLFast(w) > gy - 0.03 || (bare > 0.5 && hb.x < 0.9)){ hideV(); return; }
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float fade = 1.0 - smoothstep(uGR * 0.72, uGR, dist);
  float tall = 0.7 + 0.45 * sn(w * 0.125) + 0.2 * sn(w * 0.5);
  float H = P(0, z3).a * 1.1 * tall * (0.45 + 0.8 * hb.y) * (0.4 + 0.6 * fade) * (1.0 - 0.7 * snow) * (1.0 - 0.6 * bare) * (0.25 + 0.75 * grw);
  if (H < 0.02){ hideV(); return; }
  float lvl = aV.y;
  float wvWind;
  vec2 L = grassLeanW(w, rx, dist, wvWind);
  float ang = hb.z * TAU;
  vec2 own = vec2(cos(ang), sin(ang));
  float fl = sin(uTime * (1.7 + 2.3 * hb.x) + hb.y * 40.0);
#if MEADOW_GRASS_CARD
  L += own * 0.08 + vec2(-own.y, own.x) * fl * 0.06 * (0.6 + 0.4 * uGust.w);
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.0);
  vec2 toC = -rx / max(dist, 0.01);
  vec2 side = normalize(mix(vec2(-own.y, own.x), vec2(-toC.y, toC.x), 0.85) + vec2(1e-4, 0.0));
  vec2 a = arc(phi, lvl) * H;
  float W = uGCell * 0.5 * widen;
  vec3 rel = vec3(rx.x + side.x * aV.x * W + dir.x * a.x, gy - uCamY + a.y, rx.y + side.y * aV.x * W + dir.y * a.x);
  gl_Position = uVP * vec4(rel, 1.0);
  vUV = vec2(aV.x * 0.5 + 0.5, lvl);
  vS = hb.x;
  vPx = (dist * uPxAng) / (uGCell * widen) * uGPer;
#else
  L += own * (0.12 + 0.25 * h.w) + vec2(-own.y, own.x) * fl * 0.06 * (0.6 + 0.4 * uGust.w);
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.35);
  vec2 toC = -rx / max(dist, 0.01);
  vec2 side = normalize(mix(vec2(-own.y, own.x), vec2(-toC.y, toC.x), 0.6) + vec2(1e-4, 0.0));
  float pxw = dist * uPxAng;
  float wv = waveIn(dist);
  bool flower = h.w < wv * 0.08 * step(snow, 0.5);
  vec3 rel;
  if (flower){
    vec2 tipP = arc(phi, 1.0) * H * 1.08;
    float hw = max(0.05, pxw * 1.2);
    float yy = tipP.y - lvl * hw * 1.6;
    float ww = hw * (1.0 - lvl);
    rel = vec3(rx.x + side.x * aV.x * ww + dir.x * tipP.x, gy - uCamY + yy, rx.y + side.y * aV.x * ww + dir.y * tipP.x);
  } else {
    vec2 a = arc(phi, lvl) * H;
    float W = max(0.045, pxw * 0.9) * (1.0 - lvl * lvl * 0.85);
    rel = vec3(rx.x + side.x * aV.x * W + dir.x * a.x, gy - uCamY + a.y, rx.y + side.y * aV.x * W + dir.y * a.x);
  }
#endif
  float sh = mix(1.0, shadowAt(w), 0.85);
  vec3 n = normalize(vec3(dir.x * phi * 0.6 + toC.x * 0.3, 1.0, dir.y * phi * 0.6 + toC.y * 0.3));
  vec3 gbRgb = P(0, z3).rgb;
  vec3 gtRgb = P(1, z3).rgb;
  float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
  vec3 tip = mix(gtRgb, gtRgb * vec3(1.12, 1.06, 0.78), smoothstep(0.45, 0.8, pt) * 0.6);
  vec3 alb = mix(gbRgb * 0.75 + tip * 0.1, tip, 0.25 + 0.75 * lvl) * (0.92 + 0.16 * hb.y);
  alb = mix(alb, vec3(0.88, 0.92, 1.0), snow * lvl * 0.75);
  alb *= 1.0 - 0.3 * uWx.x;
  alb *= 1.0 + 0.22 * wvWind * lvl;
#if !MEADOW_GRASS_CARD
  if (flower) alb = fract(hb.x * 13.7) < 0.5 ? P(14, z3).rgb : P(15, z3).rgb;
#endif
  vec3 c = lit(alb, n, sh);
  float tr = pow(max(dot(normalize(vec3(rx.x, 0.3, rx.y)), uSunDir), 0.0), 2.0);
  c += alb * uSunCol * 0.35 * tr * lvl * sh;
  if (hb.z > 0.92) c += gtRgb * uBeat.y * 0.15 * lvl;
  float e = P(18, z3).y * lvl * lvl * (0.5 + 0.4 * uBeat.x + 0.8 * kickRing(dist));
  c += gtRgb * e;
#if !MEADOW_GRASS_CARD
  if (flower && wv > 0.0){ e = max(e, wv * 0.25); c += alb * wv * 0.25; }
  vC = fogit(c, rel);
  vE = e;
  gl_Position = uVP * vec4(rel, 1.0);
#else
  vE = e;
  {
    vec2 ffld = flowerField(w, z3);
    int spA = flSpecies(z3, hb.y, int(ffld.y + 0.5) & 7), spB = flSpecies(z3, hb.y, int(hb.x * 7.99));
    float fshare = clamp(ffld.x * 8.0 / max(want, 1.0), 0.0, 0.6) * smoothstep(uGR * 0.3, uGR * 0.42, dist);
    vec3 fc = fogC(rel);
    float ff = fogF(rel);
    vC = mix(c, fc, ff);
    vec3 lbase = uAmbSky + uSunCol * max(uSunDir.y, 0.0) * sh;
    vFA = vec4(mix(flA(spA).rgb * lbase, fc, ff), fshare * (snow > 0.6 && spA != 20 && spA != 38 && spA != 65 && spA != 66 ? 0.0 : 1.0));
    vFB = mix(flA(spB).rgb * lbase, fc, ff);
  }
#endif
}
#endif
#endif
