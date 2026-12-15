#ifndef MEADOW_BLOB_FAR
#define MEADOW_BLOB_FAR 0
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#if MEADOW_BLOB_FAR && MEADOW_T0
in vec2 vQ;
flat in vec3 vCol;
flat in vec3 vLit;
flat in float vEmis;
flat in float vSeed;
out vec4 oCol;
void main(){
  float q2 = dot(vQ, vQ);
  float rim = 0.90 + 0.08 * vQ.y + 0.08 * sin(vQ.x * 5.0 + vSeed * 40.0);
  if (q2 > rim * rim) discard;
  float dz = sqrt(max(0.0, 1.0 - min(q2, 1.0)));
  oCol = outc(vCol + vLit * dz, vEmis);
}
#else
const vec3 FTD[6] = vec3[6](vec3(0.85, 0.55, 0.70), vec3(0.88, 0.76, 0.78), vec3(0.42, 0.29, 0.72), vec3(0.78, 0.60, 0.05), vec3(0.72, 0.13, 0.05), vec3(0.47, 0.35, 0.78));
const vec3 FTL[6] = vec3[6](vec3(1.00, 0.94, 0.97), vec3(1.00, 1.00, 0.98), vec3(0.71, 0.60, 0.94), vec3(1.00, 0.94, 0.38), vec3(1.00, 0.48, 0.16), vec3(0.78, 0.69, 1.00));
#if !MEADOW_BLOB_FAR
const vec3 FRD[12] = vec3[12](vec3(0.55, 0.06, 0.05), vec3(0.80, 0.35, 0.02), vec3(0.55, 0.60, 0.12), vec3(0.35, 0.02, 0.05), vec3(0.80, 0.30, 0.03), vec3(0.22, 0.08, 0.30), vec3(0.55, 0.03, 0.06), vec3(0.20, 0.28, 0.45), vec3(0.60, 0.08, 0.02), vec3(0.70, 0.50, 0.12), vec3(0.35, 0.28, 0.65), vec3(0.60, 0.02, 0.04));
const vec3 FRL[12] = vec3[12](vec3(0.95, 0.25, 0.15), vec3(1.00, 0.66, 0.15), vec3(0.90, 0.88, 0.40), vec3(0.80, 0.08, 0.12), vec3(1.00, 0.58, 0.12), vec3(0.55, 0.32, 0.65), vec3(0.95, 0.18, 0.20), vec3(0.55, 0.65, 0.85), vec3(1.00, 0.55, 0.15), vec3(1.00, 0.88, 0.45), vec3(0.85, 0.80, 1.00), vec3(1.00, 0.15, 0.12));
const float FRK[12] = float[12](0.10, 0.14, 0.09, 0.20, 0.16, 0.14, 0.24, 0.22, 0.16, 0.12, 0.20, 0.22);
const float FRG[12] = float[12](0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.9, 0.3, 0.8, 0.0);
#endif
in vec3 vRel;
in vec2 vQ;
flat in vec4 vL;
flat in vec3 vCtr;
flat in vec4 vG;
flat in float vLodT;
flat in vec4 vPalAmt;
flat in vec4 vPalLt;
flat in vec4 vPalMeta;
uniform vec3 uLod;
out vec4 oCol;
uniform float uHide;
bool chunkHidden(){
  if (uHide == 0.0) return false;
  ivec2 p = ivec2(gl_FragCoord.xy);
  int x = p.x & 3, y = p.y & 3;
  float b = (float(((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1)) + 0.5) / 16.0;
  return uHide > 0.0 ? b < uHide : 1.0 - b < -uHide;
}
float bay4(ivec2 p){
  int x = p.x & 3, y = p.y & 3;
  int b = ((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1);
  return (float(b) + 0.5) / 16.0;
}
#if !MEADOW_BLOB_FAR
vec2 h22(vec2 p){
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}
#endif
void main(){
  float bt = bay4(ivec2(gl_FragCoord.xy));
#if MEADOW_BLOB_FAR
  if (bt >= vLodT) discard;
#else
  if (bt < vLodT) discard;
#endif
  if (chunkHidden() || sideHidden(vRel.xz + uCamMod, vRel.y + uCamY)) discard;
  float r = vL.x;
  int kind = int(vL.y + 0.5);
  float dist = length(vRel);
  float pxm = dist * uPxAng;
  if (kind == 4){
    float ema = vPalAmt.a;
    if (ema < 0.05) discard;
    float ft = max(0.07, pxm) / r;
    vec2 q = floor(vQ / ft) * ft;
    float y = (q.y + 1.0) / 2.3;
    float fl = sn(vec2(q.x * 2.0 + vL.z * 30.0, q.y * 1.5 - uTime * 3.5));
    float wd = 0.8 * (1.0 - y) * sqrt(max(y, 0.0) * 3.0 + 0.05) * (0.6 + 0.8 * fl) * (0.85 + 0.45 * uBeat.x);
    float x = q.x + sin(q.y * 3.0 + uTime * 5.0 + vL.z * 20.0) * 0.12 * y;
    if (y < 0.0 || y > 1.0 || abs(x) > wd) discard;
    float heat = (1.0 - abs(x) / max(wd, 1e-3)) * (1.0 - y * 0.6);
    vec3 fc = heat > 0.62 ? vec3(1.0, 0.9, 0.5) : heat > 0.3 ? vec3(1.0, 0.5, 0.1) : vec3(0.8, 0.16, 0.04);
#if !MEADOW_BLOB_FAR
    gl_FragDepth = gl_FragCoord.z;
#endif
    oCol = outc(fogit(fc * 1.7 * ema, vRel), 0.9 * ema);
    return;
  }
  float grain = 1.0;
#if MEADOW_BLOB_FAR
  float q2 = dot(vQ, vQ);
  if (q2 > 1.25 * 1.25) discard;
  float lr = sqrt(q2);
  vec2 lc = vQ;
  float clump = sn(lc * r * 1.6 + vL.z * 41.0);
  float ang = atan(lc.y, lc.x);
  float rim = 0.9 + 0.1 * sin(ang * 3.0 + vL.z * 40.0) + 0.07 * sin(ang * 7.0 + vL.z * 17.0) + 0.06 * lc.y + (clump - 0.5) * 0.12;
  float ls = max(0.24, pxm * 2.2) / r;
  vec2 gc = floor(vQ / ls);
  float hv = h2(gc + vec2(floor(vL.z * 97.0), floor(vL.z * 13.0)));
  bool leaf = lr < rim - 0.18 * hv * smoothstep(0.45, 1.0, lr);
  bool gap = !leaf;
  if (!leaf && lr > rim - 0.24) discard;
#else
  float lg = log2(max(1.0, pxm * 2.2 / 0.16));
  float oct = floor(lg) + step(bay4(ivec2(gl_FragCoord.xy) + ivec2(1, 2)), fract(lg));
  float ls = 0.16 * exp2(oct) / r;
  float maxR = 1.22 + 1.28 * ls;
  if (dot(vQ, vQ) > maxR * maxR) discard;
  vec2 sdo = vec2(floor(vL.z * 97.0) + oct * 57.0, floor(vL.z * 13.0) - oct * 31.0);
  vec2 g = vQ / ls, gi = floor(g);
  float md = 9.0, hv = 0.0, hf2 = 0.0;
  vec2 lc = vec2(0.0), ddm = vec2(0.0);
  for (int j = -1; j <= 1; j++) for (int i = -1; i <= 1; i++){
    vec2 c = gi + vec2(float(i), float(j));
    vec2 hh = h22(c + sdo);
    vec2 pt = c + 0.5 + (hh - 0.5) * 0.8;
    vec2 dd = g - pt;
    float q = dot(dd, dd);
    if (q < md){ md = q; lc = pt * ls; hv = fract(hh.x * 7.13 + hh.y * 3.71); hf2 = fract(hh.x * 3.31 + hh.y * 5.17); ddm = dd; }
  }
  float clump = sn(lc * r * 1.6 + vL.z * 41.0);
  float ang = atan(lc.y, lc.x);
  float rim = 0.9 + 0.1 * sin(ang * 3.0 + vL.z * 40.0) + 0.07 * sin(ang * 7.0 + vL.z * 17.0) + 0.06 * lc.y + (clump - 0.5) * 0.12;
  float lr = length(lc);
  bool leaf = lr < rim - 0.22 * hv * smoothstep(0.45, 1.0, lr);
  bool gap = !leaf;
  if (!leaf && length(vQ) > rim - 0.28) discard;
#endif
  float dz = sqrt(max(0.0, 1.0 - min(lr * lr, 1.0)));
  float best = gap ? 0.55 * dz - 0.08 : 0.72 * dz + 0.1 * hv;
  float ta = hv * 40.0;
  vec3 bn = vec3(lc * 0.9 + vec2(cos(ta), sin(ta)) * 0.38, dz + 0.25);
  bn = normalize(bn);
  bool isFruit = kind >= 17;
  float bloom = vPalMeta.x;
  vec4 amt = vPalAmt;
  if (kind >= 11 && kind < 17 && bloom < 0.35) discard;
#if MEADOW_BLOB_FAR
  bool fruit = false;
#else
  int fp = isFruit ? kind - 17 : 0;
  bool fruit = isFruit && leaf && hf2 < FRK[fp] * vPalMeta.y && md < 0.38 * 0.38;
#endif
  vec3 toC = normalize(-vCtr);
  float nz = clamp(bn.z, 0.0, 1.0);
  vec3 sp = vCtr + (uCamR * lc.x + uCamU * lc.y) * r + toC * best * r;
  bool crown = vG.w > 0.0;
  float rf = crown ? clamp(length(sp - vG.xyz) / vG.w, 0.0, 1.0) : 1.0;
  float keep = mix(0.5, hv, grain * 0.7) * 0.6 + clump * 0.4;
  bool thin = keep > amt.a + 0.02 * grain;
  if (thin && !fruit && (amt.a < 0.35 || (crown ? rf > 0.78 && nz < 0.6 : nz < 0.55))) discard;
  vec3 dk = amt.rgb, lt = vPalLt.rgb;
  if (kind >= 5 && !isFruit){
    int pal = kind >= 11 ? kind - 11 : kind - 5;
    float fm = kind >= 11 ? 1.0 : step(1.0 - bloom * 0.92, mix(0.5, hv, grain) * 0.35 + clump * 0.65);
    dk = mix(dk, FTD[pal], fm); lt = mix(lt, FTL[pal], fm);
  }
  vec3 nl = normalize(uCamR * bn.x + uCamU * bn.y + toC * (nz + 0.15));
  vec3 n = nl;
  float ao = 0.6 + 0.4 * clamp(best / 0.85, 0.0, 1.0);
  if (crown){
    vec3 cn = normalize(sp - vG.xyz + vec3(0.0, 0.15 * vG.w, 0.0));
    n = normalize(mix(nl, cn, 0.72));
    ao = (0.55 + 0.45 * smoothstep(0.25, 0.95, rf)) * (0.88 + 0.12 * clamp(best / 0.85, 0.0, 1.0));
  }
  float d = max(dot(n, uSunDir), 0.0);
  float qn = crown ? 6.0 : 4.0;
  d = floor(d * qn + mix(0.5, hv, grain * 0.8)) / qn;
  float tone = mix(0.5, hv, grain) * 0.5 + clump * 0.5;
  vec3 alb = mix(dk, lt, clamp(0.12 + 0.55 * tone + 0.35 * n.y, 0.0, 1.0));
  if (thin) alb *= 0.78;
  if (gap){ alb = mix(dk, lt, 0.15 + 0.2 * clump) * 0.74; d *= 0.3; }
  if (kind == 1){
    alb = mix(alb, vec3(1.0, 0.95, 0.97), 0.18 * smoothstep(0.55, 0.95, tone) * smoothstep(0.2, 0.8, n.y));
  }
  float snow = vPalLt.a;
  float sm = smoothstep(0.25, 0.6, n.y + (hv - 0.5) * 0.3) * snow;
  alb = mix(alb, vec3(0.9, 0.93, 1.0), sm);
  alb *= 1.0 - 0.25 * uWx.x;
  vec3 amb = mix(uAmbGnd, uAmbSky, n.y * 0.5 + 0.5);
  vec3 c = alb * (amb * ao + uSunCol * d * mix(0.75, 1.0, ao));
  c += alb * uSunCol * 0.35 * pow(max(dot(-toC, uSunDir), 0.0), 3.0) * (1.0 - nz);
  c += lt * uBeat.y * 0.08 * smoothstep(0.5, 0.9, tone);
  float emis = 0.0;
  if (kind == 3){
    float glow = vPalMeta.z;
    float e = glow * (0.45 + 0.55 * nz + 0.9 * uBeat.x + 0.6 * uBeat.z) * (0.7 + 0.3 * sin(uTime * 2.0 + vL.z * 30.0));
    c = mix(c, lt * (0.6 + nz), glow * 0.7) + lt * e * 0.5;
    emis = e;
  }
#if !MEADOW_BLOB_FAR
  if (fruit){
    vec2 fq = ddm / 0.38;
    vec3 fn = vec3(fq, sqrt(max(0.0, 1.0 - dot(fq, fq))));
    vec3 wn = normalize(uCamR * fn.x + uCamU * fn.y + toC * fn.z);
    float fd = floor(max(dot(wn, uSunDir), 0.0) * 3.0 + 0.5) / 3.0;
    vec3 fa = mix(FRD[fp], FRL[fp], clamp(0.25 + 0.75 * fd, 0.0, 1.0));
    c = fa * (mix(uAmbGnd, uAmbSky, wn.y * 0.5 + 0.5) * 0.9 + uSunCol * fd * 0.9);
    float shine = step(0.8, dot(fn, normalize(vec3(-0.35, 0.45, 0.82)))) * step(oct, 0.5) * step(0.3, fd);
    c += uSunCol * 0.35 * shine;
    float fg = FRG[fp];
    c += FRL[fp] * fg * (0.45 + 0.45 * fn.z + 0.5 * uBeat.x);
    emis = max(emis, fg * (0.5 + 0.4 * fn.z + 0.6 * uBeat.x));
  }
  vec4 cp = uVP * vec4(vRel + toC * best * r, 1.0);
  gl_FragDepth = clamp(cp.z / cp.w * 0.5 + 0.5, 0.0, 1.0);
#endif
  c = fogit(c, vRel);
  glowEdge(c, emis);
  oCol = outc(c, emis);
}
#endif
