#define RV_VERTEX_SHADER 1
#define RV_NO_STATE 1
#include "../prelude.glsl"

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
#include "../state_helpers.glsl"
#include "../crt_wall_common.glsl"
#include "rast_common.glsl"

layout(location = 0) in vec2 aLocalPos;
layout(location = 2) in vec4 aInstCenterPlinth;
layout(location = 3) in vec4 aInstHalfModel;
layout(location = 4) in vec4 aInstIdMeta;
#ifndef RV_LITE
layout(location = 5) in vec4 aInstSlot;
#endif
layout(location = 7) in vec4 aInstFinSharpWoodAge;
layout(location = 8) in vec4 aInstScreenChan;
layout(location = 9) in vec4 aInstScreenGlow;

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

  vec3 low = centre - halfSz;
  vec3 worldPos = vec3(low.x + aLocalPos.x, low.y + plinth + aLocalPos.y, low.z);
  gl_Position = cwProjectWorld(worldPos);

  vec4 scr = modelScreen(model);
  vec2 sh = 0.5 * (scr.zw - scr.xy);
  float corner = modelRound(model) * min(sh.x, sh.y);

  vWorldPos = worldPos;
  vSp = aLocalPos - 0.5 * (scr.xy + scr.zw);
  vScreenInfo = vec4(sh.x, sh.y, corner, aInstFinSharpWoodAge.z);
  vScreenChan = aInstScreenChan;
  vScreenMeta = vec4(aInstIdMeta.z, aInstIdMeta.x, aInstIdMeta.y, aInstIdMeta.w);
  vScreenGlow = vec4(aInstScreenGlow.xyz * aInstScreenGlow.w, aInstFinSharpWoodAge.w);
#ifndef RV_LITE
  vSlot = aInstSlot;
#endif
}
