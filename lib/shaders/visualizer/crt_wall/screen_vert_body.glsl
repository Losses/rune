#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#define CW_USES_COVERS 1
#include "../prelude.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
uniform sampler2D uCovers;
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"

layout(location = 0) in vec2 aLocalPos;
layout(location = 2) in vec4 aInstCenterPlinth;
layout(location = 3) in vec4 aInstHalfModel;
layout(location = 4) in vec2 aInstId;
#ifndef RV_LITE
layout(location = 5) in vec4 aInstSlot;
#endif

out vec3 vWorldPos;
out vec2 vSp;
flat out vec4 vScreenInfo;
flat out vec4 vScreenChan;
flat out vec4 vScreenMeta;
flat out vec4 vScreenGlow;
#ifndef RV_LITE
flat out vec4 vSlot;
#endif

void main() {
  vec3 centre = aInstCenterPlinth.xyz;
  float plinth = aInstCenterPlinth.w;
  vec3 halfSz = aInstHalfModel.xyz;
  int model = int(floor(aInstHalfModel.w + 0.5));
  vec2 id = aInstId;

  vec3 low = centre - halfSz;
  vec3 worldPos = vec3(low.x + aLocalPos.x, low.y + plinth + aLocalPos.y, low.z);
  gl_Position = cwProjectWorld(worldPos);

  vec4 scr = modelScreen(model);
  vec2 sh = 0.5 * (scr.zw - scr.xy);
  float corner = modelRound(model) * min(sh.x, sh.y);
  float wearP = rvReadParam(17.0);
  float finAge = ageOfId(id, wearP);
  float tag = cwHash(id + 0.29);

  bool coversPlaying = textureLod(uCovers, vec2(0.0625), 0.0).a > 0.5;
  Screen sc = screenOfFor(id, centre.xy, coversPlaying);
  vec3 glow = (tag < wearP * 0.45) ? screenGlow(sc, screensLight(), coversPlaying) : vec3(0.0);

  vWorldPos = worldPos;
  vSp = aLocalPos - 0.5 * (scr.xy + scr.zw);
  vScreenInfo = vec4(sh.x, sh.y, corner, finAge);
  vScreenChan = vec4(float(sc.chan), sc.seed, float(sc.old_chan), sc.old_seed);
  vScreenMeta = vec4(sc.roll, id.x, id.y, tag);
  vScreenGlow = vec4(glow, coversPlaying ? 1.0 : 0.0);
#ifndef RV_LITE
  vSlot = aInstSlot;
#endif
}
