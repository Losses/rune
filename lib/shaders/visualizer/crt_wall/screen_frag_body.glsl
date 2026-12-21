#ifdef RV_LITE
#define RV_NO_STATE 1
#endif
#define CW_USES_COVERS 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#ifndef RV_NO_STATE
uniform sampler2D uState;
#endif
#include "../state_helpers.glsl"
uniform sampler2D uScopeBuf;
uniform sampler2D uCovers;
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"

in vec3 vWorldPos;
in vec2 vSp;
flat in vec4 vScreenInfo;
flat in vec4 vScreenChan;
flat in vec4 vScreenMeta;
flat in vec4 vScreenGlow;
#ifndef RV_LITE
flat in vec4 vSlot;
#endif

vec3 phosphorCol(float v) {
  return uHead[6].xyz * v + vec3(max(v - 0.85, 0.0) * 0.7);
}

float drawSnow(vec2 s, float asp, float seed, float fade) {
  float t = uTimeInfo.z;
  vec2 g = floor(vec2(s.x * asp * LINES * 2.0, s.y * LINES));
  float n = cwHash(g + vec2(floor(t * 30.0) * 13.17, seed * 7.3));
  float bar = 0.18 * smoothstep(0.82, 1.0, sin(s.y * 3.0 - uHead[2].z * 1.7 + seed));
  return mix(n, 0.5, fade * 0.4) * 0.3 + bar * 0.7;
}

float drawScope(vec2 s, float asp, float seed, float fade) {
  float v = 0.0;
  if (fract(seed) < 0.5) {
    vec2 q = vec2((s.x - 0.5) * asp, s.y - 0.5) * 2.1;
    if (abs(q.x) < 1.0 && abs(q.y) < 1.0) {
      v = textureLod(uScopeBuf, vec2(0.25 + q.x * 0.25, 0.5 - q.y * 0.5), 0.0).r;
    }
  } else {
    v = textureLod(uScopeBuf, vec2(0.5 + clamp(s.x, 0.001, 0.999) * 0.5, 1.0 - s.y), 0.0).r;
  }
  vec2 g = abs(fract(s * vec2(10.0, 8.0)) - 0.5);
  float line = smoothstep(0.47, 0.49, max(g.x, g.y)) * (1.0 - fade);
  return 1.3 * v + 0.05 * line;
}

vec3 drawCover(vec2 s, float asp, float seed, float foot, bool coversPlaying) {
  if (rvReadCore(23.0) < 0.5) {
    return vec3(0.0);
  }
  float k = coverCell(seed, coversPlaying);
  float side = 0.94;
  vec2 f = vec2((s.x - 0.5) * asp, s.y - 0.5) / side + 0.5;
  if (f.x < 0.0 || f.y < 0.0 || f.x > 1.0 || f.y > 1.0) {
    return vec3(0.0);
  }
  float kx = mod(k, 8.0);
  float ky = floor(k / 8.0);
  vec2 uv = (vec2(kx, ky) + clamp(vec2(f.x, 1.0 - f.y), vec2(0.01), vec2(0.99))) / 8.0;
  vec3 c = rv_srgb_to_linear(textureLod(uCovers, uv, 0.0).rgb) * rvReadParam(8.0);
  float triad = fract(s.x * asp * LINES * 1.3) * 3.0;
  vec3 mask = vec3(triad < 1.0 ? 1.0 : 0.0, (triad >= 1.0 && triad < 2.0) ? 1.0 : 0.0, triad >= 2.0 ? 1.0 : 0.0);
  float fine = 1.0 - smoothstep(0.15, 0.4, foot * LINES * 1.3 * 3.0);
  return c * mix(vec3(1.0), 0.4 + 1.8 * mask, fine * 0.6);
}

struct Pic {
  vec3 rest;
  vec3 cover;
};

Pic picMix(Pic a, Pic b, float t) {
  Pic p;
  p.rest = mix(a.rest, b.rest, t);
  p.cover = mix(a.cover, b.cover, t);
  return p;
}

Pic picScale(Pic a, float k) {
  Pic p;
  p.rest = a.rest * k;
  p.cover = a.cover * k;
  return p;
}

Pic noPic() {
  Pic p;
  p.rest = vec3(0.0);
  p.cover = vec3(0.0);
  return p;
}

Pic pictureAt(int chan, float seed, vec2 s, float asp, float foot, bool coversPlaying) {
  float fade = smoothstep(0.5, 1.5, foot * LINES);
  if (chan == 0) {
    float v = drawSnow(s, asp, seed, fade);
    Pic p;
    p.rest = mix(vec3(v), phosphorCol(v), 0.3);
    p.cover = vec3(0.0);
    return p;
  }
  if (chan == 1) {
    Pic p;
    p.rest = phosphorCol(drawScope(s, asp, seed, fade));
    p.cover = vec3(0.0);
    return p;
  }
  if (chan == 2) {
    Pic p;
    p.rest = vec3(0.0);
    p.cover = drawCover(s, asp, seed, foot, coversPlaying);
    return p;
  }
  return noPic();
}

int wayNow() {
  return int(floor(uHead[16].y + 0.5));
}

struct PicTap {
  int chan;
  float seed;
  vec2 at;
  float foot;
};

int rollOver(Screen sc, vec2 s, float foot, bool down, out PicTap a) {
  float y = down ? (1.0 - s.y) : s.y;
  float up = rollEase(sc.roll) * (1.0 + BLANK);
  float band = floor(y * TEAR_BANDS);
  float tick = floor(sc.roll * 6.0) + sc.seed;
  float torn = step(0.7, cwHash(vec2(band, tick)));
  float tear = (cwHash(vec2(band + 31.0, tick * 1.7)) - 0.5) * 0.3 * torn * sin(PI * sc.roll);
  float x = s.x + tear;
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (y >= up) {
    float v = y - up;
    a = PicTap(sc.old_chan, sc.old_seed, vec2(x, down ? (1.0 - v) : v), foot);
    return 1;
  }
  if (y <= up - BLANK) {
    float v = y - up + BLANK + 1.0;
    a = PicTap(sc.chan, sc.seed, vec2(x, down ? (1.0 - v) : v), foot);
    return 1;
  }
  return 0;
}

int slipPic(Screen sc, vec2 s, float foot, out PicTap a) {
  float dir = (cwHash(vec2(sc.old_seed, 3.3)) < 0.5) ? -1.0 : 1.0;
  float at = rollEase(sc.roll) * (1.0 + SLIP_GAP);
  float band = floor(s.y * TEAR_BANDS);
  float tick = floor(sc.roll * 6.0) + sc.seed;
  float shear = sin(PI * sc.roll) * ((s.y - 0.5) * 0.5 + (cwHash(vec2(band, tick)) - 0.5) * 0.25);
  float x = (dir < 0.0) ? (1.0 - (s.x + shear)) : (s.x + shear);
  float u = x - at;
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (u >= 0.0) {
    a = PicTap(sc.old_chan, sc.old_seed, vec2(dir < 0.0 ? (1.0 - u) : u, s.y), foot);
    return 1;
  }
  if (u <= -SLIP_GAP) {
    float v = u + 1.0 + SLIP_GAP;
    a = PicTap(sc.chan, sc.seed, vec2(dir < 0.0 ? (1.0 - v) : v, s.y), foot);
    return 1;
  }
  return 0;
}

int collapsePic(Screen sc, vec2 s, float foot, out PicTap a) {
  bool closing = sc.roll < 0.5;
  float k = 1.0;
  if (closing) {
    float u = sat(sc.roll / 0.45);
    k = (1.0 - u) * (1.0 - u);
  } else {
    float u = sat((sc.roll - 0.55) / 0.45);
    k = 1.0 - (1.0 - u) * (1.0 - u);
  }
  k = max(k, LINE_MIN);
  a = PicTap(sc.chan, sc.seed, s, foot);
  if (abs(s.y - 0.5) > 0.5 * k) {
    return 0;
  }
  vec2 at = vec2(s.x, 0.5 + (s.y - 0.5) / k);
  if (closing) {
    a = PicTap(sc.old_chan, sc.old_seed, at, foot / k);
  } else {
    a = PicTap(sc.chan, sc.seed, at, foot / k);
  }
  return 1;
}

Pic screenPicture(Screen sc, vec2 s, float asp, float foot, bool coversPlaying) {
  PicTap a = PicTap(sc.chan, sc.seed, s, foot);
  float g = 0.0;
  int taps = 1;
  if (sc.roll < 1.0) {
    int w = wayNow();
    if (w == 1) {
      taps = rollOver(sc, s, foot, true, a);
    } else if (w == 2) {
      taps = slipPic(sc, s, foot, a);
    } else if (w == 3) {
      taps = collapsePic(sc, s, foot, a);
    } else if (w == 4) {
      vec2 cell = floor(vec2(s.x * asp * LINES * 2.0, s.y * LINES));
      float n = cwHash(cell + vec2(floor(uTimeInfo.z * 30.0) * 5.3, sc.seed * 3.1));
      PicTap snowy = PicTap(0, sc.seed + 7.0, s, foot);
      if (sc.roll < 0.5) {
        float t = smoothstep(0.0, 0.5, sc.roll);
        if (n < t) {
          a = snowy;
        } else {
          g = GHOST * smoothstep(0.0, 0.3, sc.roll);
          a = PicTap(sc.old_chan, sc.old_seed, s, foot);
          taps = (g > 0.0) ? 2 : 1;
        }
      } else {
        float t = smoothstep(0.5, 1.0, sc.roll);
        if (n >= t) {
          a = snowy;
        } else {
          g = GHOST * (1.0 - t);
          a = PicTap(sc.chan, sc.seed, s, foot);
          taps = (g > 0.0) ? 2 : 1;
        }
      }
    } else {
      taps = rollOver(sc, s, foot, false, a);
    }
  }
  Pic res = noPic();
  for (int k = 0; k < 2; k++) {
    if (k >= taps) {
      break;
    }
    vec2 tapAt = (k == 0) ? a.at : (a.at + vec2(0.04, 0.0));
    Pic pk = pictureAt(a.chan, a.seed, tapAt, asp, a.foot, coversPlaying);
    if (k == 0) {
      res = pk;
    } else {
      res = picMix(res, pk, g);
    }
  }
  return res;
}

Pic screenLight(Screen sc, vec2 s0, float asp, float foot, float sLight, bool coversPlaying) {
  vec2 c = s0 - 0.5;
  vec2 s = c * (1.0 + 0.08 * dot(c, c)) + 0.5;
  Pic v = screenPicture(sc, s, asp, foot, coversPlaying);
  float lines = 0.5 + 0.5 * cos(s.y * LINES * TAU);
  float k = mix(1.0, 0.6 + 0.4 * lines, 1.0 - smoothstep(0.35, 0.6, foot * LINES)) * sat(1.0 - 1.6 * dot(c, c));
  v = picScale(v, k * sLight);
  Pic res;
  res.rest = max(v.rest, vec3(0.0));
  res.cover = max(v.cover, vec3(0.0));
  return res;
}

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec3 toP = vWorldPos - uHead[0].xyz;
  float hT = length(toP);
  vec3 rd = toP / max(hT, 1e-6);
  vec3 hN = vec3(0.0, 0.0, -1.0);

  vec2 sh = vScreenInfo.xy;
  float corner = vScreenInfo.z;
  float finAge = vScreenInfo.w;
  float sd = min(rrect(vSp, sh, corner), 0.0);

  float pixel = uHead[13].w / max(uSize.y, 1.0);
  float foot = hT * pixel / max(abs(rd.z), 0.2);
#ifdef RV_LITE
  float key = samplePool(vWorldPos);
#else
  float key = keylit(vWorldPos, hN, 1, vSlot) * samplePool(vWorldPos);
#endif

  Screen sc;
  sc.chan = int(floor(vScreenChan.x + 0.5));
  sc.seed = vScreenChan.y;
  sc.old_chan = int(floor(vScreenChan.z + 0.5));
  sc.old_seed = vScreenChan.w;
  sc.roll = vScreenMeta.x;
  vec2 id = vScreenMeta.yz;
  float tag = vScreenMeta.w;
  bool coversPlaying = vScreenGlow.w > 0.5;

  float sLight = screensLight();
  Pic pic = screenLight(sc, vSp / (2.0 * sh) + 0.5, sh.x / sh.y, foot / (2.0 * sh.y), sLight, coversPlaying);
  vec3 c = pic.rest;
  vec3 coverLight = pic.cover;
  float stop = mix(0.15, 1.0, smoothstep(0.0, 0.025 * min(sh.x, sh.y) / 0.15, -sd));
  c *= stop;
  coverLight *= stop;

  vec3 gn = normalize(vec3((vSp / sh) * 0.2, -1.0));
  float cosv = max(dot(gn, -rd), 0.0);
  float fc = 1.0 - cosv;
  float fc2 = fc * fc;
  float fres = 0.04 + 0.96 * (fc2 * fc2 * fc);
  vec3 r = reflect(rd, gn);
  vec3 room = vec3(0.006, 0.007, 0.009) * (0.5 + 0.5 * r.y);
  float toward = max(dot(r, KEY_DIR), 0.0);
  vec3 stKey = uHead[7].xyz;
  float tw2 = toward * toward;
  float tw4 = tw2 * tw2;
  vec3 glare = vec3(0.0);
  if (toward >= 0.985) {
    float tw8 = tw4 * tw4;
    float tw16 = tw8 * tw8;
    float tw32 = tw16 * tw16;
    float tw64 = tw32 * tw32;
    float tw128 = tw64 * tw64;
    float tw256 = tw128 * tw128;
    float tw512 = tw256 * tw256;
    glare = stKey * (tw512 * tw256 * tw128 * tw4) * 6.0 * key;
  }
  float fillP = rvReadParam(25.0);
  float glassP = rvReadParam(20.0);
  c += vec3(0.018, 0.021, 0.02) * (stKey * max(dot(gn, KEY_DIR), 0.0) * key + vec3(fillP));
  c += (room + glare) * mix(fres, 1.0, 0.08) * glassP;
  c += stKey * (tw4 * tw2) * 0.25 * (0.25 + fres) * key * glassP;

  float quality = rvReadCore(24.0);
  float smudge = (!rvLowOnly && quality > 0.625) ? rv_noise(vSp * 18.0 + id) : 0.0;
  float film = finAge * (0.4 + 0.6 * smoothstep(-0.2, 0.6, smudge));
  c = c * (1.0 - 0.12 * film) + film * 0.02 * (stKey * key + vec3(fillP * 4.0));
  coverLight *= 1.0 - 0.12 * film;

  float wearP = rvReadParam(17.0);
  if (tag < wearP * 0.45) {
    vec3 glow = vScreenGlow.rgb;
    float cx = (cwHash(id + 0.31) < 0.5) ? -1.0 : 1.0;
    float cy = (cwHash(id + 0.37) < 0.5) ? -1.0 : 1.0;
    vec2 at = sh - vec2(0.05, 0.04) - corner * 0.3;
    vec2 local = (vSp - vec2(cx, cy) * at) * vec2(cx, cy);
    if (tag < wearP * 0.28) {
      vec2 sz = vec2(0.03, 0.019);
      float rr = rrect(local, sz, 0.002);
      if (rr < 0.0) {
        float lines = step(0.5, fract((local.y + sz.y) / 0.006)) * step(abs(local.x), sz.x * 0.75) * step(abs(local.y), sz.y * 0.7);
        float fine = 1.0 - smoothstep(0.001, 0.003, foot);
        vec3 paper = mix(vec3(0.62, 0.6, 0.52), vec3(0.6, 0.5, 0.3), finAge) * (1.0 - 0.6 * lines * fine);
        coverLight = vec3(0.0);
        c = lit(paper, gn, rd, key, 1.0, 0.1, 12.0, glow * 0.3);
      }
    } else {
      float along = (local.x + local.y) * 0.7071;
      float across = (local.x - local.y) * 0.7071;
      if (abs(across) < 0.011 && along > -0.06 + 0.004 * rv_noise(vec2(across * 300.0, 1.0)) && along < 0.05) {
        vec3 tape = vec3(0.42, 0.37, 0.24) * (1.0 + 0.3 * finAge);
        coverLight *= 0.15;
        c = mix(c, lit(tape, gn, rd, key, 1.0, 0.3, 20.0, glow * 0.4), 0.85);
      }
    }
  }

  float intoDark = 1.0;
  float view = uHead[1].z;
  if (view > 2.5 && view < 3.5) {
    intoDark = exp(-0.12 * max(hT - 3.0, 0.0));
  }
  vec3 outCol = (grade(c) + coverLight) * intoDark;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
