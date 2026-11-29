#version 460 core
#include "prelude.glsl"

// 1:1 GLSL port of HEAD:visualizer/scenes/crt-wall/scope.wgsl.

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;

uniform sampler2D uState;
#include "state_helpers.glsl"
uniform sampler2D uPrevScopeBuf;

const int POINTS = 96;
const int SCOPE_RUNS = 12;

vec2 stStereoPt(int i) {
  return rvReadStateV2(244.0 + float(i) * 2.0);
}

vec4 stScopeRun(int r) {
  return rvReadStateV4(436.0 + float(r) * 4.0);
}

vec2 stWavePt(int i) {
  return rvReadStateV2(484.0 + float(i) * 2.0);
}

void main() {
  vec2 uv = FlutterFragCoord().xy / max(uSize, vec2(1.0));
  float keepUniforms = (uAudio.x + uBeat.x + uTierInfo.x + uAccent.x) * 0.0;

  bool rightHalf = uv.x >= 0.5;
  vec2 a = vec2(fract(uv.x * 2.0) * 2.0 - 1.0, 1.0 - uv.y * 2.0);
  float w = 4.0 / max(uSize.y, 1.0);
  float reach = 6.0 * w;
  float d = 1e9;

  if (!rightHalf) {
    for (int r = 0; r < SCOPE_RUNS; r++) {
      vec4 bounds = stScopeRun(r);
      if (a.x >= bounds.x - reach && a.y >= bounds.y - reach && a.x <= bounds.z + reach && a.y <= bounds.w + reach) {
        int baseIdx = r * 8;
        vec2 p0 = stStereoPt(baseIdx);
        for (int k = 1; k <= 8; k++) {
          int i = baseIdx + k;
          if (i >= POINTS) break;
          vec2 p1 = stStereoPt(i);
          d = min(d, rv_sd_segment(a, p0, p1));
          p0 = p1;
        }
      }
    }
  } else {
    float per = 0.5 * float(POINTS - 1);
    int first = int(clamp(floor((a.x - reach + 1.0) * per), 0.0, float(POINTS - 1)));
    int end = int(clamp(ceil((a.x + reach + 1.0) * per) + 1.0, 1.0, float(POINTS)));
    vec2 lastP = vec2(0.0);
    for (int k = 0; k < 64; k++) {
      int i = first + k;
      if (i >= end) break;
      vec2 p = stWavePt(i);
      if (k > 0) {
        d = min(d, rv_sd_segment(a, lastP, p));
      }
      lastP = p;
    }
  }

  float beam = exp(-d * d / max(w * w, 1e-8));
  float before = texture(uPrevScopeBuf, uv).r;
  float persist = max(rvReadParam(14.0), 0.01);
  float keep = (uTierInfo.x < 0.5) ? 0.0 : exp(-uTimeInfo.y / persist);
  fragColor = vec4(sat(max(beam, before * keep)) + keepUniforms, 0.0, 0.0, 1.0);
}
