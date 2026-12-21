#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
#ifndef MEADOW_TREE_FADE
#define MEADOW_TREE_FADE 0
#endif
#ifndef MEADOW_TREE_WOOD
#define MEADOW_TREE_WOOD 0
#endif
#ifndef MEADOW_TREE_PROP
#define MEADOW_TREE_PROP 0
#endif
in vec3 vRel;
in vec3 vN;
in vec2 vK;
in vec3 vLoc;
in vec4 vB;
out vec4 oCol;
#if MEADOW_TREE_FADE
uniform float uHide;
bool chunkHidden(){
  if (uHide == 0.0) return false;
  ivec2 p = ivec2(gl_FragCoord.xy);
  int x = p.x & 3, y = p.y & 3;
  float b = (float(((x ^ y) & 1) * 8 + (y & 1) * 4 + ((x ^ y) & 2) + ((y >> 1) & 1)) + 0.5) / 16.0;
  return uHide > 0.0 ? b < uHide : 1.0 - b < -uHide;
}
#endif
#if !MEADOW_T0 && !MEADOW_TREE_WOOD
float mcirc(vec2 p, float R, float lw, float rot){
  float r = length(p);
  float v = 1.0 - smoothstep(lw * 0.5, lw, abs(r - R));
  v = max(v, 1.0 - smoothstep(lw * 0.5, lw, abs(r - R * 0.8)));
  float a = atan(p.y, p.x) + rot;
  v = max(v, step(0.6, fract(a * 24.0 / TAU)) * step(R * 0.8, r) * step(r, R) * 0.7);
  for (int k = 0; k < 6; k++){
    float an = rot + float(k) * TAU / 6.0;
    vec2 nn = vec2(cos(an), sin(an));
    float dl = abs(dot(p, nn) - R * 0.4);
    float along = abs(dot(p, vec2(-nn.y, nn.x)));
    v = max(v, (1.0 - smoothstep(lw * 0.5, lw, dl)) * step(along, R * 0.693));
  }
  return v;
}
#endif
void main(){
#if MEADOW_T0
  vec3 z3 = zw(vRel.z);
  vec3 n = normalize(vN);
  int kind = int(vK.x + 0.5);
  vec4 bk = P(12, z3), bd = P(13, z3);
  float ch = bk.a;
  vec3 alb = mix(bd.rgb, bk.rgb, 0.65);
  float emis = 0.0;
  vec4 em = P(16, z3);
  if (kind == 1){
    alb = mix(vec3(0.84, 0.83, 0.78), alb, ch);
  } else if (kind == 2){
    alb = mix(P(8, z3).rgb, P(9, z3).rgb, 0.5 + 0.25 * n.y);
    alb = mix(alb, bd.rgb * 0.6, ch * 0.8);
  } else if (kind == 3){
    alb = mix(alb, vec3(0.06, 0.05, 0.05), 0.6);
  } else if (kind == 4){
    alb = mix(alb, vec3(0.08, 0.06, 0.16), 0.7);
  } else if (kind == 5){
    alb = mix(P(22, z3).rgb, P(23, z3).rgb, clamp(0.5 + 0.25 * n.y, 0.0, 1.0));
  } else if (kind == 6){
    alb = vec3(0.68, 0.64, 0.8);
  } else if (kind == 7){
    alb = mix(P(4, z3).rgb, P(5, z3).rgb, clamp(0.45 + 0.3 * n.y, 0.0, 1.0));
  } else if (kind == 8){
    alb = mix(P(10, z3).rgb, P(11, z3).rgb, clamp(0.45 + 0.3 * n.y, 0.0, 1.0));
    emis = 0.35 + 0.5 * uBeat.x;
  } else if (kind == 9){
    alb = mix(vec3(0.05, 0.14, 0.04), vec3(0.17, 0.3, 0.08), clamp(0.55 + 0.2 * n.y, 0.0, 1.0));
  } else if (kind == 10){
    float sk = fract(vB.w * 0.37);
    vec3 top = sk < 0.4 ? vec3(0.78, 0.12, 0.08) : sk < 0.75 ? vec3(0.52, 0.32, 0.18) : vec3(0.74, 0.6, 0.42);
    alb = top * (0.8 + 0.25 * n.y);
  } else if (kind == 11){
    alb = vec3(0.84, 0.81, 0.72);
  } else if (kind == 12){
    alb = mix(vec3(0.82, 0.78, 0.66), P(23, z3).rgb, 0.3);
  }
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float sm = smoothstep(0.35, 0.75, n.y) * snow;
  alb = mix(alb, vec3(0.88, 0.92, 1.0), sm);
  alb *= 1.0 - 0.3 * uWx.x * (1.0 - sm);
  float d = floor(max(dot(n, uSunDir), 0.0) * 4.0 + 0.5) / 4.0;
  vec3 amb = mix(uAmbGnd, uAmbSky, n.y * 0.5 + 0.5);
  vec3 c = alb * (amb + uSunCol * d * 0.95);
  if (emis > 0.0) c += alb * emis * 0.8;
  if (em.a > 0.02 && kind != 2 && kind < 5){
    float e = em.a * smoothstep(0.55, 1.0, vK.y) * (0.6 + 1.2 * uBeat.x);
    c += em.rgb * e; emis = max(emis, e);
  }
  c = fogit(c, vRel);
  oCol = outc(c, emis);
#else
#if MEADOW_TREE_FADE
  if (chunkHidden() || sideHidden(vRel.xz + uCamMod, vRel.y + uCamY)) discard;
#endif
  vec3 z3 = zw(vRel.z);
  vec3 n = normalize(vN);
  int kind = int(vK.x + 0.5);
  vec4 bk = P(12, z3), bd = P(13, z3);
  float ch = bk.a;
#if !MEADOW_TREE_WOOD
  vec2 w = vRel.xz + uCamMod;
#endif
  float dist = length(vRel);
  float pxm = dist * uPxAng;
  float grain = clamp(1.6 - pxm * 8.0, 0.0, 1.0);
  float ang = 0.0;
  float r = 0.5;
  if (grain > 0.0){
    ang = atan(n.z, n.x);
    r = mix(0.5, h2(vec2(vLoc.y * 9.0, ang * 3.0 + vLoc.x * 7.0)), grain);
  }
  vec3 alb = mix(bd.rgb, bk.rgb, 0.4 + 0.5 * r);
  float emis = 0.0;
  vec4 em = P(16, z3);
#if !MEADOW_TREE_PROP
  if (kind == 1){
    float mark = grain > 0.0 ? step(0.82, h2(vec2(vLoc.y * 7.0, ang * 2.0))) : 0.0;
    vec3 b = mix(vec3(0.86, 0.85, 0.8), vec3(0.12, 0.1, 0.1), mark * grain);
    alb = mix(b, alb, ch);
  } else if (kind == 2){
    vec4 nd = P(8, z3), nl2 = P(9, z3);
    alb = mix(nd.rgb, nl2.rgb, 0.25 + 0.5 * r + 0.25 * n.y);
    alb = mix(alb, bd.rgb * 0.6, ch * 0.8);
  } else if (kind == 3){
    alb = mix(alb, vec3(0.06, 0.05, 0.05), 0.6);
  } else if (kind == 4){
    alb = mix(alb, vec3(0.08, 0.06, 0.16), 0.7);
  }
#endif
#if !MEADOW_TREE_WOOD
  vec3 kc = vec3(0.0);
  float ke = 0.0;
  float wy = vRel.y + uCamY;
  if (kind == 5){
    vec4 r0 = P(22, z3), r1 = P(23, z3);
    float bandv = fract(wy * 1.4 + sn(w * 0.3) * 0.9);
    float strata = r1.a * (step(0.5, bandv) * 0.24 - 0.1);
    alb = mix(r0.rgb, r1.rgb, clamp(0.28 + 0.45 * r + 0.25 * n.y + strata, 0.0, 1.0));
    float moss = clamp(P(0, z3).a * 0.8, 0.0, 0.6) * (1.0 - bareAt(w, P(3, z3).a)) * smoothstep(0.5, 0.85, n.y + (r - 0.5) * 0.35);
    alb = mix(alb, P(0, z3).rgb * 1.1, moss);
    float lw = max(0.035, pxm * 0.8);
    if (r0.a > 0.02){
      float rot = uTime * 0.15 + vB.w;
      float v = 0.0;
      if (n.y > 0.6) v = mcirc(vLoc.xz, 0.62, lw, rot);
      else {
        float a = atan(vLoc.z, vLoc.x) / TAU * 18.0;
        float gv = floor(vLoc.y / 0.2);
        if (mod(gv, 4.0) == 1.0){
          vec2 sub = floor(fract(vec2(a, vLoc.y / 0.2)) * 3.0);
          v = step(0.5, h2(vec2(floor(a) * 3.0 + sub.x, gv * 3.0 + sub.y) + vB.w)) * step(0.3, h2(vec2(floor(a), gv) + 7.0)) * grain;
        }
      }
      float e = r0.a * v * (0.55 + 0.35 * sin(uTime * 1.3 + vB.w) + 1.1 * uBeat.x + 0.6 * uBeat.z);
      kc += em.rgb * e; ke = max(ke, e);
    }
    if (em.a > 0.02){
      vec2 cc = cells(vec2(vLoc.x + vLoc.z, vLoc.y) * 1.3 + vB.w);
      float line = (1.0 - smoothstep(0.0, lw * 1.3, cc.y - cc.x)) * min(1.0, 0.05 / lw);
      float e = em.a * line * (0.5 + 0.3 * sin(uTime + vLoc.y * 3.0) + 0.9 * uBeat.x);
      kc += em.rgb * e; ke = max(ke, e);
    }
  } else if (kind == 6){
    alb = vec3(0.7, 0.66, 0.82) * (0.8 + 0.3 * r);
    float band = step(0.9, fract(vLoc.y * 1.3 - uTime * 0.35));
    float e = band * (0.6 + uBeat.x);
    kc += P(11, z3).rgb * e; ke = max(ke, e * 0.8);
  } else if (kind == 7){
    alb = mix(P(4, z3).rgb, P(5, z3).rgb, clamp(0.25 + 0.4 * r + 0.3 * n.y, 0.0, 1.0));
    vec2 sp = vLoc.xz / 0.45;
    vec2 fc = fract(sp) - 0.5 - (vec2(h2(floor(sp)), h2(floor(sp) + 5.0)) - 0.5) * 0.4;
    float spot = step(length(fc), 0.2) * step(0.45, h2(floor(sp) + 9.0)) * step(0.0, n.y);
    float gill = step(n.y, -0.05) * (0.45 + 0.55 * step(0.6, h2(floor(w * 9.0 + vLoc.y * 9.0))) * grain);
    alb = mix(alb, P(11, z3).rgb, spot);
    float e = spot * (0.7 + 0.8 * uBeat.x) + gill * (0.5 + 0.7 * uBeat.x + 0.4 * uBeat.z);
    kc += mix(P(11, z3).rgb, em.rgb, gill) * e; ke = max(ke, e * 0.8);
  } else if (kind == 8){
    float fa = floor(atan(n.z, n.x) / TAU * 6.0 + 0.5);
    float fh = h2(vec2(fa, floor(vB.w * 7.0)));
    alb = mix(P(10, z3).rgb, P(11, z3).rgb, clamp(0.2 + 0.5 * fh + 0.3 * n.y, 0.0, 1.0));
    alb = mix(alb, P(5, z3).rgb, step(0.72, fh) * 0.6);
    float band = smoothstep(0.85, 1.0, sin(vLoc.y * 2.2 - uTime * 2.0 + fh * 6.0) * 0.5 + 0.5);
    float e = 0.25 + 0.7 * band + 0.9 * uBeat.x;
    kc += alb * e * 0.8; ke = max(ke, e * 0.7);
  } else if (kind == 9){
    alb = mix(vec3(0.05, 0.14, 0.04), vec3(0.17, 0.3, 0.08), clamp(0.3 + 0.5 * r + 0.2 * n.y, 0.0, 1.0));
    alb = mix(alb, vec3(0.8, 0.75, 0.5), step(0.9, h2(vec2(vLoc.y * 14.0, atan(n.z, n.x) * 9.0))) * grain);
  } else if (kind == 10){
    float sk = fract(vB.w * 0.37);
    vec3 top = sk < 0.4 ? vec3(0.78, 0.12, 0.08) : sk < 0.75 ? vec3(0.52, 0.32, 0.18) : vec3(0.74, 0.6, 0.42);
    alb = top * (0.85 + 0.25 * r) * (0.8 + 0.25 * n.y);
    vec2 sp = vLoc.xz / 0.07;
    vec2 fc = fract(sp) - 0.5;
    float fleck = step(length(fc), 0.22) * step(0.5, h2(floor(sp) + 3.0)) * step(0.2, n.y) * step(sk, 0.4) * grain;
    alb = mix(alb, vec3(0.95, 0.93, 0.86), fleck);
    alb = mix(alb, vec3(0.86, 0.8, 0.68), step(n.y, -0.05));
  } else if (kind == 11){
    alb = vec3(0.88, 0.85, 0.76) * (0.85 + 0.2 * r);
  } else if (kind == 12){
    alb = mix(vec3(0.86, 0.82, 0.7), P(23, z3).rgb, 0.3) * (0.82 + 0.22 * r);
    alb *= 1.0 - 0.25 * step(0.86, h2(vec2(vLoc.y * 11.0, atan(n.z, n.x) * 4.0))) * grain;
  } else if (kind == 13){
    float moss = clamp(P(0, z3).a, 0.0, 0.8) * smoothstep(0.45, 0.85, n.y + (r - 0.5) * 0.4) * (1.0 - bareAt(w, P(3, z3).a));
    alb = mix(alb, P(0, z3).rgb * 1.05, moss);
    if (n.y > 0.975){
      float ring = step(0.7, fract(length(vLoc.xz) * 14.0 + r * 0.3)) * grain;
      alb = mix(vec3(0.72, 0.58, 0.4), vec3(0.5, 0.38, 0.24), ring) * (0.9 + 0.15 * r);
    }
  }
#endif
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float sm = smoothstep(0.35, 0.75, n.y) * snow;
#if !MEADOW_TREE_PROP
  if (kind == 2) sm = smoothstep(0.1, 0.5, n.y + (r - 0.5) * 0.4) * snow;
#endif
  alb = mix(alb, vec3(0.88, 0.92, 1.0), sm);
  alb *= 1.0 - 0.3 * uWx.x * (1.0 - sm);
  float d = max(dot(n, uSunDir), 0.0);
  d = floor(d * 4.0 + 0.5) / 4.0;
  vec3 amb = mix(uAmbGnd, uAmbSky, n.y * 0.5 + 0.5);
  vec3 c = alb * (amb + uSunCol * d * 0.95);
#if !MEADOW_TREE_WOOD
  c += kc; emis = max(emis, ke);
#endif
#if !MEADOW_TREE_PROP
  if (em.a > 0.02 && kind != 2 && kind < 5){
    float tipE = smoothstep(0.55, 1.0, vK.y) * (0.6 + 0.4 * sin(uTime * 3.0 + vLoc.y * 4.0));
    float e = em.a * tipE * (0.6 + 1.2 * uBeat.x + 0.8 * uBeat.z) * step(0.4, r + 0.3 * tipE);
    c += em.rgb * e; emis = max(emis, e);
  }
  if (kind == 4 && grain > 0.0){
    float v = smoothstep(0.92, 1.0, sin(vLoc.y * 5.0 + ang * 2.0 - uTime * 1.5) * 0.5 + 0.5);
    float e = v * (0.5 + uBeat.x) * grain;
    c += em.rgb * e; emis = max(emis, e);
  }
#endif
  c = fogit(c, vRel);
  glowEdge(c, emis);
  oCol = outc(c, emis);
#endif
}
