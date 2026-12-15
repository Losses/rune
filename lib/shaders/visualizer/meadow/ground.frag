#ifndef MEADOW_T0
#define MEADOW_T0 0
#endif
in vec3 vRel;
in vec2 vW;
out vec4 oCol;
void main(){
#if MEADOW_T0
  vec2 w = vW;
  vec3 z3 = zw(vRel.z);
  float dist = length(vRel);
  float big = sn(w * 0.45);
  vec3 gbRgb = P(0, z3).rgb;
  vec3 gtRgb = P(1, z3).rgb;
  vec3 gsRgb = P(2, z3).rgb;
  float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
  vec3 tipc = mix(gtRgb, gtRgb * vec3(1.15, 1.08, 0.72), smoothstep(0.45, 0.8, pt) * 0.7);
  vec3 grassCol = mix(gbRgb * 0.75 + tipc * 0.1, tipc, 0.55) * (0.94 + 0.12 * big);
  grassCol = mix(grassCol, gsRgb, 0.08);
  grassCol *= mix(0.88, 1.0, smoothstep(2.0, 16.0, dist));
  grassCol *= 1.0 + 0.4 * windWave(w) * smoothstep(3.0, 16.0, dist);
  float bm = bareAt(w, P(3, z3).a);
  vec3 soilCol = gsRgb * (0.9 + 0.2 * big);
  vec3 alb = mix(grassCol, soilCol, bm);
  float wd = waterLFast(w) - groundHFast(w);
  float lk = smoothstep(0.0, 0.05, wd);
  vec3 n = groundN(w);
  float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
  float sm = smoothstep(0.15, 0.6, clamp(snow * 1.5 - (1.0 - n.y) * 2.0, 0.0, 1.0)) * (1.0 - lk);
  alb = mix(alb, vec3(0.86, 0.9, 0.97), sm);
  alb *= 1.0 - 0.38 * uWx.x * (1.0 - sm);
  vec3 c = lit(alb, n, 1.0);
  c += uFogCol * 0.18 * uWx.x * (1.0 - sm) * (1.0 - n.y * 0.3);
  float emis = 0.0;
  float hgt = vRel.y + uCamY;
  float dep = lk > 0.0 ? clamp(wd / 1.2, 0.0, 1.0) : clamp((-6.0 - hgt) / 1.6, 0.0, 1.0);
  float pm = max(poolAt(hgt) * P(24, z3).w, lk);
  if (pm > 0.0){
    float k = pm * smoothstep(0.0, 0.25, dep);
    vec3 dir = normalize(vRel);
    float fr = 0.35 + 0.65 * pow(1.0 - abs(dir.y), 4.0);
    vec3 refl = fogC(vec3(dir.x, abs(dir.y), dir.z));
    vec3 wc = mix(P(0, z3).rgb * 0.25 + vec3(0.02, 0.04, 0.06), refl, fr);
    wc = mix(mix(c * vec3(0.55, 0.68, 0.72), refl, fr * 0.6), wc, smoothstep(0.0, 0.6, dep));
    c = mix(c, wc, k);
  }
  c = fogit(c, vRel);
  oCol = outc(c, emis);
#else
  vec2 w = vW;
  transAt(w);
  vec3 alb;
  {
    vec3 z3 = zw(vRel.z);
    float dist = length(vRel);
    float pxm = dist * uPxAng;
    float grain = clamp(1.6 - pxm * 6.0, 0.0, 1.0);
    float rr = mix(0.5, h2(w * 6.0), grain);
    float big = sn(w * 0.45);
    vec3 gbRgb = P(0, z3).rgb;
    vec3 gtRgb = P(1, z3).rgb;
    vec3 gsRgb = P(2, z3).rgb;
    float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
    vec3 tipc = mix(gtRgb, gtRgb * vec3(1.15, 1.08, 0.72), smoothstep(0.45, 0.8, pt) * 0.7);
    vec3 grassCol = mix(gbRgb * 0.75 + tipc * 0.1, tipc, 0.5 + 0.1 * rr) * (0.94 + 0.12 * big);
    grassCol = mix(grassCol, gsRgb, 0.08);
    grassCol *= mix(0.88, 1.0, smoothstep(2.0, 16.0, dist));
    vec2 ffl = flowerField(w, z3);
    int fsp = flSpecies(z3, h2(w * 0.5), int(ffl.y + 0.5) & 7);
    grassCol = mix(grassCol, flA(fsp).rgb, ffl.x * 0.32 * smoothstep(18.0, 45.0, dist));
    grassCol *= 1.0 + 0.4 * windWave(w) * smoothstep(3.0, 16.0, dist);
    float bm = bareAt(w, P(3, z3).a);
    vec3 soilCol = gsRgb * (0.85 + 0.3 * rr) * (0.9 + 0.2 * big);
    float ftZ = P(24, z3).z;
    if (ftZ > 0.01){
      float rip = sin((w.x * 0.55 + w.y * 0.83) * 7.0 + sn(w * 0.4) * 7.0);
      float rg = clamp(1.3 - pxm * 5.0, 0.0, 1.0);
      soilCol *= 1.0 + ftZ * rg * (step(0.55, rip) * 0.13 - step(rip, -0.7) * 0.11);
      soilCol *= 1.0 + ftZ * (sn(w * 0.035) - 0.5) * 0.4;
    }
    alb = mix(grassCol, soilCol, bm);
    if (P(24, z3).x > 0.01){
      float hl = h2(w * 5.0 + 71.0), hz = h2(w * 5.0 + vec2(13.0, 290.0));
      int lz = hz < z3.x ? 0 : (hz < z3.x + z3.y ? 1 : 2);
      float la = TH(lz * 28 + 24).x;
      vec3 lc = mix(TH(lz * 28 + 4).rgb, TH(lz * 28 + 6).rgb, step(0.5, fract(hl * 7.0)));
      alb = mix(alb, lc, step(1.0 - 0.3 * la, hl) * step(0.01, la) * grain);
      vec3 lt = TH(4).rgb * TH(24).x * z3.x + TH(32).rgb * TH(52).x * z3.y + TH(60).rgb * TH(80).x * z3.z;
      float aw = TH(24).x * z3.x + TH(52).x * z3.y + TH(80).x * z3.z;
      alb = mix(alb, alb * (1.0 - 0.14 * aw) + lt * 0.14, 1.0 - grain);
    }
  }
  float wd = waterL(w) - groundH(w);
  float lk = smoothstep(0.0, 0.05, wd);
  float sm;
  vec3 c;
  {
    vec3 z3 = zw(vRel.z);
    vec3 n = groundN(w);
    float snow = clamp(P(2, z3).a + uWx.y, 0.0, 1.0);
    sm = clamp(snow * 1.5 - (1.0 - n.y) * 2.0 + (sn(w * 1.9) - 0.5) * 0.5, 0.0, 1.0);
    sm = smoothstep(0.15, 0.6, sm) * (1.0 - lk);
    float grain = clamp(1.6 - length(vRel) * uPxAng * 6.0, 0.0, 1.0);
    float rr = mix(0.5, h2(w * 6.0), grain);
    alb = mix(alb, vec3(0.86, 0.9, 0.97) * (0.95 + 0.08 * rr), sm);
    alb *= 1.0 - 0.38 * uWx.x * (1.0 - sm);
    c = lit(alb, n, shadowAt(w));
    c += uFogCol * 0.18 * uWx.x * (1.0 - sm) * (1.0 - n.y * 0.3);
    if (sm > 0.5 && grain > 0.2 && h2(w * 6.0 + 17.0) > 0.985) c += vec3(0.6) * (0.4 + 1.5 * uBeat.y) * grain;
  }
  float emis = 0.0;
  {
    vec3 z3 = zw(vRel.z);
    float emA = P(16, z3).a;
    if (emA > 0.02){
      float dist = length(vRel);
      vec2 cc = cells(w / 3.2);
      float lw = max(0.05, dist * uPxAng / 3.2 * 0.9);
      float line = (1.0 - smoothstep(0.0, lw, cc.y - cc.x)) * min(1.0, 0.05 / lw);
      float pulse = 0.55 + 0.35 * sin(uTime * 0.7 + sn(w * 0.45) * 9.0) + 0.9 * uBeat.x + 2.2 * kickRing(dist) + 0.8 * uBeat.z;
      float e = emA * line * pulse * (1.0 - sm);
      c = mix(c, c * 0.6, emA * 0.5) + P(16, z3).rgb * e;
      emis = max(emis, e);
    }
    float exZ = P(18, z3).z;
    if (exZ > 0.02){
      float dist = length(vRel);
      vec2 cc = cells(w / 5.0 + 50.0);
      float lw = max(0.04, dist * uPxAng / 5.0 * 0.9);
      float line = (1.0 - smoothstep(0.0, lw, cc.y - cc.x)) * min(1.0, 0.04 / lw);
      float flow = 0.35 + 0.65 * pow(0.5 + 0.5 * sin(cc.x * 6.0 - uTime * 2.2), 3.0);
      float e = exZ * line * (flow + 0.8 * uBeat.x + 2.0 * kickRing(dist));
      c += P(16, z3).rgb * e * 0.9;
      emis = max(emis, e);
    }
  }
  float dep;
  float pm;
  {
    vec3 z3 = zw(vRel.z);
    float hgt = vRel.y + uCamY;
    dep = lk > 0.0 ? clamp(wd / 1.2, 0.0, 1.0) : clamp((-6.0 - hgt) / 1.6, 0.0, 1.0);
    pm = max(poolAt(hgt) * P(24, z3).w, lk);
  }
  if (pm > 0.0){
    float grain0 = clamp(1.6 - length(vRel) * uPxAng * 6.0, 0.0, 1.0);
    float rr0 = mix(0.5, h2(w * 6.0), grain0);
    float k = pm * smoothstep(0.0, 0.25, dep + (rr0 - 0.5) * 0.15 * grain0);
    {
      vec3 z3 = zw(vRel.z);
      float water = clamp(1.0 - clamp(P(2, z3).a, 0.0, 1.0) - clamp(P(16, z3).a, 0.0, 1.0) - clamp(P(11, z3).a, 0.0, 1.0), 0.0, 1.0);
      if (water > 0.001){
        float rip = sn(vec2(w.x * 0.5 + uTime * 0.06, w.y * 0.5 - uTime * 0.04)) + sn(vec2(w.x * 1.5 - uTime * 0.11, w.y * 1.25 + uTime * 0.07)) * 0.5;
        vec3 wn = normalize(vec3((rip - 0.75) * 0.25, 1.0, (sn(w * 0.75 + vec2(uTime * 0.05, 9.0)) - 0.5) * 0.25));
        vec3 dir = normalize(vRel);
        float sg = pow(max(dot(reflect(dir, wn), uSunDir), 0.0), 24.0);
        float fr = 0.35 + 0.65 * pow(1.0 - abs(dir.y), 4.0);
        vec3 refl = fogC(vec3(dir.x, abs(dir.y), dir.z));
        float tw = step(0.55, h2(floor(w * 5.0) + floor(uTime * 5.0 + rip * 3.0) * 17.0));
        float glim = step(0.98, rip + 0.12 * grain0 * (rr0 - 0.5)) * (1.0 - 0.5 * fr);
        float spec = (sg * tw * (1.2 + 1.5 * uBeat.y) + sg * 0.25) * (1.0 - uWx.x * 0.6);
        float fl = waterFlow(w);
        float strm = clamp(abs(fl) * 4.0, 0.0, 1.0) * lk;
        vec3 wc = mix(P(0, z3).rgb * 0.25 + vec3(0.02, 0.04, 0.06), refl, fr);
        wc = mix(mix(c * vec3(0.55, 0.68, 0.72), refl, fr * 0.6), wc, smoothstep(0.0, 0.6, dep));
        if (strm > 0.0){
          float sk = sn(vec2(w.x * 1.0 + 3.0, w.y * 0.125 - uTime * fl * 1.4));
          wc += refl * 0.35 * smoothstep(0.62, 0.7, sk) * strm;
        }
        wc += refl * 0.22 * glim + uSunCol * spec;
        float shore = 1.0 - smoothstep(0.04, 0.16, dep + (rr0 - 0.5) * 0.05 * grain0);
        wc = mix(wc, mix(refl, vec3(1.0), 0.35), shore * 0.55 * (0.8 + 0.2 * sin(uTime * 1.3 + (w.x + w.y) * 0.8)));
        if (lk > 0.5 && strm < 0.1 && dep > 0.35){
          vec2 gq = w / 1.3, gi = floor(gq);
          float warm = clamp(1.0 - P(2, z3).a * 2.0, 0.0, 1.0) * step(h2(gi), 0.35);
          vec2 dd = fract(gq) - (vec2(h2(gi + 3.1), h2(gi + 7.7)) * 0.5 + 0.25);
          warm *= step(length(dd), 0.16 + 0.12 * h2(gi + 11.3)) * (1.0 - step(0.0, dd.x) * step(abs(dd.y), 0.05));
          if (warm > 0.0){
            vec3 padc = mix(P(0, z3).rgb, P(1, z3).rgb, 0.5) * (0.85 + 0.2 * rr0) * (uAmbSky + uSunCol * max(uSunDir.y, 0.0) * shadowAt(w));
            wc = mix(wc, padc, warm);
          }
        }
        float rp = h2(floor(w * 4.0) + floor(uTime * 6.0) * 13.0);
        wc += vec3(0.25) * step(0.985 - 0.03 * uWx.z, rp) * grain0 + uSunCol * 0.4 * step(0.996, h2(w * 9.0 + floor(uTime * 3.0))) * uBeat.y;
        c = c * (1.0 - k) + wc * (water * k);
      } else {
        c *= 1.0 - k;
      }
    }
    {
      vec3 z3 = zw(vRel.z);
      float ice = clamp(P(2, z3).a, 0.0, 1.0);
      float lava = clamp(P(16, z3).a, 0.0, 1.0);
      if (ice > 0.001 || lava > 0.001){
        float pxm = length(vRel) * uPxAng;
        vec2 cc = cells(w / 2.2);
        float crack = 1.0 - smoothstep(0.0, max(0.05, pxm * 0.5), cc.y - cc.x);
        if (ice > 0.001){
          vec3 dir = normalize(vRel);
          vec3 refl = fogC(vec3(dir.x, abs(dir.y), dir.z));
          vec3 ic = lit(vec3(0.62, 0.76, 0.86) * (0.9 + 0.2 * rr0) - crack * 0.18 * grain0, vec3(0.0, 1.0, 0.0), 1.0) + refl * 0.25;
          c += ic * (ice * k);
        }
        if (lava > 0.001){
          float flow = sn(w * 0.8 + vec2(uTime * 0.2, -uTime * 0.13));
          vec3 lc = mix(P(16, z3).rgb * 1.8, vec3(1.0, 0.85, 0.4) * 1.6, step(0.62, flow)) * (1.0 - crack * 0.75);
          lc *= 0.8 + 0.5 * uBeat.x + 0.8 * kickRing(length(vRel));
          c += lc * (lava * k);
          emis = max(emis, lava * (0.6 + 0.4 * flow) * k);
        }
      }
    }
    {
      vec3 z3 = zw(vRel.z);
      float mana = clamp(P(11, z3).a, 0.0, 1.0);
      if (mana > 0.001){
        vec3 mc = P(16, z3).rgb * (0.6 + 0.6 * sin(length(w - floor(w / 9.0) * 9.0 - 4.5) * 3.0 - uTime * 2.0)) + P(11, z3).rgb * 0.3;
        c += mc * (mana * k);
        emis = max(emis, mana * 0.5 * k);
      }
    }
  }
  float wr = waveRing(length(vRel));
  if (wr > 0.0){
    vec3 z3 = zw(vRel.z);
    vec4 em = P(16, z3);
    vec3 wc = mix(P(14, z3).rgb, em.rgb, clamp(em.a + P(18, z3).z, 0.0, 1.0));
    c += wc * wr * 0.35;
    emis = max(emis, wr * 0.4);
  }
  c = fogit(c, vRel);
  glowEdge(c, emis);
  oCol = outc(c, emis);
#endif
}
