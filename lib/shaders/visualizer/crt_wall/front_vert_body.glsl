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

layout(location = 0) in vec3 aLocalPos;
layout(location = 2) in vec4 aInstCenterPlinth;
layout(location = 3) in vec4 aInstHalfModel;
layout(location = 4) in vec2 aInstId;
#ifndef RV_LITE
layout(location = 5) in vec4 aInstSlot;
#endif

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
  int model = int(floor(aInstHalfModel.w + 0.5));
  vec2 id = aInstId;

  vec3 low = centre - halfSz;
  float yLocal = aLocalPos.y + plinth * (1.0 - aLocalPos.z);
  vec3 worldPos = vec3(low.x + aLocalPos.x, low.y + yLocal, low.z);
  gl_Position = cwProjectWorld(worldPos);

  float wearP = rvReadParam(17.0);
  Finish fin = finishOfFor(model, id, wearP);
  bool coversPlaying = textureLod(uCovers, vec2(0.0625), 0.0).a > 0.5;
  Screen sc = screenOfFor(id, centre.xy, coversPlaying);
  vec3 glow = screenGlow(sc, screensLight(), coversPlaying);

  vWorldPos = worldPos;
  vU = vec2(aLocalPos.x, yLocal - plinth);
  vQ = worldPos.xy - centre.xy;
  vHalfModelAge = vec4(halfSz.x, halfSz.y, float(model), fin.age);
  vFinAlbedoShine = vec4(fin.albedo, fin.shine);
  vFinSharpWoodId = vec4(fin.sharp, fin.wood ? 1.0 : 0.0, id.x, id.y);
  vGlowLowY = vec4(glow, low.y);
#ifndef RV_LITE
  vSlot = aInstSlot;
#endif
}
