#version 460 core
#define RV_NO_STATE 1
#include "../prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec4 uTimeInfo;
uniform vec4 uAudio;
uniform vec4 uBeat;
uniform vec4 uTierInfo;
uniform vec4 uAccent;
uniform sampler2D uCrests;
#include "../state_helpers.glsl"
#include "rast_common.glsl"
#include "material_common.glsl"

in vec3 vLocalPos;
in vec3 vLocalNormal;
in vec3 vWorldRel;
flat in vec3 vRx;
flat in vec3 vRy;
flat in vec3 vRz;
flat in vec3 vMeta; // (sz, ry.w, rz.w)

vec3 lacquerColour(float k) {
  return (k > 1.5) ? stCol(14) : ((k > 0.5) ? stCol(13) : stCol(12));
}

vec3 leafColour(float k) {
  return (k > 0.5) ? stCol(16) : stCol(15);
}

vec2 sideDir(float k, float n) {
  float a = (k * 2.0 + 1.0) * 3.14159265 / max(n, 1.0);
  return vec2(cos(a), sin(a));
}

vec3 faceReachHex(vec2 q) {
  vec3 best = vec3(0.0);
  for (int ki = 0; ki < 3; ki++) {
    vec2 u = sideDir(float(ki), 6.0);
    float o = dot(q, u);
    if (abs(o) > best.x) {
      best = vec3(abs(o), u * sign(o));
    }
  }
  return best;
}

float crestTurn(int k) {
  if (k == 0 || k == 7) return 6.2831853 / 3.0;
  if (k == 1 || k == 4 || k == 11) return 6.2831853 / 4.0;
  if (k == 2 || k == 3) return 6.2831853 / 6.0;
  if (k == 5) return 6.2831853 / 5.0;
  if (k == 6) return 0.0;
  if (k == 8) return 6.2831853 / 8.0;
  return 6.2831853 / 2.0;
}

float bandCov(float r, float a, float b, float f) {
  return smoothstep(a - f * 0.5, a + f * 0.5, r) * (1.0 - smoothstep(b - f * 0.5, b + f * 0.5, r));
}

void main() {
  float t = length(vWorldRel);
  vec3 d = vWorldRel / max(t, 1e-6);
  float far = smoothstep(55.0, 95.0, t);
  float pixel = 1.0 / (ET_FOCAL * max(uSize.y, 1.0));
  vec3 q = vLocalPos;
  vec3 nl = vLocalNormal;
  float sz = vMeta.x;
  float ryW = vMeta.y;
  float rzW = vMeta.z;

  vec3 body = lacquerColour(mod(ryW, 8.0));
  mat3 toWorld = mat3(vRx, vRy, vRz);
  vec3 col;
  if (abs(nl.z) < 0.5) {
    float z = q.z / THICK;
    float bend = sign(z) * smoothstep(0.4, 1.0, abs(z)) * 1.2;
    col = shadeMaterial(body, normalize(toWorld * normalize(nl + vec3(0.0, 0.0, bend))), d, 0.0);
  } else {
    vec3 gold = leafColour(floor(ryW / 8.0));
    vec3 reach = faceReachHex(q.xy);
    float edge = smoothstep(0.93, 1.0, reach.x);
    vec3 n = normalize(toWorld * normalize(vec3(q.xy * 0.12 + reach.yz * edge * 1.4, nl.z)));
    float f = max(t * pixel / max(sz, 1e-4) / max(abs(dot(n, d)), 0.25), 0.002);
    float cover = max(bandCov(reach.x, FRAME_OUT.x, FRAME_OUT.y, f), bandCov(reach.x, FRAME_IN.x, FRAME_IN.y, f));
    float k = mod(floor(rzW + 0.5), 16.0);
    int ki = int(clamp(floor(k + 0.1), 0.0, 11.0));
    float way = (rzW >= 16.0) ? 1.0 : -1.0;
    float a = ET_TURN * crestTurn(ki) * way;
    vec2 cq = q.xy / CREST_R;
    if (nl.z > 0.0) {
      cq.x = -cq.x;
    }
    float ca = cos(a);
    float sa = sin(a);
    cq = vec2(cq.x * ca - cq.y * sa, cq.x * sa + cq.y * ca);
    if (dot(cq, cq) < 1.3) {
      vec2 cell = vec2(mod(k, 4.0), floor(k / 4.0));
      vec2 uv = clamp(vec2(0.5 + cq.x * 0.43, 0.5 - cq.y * 0.43), vec2(0.002), vec2(0.998));
      float px = max(f / CREST_R * 0.43 * 256.0, 1.0);
      float v = textureLod(uCrests, (cell + uv) / 4.0, 0.0).r;
      cover = max(cover, smoothstep(-0.5 * px, 0.5 * px, (v - 0.5) * 32.0));
    }
    col = mix(shadeMaterial(body, n, d, 0.0), shadeMaterial(gold, n, d, 1.0), cover);
  }
  fragColor = vec4(col, 1.0 - far);
}
