#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
in vec2 vUV;
uniform vec3 uZen;
uniform vec3 uHor;
uniform vec2 uTanFov;
uniform vec3 uSunPos;
uniform vec3 uMoonPos;
uniform vec4 uSky2;
uniform vec4 uRealm;
uniform vec4 uMet[12];
uniform vec3 uMetS[12];
uniform vec3 uMetE[12];
uniform vec4 uBolt;
uniform vec3 uCloudCol;
uniform vec4 uBow;
uniform vec4 uSkyWx;
uniform vec4 uSkyWx2;
out vec4 oCol;
#if MEADOW_T0
void main(){
  vec2 ndc = vUV * 2.0 - 1.0;
  vec3 d = normalize(uCamF + uCamR * ndc.x * uTanFov.x + uCamU * ndc.y * uTanFov.y);
  float el = d.y;
  float e = 0.0;
  vec3 c = mix(uHor, uZen, pow(max(clamp(el, 0.0, 1.0), 1e-6), 0.55));
  if (el < 0.0) c = mix(uHor, uHor * 0.55, clamp(-el * 4.0, 0.0, 1.0));
  float sd = dot(d, uSunPos);
  float sdp = max(sd, 0.0);
  float sdp2 = sdp * sdp;
  float sdp4 = sdp2 * sdp2;
  float sdp16 = sdp4 * sdp4 * sdp4 * sdp4;
  c += uSunCol * (sdp16 * sdp4 * 0.5 + sdp4 * 0.15) * uSky2.x;
  float cloud = uSky2.w;
  if (uSky2.z > 0.01 && el > 0.0){
    vec3 q = floor(d * 170.0);
    float hs = hf(uint(int(q.x) + 4096) * 73856093u ^ uint(int(q.y) + 4096) * 19349663u ^ uint(int(q.z) + 4096) * 83492791u);
    if (hs > 0.9965){
      float sv = uSky2.z * (1.0 - cloud) * smoothstep(0.0, 0.15, el);
      c += vec3(0.85, 0.9, 1.0) * sv;
    }
  }
  if (sd > 0.9992 && uSky2.x > 0.01){
    vec3 sc = uSunCol * 1.6 + vec3(0.3);
    c = mix(c, sc, uSky2.x * (1.0 - cloud * 0.85));
  }
  float md = dot(d, uMoonPos);
  if (md > 0.9990 && uSky2.y > 0.01){
    c = mix(c, vec3(0.9, 0.92, 0.85), uSky2.y * (1.0 - cloud * 0.8));
  }
  if (el > 0.0){
    vec2 uv = d.xz / (el + 0.16) * 0.55 + uSkyWx.xy;
    float nn = sn(uv * 5.0) * 0.65 + sn(uv * 11.0 + 13.0) * 0.35;
    float a = 0.68 - cloud * 0.42;
    float t = smoothstep(a, a + 0.28, nn);
    float hz = smoothstep(0.0, 0.14, el);
    vec3 cc = uCloudCol * mix(0.82, 1.08, smoothstep(0.2, 0.85, t));
    c = mix(c, cc, t * 0.88 * hz);
  }
  oCol = outc(c, e);
}
#else
float cfield(vec2 uv, float cloud, float lo){
  vec2 w = vec2(sn(uv * 3.0 + 31.0), sn(uv * 3.0 + 57.0)) - 0.5;
  uv += w * 0.06;
  float nn = (sn(uv * 5.0) * 0.62 + sn(uv * 11.0 + 13.0) * 0.38) * 0.85;
  nn += lo > 0.5 ? 0.075 : sn(uv * 26.0 + 7.0) * 0.15;
  float a = 1.0 - cloud * 0.72, b = 1.22 - cloud * 0.55;
  return (nn + cloud * 0.2 - a) / (b - a);
}
const float CUC = 256.0 / 360.0;
float cuHash(vec2 k, float s){ return h2(k + vec2(s * 41.0, s * 17.0)); }
float cumulus(vec3 rd, vec2 off, float cloud, out vec3 nOut, out float hy){
  float best = 1e9;
  nOut = vec3(0.0, -1.0, 0.0); hy = 1.0;
  vec2 prev = vec2(-999.0);
  float tp = 1.0 / rd.y;
  for (int s = 0; s < 5; s++){
    float y = 1.0 + 0.1 * float(s);
    vec2 k = floor((rd.xz * (y / rd.y) + off) / CUC);
    if (k == prev) continue;
    prev = k;
    vec2 kh = mod(k, 40.0);
    if (cuHash(kh, 1.0) > 0.2 + 0.55 * cloud) continue;
    float sz = (0.55 + 0.45 * cuHash(kh, 2.0)) * (0.75 + 0.5 * cloud);
    vec2 cc = (k + 0.5 + (vec2(cuHash(kh, 3.0), cuHash(kh, 4.0)) - 0.5) * 0.1) * CUC - off;
    float R0 = sz * CUC * 0.2;
    float a0 = cuHash(kh, 9.0) * 6.283;
    for (int j = 0; j < 9; j++){
      float fj = float(j);
      float jj = cuHash(kh, 20.0 + fj), jr = cuHash(kh, 30.0 + fj), jy = cuHash(kh, 40.0 + fj);
      vec2 o = vec2(0.0);
      float r = R0, yc = 1.0 + 0.05 * R0;
      if (j >= 1 && j < 6){
        float a = fj * 1.2566 + jj * 0.8 + a0;
        o = vec2(cos(a) * 1.3, sin(a)) * R0 * (0.55 + 0.25 * jr);
        r = R0 * (0.45 + 0.2 * jy); yc = 1.0 + r * (0.1 + 0.4 * jr);
      } else if (j >= 6){
        float a = jj * 6.283;
        o = vec2(cos(a), sin(a)) * R0 * 0.3 * jr;
        r = R0 * (0.4 + 0.15 * jy); yc = 1.0 + R0 * (0.55 + 0.3 * jr);
      }
      vec3 C = vec3(cc.x + o.x, yc, cc.y + o.y);
      float b = dot(rd, C);
      float disc = b * b - dot(C, C) + r * r;
      if (disc <= 0.0) continue;
      float sq = sqrt(disc);
      float t0 = b - sq, t1 = b + sq;
      float tin = max(t0, tp);
      if (tin < t1 && tin < best){
        best = tin;
        nOut = tp >= t0 ? vec3(0.0, -1.0, 0.0) : (rd * tin - C) / r;
        hy = rd.y * tin;
      }
    }
  }
  return best;
}
vec3 bowCol(float i){
  if (i < 0.5) return vec3(0.45, 0.2, 0.75);
  if (i < 1.5) return vec3(0.2, 0.25, 0.95);
  if (i < 2.5) return vec3(0.1, 0.7, 0.95);
  if (i < 3.5) return vec3(0.2, 0.85, 0.3);
  if (i < 4.5) return vec3(0.95, 0.9, 0.2);
  if (i < 5.5) return vec3(1.0, 0.55, 0.1);
  return vec3(0.95, 0.15, 0.1);
}
void main(){
  vec2 ndc = vUV * 2.0 - 1.0;
  vec3 d = normalize(uCamF + uCamR * ndc.x * uTanFov.x + uCamU * ndc.y * uTanFov.y);
  float el = d.y;
  float e = 0.0;
  vec3 c = mix(uHor, uZen, pow(max(clamp(el, 0.0, 1.0), 1e-6), 0.55));
  if (el < 0.0) c = mix(uHor, uHor * 0.55, clamp(-el * 4.0, 0.0, 1.0));
  float sd = dot(d, uSunPos);
  c += uSunCol * pow(max(sd, 0.0), 24.0) * 0.5 * uSky2.x;
  c += uSunCol * pow(max(sd, 0.0), 4.0) * 0.15 * uSky2.x;
  float cloud = uSky2.w;
  if (uSky2.z > 0.01 && el > 0.0){
    vec3 q = floor(d * 170.0);
    float hs = hf(uint(int(q.x) + 4096) * 73856093u ^ uint(int(q.y) + 4096) * 19349663u ^ uint(int(q.z) + 4096) * 83492791u);
    if (hs > 0.9965){
      float tw = 0.6 + 0.4 * sin(uTime * 3.0 + hs * 900.0) + uBeat.y * 0.8;
      float sv = uSky2.z * tw * (1.0 - cloud) * smoothstep(0.0, 0.15, el);
      c += vec3(0.85, 0.9, 1.0) * sv; e = max(e, sv * 0.6);
    }
  }
  if (sd > 0.9992 && uSky2.x > 0.01){ vec3 sc = uSunCol * 1.6 + vec3(0.3); c = mix(c, sc, uSky2.x * (1.0 - cloud * 0.85)); e = max(e, uSky2.x * (1.0 - cloud)); }
  float md = dot(d, uMoonPos);
  if (md > 0.9990 && uSky2.y > 0.01){
    vec3 ax = normalize(cross(uMoonPos, vec3(0.0, 1.0, 0.0)));
    float lx = dot(d - uMoonPos, ax) / 0.045;
    float lit2 = step(-0.3, lx + 0.6);
    c = mix(c, vec3(0.9, 0.92, 0.85) * (0.35 + 0.65 * lit2), uSky2.y * (1.0 - cloud * 0.8));
    e = max(e, uSky2.y * 0.5 * lit2);
  }
  if (uRealm.x > 0.01){
    vec3 pd = normalize(vec3(0.55, 0.32, 0.77));
    float pc = dot(d, pd);
    vec3 px = normalize(cross(pd, vec3(0.0, 1.0, 0.0)));
    vec3 py = cross(px, pd);
    vec2 pq = vec2(dot(d, px), dot(d, py)) / 0.2;
    float pr = length(pq);
    vec3 pcol = vec3(0.0);
    float pa = 0.0;
    if (pc > 0.0 && pr < 1.0){
      float band = sin(pq.y * 14.0 + sin(pq.x * 3.0) * 1.5);
      pcol = mix(vec3(0.35, 0.15, 0.55), vec3(0.95, 0.55, 0.75), step(0.2, band) * 0.6 + pq.y * 0.2);
      pcol *= 0.45 + 0.75 * clamp(dot(normalize(vec3(pq, sqrt(max(0.0, 1.0 - pr * pr)))), normalize(vec3(-0.6, 0.5, 0.6))), 0.0, 1.0);
      pa = 1.0;
    }
    vec2 rq = vec2(pq.x, pq.y * 3.2 + pq.x * 0.6);
    float rr = length(rq);
    if (pc > 0.0 && rr > 1.25 && rr < 1.9 && (pq.y * 3.2 + pq.x * 0.6 < 0.0 || pr > 1.0)){
      pcol = vec3(0.75, 0.85, 1.0) * (0.5 + 0.5 * step(0.5, fract(rr * 6.0))); pa = 0.85;
    }
    c = mix(c, pcol, pa * uRealm.x * (1.0 - cloud * 0.6));
    e = max(e, pa * uRealm.x * 0.25);
  }
  if (el > 0.0){
    vec3 rd = normalize(vec3(d.x * 0.7, d.y + 0.12, d.z * 0.7));
    vec2 uv = rd.xz / rd.y + uSkyWx.xy;
    float toward = 0.3 + 0.7 * max(0.0, dot(normalize(d.xz + vec2(0.00001)), uSkyWx2.wz));
    float mv = uSky2.y * (1.0 - uSky2.x);
    vec3 ld = normalize(mix(uSunPos, uMoonPos, mv));
    float lvis = max(uSky2.x, mv * 0.5);
    float flash = uBeat.w * 1.6 * toward;
    float hz = smoothstep(0.0, 0.12, el);
    float ws = smoothstep(0.45, 0.85, cloud);
    if (ws > 0.0){
      float t = cfield(uv * 0.7, cloud, 1.0);
      if (t > 0.0){
        vec2 l2 = normalize(ld.xz + vec2(0.00001));
        float t0 = sqrt(clamp(t, 0.0, 1.5));
        float tL = sqrt(clamp(cfield(uv * 0.7 + l2 * 0.03, cloud, 1.0), 0.0, 1.5));
        float face = clamp(0.5 + (t0 - tL) * 3.0, 0.0, 1.0);
        float L = 0.45 + (face - 0.5) * 0.4 * (0.4 + 0.6 * lvis) - 0.12 * smoothstep(0.3, 1.2, t);
        L = floor(clamp(L, 0.0, 1.0) * 4.0 + 0.5) / 4.0;
        vec3 sc = uCloudCol * mix(0.7, 1.05, L);
        sc += vec3(0.55, 0.6, 0.85) * flash * (0.4 + 0.6 * sn(uv * 5.0 + uBolt.w * 50.0));
        c = mix(c, sc, (t < 0.06 ? 0.5 : 0.95) * ws * hz);
      }
    }
    vec3 cn; float chy;
    float ct = cumulus(rd, uSkyWx.xy, cloud, cn, chy);
    if (ct < 1e8){
      vec3 ls = normalize(vec3(ld.x * 0.7, ld.y, ld.z * 0.7));
      float diff = 0.5 + 0.5 * dot(cn, ls);
      float ao = smoothstep(1.0, 1.0 + 0.3 * CUC, chy);
      float L = 0.2 + 0.5 * diff * (0.4 + 0.6 * lvis) + 0.35 * ao;
      L = floor(clamp(L, 0.0, 1.0) * 4.0 + 0.5) / 4.0;
      vec3 cc = uCloudCol * mix(0.62, 1.12, L);
      cc += uSunCol * 0.18 * smoothstep(0.6, 0.95, diff) * uSky2.x * (1.0 - cloud);
      float sil = 1.0 - abs(dot(cn, rd));
      float rim = sil * sil * pow(max(dot(d, ld), 0.0), 6.0) * lvis * (1.0 - 0.5 * cloud);
      cc += uSunCol * floor(rim * 3.0 + 0.5) / 3.0 * 0.7;
      cc += vec3(0.55, 0.6, 0.85) * flash * (0.4 + 0.6 * sn(uv * 5.0 + uBolt.w * 50.0));
      c = mix(c, cc, 0.96 * hz);
      e = max(e, rim * 0.4);
    }
    if (uSkyWx2.y > 0.01){
      vec2 uv2 = d.xz / (el + 0.2) * 0.9 + uSkyWx.zw;
      float n2 = sn(uv2 * 7.0 + 71.0) * 0.7 + sn(uv2 * 21.0 + 5.0) * 0.3;
      float c2 = smoothstep(0.52, 0.74, n2) * uSkyWx2.y * smoothstep(0.0, 0.1, el);
      c2 = floor(c2 * 2.0 + 0.5) * 0.5;
      c = mix(c, uCloudCol * 0.62 + vec3(0.5, 0.55, 0.8) * uBeat.w * toward, c2 * 0.8);
    }
  }
  if (uSkyWx2.x > 0.01 && el > -0.06 && el < 0.4){
    vec2 hd = normalize(d.xz + vec2(0.00001));
    float patchv = smoothstep(0.38, 0.68, sn(hd * 3.5 + uSkyWx.xy * 2.0 + 50.0));
    float streak = sn(hd * 90.0 + vec2(el * 18.0, 0.0) + uSkyWx.xy * 6.0);
    float hang = smoothstep(0.38, 0.12, el) * smoothstep(-0.06, 0.01, el);
    float v = uSkyWx2.x * patchv * hang * (0.6 + 0.4 * streak);
    v = floor(v * 4.0 + 0.5) * 0.25;
    c = mix(c, uCloudCol * 0.82, v * 0.55);
  }
  if (uBow.x > 0.01 && el > -0.02){
    float ang = acos(clamp(dot(d, normalize(uBow.yzw)), -1.0, 1.0));
    float t1 = (ang - 0.69) / 0.05;
    float t2 = (0.93 - ang) / 0.06;
    vec3 bc = vec3(0.0); float bv = 0.0;
    if (t1 > 0.0 && t1 < 1.0){ bv = 1.0; bc = bowCol(floor(t1 * 7.0)); }
    else if (t2 > 0.0 && t2 < 1.0){ bv = 0.35; bc = bowCol(floor(t2 * 7.0)); }
    float fade = smoothstep(-0.02, 0.06, el) * (1.0 - smoothstep(0.55, 0.8, el)) * (0.8 + 0.2 * sn(d.xz * 8.0));
    float v = bv * fade * uBow.x * (0.75 + 0.25 * uBeat.x);
    c = mix(c, c * 0.6 + bc * 0.8, v * 0.7); e = max(e, v * 0.15);
  }
  if (uRealm.z > 0.01 && el > 0.0){
    float az = atan(d.x, d.z);
    vec3 acc = vec3(0.0);
    float aa = 0.0;
    for (int k = 0; k < 3; k++){
      float fk = float(k);
      float t = uTime * (0.05 + 0.015 * fk);
      float y0 = 0.15 + 0.08 * fk + 0.07 * sin(az * (2.0 + fk) + t * 3.0 + fk * 1.7) + 0.03 * sin(az * (5.0 + 2.0 * fk) - t * 4.0 + fk);
      float tall = 0.2 + 0.08 * sin(az * 3.0 + t * 2.0 + fk * 2.3);
      float hh = el - y0;
      if (hh < -0.04 || hh > tall * 1.8) continue;
      float up = exp(-max(hh, 0.0) / (tall * 0.45));
      float rays = 0.55 + 0.45 * sn(vec2(az * 40.743665 + fk * 13.0, t * 25.0 + fk * 5.0));
      rays *= 0.75 + 0.25 * sn(vec2(az * 122.230996, fk * 7.0 + t * 9.0));
      float fold = 0.55 + 0.45 * sin(az * (7.0 + fk) + t * 5.0 + fk * 3.0);
      float v = smoothstep(-0.04, 0.0, hh) * up * rays * fold * (1.0 - 0.25 * fk);
      vec3 col = mix(vec3(0.3, 1.0, 0.55), vec3(0.2, 0.8, 1.0), smoothstep(0.0, tall * 0.6, hh));
      col = mix(col, vec3(0.5, 0.35, 1.0), smoothstep(tall * 0.5, tall * 1.5, hh));
      acc += col * v;
      aa = max(aa, v);
    }
    float ak = uRealm.z * (1.0 - cloud) * (0.8 + 0.35 * uBeat.x) * smoothstep(0.0, 0.08, el);
    float aq = floor(aa * ak * 6.0 + 0.5) / 6.0;
    acc *= aa > 0.001 ? aq / aa : 0.0;
    c += acc * 0.85; e = max(e, aq * 0.55);
  }
  if (uRealm.y > 0.01){
    c += vec3(0.9, 0.25, 0.05) * pow(max(1.0 - clamp(el, 0.0, 1.0), 1e-6), 6.0) * uRealm.y * (0.6 + 0.4 * uBeat.x);
  }
  for (int i = 0; i < 12; i++){
    float t = uMet[i].w;
    if (t <= 0.0 || t >= 1.0) continue;
    vec3 hd = normalize(mix(uMetS[i], uMetE[i], t));
    vec3 tl = normalize(mix(uMetS[i], uMetE[i], max(0.0, t - 0.22)));
    vec3 ab = hd - tl;
    float u = clamp(dot(d - tl, ab) / max(dot(ab, ab), 1e-6), 0.0, 1.0);
    float dd = length(d - (tl + ab * u));
    float wd = 0.0012 + 0.0032 * u * u;
    float mv = (1.0 - smoothstep(0.0, wd, dd)) * pow(max(u, 1e-6), 1.6) * sin(t * 3.14159);
    vec3 mc = mix(vec3(1.0, 0.85, 0.6), uMet[i].rgb, u);
    c += mc * mv * 1.3 * (1.0 - cloud); e = max(e, mv);
  }
  if (uBolt.y >= 0.0 && uBolt.y < 0.35 && el > 0.0 && el < 0.7){
    float az = atan(d.x, d.z);
    float sx = uBolt.x * 40.0 + uBolt.w * 90.0;
    float x = uBolt.x + (sn(vec2(el * 14.0, sx)) - 0.5) * 0.12 + (sn(vec2(el * 40.0, 7.0 + sx)) - 0.5) * 0.04;
    float wdt = 0.006 * (1.0 + uBolt.z * 0.6);
    float bv = 1.0 - smoothstep(0.0, wdt, abs(az - x));
    if (uBolt.z > 0.3){
      for (int k = 0; k < 2; k++){
        float y0 = 0.22 + 0.18 * float(k) + 0.1 * fract(uBolt.w * 7.0 + float(k) * 0.37);
        if (el < y0 && el > y0 - 0.22){
          float dir = (fract(uBolt.w * 13.0 + float(k) * 0.5) < 0.5 ? -1.0 : 1.0);
          float xb = x + dir * (y0 - el) * 0.55 + (sn(vec2(el * 30.0, sx + 3.0 + float(k))) - 0.5) * 0.03;
          bv = max(bv, (1.0 - smoothstep(0.0, 0.004, abs(az - xb))) * (1.0 - (y0 - el) / 0.22) * uBolt.z);
        }
      }
    }
    bv *= (1.0 - uBolt.y / 0.35) * step(0.5, fract(uBolt.y * 9.0) + 0.3);
    c += vec3(0.9, 0.9, 1.0) * bv * 2.0; e = max(e, bv);
  }
  oCol = outc(c, e);
}
#endif
