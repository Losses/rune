#include "prelude.glsl"

// Specialized paletteP == 0 grade shader for Neon Street (100% lossless),
// with optional fused 5-tap log-depth ink outline when RV_FUSE_INK is defined.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

#define RV_NO_STATE 1
#include "state_helpers.glsl"

#ifdef RV_FUSE_INK
uniform sampler2D uStreet;
uniform sampler2D uDepth;

const float LOG_DEPTH_MIN = -2.9957323; // log(0.05)
const float LOG_DEPTH_MAX = 5.5214609;  // log(250.0)

float decodeLogDepth(vec2 uv) {
  float norm = textureLod(uDepth, sat2(uv), 0.0).r;
  return mix(LOG_DEPTH_MIN, LOG_DEPTH_MAX, norm);
}
#else
uniform sampler2D uTrail;
#endif

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uAccent.x) * 0.0;

#ifdef RV_FUSE_INK
  vec3 c = rvDecodeHdr(textureLod(uStreet, uv, 0.0));
  float inkP = rvReadParam(45.0);
  float inkWidth = rvReadParam(46.0);
  vec2 off = inkWidth * invSize;
  float dc = decodeLogDepth(uv);
  float hereDepth = exp(dc);
  float dR = decodeLogDepth(uv + vec2(off.x, 0.0));
  float dL = decodeLogDepth(uv - vec2(off.x, 0.0));
  float dU = decodeLogDepth(uv + vec2(0.0, off.y));
  float dD = decodeLogDepth(uv - vec2(0.0, off.y));
  float jump = max(max(abs(dR - dc), abs(dL - dc)), max(abs(dU - dc), abs(dD - dc)));
  bool nearer = (dR > dc) || (dL > dc) || (dU > dc) || (dD > dc);
  float line = smoothstep(0.08, 0.25, jump) * (nearer ? 1.0 : 0.0) * (1.0 - smoothstep(40.0, 120.0, hereDepth));
  c *= 1.0 - inkP * line;
#else
  vec3 c = rvDecodeHdr(textureLod(uTrail, uv, 0.0));
#endif

  float l = rv_luma(c);
  float coolShadows = rvReadParam(41.0);
  float shadows = 1.0 - smoothstep(0.0, 0.15, l);
  vec3 outCol = c * mix(vec3(1.0), vec3(0.85, 0.9, 1.2), shadows * 0.5 * coolShadows);

  fragColor = rvFinishScene(outCol + keepUniforms, uv);
}
