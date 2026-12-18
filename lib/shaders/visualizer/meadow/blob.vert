#ifndef MEADOW_BLOB_FAR
#define MEADOW_BLOB_FAR 0
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
layout(location = 0) in vec3 aC;
layout(location = 1) in vec2 aQ;
layout(location = 2) in vec4 aL;
layout(location = 3) in vec4 aB;
layout(location = 4) in vec4 aG;
uniform vec3 uOff;
uniform vec3 uLod;
#if MEADOW_BLOB_FAR && MEADOW_T0
const vec3 FTD_V[6] = vec3[6](vec3(0.85, 0.55, 0.70), vec3(0.88, 0.76, 0.78), vec3(0.42, 0.29, 0.72), vec3(0.78, 0.60, 0.05), vec3(0.72, 0.13, 0.05), vec3(0.47, 0.35, 0.78));
const vec3 FTL_V[6] = vec3[6](vec3(1.00, 0.94, 0.97), vec3(1.00, 1.00, 0.98), vec3(0.71, 0.60, 0.94), vec3(1.00, 0.94, 0.38), vec3(1.00, 0.48, 0.16), vec3(0.78, 0.69, 1.00));
out vec2 vQ;
flat out vec3 vCol;
flat out vec3 vLit;
flat out float vEmis;
flat out float vSeed;
void main(){
  vec3 rc = aC + uOff;
  float ph = aB.w;
  vec2 s = vec2(sin(uTime * 1.1 + ph), sin(uTime * 0.83 + ph * 1.7)) * 0.05 * uGust.w + uGust.xy * 0.25;
  float hgt = clamp((aC.y - aB.y) / 8.0, 0.0, 1.0);
  rc.xz += s * hgt * hgt * 3.0;
  int kind = int(aL.y + 0.5);
  vec3 z3 = zw(rc.z);
  float r = aL.x * (1.0 + 0.04 * uBeat.x);
  vec3 rel = rc + (uCamR * aQ.x + uCamU * aQ.y) * r * 1.15;
  vec3 c;
  vec3 litBoost = vec3(0.0);
  float emis = 0.0;
  if (kind == 4){
    float ema = P(16, z3).a;
    if (ema < 0.05){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vQ = vec2(0.0); vCol = vec3(0.0); vLit = vec3(0.0); vEmis = 0.0; vSeed = 0.0; return; }
    c = vec3(1.0, 0.55, 0.12) * 1.6 * ema;
    litBoost = vec3(0.45, 0.45, 0.25) * ema;
    emis = 0.9 * ema;
  } else {
    bool isFruit = kind >= 17;
    int fp = isFruit ? kind - 17 : 0;
    int ck = isFruit && (fp == 7 || fp == 11) ? 2 : (kind >= 5 ? 0 : kind);
    float bloom = kind >= 5 && !isFruit ? P(27, z3).x : 0.0;
    if (kind >= 11 && kind < 17 && bloom < 0.35){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vQ = vec2(0.0); vCol = vec3(0.0); vLit = vec3(0.0); vEmis = 0.0; vSeed = 0.0; return; }
    vec4 amt = P(4 + ck * 2, z3);
    if (kind >= 11 && kind < 17) amt.a = 1.0;
    else if (kind >= 5 && !isFruit) amt.a = max(amt.a, bloom);
    if (amt.a < 0.2){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vQ = vec2(0.0); vCol = vec3(0.0); vLit = vec3(0.0); vEmis = 0.0; vSeed = 0.0; return; }
    vec3 dk = amt.rgb, lt = P(5 + ck * 2, z3).rgb;
    if (kind >= 5 && !isFruit){
      int pal = kind >= 11 ? kind - 11 : kind - 5;
      float fm = kind >= 11 ? 1.0 : smoothstep(0.3, 0.8, bloom);
      dk = mix(dk, FTD_V[pal], fm); lt = mix(lt, FTL_V[pal], fm);
    }
    vec3 gc = aG.xyz + uOff;
    vec3 cn = aG.w > 0.0 ? normalize(rc - gc + vec3(0.0, 0.25 * aG.w, 0.0)) : vec3(0.0, 0.65, 0.0);
    float rf = aG.w > 0.0 ? clamp(length(rc - gc) / aG.w, 0.0, 1.0) : 0.7;
    float ao = 0.58 + 0.42 * smoothstep(0.2, 0.95, rf);
    float d = floor(max(dot(cn, uSunDir), 0.0) * 5.0 + 0.5) / 5.0;
    vec3 alb = mix(dk, lt, clamp(0.25 + 0.35 * aL.z + 0.35 * cn.y, 0.0, 1.0));
    float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
    alb = mix(alb, vec3(0.9, 0.93, 1.0), smoothstep(0.25, 0.6, cn.y) * snow);
    alb *= 1.0 - 0.25 * uWx.x;
    vec3 amb = mix(uAmbGnd, uAmbSky, cn.y * 0.5 + 0.5);
    c = alb * (amb * ao * 0.85 + uSunCol * d * 0.65 * ao);
    litBoost = alb * (amb * 0.25 + uSunCol * (0.35 * d + 0.15));
    if (kind == 3){
      float glow = P(11, z3).a;
      float e = glow * (0.65 + 0.7 * uBeat.x);
      c = mix(c, lt, glow * 0.65) + lt * e * 0.45;
      emis = e;
    }
  }
  float ff = fogF(rc);
  vec3 fc = fogC(rc);
  vCol = mix(c, fc, ff);
  vLit = litBoost * (1.0 - ff);
  vEmis = emis;
  vSeed = aL.z;
  vQ = aQ * 1.15;
  gl_Position = uVP * vec4(rel, 1.0);
}
#else
out vec3 vRel;
out vec2 vQ;
flat out vec4 vL;
flat out vec3 vCtr;
flat out vec4 vG;
flat out float vLodT;
flat out vec4 vPalAmt;
flat out vec4 vPalLt;
flat out vec4 vPalMeta;
flat out vec4 vToCBack;
void main(){
  float lodT = smoothstep(uLod.y, uLod.z, length(aB.xz + uOff.xz));
  vLodT = lodT;
#if MEADOW_BLOB_FAR
  if (lodT <= 0.0) {
#else
  if (lodT >= 1.0) {
#endif
    vRel = vec3(0.0);
    vQ = vec2(0.0);
    vL = aL;
    vCtr = vec3(0.0);
    vG = vec4(0.0);
    vPalAmt = vec4(0.0);
    vPalLt = vec4(0.0);
    vPalMeta = vec4(0.0);
    vToCBack = vec4(0.0, 0.0, 1.0, 0.0);
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    return;
  }
  vec3 rc = aC + uOff;
  float ph = aB.w;
  vec2 s = vec2(sin(uTime * 1.1 + ph), sin(uTime * 0.83 + ph * 1.7)) * 0.05 * uGust.w + uGust.xy * gustAt(rc.xz) * 0.35;
  float hgt = clamp((aC.y - aB.y) / 8.0, 0.0, 1.0);
  rc.xz += s * hgt * hgt * 3.0;
  vec3 gc = aG.xyz + uOff;
  float hg = clamp((aG.y - aB.y) / 8.0, 0.0, 1.0);
  gc.xz += s * hg * hg * 3.0;
  vG = vec4(gc, aG.w);

  gT = (uTrans.y >= 0.5 && uSide != 0.0) ? (uSide > 0.0 ? 1.0 : 0.0) : 0.0;
  int kind = int(aL.y + 0.5);
  vec3 z3 = zw(rc.z);
  if (kind == 4) {
    float ema = P(16, z3).a;
    vPalAmt = vec4(0.0, 0.0, 0.0, ema);
    vPalLt = vec4(0.0);
    vPalMeta = vec4(0.0);
    if (ema < 0.05) {
      vRel = vec3(0.0);
      vQ = vec2(0.0);
      vL = aL;
      vCtr = rc;
      vToCBack = vec4(0.0, 0.0, 1.0, 0.0);
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      return;
    }
  } else {
    bool isFruit = kind >= 17;
    int fp = isFruit ? kind - 17 : 0;
    int ck = isFruit && (fp == 7 || fp == 11) ? 2 : (kind >= 5 ? 0 : kind);
    float bloom = kind >= 5 && !isFruit ? P(27, z3).x : 0.0;
    if (kind >= 11 && kind < 17 && bloom < 0.35) {
      vRel = vec3(0.0);
      vQ = vec2(0.0);
      vL = aL;
      vCtr = rc;
      vPalAmt = vec4(0.0);
      vPalLt = vec4(0.0);
      vPalMeta = vec4(0.0);
      vToCBack = vec4(0.0, 0.0, 1.0, 0.0);
      gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
      return;
    }
    vec4 amt = P(4 + ck * 2, z3);
    if (kind >= 11 && kind < 17) {
      amt.a = 1.0;
    } else if (kind >= 5 && !isFruit) {
      amt.a = max(amt.a, bloom);
    }
    vec3 lt = P(5 + ck * 2, z3).rgb;
    float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
    float fruitK = isFruit ? P(27, z3).w : 0.0;
    float glow = kind == 3 ? P(11, z3).a : 0.0;
    vPalAmt = amt;
    vPalLt = vec4(lt, snow);
    vPalMeta = vec4(bloom, fruitK, glow, 0.0);
  }

  float r = aL.x * (1.0 + 0.04 * uBeat.x);
  vec3 toC = normalize(-rc);
  float backLit = 0.35 * pow(max(dot(-toC, uSunDir), 0.0), 3.0);
  vToCBack = vec4(toC, backLit);
#if MEADOW_BLOB_FAR
  vec3 rel = rc + (uCamR * aQ.x + uCamU * aQ.y) * r * 1.25;
  vRel = rel; vQ = aQ * 1.25; vL = aL; vCtr = rc;
#else
  vec3 rel = rc + (uCamR * aQ.x + uCamU * aQ.y) * r * 1.32;
  vRel = rel; vQ = aQ * 1.32; vL = aL; vCtr = rc;
#endif
  gl_Position = uVP * vec4(rel, 1.0);
}
#endif
