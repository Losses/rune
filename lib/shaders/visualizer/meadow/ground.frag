in vec3 vRel;
in vec2 vW;
out vec4 oCol;
void main(){
  vec2 w = vW;
  transAt(w);
  vec3 z3 = zw(vRel.z);
  vec4 gb = P(0, z3), gt = P(1, z3), gs = P(2, z3), pa = P(3, z3);
  float dist = length(vRel);
  float pxm = dist * uPxAng;
  vec3 n = groundN(w);
  float r = h2(w * 6.0);
  float grain = clamp(1.6 - pxm * 6.0, 0.0, 1.0);
  float rr = mix(0.5, r, grain);
  float big = sn(w * 0.45);
  float pt = sn(w * 0.0625) * 0.6 + sn(w * 0.25 + 40.0) * 0.4;
  vec3 tipc = mix(gt.rgb, gt.rgb * vec3(1.15, 1.08, 0.72), smoothstep(0.45, 0.8, pt) * 0.7);
  vec3 grassCol = mix(gb.rgb * 0.75 + tipc * 0.1, tipc, 0.5 + 0.1 * rr) * (0.94 + 0.12 * big);
  grassCol = mix(grassCol, gs.rgb, 0.08);
  grassCol *= mix(0.88, 1.0, smoothstep(2.0, 16.0, dist));
  vec2 ffl = flowerField(w, z3);
  int fsp = flSpecies(z3, h2(w * 0.5), int(ffl.y + 0.5) & 7);
  grassCol = mix(grassCol, FLA[fsp].rgb, ffl.x * 0.32 * smoothstep(18.0, 45.0, dist));
  grassCol *= 1.0 + 0.4 * fieldAt(w).r * smoothstep(3.0, 16.0, dist);
  float pathM = 0.0;
  vec4 ft = P(24, z3);
  float hgt = vRel.y + uCamY;
  float bed = groundH(w), wlv = waterL(w);
  float lk = smoothstep(0.0, 0.05, wlv - bed);
  float strm = clamp(abs(waterFlow(w)) * 4.0, 0.0, 1.0) * lk;
  float bm = bareAt(w, pa.a);
  vec3 soilCol = gs.rgb * (0.85 + 0.3 * rr) * (0.9 + 0.2 * big);
  if (ft.z > 0.01){
    float rip = sin((w.x * 0.55 + w.y * 0.83) * 7.0 + sn(w * 0.4) * 7.0);
    float rg = clamp(1.3 - pxm * 5.0, 0.0, 1.0);
    soilCol *= 1.0 + ft.z * rg * (step(0.55, rip) * 0.13 - step(rip, -0.7) * 0.11);
    soilCol *= 1.0 + ft.z * (sn(w * 0.035) - 0.5) * 0.4;
  }
  vec3 alb = mix(mix(grassCol, soilCol, bm), pa.rgb * (0.88 + 0.24 * rr), pathM);
  if (ft.x > 0.01){
    float hl = h2(w * 5.0 + 71.0), hz = h2(w * 5.0 + vec2(13.0, 290.0));
    int lz = hz < z3.x ? 0 : (hz < z3.x + z3.y ? 1 : 2);
    float la = TH(lz * 28 + 24).x;
    vec3 lc = mix(TH(lz * 28 + 4).rgb, TH(lz * 28 + 6).rgb, step(0.5, fract(hl * 7.0)));
    alb = mix(alb, lc, step(1.0 - 0.3 * la, hl) * step(0.01, la) * grain);
    vec3 lt = TH(4).rgb * TH(24).x * z3.x + TH(32).rgb * TH(52).x * z3.y + TH(60).rgb * TH(80).x * z3.z;
    float aw = TH(24).x * z3.x + TH(52).x * z3.y + TH(80).x * z3.z;
    alb = mix(alb, alb * (1.0 - 0.14 * aw) + lt * 0.14, 1.0 - grain);
  }
  float snow = clamp(gs.a + uWx.y, 0.0, 1.0);
  float sm = clamp(snow * 1.5 - (1.0 - n.y) * 2.0 + (sn(w * 1.9) - 0.5) * 0.5 - pathM * 0.25 * (1.0 - snow), 0.0, 1.0);
  sm = smoothstep(0.15, 0.6, sm) * (1.0 - lk);
  alb = mix(alb, vec3(0.86, 0.9, 0.97) * (0.95 + 0.08 * rr), sm);
  alb *= 1.0 - 0.38 * uWx.x * (1.0 - sm);
  float sh = shadowAt(w);
  vec3 c = lit(alb, n, sh);
  c += uFogCol * 0.18 * uWx.x * (1.0 - sm) * (1.0 - n.y * 0.3);
  if (sm > 0.5 && grain > 0.2 && h2(w * 6.0 + 17.0) > 0.985) c += vec3(0.6) * (0.4 + 1.5 * uBeat.y) * grain;
  float emis = 0.0;
  vec4 em = P(16, z3);
  vec4 ex = P(18, z3);
  float kr = kickRing(dist);
  if (em.a > 0.02){
    vec2 cc = cells(w / 3.2);
    float lw = max(0.05, pxm / 3.2 * 0.9);
    float line = (1.0 - smoothstep(0.0, lw, cc.y - cc.x)) * min(1.0, 0.05 / lw);
    float pulse = 0.55 + 0.35 * sin(uTime * 0.7 + big * 9.0) + 0.9 * uBeat.x + 2.2 * kr + 0.8 * uBeat.z;
    float e = em.a * line * pulse * (1.0 - sm);
    c = mix(c, c * 0.6, em.a * 0.5) + em.rgb * e;
    emis = max(emis, e);
  }
  if (ex.z > 0.02){
    vec2 cc = cells(w / 5.0 + 50.0);
    float lw = max(0.04, pxm / 5.0 * 0.9);
    float line = (1.0 - smoothstep(0.0, lw, cc.y - cc.x)) * min(1.0, 0.04 / lw);
    float flow = 0.35 + 0.65 * pow(0.5 + 0.5 * sin(cc.x * 6.0 - uTime * 2.2), 3.0);
    float e = ex.z * line * (flow + 0.8 * uBeat.x + 2.0 * kr);
    c += em.rgb * e * 0.9;
    emis = max(emis, e);
  }
  float pm = max(poolAt(hgt) * ft.w, lk);
  if (pm > 0.0){
    float dep = lk > 0.0 ? clamp((wlv - bed) / 1.2, 0.0, 1.0) : clamp((-6.0 - hgt) / 1.6, 0.0, 1.0);
    float ice = clamp(gs.a, 0.0, 1.0), lava = clamp(em.a, 0.0, 1.0), mana = clamp(P(11, z3).a, 0.0, 1.0);
    float water = clamp(1.0 - ice - lava - mana, 0.0, 1.0);
    vec3 dir = normalize(vRel);
    float fr = 0.35 + 0.65 * pow(1.0 - abs(dir.y), 4.0);
    vec3 refl = fogC(vec3(dir.x, abs(dir.y), dir.z));
    vec3 wc = mix(gb.rgb * 0.25 + vec3(0.02, 0.04, 0.06), refl, fr);
    wc = mix(mix(c * vec3(0.55, 0.68, 0.72), refl, fr * 0.6), wc, smoothstep(0.0, 0.6, dep));
    if (strm > 0.0){
      float fl = waterFlow(w);
      float sk = sn(vec2(w.x * 1.0 + 3.0, w.y * 0.125 - uTime * fl * 1.4));
      wc += refl * 0.35 * smoothstep(0.62, 0.7, sk) * strm;
    }
    float rip = sn(vec2(w.x * 0.5 + uTime * 0.06, w.y * 0.5 - uTime * 0.04)) + sn(vec2(w.x * 1.5 - uTime * 0.11, w.y * 1.25 + uTime * 0.07)) * 0.5;
    vec3 wn = normalize(vec3((rip - 0.75) * 0.25, 1.0, (sn(w * 0.75 + vec2(uTime * 0.05, 9.0)) - 0.5) * 0.25));
    wc += refl * 0.22 * step(0.98, rip + 0.12 * grain * (rr - 0.5)) * (1.0 - 0.5 * fr);
    vec3 rd = reflect(dir, wn);
    float sg = pow(max(dot(rd, uSunDir), 0.0), 24.0);
    float tw = step(0.55, h2(floor(w * 5.0) + floor(uTime * 5.0 + rip * 3.0) * 17.0));
    wc += uSunCol * (sg * tw * (1.2 + 1.5 * uBeat.y) + sg * 0.25) * (1.0 - uWx.x * 0.6);
    float shore = 1.0 - smoothstep(0.04, 0.16, dep + (rr - 0.5) * 0.05 * grain);
    wc = mix(wc, mix(refl, vec3(1.0), 0.35), shore * 0.55 * (0.8 + 0.2 * sin(uTime * 1.3 + (w.x + w.y) * 0.8)));
    if (lk > 0.5 && strm < 0.1 && dep > 0.35){
      vec2 gq = w / 1.3, gi = floor(gq);
      vec2 o = vec2(h2(gi + 3.1), h2(gi + 7.7)) * 0.5 + 0.25;
      vec2 dd = fract(gq) - o;
      float pr = 0.16 + 0.12 * h2(gi + 11.3);
      float notch = step(0.0, dd.x) * step(abs(dd.y), 0.05);
      float warm = clamp(1.0 - gs.a * 2.0, 0.0, 1.0) * step(h2(gi), 0.35) * step(length(dd), pr) * (1.0 - notch);
      vec3 padc = lit(mix(gb.rgb, gt.rgb, 0.5) * (0.85 + 0.2 * rr), vec3(0.0, 1.0, 0.0), sh);
      wc = mix(wc, padc, warm);
    }
    float rp = h2(floor(w * 4.0) + floor(uTime * 6.0) * 13.0);
    wc += vec3(0.25) * step(0.985 - 0.03 * uWx.z, rp) * grain + uSunCol * 0.4 * step(0.996, h2(w * 9.0 + floor(uTime * 3.0))) * uBeat.y;
    vec2 cc = cells(w / 2.2);
    float crack = 1.0 - smoothstep(0.0, max(0.05, pxm * 0.5), cc.y - cc.x);
    vec3 ic = lit(vec3(0.62, 0.76, 0.86) * (0.9 + 0.2 * rr) - crack * 0.18 * grain, vec3(0.0, 1.0, 0.0), 1.0) + refl * 0.25;
    float flow = sn(w * 0.8 + vec2(uTime * 0.2, -uTime * 0.13));
    vec3 lc = mix(em.rgb * 1.8, vec3(1.0, 0.85, 0.4) * 1.6, step(0.62, flow)) * (1.0 - crack * 0.75);
    lc *= 0.8 + 0.5 * uBeat.x + 0.8 * kr;
    vec3 mc = em.rgb * (0.6 + 0.6 * sin(length(w - floor(w / 9.0) * 9.0 - 4.5) * 3.0 - uTime * 2.0)) + P(11, z3).rgb * 0.3;
    vec3 pc = wc * water + ic * ice + lc * lava + mc * mana;
    float pe = lava * (0.6 + 0.4 * flow) + mana * 0.5;
    float edge = smoothstep(0.0, 0.25, dep + (rr - 0.5) * 0.15 * grain);
    c = mix(c, pc, pm * edge);
    emis = max(emis, pe * pm * edge);
  }
  float wr = waveRing(dist);
  if (wr > 0.0){ vec3 wc = mix(P(14, z3).rgb, em.rgb, clamp(em.a + ex.z, 0.0, 1.0)); c += wc * wr * 0.35; emis = max(emis, wr * 0.4); }
  c = fogit(c, vRel);
  glowEdge(c, emis);
  oCol = outc(c, emis);
}
