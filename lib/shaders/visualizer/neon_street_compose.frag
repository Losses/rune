#version 460 core
#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/neon-street/{ink.wgsl,compose.wgsl}.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
uniform sampler2D uStreet;
uniform sampler2D uDepth;
uniform sampler2D uPrevTrail;

const float LOG_DEPTH_MIN = -2.9957323; // log(0.05)
const float LOG_DEPTH_MAX = 5.5214609;  // log(250.0)

float decodeDepthRaw(vec2 uv) {
  vec4 dpx = texture(uDepth, sat2(uv));
  float hi = floor(dpx.r * 255.0 + 0.5);
  float lo = floor(dpx.g * 255.0 + 0.5);
  float norm = (hi * 256.0 + lo) / 65535.0;
  float logD = mix(LOG_DEPTH_MIN, LOG_DEPTH_MAX, norm);
  return exp(logD);
}

void main() {
  vec2 invSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invSize;
  float keepUniforms = (uTimeInfo.x + uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  vec3 now = rvDecodeHdr(texture(uStreet, uv));
  float inkP = rvReadParam(45.0);
  float inkWidth = rvReadParam(46.0);
  float blurP = rvReadParam(33.0);
  float view = rvReadStateF(7.0);
  float stClear = rvReadStateF(12.0);

  if (inkP > 0.0) {
    vec2 off = inkWidth * invSize;
    float hereDepth = decodeDepthRaw(uv);
    float c = log(max(hereDepth, 0.05));
    float dR = log(max(decodeDepthRaw(uv + vec2(off.x, 0.0)), 0.05));
    float dL = log(max(decodeDepthRaw(uv - vec2(off.x, 0.0)), 0.05));
    float dU = log(max(decodeDepthRaw(uv + vec2(0.0, off.y)), 0.05));
    float dD = log(max(decodeDepthRaw(uv - vec2(0.0, off.y)), 0.05));
    float jump = max(max(abs(dR - c), abs(dL - c)), max(abs(dU - c), abs(dD - c)));
    bool nearer = (dR > c) || (dL > c) || (dU > c) || (dD > c);
    float line = smoothstep(0.08, 0.25, jump) * (nearer ? 1.0 : 0.0) * (1.0 - smoothstep(40.0, 120.0, hereDepth));
    now *= 1.0 - inkP * line;
  }

  float keep = blurP * (1.0 - stClear) * ((view == 3.0 || view == 7.0) ? 0.3 : 1.0);
  if (keep > 0.0) {
    vec3 before = rvDecodeHdr(texture(uPrevTrail, uv));
    float dt = min(uTimeInfo.y, 0.05);
    now = mix(now, before, pow(keep, dt * 60.0));
  }

  fragColor = rvEncodeHdr(now + keepUniforms);
}
