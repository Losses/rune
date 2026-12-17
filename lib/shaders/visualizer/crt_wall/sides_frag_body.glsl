#ifdef RV_LITE
#define RV_NO_STATE 1
#else
#define CW_USES_COVERS 1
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
#ifndef RV_LITE
uniform sampler2D uCovers;
#endif
uniform sampler2D uPlastic;
uniform sampler2D uPlasticTone;
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"
#include "cabinet_skin.glsl"

in vec3 vWorldPos;
in vec3 vQ;
flat in vec3 vNormal;
flat in vec4 vHalfSzAge;
flat in vec4 vFinAlbedoShine;
flat in vec4 vFinSharpWoodId;
#ifndef RV_LITE
flat in vec4 vSlot;

struct NeighborSet {
  vec3 centre;
  vec3 halfSz;
  int model;
  vec2 id;
  bool on;
  float plinth;
};

NeighborSet neighborSetFromPlan(float x, float y) {
  float b = floor(x / BAY);
  float lift = bayLift(b);
  float kb = floor((y - lift) / BLOCK);
  int row = -1;
  Bay bay = plannedBay(b, kb, lift, row);
  Column c = columnIn(bay, b, kb, x, row);
  Pile pile = plannedPile(row, c);
  float gaps = rvReadParam(15.0);

  NeighborSet s;
  s.centre = vec3(0.0);
  s.halfSz = vec3(0.0);
  s.model = 0;
  s.id = vec2(0.0);
  s.on = false;
  s.plinth = 0.0;
  int cnt = pileCount(pile);
  if (cnt == 0 || y < pile.yA.x) {
    return s;
  }
  float end = pileY(pile, cnt);
  if (y >= end) {
    return s;
  }
  float fc = float(cnt);
  vec4 gA = step(pile.yA, vec4(y)) * step(vec4(1.0, 2.0, 3.0, 4.0), vec4(fc)) * vec4(0.0, 1.0, 1.0, 1.0);
  vec4 gB = step(pile.yB, vec4(y)) * step(vec4(5.0, 6.0, 7.0, 8.0), vec4(fc)) * vec4(1.0, 1.0, 1.0, 0.0);
  int j = int(dot(gA, vec4(1.0)) + dot(gB, vec4(1.0)));
  float y0 = pileY(pile, j);
  int model = pileModel(pile, j);
  vec3 m = sizeOf(model);
  s.model = model;
  s.id = vec2(c.id, floor(y0 * 7.0));
  s.on = cwHash(s.id + 0.37) >= gaps;
  float room = c.x1 - c.x0 - SIDE_GAP - m.x;
  float side = floor(cwHash(s.id + 0.71) * 3.0) * 0.5;
  float sx = c.x0 + 0.5 * SIDE_GAP + room * side + 0.5 * m.x;
  float depth = m.z + pile.push + 0.08 * cwHash(s.id + 0.93);
  float height = m.y + pile.plinth;
  s.plinth = pile.plinth;
  s.centre = vec3(sx, y0 + 0.5 * height, -0.5 * depth);
  s.halfSz = vec3(0.5 * m.x, 0.5 * height, 0.5 * depth);
  return s;
}

vec3 calcSpillRast(vec3 p, vec3 n, vec3 centre, vec3 halfSz, float sLight) {
  NeighborSet o = neighborSetFromPlan(centre.x + sign(n.x) * (halfSz.x + 0.08), p.y);
  if (!o.on) {
    return vec3(0.0);
  }
  vec4 scr = modelScreen(o.model);
  vec3 low = o.centre - o.halfSz + vec3(0.0, o.plinth, 0.0);
  vec3 mid = vec3(low.x + 0.5 * (scr.x + scr.z), low.y + 0.5 * (scr.y + scr.w), low.z);
  vec3 l = mid - p;
  float r2 = dot(l, l);
  float r = sqrt(r2);
  float cosIn = max(dot(n, l / max(r, 1e-5)), 0.0);
  float cosOut = max(l.z / max(r, 1e-5), 0.0);
  float area = (scr.z - scr.x) * (scr.w - scr.y);
  bool coversPlaying = textureLod(uCovers, vec2(0.0625), 0.0).a > 0.5;
  Screen osc = screenOfFor(o.id, o.centre.xy, coversPlaying);
  return screenGlow(osc, sLight, coversPlaying) * area * cosIn * cosOut / (PI * r2 + 0.02) * rvReadParam(23.0);
}
#endif

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  vec3 toP = vWorldPos - uHead[0].xyz;
  float hT = length(toP);
  vec3 rd = toP / max(hT, 1e-6);
  vec3 faceN = vNormal;
  vec3 ax0;
  vec3 ax1;
  faceAxes(faceN, ax0, ax1);

  vec3 halfSz = vHalfSzAge.xyz;
  Finish fin;
  fin.albedo = vFinAlbedoShine.rgb;
  fin.shine = vFinAlbedoShine.w;
  fin.sharp = vFinSharpWoodId.x;
  fin.wood = vFinSharpWoodId.y > 0.5;
  fin.age = vHalfSzAge.w;
  vec2 id = vFinSharpWoodId.zw;

  float pixel = uHead[13].w / max(uSize.y, 1.0);
  float foot = hT * pixel / max(abs(dot(faceN, rd)), 0.2);
  float quality = rvReadCore(24.0);
#ifdef RV_LITE
  float key = (dot(faceN, KEY_DIR) <= 0.0) ? 0.0 : samplePool(vWorldPos);
#else
  float key = keylit(vWorldPos, faceN, 1, vSlot) * samplePool(vWorldPos);
#endif

  Skin k0 = getSkinRast(vWorldPos, vQ, halfSz, faceN, ax0, ax1, id, fin, foot, quality);
  vec3 n = k0.n;
  vec3 albedo = k0.albedo;
  float open = k0.open;
  float shine = fin.shine * k0.dull;
  float sharp = fin.sharp;

  float behind = vQ.z + halfSz.z;
  float seam = 1.0 - smoothstep(0.0, max(0.0015, foot), abs(behind - 0.035));
  open *= 1.0 - 0.7 * seam * (fin.wood ? 0.0 : 1.0);
  float deep = sat(-vWorldPos.z / (2.0 * halfSz.z));
  open *= mix(0.35, 1.0, 1.0 - deep);

  vec3 extra = vec3(0.0);
#ifndef RV_LITE
  if (abs(faceN.x) > 0.5 && !rvLowQuality(quality)) {
    vec3 centre = vWorldPos - vQ;
    extra = calcSpillRast(vWorldPos, faceN, centre, halfSz, screensLight());
  }
#endif

  n = normalize(roundedNormal(n, vQ, halfSz, ax0, ax1, 0.012, foot));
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
