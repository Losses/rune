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

layout(location = 0) in vec3 aLocalPos;
layout(location = 2) in vec4 aInstCenterPlinth;
layout(location = 3) in vec4 aInstHalfModel;
layout(location = 4) in vec4 aInstIdMeta;
#ifndef RV_LITE
layout(location = 5) in vec4 aInstSlot;
#endif
layout(location = 6) in vec4 aInstFinAlbedoShine;
layout(location = 7) in vec4 aInstFinSharpWoodAge;
layout(location = 9) in vec4 aInstScreenGlow;

out vec3 vWorldPos;
out vec2 vU;
out vec2 vQ;
flat out vec4 vHalfModelAge;
flat out vec4 vFinAlbedoShine;
flat out vec4 vFinSharpWoodId;
flat out vec4 vGlowLowY;
#ifndef RV_LITE
flat out vec4 vSlot;
#endif

void main() {
  vec3 centre = aInstCenterPlinth.xyz;
  float plinth = aInstCenterPlinth.w;
  vec3 halfSz = aInstHalfModel.xyz;

  vec3 low = centre - halfSz;
  float yLocal = aLocalPos.y + plinth * (1.0 - aLocalPos.z);
  vec3 worldPos = vec3(low.x + aLocalPos.x, low.y + yLocal, low.z);
  gl_Position = cwProjectWorld(worldPos);

  vWorldPos = worldPos;
  vU = vec2(aLocalPos.x, yLocal - plinth);
  vQ = worldPos.xy - centre.xy;
  vHalfModelAge = vec4(halfSz.x, halfSz.y, aInstHalfModel.w, aInstFinSharpWoodAge.z);
  vFinAlbedoShine = aInstFinAlbedoShine;
  vFinSharpWoodId = vec4(aInstFinSharpWoodAge.x, aInstFinSharpWoodAge.y, aInstIdMeta.x, aInstIdMeta.y);
  vGlowLowY = vec4(aInstScreenGlow.xyz, low.y);
#ifndef RV_LITE
  vSlot = aInstSlot;
#endif
}
