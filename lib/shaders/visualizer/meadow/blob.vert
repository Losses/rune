#ifndef MEADOW_BLOB_FAR
#define MEADOW_BLOB_FAR 0
#endif
layout(location = 0) in vec3 aC;
layout(location = 1) in vec2 aQ;
layout(location = 2) in vec4 aL;
layout(location = 3) in vec4 aB;
layout(location = 4) in vec4 aG;
uniform vec3 uOff;
uniform vec3 uLod;
out vec3 vRel;
out vec2 vQ;
flat out vec4 vL;
flat out vec3 vCtr;
flat out vec4 vG;
flat out float vLodT;
flat out vec4 vPalAmt;
flat out vec4 vPalLt;
flat out vec4 vPalMeta;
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
  vec3 rel = rc + (uCamR * aQ.x + uCamU * aQ.y) * r * 1.32;
  vRel = rel; vQ = aQ * 1.32; vL = aL; vCtr = rc;
  gl_Position = uVP * vec4(rel, 1.0);
}
