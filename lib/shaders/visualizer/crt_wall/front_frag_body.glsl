#ifdef RV_LITE
#define RV_NO_STATE 1
#endif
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
uniform sampler2D uPlastic;
uniform sampler2D uPlasticTone;
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"
#include "cabinet_skin.glsl"

in vec3 vWorldPos;
in vec2 vU;
in vec2 vQ;
flat in vec4 vHalfModelAge;
flat in vec4 vFinAlbedoShine;
flat in vec4 vFinSharpWoodId;
flat in vec4 vGlowLowY;
#ifndef RV_LITE
flat in vec4 vSlot;
#endif

vec4 modelPanel(int m) {
  if (m == 0) return vec4(0.36, 0.035, 0.435, 0.365);
  if (m == 1) return vec4(0.52, 0.04, 0.625, 0.5);
  if (m == 2) return vec4(0.045, 0.03, 0.815, 0.135);
  if (m == 3) return vec4(0.02, 0.012, 0.32, 0.058);
  if (m == 4) return vec4(0.03, 0.18, 0.27, 0.51);
  if (m == 5) return vec4(0.03, 0.02, 0.55, 0.095);
  return vec4(0.07, 0.04, 0.45, 0.2);
}

vec4 modelGrille(int m) {
  if (m == 0) return vec4(0.372, 0.06, 0.423, 0.2);
  if (m == 1) return vec4(0.535, 0.07, 0.61, 0.27);
  if (m == 2) return vec4(0.065, 0.045, 0.5, 0.12);
  if (m == 5) return vec4(0.04, 0.035, 0.2, 0.08);
  return vec4(-1.0);
}

vec3 modelKnob(int m, int k) {
  if (m == 0) return (k == 0) ? vec3(0.3975, 0.305, 0.021) : vec3(0.3975, 0.24, 0.015);
  if (m == 1) return (k == 0) ? vec3(0.5725, 0.43, 0.028) : vec3(0.5725, 0.35, 0.021);
  if (m == 2) return (k == 0) ? vec3(0.62, 0.0825, 0.03) : vec3(0.72, 0.0825, 0.03);
  if (m == 3) return (k == 0) ? vec3(0.235, 0.035, 0.012) : vec3(0.285, 0.035, 0.012);
  if (m == 4) return (k == 0) ? vec3(0.09, 0.1, 0.032) : vec3(0.21, 0.1, 0.032);
  if (m == 5) return (k == 0) ? vec3(0.44, 0.0575, 0.016) : vec3(0.5, 0.0575, 0.016);
  return (k == 0) ? vec3(0.17, 0.25, 0.025) : vec3(0.35, 0.25, 0.025);
}

bool modelWeave(int m) {
  return m == 4 || m == 6;
}

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec3 toP = vWorldPos - uHead[0].xyz;
  float hT = length(toP);
  vec3 rd = toP / max(hT, 1e-6);
  vec3 faceN = vec3(0.0, 0.0, -1.0);
  vec3 ax0 = vec3(1.0, 0.0, 0.0);
  vec3 ax1 = vec3(0.0, 1.0, 0.0);

  vec3 halfSz = vec3(vHalfModelAge.xy, 0.0);
  int model = int(floor(vHalfModelAge.z + 0.5));
  Finish fin;
  fin.albedo = vFinAlbedoShine.rgb;
  fin.shine = vFinAlbedoShine.w;
  fin.sharp = vFinSharpWoodId.x;
  fin.wood = vFinSharpWoodId.y > 0.5;
  fin.age = vHalfModelAge.w;
  vec2 id = vFinSharpWoodId.zw;

  float pixel = uHead[13].w / max(uSize.y, 1.0);
  float foot = hT * pixel / max(abs(rd.z), 0.2);
  float quality = rvReadCore(24.0);
  float wearP = rvReadParam(17.0);
#ifdef RV_LITE
  float key = samplePool(vWorldPos);
#else
  float key = keylit(vWorldPos, faceN, 1, vSlot) * samplePool(vWorldPos);
#endif

  vec3 q = vec3(vQ, 0.0);
  Skin k0 = getSkinRast(vWorldPos, q, halfSz, faceN, ax0, ax1, id, fin, foot, quality);
  vec3 n = faceN;
  vec3 albedo = k0.albedo;
  float open = k0.open;
  float shine = fin.shine * k0.dull;
  float sharp = fin.sharp;
  vec3 bent = k0.n - faceN;
  bool plain = true;

  vec4 scr = modelScreen(model);
  vec2 sh = 0.5 * (scr.zw - scr.xy);
  vec2 sp = vU - 0.5 * (scr.xy + scr.zw);
  float corner = modelRound(model) * min(sh.x, sh.y);
  float sd = max(rrect(sp, sh, corner), 0.0);

  float ring = 0.016;
  float glowMul = 0.7 * exp(-sd / 0.02);
  if (sd < ring) {
    float e = 0.002;
    vec2 grad = normalize(vec2(
      rrect(sp + vec2(e, 0.0), sh, corner) - rrect(sp - vec2(e, 0.0), sh, corner),
      rrect(sp + vec2(0.0, e), sh, corner) - rrect(sp - vec2(0.0, e), sh, corner)
    ));
    float lean = 0.9 * sat(ring / max(foot * 1.5, ring));
    n = normalize(vec3(-grad * lean, -1.0));
    open *= 0.75;
    glowMul = 1.6 * (1.0 - sd / ring);
    albedo = min(albedo, vec3(0.03));
  }

  vec4 panel = modelPanel(model);
  vec2 ph = 0.5 * (panel.zw - panel.xy);
  vec2 pp = vU - 0.5 * (panel.xy + panel.zw);
  bool alongX = ph.x > ph.y;
  float pd = rrect(pp, ph, 0.004);
  if (pd < 0.0 && sd >= ring) {
    plain = false;
    if (modelWeave(model)) {
      float fine = 1.0 - smoothstep(0.0008, 0.003, foot);
      vec2 wv = abs(fract(vU / 0.0025) - 0.5) + abs(fract(vU.yx / 0.0025) - 0.5);
      float weave = mix(0.5, 0.5 + 0.5 * sin((wv.x - wv.y) * 6.28), fine);
      albedo = (!fin.wood ? vec3(0.2, 0.18, 0.14) : vec3(0.11, 0.085, 0.06)) * (0.8 + 0.3 * weave);
      bent = vec3(0.0);
      n = normalize(vec3((weave - 0.5) * 0.3 * fine, 0.0, -1.0));
      open *= 0.8 * mix(0.6, 1.0, smoothstep(0.0, 0.008, -pd));
      shine = 0.03;
      sharp = 8.0;
    } else {
      float across = alongX ? vU.y : vU.x;
      float streak = cwHash(vec2(floor(across * 2400.0), id.x)) - 0.5;
      float fine = 1.0 - smoothstep(0.0003, 0.0012, foot);
      float b = streak * 0.25 * fine;
      bent = vec3(0.0);
      n = normalize(vec3(alongX ? 0.0 : b, alongX ? b : 0.0, -1.0));
      float edge = sat(1.0 + pd / max(0.003, foot * 1.5));
      if (pd > -0.003) {
        n = normalize(n + vec3(normalize(pp) * edge * 0.5, 0.0));
      }
      albedo = vec3(0.3, 0.31, 0.32) * (0.92 + 0.16 * streak * fine);
      float spots = (!rvLowOnly && quality > 0.625) ? rv_noise(vU * 40.0 + id) : 0.1;
      albedo *= 1.0 - 0.45 * fin.age * smoothstep(0.0, 0.5, spots);
      shine = 1.4 * (1.0 - 0.6 * fin.age);
      sharp = 60.0;
      open = 1.0;
    }
    glowMul *= 0.4;
  }

  vec4 grille = modelGrille(model);
  vec2 gh = 0.5 * (grille.zw - grille.xy);
  vec2 gp = vU - 0.5 * (grille.xy + grille.zw);
  if (rrect(gp, gh, 0.003) < 0.0) {
    float pitch = 0.0075;
    vec2 cell = vec2(pitch, pitch * 0.866);
    float row = floor(gp.y / cell.y);
    float gx = gp.x + (fract(row * 0.5) > 0.25 ? 0.5 * pitch : 0.0);
    vec2 local = vec2(fract(gx / pitch) - 0.5, fract(gp.y / cell.y) - 0.5) * cell;
    float hole = length(local) - 0.0024;
    float nearF = 1.0 - smoothstep(pitch * 0.25, pitch * 0.6, foot);
    float insideF = smoothstep(foot * 0.5, -foot * 0.5, hole) * nearF;
    float rim = smoothstep(0.0012, 0.0, abs(hole)) * nearF;
    if (hole < 0.0012) {
      n = normalize(n + vec3(-normalize(local + 1e-5) * rim * 0.6, 0.0));
    }
    open *= (1.0 - 0.45 * (1.0 - nearF)) * (1.0 - 0.92 * insideF);
    albedo *= mix(0.55, 1.0, nearF);
  }

  int hitK = -1;
  vec3 hitKb = vec3(0.0);
  vec2 hitKp = vec2(0.0);
  float hitKp2 = 0.0;
  for (int k = 0; k < 2; k++) {
    vec3 kb = modelKnob(model, k);
    vec2 kp = vU - kb.xy;
    float kp2 = dot(kp, kp);
    if (kp2 < kb.z * kb.z) {
      hitK = k;
      hitKb = kb;
      hitKp = kp;
      hitKp2 = kp2;
    }
  }
  if (hitK >= 0) {
    float hitLen = sqrt(hitKp2);
    float hitKr = hitLen / hitKb.z;
    if (cwHash(id + float(hitK) * 5.9) < wearP * 0.08) {
      bent = vec3(0.0);
      plain = false;
      bool shaft = hitKr < 0.18;
      albedo = shaft ? vec3(0.25) : vec3(0.005);
      shine = shaft ? 0.8 : 0.0;
      n = vec3(0.0, 0.0, -1.0);
      open = shaft ? 1.0 : 0.3;
      glowMul = 0.0;
    } else {
      vec2 outD = hitKp / max(hitLen, 1e-5);
      float edge = smoothstep(0.78, 1.0, hitKr);
      float a = rv_atan2(hitKp.y, hitKp.x);
      float knurl = sin(a * 36.0) * smoothstep(0.84, 0.9, hitKr) * (1.0 - smoothstep(0.0005, 0.002, foot));
      vec2 tangent = vec2(-outD.y, outD.x);
      n = normalize(vec3(outD * edge * 1.6 + tangent * knurl * 0.3, -1.0));
      bent = vec3(0.0);
      albedo = fin.wood ? vec3(0.4, 0.37, 0.3) : vec3(0.03);
      shine = 0.9;
      sharp = 40.0;
      open = 1.0;
      plain = false;
      glowMul = 0.6;
      float turn = cwHash(id + float(hitK) * 3.3) * 5.0 - 2.5;
      vec2 pointer = vec2(sin(turn), cos(turn));
      float along = dot(hitKp, pointer);
      float side = abs(dot(hitKp, vec2(-pointer.y, pointer.x)));
      if (along > hitKb.z * 0.25 && along < hitKb.z * 0.8 && side < hitKb.z * 0.06 + foot * 0.5) {
        albedo = fin.wood ? vec3(0.03) : vec3(0.6);
      }
    }
  }

  if (plain) {
    n = normalize(n + bent);
  }
  open *= mix(0.45, 1.0, smoothstep(0.0, 0.3, (vWorldPos.y - vGlowLowY.w) / (2.0 * halfSz.y)));
  vec3 extra = (glowMul > 0.0) ? (vGlowLowY.rgb * glowMul) : vec3(0.0);

  n = normalize(roundedNormal(n, q, halfSz, ax0, ax1, 0.012, foot));
  vec3 c = lit(albedo, n, rd, key, open, shine, sharp, extra) * open;

  float intoDark = 1.0;
  float view = uHead[1].z;
  if (view > 2.5 && view < 3.5) {
    intoDark = exp(-0.12 * max(hT - 3.0, 0.0));
  }
  vec3 outCol = grade(c) * intoDark;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;
  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
