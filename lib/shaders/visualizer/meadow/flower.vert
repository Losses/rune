#ifndef MEADOW_FLOWER_NEAR
#define MEADOW_FLOWER_NEAR 0
#endif
#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#ifndef MEADOW_FLOWER_BAKE
#define MEADOW_FLOWER_BAKE 0
#endif
#ifndef MEADOW_FLOWER_DRAW
#define MEADOW_FLOWER_DRAW 0
#endif

#if MEADOW_FLOWER_BAKE
layout(location = 1) in float aBl;
layout(location = 2) in vec2 aCell;
uniform int uGMask;
uniform float uGCell;
uniform float uGR;
uniform float uGPer;
uniform float uGId;
out vec4 tf0;
out vec4 tf1;
out vec4 tf2;
out vec4 tf3;
out vec4 tf4;
out vec4 tf5;
out vec4 tf6;
void hideBake(){
  tf0 = vec4(0.0, 0.0, 0.0, -1.0);
  tf1 = vec4(0.0);
  tf2 = vec4(0.0);
  tf3 = vec4(0.0);
  tf4 = vec4(0.0);
  tf5 = vec4(0.0);
  tf6 = vec4(0.0);
  gl_Position = vec4(0.0, 0.0, 0.0, 1.0);
}
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGPer){ hideBake(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 29u + uint(bi)) * 8u + 0x51ed27u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < (dist > 14.0 ? 0.2 * dist : -2.0)){ hideBake(); return; }
  float swd = 7.5 + 2.0 * hb.y;
  if (uGId > 0.5){
    if (dist > swd){ hideBake(); return; }
  } else {
    if (dist <= swd){ hideBake(); return; }
  }
  transAt(w);
  vec3 z3 = zw(rx.y);
  vec2 ff = flowerField(w, z3);
  float wv = waveIn(dist);
  float dens = clamp(ff.x + wv * 0.6, 0.0, 1.0) * (1.0 - smoothstep(uGR * 0.7, uGR, dist));
  float need = h.z * uGPer, have = dens * 10.0 * uGCell * uGCell;
  if (need >= have){ hideBake(); return; }
  float grow = clamp((have - need) / 1.4, 0.0, 1.0);
  grow = grow * grow * (3.0 - 2.0 * grow);
  int fm = int(ff.y + 0.5), fmode = fm >> 3;
  int kk = (fmode == 0 ? h.w < 0.97 : (fmode == 1 ? h.w < 0.75 : true)) ? (fm & 7) : int(hb.x * 7.99);
  int sp = flSpecies(z3, hb.y, kk);
  if (sp == 1 && hb.x > 0.62) sp = 24;
  float gy = groundH(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  if (pool > 0.3 || waterL(w) > gy - 0.03 || bare > 0.5 || (snow > 0.6 && sp != 20 && sp != 38 && sp != 65 && sp != 66)){ hideBake(); return; }
  int pat = int(flA(sp).w + 0.5);
  float bw = flB(sp).w;
  vec3 C = flC(sp).xyz;
  vec4 p0 = P(0, z3);
  vec4 p1 = P(1, z3);
  float stemH = (p0.a * 0.8 * (1.0 - 0.7 * snow) + C.y * 0.6) * (0.8 + 0.4 * h.y);
  if (sp == 12) stemH = C.y * (0.85 + 0.3 * h.y);
  float hs = C.x * (0.85 + 0.3 * hb.z);
  float eVal = C.z * (0.45 + 0.4 * uBeat.x + 0.3 * sin(uTime * 2.0 + hb.y * 20.0)) + wv * 0.2;
  stemH *= mix(0.12, 1.0, grow);
  float open = smoothstep(0.35, 1.0, grow);
  float brush = 1.0 - smoothstep(0.4, 2.2, dist);
  vec2 L = grassLean(w, rx, dist) * 0.95;
  float ang = hb.z * TAU;
  {
    vec2 own = vec2(cos(ang), sin(ang));
    float t1 = uTime * (0.7 + 0.6 * hb.x) + hb.y * 30.0;
    float sw = sin(t1) * 0.09 + sin(uTime * (1.9 + 0.8 * hb.y) + hb.x * 20.0) * 0.035;
    L += own * 0.1 + vec2(-own.y, own.x) * sw * (0.6 + 0.4 * uGust.w) + vec2(0.844, 0.537) * sin(t1 * 0.5 + 1.0) * 0.05;
  }
  L += (rx / max(dist, 0.05)) * brush * 0.45;
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.0);
  vec2 toC = -rx / max(dist, 0.01);
  float sh = mix(1.0, shadowAt(w), 0.85);
  tf0 = vec4(rx.x, gy - uCamY, rx.y, stemH);
  tf1 = vec4(dir, phi, ll);
  tf2 = vec4(hs, open, grow, dist);
  tf3 = vec4(float(sp), hb);
  tf4 = vec4(p0.rgb, sh);
  tf5 = vec4(p1.rgb, eVal);
  tf6 = vec4(float(pat), bw, toC);
  gl_Position = vec4(0.0, 0.0, 0.0, 1.0);
}
#elif MEADOW_FLOWER_DRAW
layout(location = 0) in vec3 aV;
layout(location = 1) in vec4 aTf0;
layout(location = 2) in vec4 aTf1;
layout(location = 3) in vec4 aTf2;
layout(location = 4) in vec4 aTf3;
layout(location = 5) in vec4 aTf4;
layout(location = 6) in vec4 aTf5;
layout(location = 7) in vec4 aTf6;
out vec2 vUV;
out float vPart;
out vec3 vLight;
out vec3 vRel;
out vec3 vStem;
out float vE;
out vec3 vLd;
flat out int vSp;
flat out vec4 vBall;
flat out vec3 vToC;
void hideF(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vUV = vec2(0.0); vPart = 0.0; vLight = vec3(0.0); vRel = vec3(0.0); vStem = vec3(0.0); vE = 0.0; vLd = vec3(0.0); vSp = 0; vBall = vec4(0.0); vToC = vec3(0.0); }
void main(){
  if (aTf0.w < 0.0){ hideF(); return; }
  vec3 base = aTf0.xyz;
  float stemH = aTf0.w;
  vec2 dir = aTf1.xy;
  float phi = aTf1.z;
  float ll = aTf1.w;
  float hs = aTf2.x;
  float open = aTf2.y;
  float grow = aTf2.z;
  float dist = aTf2.w;
  int sp = int(aTf3.x + 0.5);
  vec3 hb = aTf3.yzw;
  float sh = aTf4.w;
  vE = aTf5.w;
  int pat = int(aTf6.x + 0.5);
  float bw = aTf6.y;
  vec2 toC = aTf6.zw;
  vUV = aV.xy;
  vSp = sp;
  float ang = hb.z * TAU;
  vec3 side = normalize(vec3(-toC.y, 0.0, toC.x) + vec3(1e-4, 0.0, 0.0));
  vec3 rel;
  vec3 n = normalize(vec3(toC.x * 0.6, 0.8, toC.y * 0.6));
  vLd = vec3(dot(uSunDir, side), uSunDir.y, dot(uSunDir, vec3(toC.x, 0.0, toC.y)));
#if MEADOW_FLOWER_NEAR
  bool petals = (pat == 0 || pat == 1 || pat == 3 || pat == 7);
#else
  bool petals = false;
#endif
  float back = 1.0;
  bool backF = false;
  vBall = vec4(0.0);
  vToC = vec3(toC, hb.z * 37.0);
  bool sunF = pat == 1 && bw > 13.0;
#if MEADOW_FLOWER_NEAR
  if (aV.z > 2.5){
    int pi = int(aV.z - 3.0 + 0.5);
    int np = pat == 3 ? 6 : clamp(int(bw + 0.5), 4, 8);
    if (!petals || pi >= np){ hideF(); return; }
    vec2 top = arc(phi, 1.0) * stemH;
    vec3 hc = base + vec3(dir.x * top.x, top.y, dir.y * top.x);
    vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
    vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
    float vt = 0.55 * smoothstep(9.5, 18.0, dist);
    float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
    vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                   : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
    vec3 e1 = normalize(cross(nd, abs(nd.z) > 0.9 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0)));
    vec3 e2 = cross(nd, e1);
    backF = dot(nd, -hc) < 0.0;
    float th = float(pi) * TAU / float(np) + hb.z * TAU;
    vec3 rr = cos(th) * e1 + sin(th) * e2;
    vec3 tt = cross(nd, rr);
    float cup = pat == 0 ? 0.55 : pat == 1 ? 0.15 : pat == 7 ? 0.35 : 1.2;
    if (pat == 3 && (pi & 1) == 1) cup = 1.32;
    cup = mix(1.45, cup, open);
    vec3 pd = normalize(rr * cos(cup) + nd * sin(cup));
    float pLen = hs * (pat == 3 ? 1.15 : 1.0);
    float W = max(pLen * (pat == 0 ? 0.62 : pat == 1 ? 0.2 : pat == 7 ? 0.34 : 0.6), dist * uPxAng * 0.7);
    vec3 b0 = hc - nd * (pat == 3 ? pLen * 0.35 : 0.0);
    rel = b0 + pd * aV.y * pLen * max(open, 0.3) + tt * aV.x * W;
    vec3 pn = normalize(cross(pd, tt));
    if (dot(pn, nd) < 0.0) pn = -pn;
    if (pat == 3) pn = normalize(pn + rr * 0.6);
    bool front = dot(pn, -hc) > 0.0;
    n = front ? pn : -pn;
    back = front ? 1.0 : 0.74;
  } else if (aV.z < 0.5){
#else
  if (aV.z < 0.5){
#endif
    vec2 a = arc(phi, aV.y) * stemH;
    float W = max(clamp(hs * (sunF ? 0.16 : 0.1), 0.0025, 0.022), dist * uPxAng * 0.5);
    rel = base + side * aV.x * W + vec3(dir.x * a.x, a.y, dir.y * a.x);
  } else if (aV.z > 1.5){
    int li = int((aV.z - 2.0) * 10.0 + 0.5);
    int nl = 2;
    bool basal = false;
    float hl0 = 0.22, hstep = 0.22, el = 0.7, lenK = 0.24, widK = 0.28, droop = 0.15, shape = 0.0;
    if (pat == 6 || pat == 8){
      nl = 4; basal = true; el = 0.2; lenK = 0.55; widK = 0.22; droop = 0.08; shape = 4.0;
    } else if (pat == 2){
      basal = true; el = 1.05; lenK = 0.6; widK = 0.07; droop = 0.4; shape = 2.0;
    } else if (pat == 3){
      basal = true; el = 1.15; lenK = 0.5; widK = 0.22; droop = 0.22; shape = 3.0;
    } else if (pat == 4){
      basal = true; el = 1.25; lenK = 0.75; widK = 0.28; droop = 0.12; shape = 3.0;
    } else if (sunF){
      nl = 4; hl0 = 0.16; hstep = 0.17; el = 0.35; lenK = 0.26; widK = 0.75; droop = 0.35; shape = 1.0;
    } else if (pat == 5){
      nl = 3; hl0 = 0.12; hstep = 0.16; el = 0.75; lenK = 0.2; widK = 0.16; droop = 0.1;
    }
    if (sp == 27){
      nl = 3; basal = true; el = 0.3; lenK = 0.3; widK = 0.75; droop = 0.05; shape = 1.0;
    } else if (sp == 34 || sp == 46 || sp == 43 || sp == 57 || sp == 68 || sp == 52){
      basal = false; nl = 3; hl0 = 0.14; hstep = 0.2; el = 0.6; lenK = 0.22; widK = sp == 43 ? 0.4 : 0.3; droop = 0.12; shape = sp == 46 || sp == 57 ? 4.0 : 0.0;
    } else if (sp == 28){
      basal = false; nl = 3; hl0 = 0.2; hstep = 0.2; el = 0.6; lenK = 0.22; widK = 0.07; droop = 0.1; shape = 2.0;
    } else if (sp == 36 || sp == 37 || sp == 31 || sp == 59 || sp == 67){
      basal = true; nl = 3; el = 1.15; lenK = sp == 36 || sp == 67 ? 1.1 : 0.7; widK = sp == 36 || sp == 59 ? 0.06 : 0.09; droop = 0.25; shape = 2.0;
    } else if (sp == 65 || sp == 66){
      basal = true; nl = 4; el = 0.35; lenK = sp == 65 ? 0.6 : 0.9; widK = 0.5; droop = 0.1; shape = 3.0;
    } else if (sp == 40 || sp == 60 || sp == 64){
      basal = false; nl = 4; hl0 = 0.14; hstep = 0.18; el = 0.6; lenK = 0.22; widK = 0.16; droop = 0.15; shape = 0.0;
    }
    if (li >= nl){ hideF(); return; }
    float hl = basal ? 0.0 : hl0 + float(li) * hstep;
    vec2 a = arc(phi, hl) * stemH;
    vec3 at = base + vec3(dir.x * a.x, a.y, dir.y * a.x);
    float la = ang + (basal ? float(li) * TAU / float(nl) + 0.5 * hb.x : float(li) * 2.4);
    vec3 hor = vec3(cos(la), 0.0, sin(la));
    float len = stemH * lenK * (0.85 + 0.3 * fract(hb.y * 11.0 + float(li) * 0.37))
              * mix(0.5, 1.0, grow) * (1.0 - smoothstep(16.0, 22.0, dist));
    if (len < 0.003){ hideF(); return; }
    float yy = aV.y;
    vec3 up = vec3(0.0, 1.0, 0.0);
    vec3 ax0 = hor * cos(el) + up * sin(el);
    vec3 p = at + ax0 * yy * len - up * droop * len * yy * yy + vec3(dir.x, 0.0, dir.y) * (ll * 0.3 * len * yy * yy);
    vec3 tang = normalize(ax0 - up * 2.0 * droop * yy);
    vec3 wd0 = vec3(-sin(la), 0.0, cos(la));
    vec3 wd = normalize(wd0 + cross(tang, wd0) * 0.35);
    float W = max(len * widK, dist * uPxAng * 0.7);
    rel = p + wd * aV.x * W;
    vec3 ln = normalize(cross(wd, tang));
    if (dot(ln, -p) < 0.0) ln = -ln;
    n = normalize(ln + up * 0.5);
    vLd = vec3(shape, 0.0, 0.0);
  } else {
    float hh = max(hs, dist * uPxAng * 1.8) * open;
    vec2 top = arc(phi, 1.0) * stemH;
    vec3 hc = base + vec3(dir.x * top.x, top.y, dir.y * top.x);
    bool crossP = !petals && (pat == 3 || pat == 4 || pat == 5);
    bool card2 = aV.z > 1.1;
    if (card2 && !crossP){ hideF(); return; }
    if (petals){
      if (pat == 3){ hideF(); return; }
      vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
      vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
      float vt = 0.55 * smoothstep(9.5, 18.0, dist);
      float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
      vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                     : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
      vec3 e1 = normalize(cross(nd, abs(nd.z) > 0.9 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0)));
      vec3 e2 = cross(nd, e1);
      backF = dot(nd, -hc) < 0.0;
      float hr = hs * (pat == 1 ? (bw > 13.0 ? 0.42 : 0.36) : pat == 0 ? 0.3 : 0.26);
      hr *= mix(0.2, 1.0, open);
      rel = hc + nd * hr * 0.12 + e1 * aV.x * hr + e2 * aV.y * hr;
      n = backF ? -nd : nd;
      vLd = vec3(dot(uSunDir, e1), dot(uSunDir, e2), dot(uSunDir, nd));
    } else if (pat == 0 || pat == 1 || pat == 7){
      vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
      vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
      float vt = 0.55 * smoothstep(9.5, 18.0, dist);
      float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
      vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                     : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
      backF = dot(nd, -hc) < 0.0;
      vec3 v = normalize(hc);
      vec3 t1 = normalize(cross(nd, v) + vec3(1e-4, 0.0, 0.0));
      vec3 t2 = cross(t1, nd);
      if (dot(t2, vec3(0.0, 1.0, 0.0)) < 0.0){ t2 = -t2; t1 = -t1; }
      rel = hc + t1 * aV.x * hh + t2 * aV.y * hh;
      n = backF ? -nd : nd;
      vLd = vec3(dot(uSunDir, t1), dot(uSunDir, t2), dot(uSunDir, nd));
    } else if (crossP){
      float ca = ang + (card2 ? 1.5708 : 0.0);
      vec3 pn = vec3(-sin(ca), 0.0, cos(ca));
      float fc = dot(pn, vec3(toC.x, 0.0, toC.y));
      if (abs(fc) < 0.26){ hideF(); return; }
      if (fc < 0.0) pn = -pn;
      vec3 t1 = vec3(-pn.z, 0.0, pn.x);
      rel = hc + t1 * aV.x * hh + vec3(0.0, aV.y * hh, 0.0);
      n = normalize(pn * 0.6 + vec3(0.0, 0.8, 0.0));
      vLd = vec3(dot(uSunDir, t1), uSunDir.y, dot(uSunDir, pn));
    } else {
      rel = hc + side * aV.x * hh + vec3(0.0, aV.y * hh, 0.0);
      vBall = vec4(hc, hh);
    }
  }
  vLight = lit(vec3(1.0), n, sh) * (1.0 - 0.25 * uWx.x) * back;
  vStem = lit(mix(aTf4.rgb, aTf5.rgb, aV.z > 1.5 && aV.z < 2.5 ? 0.8 : 0.35) * 0.85, n, sh);
  vPart = min(aV.z, 3.0);
  if (vPart > 0.5 && vPart < 1.5 && backF && (pat == 0 || pat == 1 || pat == 7)) vPart = 1.4;
  vRel = rel;
  gl_Position = uVP * vec4(rel, 1.0);
}
#else
layout(location = 0) in vec3 aV;
layout(location = 1) in float aBl;
layout(location = 2) in vec2 aCell;
uniform int uGMask;
uniform float uGCell;
uniform float uGR;
uniform float uGPer;
out vec2 vUV;
out vec3 vRel;
#if MEADOW_T0
flat out vec3 vCol;
flat out float vE;
flat out int vSp;
void hideF(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vUV = vec2(0.0); vRel = vec3(0.0); vCol = vec3(0.0); vE = -1.0; vSp = 0; }
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGPer){ hideF(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 29u + uint(bi)) * 8u + 0x51ed27u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < -1.5){ hideF(); return; }
  vec3 z3 = zw(rx.y);
  vec2 ff = flowerField(w, z3);
  float dens = clamp(ff.x, 0.0, 1.0) * (1.0 - smoothstep(uGR * 0.7, uGR, dist));
  float need = h.z * uGPer, have = dens * 10.0 * uGCell * uGCell;
  if (need >= have){ hideF(); return; }
  float grow = clamp((have - need) / 1.4, 0.0, 1.0);
  grow = grow * grow * (3.0 - 2.0 * grow);
  int fm = int(ff.y + 0.5), fmode = fm >> 3;
  int kk = (fmode == 0 ? h.w < 0.97 : (fmode == 1 ? h.w < 0.75 : true)) ? (fm & 7) : int(hb.x * 7.99);
  int sp = flSpecies(z3, hb.y, kk);
  if (sp == 1 && hb.x > 0.62) sp = 24;
  float gy = groundHFast(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  if (pool > 0.3 || waterLFast(w) > gy - 0.03 || bare > 0.5 || (snow > 0.6 && sp != 20 && sp != 38 && sp != 65 && sp != 66)){ hideF(); return; }
  vec3 C = flC(sp).xyz;
  vec4 p0 = P(0, z3);
  float stemH = (p0.a * 0.8 * (1.0 - 0.7 * snow) + C.y * 0.6) * (0.8 + 0.4 * h.y);
  if (sp == 12) stemH = C.y * (0.85 + 0.3 * h.y);
  float hs = C.x * (0.85 + 0.3 * hb.z);
  stemH *= mix(0.12, 1.0, grow);
  vec2 toC = -rx / max(dist, 0.01);
  vec3 side = vec3(-toC.y, 0.0, toC.x);
  vec3 base = vec3(rx.x, gy - uCamY, rx.y);
  float sw = sin(uTime * 1.4 + hb.y * 25.0) * 0.12 * stemH;
  vec3 n = vec3(toC.x * 0.5, 0.866, toC.y * 0.5);
  vec3 rel;
  if (aV.z < 0.5){
    float W = max(clamp(hs * 0.1, 0.003, 0.022), dist * uPxAng * 0.55);
    rel = base + side * (aV.x * W + sw * aV.y * aV.y) + vec3(0.0, aV.y * stemH, 0.0);
    vCol = lit(mix(p0.rgb, P(1, z3).rgb, 0.35) * 0.85, n, 1.0);
    vE = -1.0;
    vUV = vec2(0.0);
    vSp = 0;
  } else {
    float open = smoothstep(0.35, 1.0, grow);
    float hh = max(hs, dist * uPxAng * 1.8) * open;
    vec3 hc = base + side * sw + vec3(0.0, stemH, 0.0);
    rel = hc + side * (aV.x * hh) + vec3(0.0, aV.y * hh, 0.0);
    vCol = lit(vec3(1.0), n, 1.0) * (1.0 - 0.25 * uWx.x);
    vE = C.z * (0.45 + 0.4 * uBeat.x);
    vUV = aV.xy;
    vSp = sp;
  }
  vRel = rel;
  gl_Position = uVP * vec4(rel, 1.0);
}
#else
out float vPart;
out vec3 vLight;
out vec3 vStem;
out float vE;
out vec3 vLd;
flat out int vSp;
flat out vec4 vBall;
flat out vec3 vToC;
void hideF(){ gl_Position = vec4(2.0, 2.0, 2.0, 1.0); vUV = vec2(0.0); vPart = 0.0; vLight = vec3(0.0); vRel = vec3(0.0); vStem = vec3(0.0); vE = 0.0; vLd = vec3(0.0); vSp = 0; vBall = vec4(0.0); vToC = vec3(0.0); }
void main(){
  ivec2 k = ivec2(floor(aCell + 0.5));
  int bi = int(aBl + 0.5);
  if (float(bi) >= uGPer){ hideF(); return; }
  uint s = uint(k.x & uGMask) | (uint(k.y & uGMask) << 13u);
  uint sb = (s * 29u + uint(bi)) * 8u + 0x51ed27u;
  vec4 h = vec4(hf(sb + 1u), hf(sb + 2u), hf(sb + 3u), hf(sb + 4u));
  vec3 hb = vec3(hf(sb + 5u), hf(sb + 6u), hf(sb + 7u));
  vec2 w = (vec2(k) + h.xy) * uGCell;
  vec2 rx = w - uCamMod;
  float dist = length(rx);
  vec2 fw = normalize(uCamF.xz + vec2(1e-5, 0.0));
  if (dist > uGR || dot(rx, fw) < (dist > 14.0 ? 0.2 * dist : -2.0)){ hideF(); return; }
  float swd = 7.5 + 2.0 * hb.y;
#if MEADOW_FLOWER_NEAR
  if (dist > swd){ hideF(); return; }
#else
  if (dist <= swd){ hideF(); return; }
#endif
  transAt(w);
  vec3 z3 = zw(rx.y);
  vec2 ff = flowerField(w, z3);
  float wv = waveIn(dist);
  float dens = clamp(ff.x + wv * 0.6, 0.0, 1.0) * (1.0 - smoothstep(uGR * 0.7, uGR, dist));
  float need = h.z * uGPer, have = dens * 10.0 * uGCell * uGCell;
  if (need >= have){ hideF(); return; }
  float grow = clamp((have - need) / 1.4, 0.0, 1.0);
  grow = grow * grow * (3.0 - 2.0 * grow);
  int fm = int(ff.y + 0.5), fmode = fm >> 3;
  int kk = (fmode == 0 ? h.w < 0.97 : (fmode == 1 ? h.w < 0.75 : true)) ? (fm & 7) : int(hb.x * 7.99);
  int sp = flSpecies(z3, hb.y, kk);
  if (sp == 1 && hb.x > 0.62) sp = 24;
  float gy = groundH(w);
  float bare = bareAt(w, P(3, z3).a), pool = poolAt(gy) * P(24, z3).w;
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  if (pool > 0.3 || waterL(w) > gy - 0.03 || bare > 0.5 || (snow > 0.6 && sp != 20 && sp != 38 && sp != 65 && sp != 66)){ hideF(); return; }
  int pat = int(flA(sp).w + 0.5);
  float bw = flB(sp).w;
  vec3 C = flC(sp).xyz;
  float stemH = (P(0, z3).a * 0.8 * (1.0 - 0.7 * snow) + C.y * 0.6) * (0.8 + 0.4 * h.y);
  if (sp == 12) stemH = C.y * (0.85 + 0.3 * h.y);
  float hs = C.x * (0.85 + 0.3 * hb.z);
  vE = C.z * (0.45 + 0.4 * uBeat.x + 0.3 * sin(uTime * 2.0 + hb.y * 20.0)) + wv * 0.2;
  vUV = aV.xy;
  vSp = sp;
  stemH *= mix(0.12, 1.0, grow);
  float open = smoothstep(0.35, 1.0, grow);
  float brush = 1.0 - smoothstep(0.4, 2.2, dist);
  vec2 L = grassLean(w, rx, dist) * 0.95;
  float ang = hb.z * TAU;
  {
    vec2 own = vec2(cos(ang), sin(ang));
    float t1 = uTime * (0.7 + 0.6 * hb.x) + hb.y * 30.0;
    float sw = sin(t1) * 0.09 + sin(uTime * (1.9 + 0.8 * hb.y) + hb.x * 20.0) * 0.035;
    L += own * 0.1 + vec2(-own.y, own.x) * sw * (0.6 + 0.4 * uGust.w) + vec2(0.844, 0.537) * sin(t1 * 0.5 + 1.0) * 0.05;
  }
  L += (rx / max(dist, 0.05)) * brush * 0.45;
  float ll = length(L);
  vec2 dir = L / max(ll, 1e-4);
  float phi = min(ll * 1.6, 1.0);
  vec2 toC = -rx / max(dist, 0.01);
  vec3 side = normalize(vec3(-toC.y, 0.0, toC.x) + vec3(1e-4, 0.0, 0.0));
  vec3 base = vec3(rx.x, gy - uCamY, rx.y);
  vec3 rel;
  vec3 n = normalize(vec3(toC.x * 0.6, 0.8, toC.y * 0.6));
  vLd = vec3(dot(uSunDir, side), uSunDir.y, dot(uSunDir, vec3(toC.x, 0.0, toC.y)));
#if MEADOW_FLOWER_NEAR
  bool petals = (pat == 0 || pat == 1 || pat == 3 || pat == 7);
#else
  bool petals = false;
#endif
  float back = 1.0;
  bool backF = false;
  vBall = vec4(0.0);
  vToC = vec3(toC, hb.z * 37.0);
  bool sunF = pat == 1 && bw > 13.0;
#if MEADOW_FLOWER_NEAR
  if (aV.z > 2.5){
    int pi = int(aV.z - 3.0 + 0.5);
    int np = pat == 3 ? 6 : clamp(int(bw + 0.5), 4, 8);
    if (!petals || pi >= np){ hideF(); return; }
    vec2 top = arc(phi, 1.0) * stemH;
    vec3 hc = base + vec3(dir.x * top.x, top.y, dir.y * top.x);
    vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
    vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
    float vt = 0.55 * smoothstep(9.5, 18.0, dist);
    float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
    vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                   : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
    vec3 e1 = normalize(cross(nd, abs(nd.z) > 0.9 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0)));
    vec3 e2 = cross(nd, e1);
    backF = dot(nd, -hc) < 0.0;
    float th = float(pi) * TAU / float(np) + hb.z * TAU;
    vec3 rr = cos(th) * e1 + sin(th) * e2;
    vec3 tt = cross(nd, rr);
    float cup = pat == 0 ? 0.55 : pat == 1 ? 0.15 : pat == 7 ? 0.35 : 1.2;
    if (pat == 3 && (pi & 1) == 1) cup = 1.32;
    cup = mix(1.45, cup, open);
    vec3 pd = normalize(rr * cos(cup) + nd * sin(cup));
    float pLen = hs * (pat == 3 ? 1.15 : 1.0);
    float W = max(pLen * (pat == 0 ? 0.62 : pat == 1 ? 0.2 : pat == 7 ? 0.34 : 0.6), dist * uPxAng * 0.7);
    vec3 b0 = hc - nd * (pat == 3 ? pLen * 0.35 : 0.0);
    rel = b0 + pd * aV.y * pLen * max(open, 0.3) + tt * aV.x * W;
    vec3 pn = normalize(cross(pd, tt));
    if (dot(pn, nd) < 0.0) pn = -pn;
    if (pat == 3) pn = normalize(pn + rr * 0.6);
    bool front = dot(pn, -hc) > 0.0;
    n = front ? pn : -pn;
    back = front ? 1.0 : 0.74;
  } else if (aV.z < 0.5){
#else
  if (aV.z < 0.5){
#endif
    vec2 a = arc(phi, aV.y) * stemH;
    float W = max(clamp(hs * (sunF ? 0.16 : 0.1), 0.0025, 0.022), dist * uPxAng * 0.5);
    rel = base + side * aV.x * W + vec3(dir.x * a.x, a.y, dir.y * a.x);
  } else if (aV.z > 1.5){
    int li = int((aV.z - 2.0) * 10.0 + 0.5);
    int nl = 2;
    bool basal = false;
    float hl0 = 0.22, hstep = 0.22, el = 0.7, lenK = 0.24, widK = 0.28, droop = 0.15, shape = 0.0;
    if (pat == 6 || pat == 8){
      nl = 4; basal = true; el = 0.2; lenK = 0.55; widK = 0.22; droop = 0.08; shape = 4.0;
    } else if (pat == 2){
      basal = true; el = 1.05; lenK = 0.6; widK = 0.07; droop = 0.4; shape = 2.0;
    } else if (pat == 3){
      basal = true; el = 1.15; lenK = 0.5; widK = 0.22; droop = 0.22; shape = 3.0;
    } else if (pat == 4){
      basal = true; el = 1.25; lenK = 0.75; widK = 0.28; droop = 0.12; shape = 3.0;
    } else if (sunF){
      nl = 4; hl0 = 0.16; hstep = 0.17; el = 0.35; lenK = 0.26; widK = 0.75; droop = 0.35; shape = 1.0;
    } else if (pat == 5){
      nl = 3; hl0 = 0.12; hstep = 0.16; el = 0.75; lenK = 0.2; widK = 0.16; droop = 0.1;
    }
    if (sp == 27){
      nl = 3; basal = true; el = 0.3; lenK = 0.3; widK = 0.75; droop = 0.05; shape = 1.0;
    } else if (sp == 34 || sp == 46 || sp == 43 || sp == 57 || sp == 68 || sp == 52){
      basal = false; nl = 3; hl0 = 0.14; hstep = 0.2; el = 0.6; lenK = 0.22; widK = sp == 43 ? 0.4 : 0.3; droop = 0.12; shape = sp == 46 || sp == 57 ? 4.0 : 0.0;
    } else if (sp == 28){
      basal = false; nl = 3; hl0 = 0.2; hstep = 0.2; el = 0.6; lenK = 0.22; widK = 0.07; droop = 0.1; shape = 2.0;
    } else if (sp == 36 || sp == 37 || sp == 31 || sp == 59 || sp == 67){
      basal = true; nl = 3; el = 1.15; lenK = sp == 36 || sp == 67 ? 1.1 : 0.7; widK = sp == 36 || sp == 59 ? 0.06 : 0.09; droop = 0.25; shape = 2.0;
    } else if (sp == 65 || sp == 66){
      basal = true; nl = 4; el = 0.35; lenK = sp == 65 ? 0.6 : 0.9; widK = 0.5; droop = 0.1; shape = 3.0;
    } else if (sp == 40 || sp == 60 || sp == 64){
      basal = false; nl = 4; hl0 = 0.14; hstep = 0.18; el = 0.6; lenK = 0.22; widK = 0.16; droop = 0.15; shape = 0.0;
    }
    if (li >= nl){ hideF(); return; }
    float hl = basal ? 0.0 : hl0 + float(li) * hstep;
    vec2 a = arc(phi, hl) * stemH;
    vec3 at = base + vec3(dir.x * a.x, a.y, dir.y * a.x);
    float la = ang + (basal ? float(li) * TAU / float(nl) + 0.5 * hb.x : float(li) * 2.4);
    vec3 hor = vec3(cos(la), 0.0, sin(la));
    float len = stemH * lenK * (0.85 + 0.3 * fract(hb.y * 11.0 + float(li) * 0.37))
              * mix(0.5, 1.0, grow) * (1.0 - smoothstep(16.0, 22.0, dist));
    if (len < 0.003){ hideF(); return; }
    float yy = aV.y;
    vec3 up = vec3(0.0, 1.0, 0.0);
    vec3 ax0 = hor * cos(el) + up * sin(el);
    vec3 p = at + ax0 * yy * len - up * droop * len * yy * yy + vec3(dir.x, 0.0, dir.y) * (ll * 0.3 * len * yy * yy);
    vec3 tang = normalize(ax0 - up * 2.0 * droop * yy);
    vec3 wd0 = vec3(-sin(la), 0.0, cos(la));
    vec3 wd = normalize(wd0 + cross(tang, wd0) * 0.35);
    float W = max(len * widK, dist * uPxAng * 0.7);
    rel = p + wd * aV.x * W;
    vec3 ln = normalize(cross(wd, tang));
    if (dot(ln, -p) < 0.0) ln = -ln;
    n = normalize(ln + up * 0.5);
    vLd = vec3(shape, 0.0, 0.0);
  } else {
    float hh = max(hs, dist * uPxAng * 1.8) * open;
    vec2 top = arc(phi, 1.0) * stemH;
    vec3 hc = base + vec3(dir.x * top.x, top.y, dir.y * top.x);
    bool crossP = !petals && (pat == 3 || pat == 4 || pat == 5);
    bool card2 = aV.z > 1.1;
    if (card2 && !crossP){ hideF(); return; }
    if (petals){
      if (pat == 3){ hideF(); return; }
      vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
      vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
      float vt = 0.55 * smoothstep(9.5, 18.0, dist);
      float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
      vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                     : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
      vec3 e1 = normalize(cross(nd, abs(nd.z) > 0.9 ? vec3(1.0, 0.0, 0.0) : vec3(0.0, 0.0, 1.0)));
      vec3 e2 = cross(nd, e1);
      backF = dot(nd, -hc) < 0.0;
      float hr = hs * (pat == 1 ? (bw > 13.0 ? 0.42 : 0.36) : pat == 0 ? 0.3 : 0.26);
      hr *= mix(0.2, 1.0, open);
      rel = hc + nd * hr * 0.12 + e1 * aV.x * hr + e2 * aV.y * hr;
      n = backF ? -nd : nd;
      vLd = vec3(dot(uSunDir, e1), dot(uSunDir, e2), dot(uSunDir, nd));
    } else if (pat == 0 || pat == 1 || pat == 7){
      vec3 sh2 = normalize(vec3(uSunDir.x, 0.0, uSunDir.z) + vec3(1e-4, 0.0, 0.0));
      vec3 own3 = vec3(cos(ang), 0.0, sin(ang));
      float vt = 0.55 * smoothstep(9.5, 18.0, dist);
      float tilt = 0.15 + 0.5 * fract(hb.y * 7.31);
      vec3 nd = sunF ? normalize(sh2 * 0.6 + vec3(0.0, 0.5, 0.0) + own3 * 0.45 - normalize(hc) * vt * 0.5)
                     : normalize(vec3(0.0, 1.0, 0.0) + sh2 * 0.12 + own3 * tilt + vec3(dir.x, 0.0, dir.y) * phi * 0.6 - normalize(hc) * vt);
      backF = dot(nd, -hc) < 0.0;
      vec3 v = normalize(hc);
      vec3 t1 = normalize(cross(nd, v) + vec3(1e-4, 0.0, 0.0));
      vec3 t2 = cross(t1, nd);
      if (dot(t2, vec3(0.0, 1.0, 0.0)) < 0.0){ t2 = -t2; t1 = -t1; }
      rel = hc + t1 * aV.x * hh + t2 * aV.y * hh;
      n = backF ? -nd : nd;
      vLd = vec3(dot(uSunDir, t1), dot(uSunDir, t2), dot(uSunDir, nd));
    } else if (crossP){
      float ca = ang + (card2 ? 1.5708 : 0.0);
      vec3 pn = vec3(-sin(ca), 0.0, cos(ca));
      float fc = dot(pn, vec3(toC.x, 0.0, toC.y));
      if (abs(fc) < 0.26){ hideF(); return; }
      if (fc < 0.0) pn = -pn;
      vec3 t1 = vec3(-pn.z, 0.0, pn.x);
      rel = hc + t1 * aV.x * hh + vec3(0.0, aV.y * hh, 0.0);
      n = normalize(pn * 0.6 + vec3(0.0, 0.8, 0.0));
      vLd = vec3(dot(uSunDir, t1), uSunDir.y, dot(uSunDir, pn));
    } else {
      rel = hc + side * aV.x * hh + vec3(0.0, aV.y * hh, 0.0);
      vBall = vec4(hc, hh);
    }
  }
  float sh = mix(1.0, shadowAt(w), 0.85);
  vLight = lit(vec3(1.0), n, sh) * (1.0 - 0.25 * uWx.x) * back;
  vec3 z3f = zw(rx.y);
  vStem = lit(mix(P(0, z3f).rgb, P(1, z3f).rgb, aV.z > 1.5 && aV.z < 2.5 ? 0.8 : 0.35) * 0.85, n, sh);
  vPart = min(aV.z, 3.0);
  if (vPart > 0.5 && vPart < 1.5 && backF && (pat == 0 || pat == 1 || pat == 7)) vPart = 1.4;
  vRel = rel;
  gl_Position = uVP * vec4(rel, 1.0);
}
#endif
#endif
