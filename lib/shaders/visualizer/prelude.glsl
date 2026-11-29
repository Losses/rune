#include <flutter/runtime_effect.glsl>

// Shared math, color, HDR-in-RGBA8, Float24 state unpacking, and WGSL-faithful
// `rv_*` stdlib utilities for Rune visualizer shaders.
// Must remain compatible with Flutter SkSL, ES 2.0/3.0, Vulkan, and Metal
// (no uint, no bitwise ops, no round(), no sampler2D function parameters).

const float PI = 3.14159265358979;
const float TAU = 6.28318530717959;
const float RV_PI = 3.14159265358979;
const float RV_TAU = 6.28318530717959;

float sat(float x) {
  return clamp(x, 0.0, 1.0);
}

vec2 sat2(vec2 x) {
  return clamp(x, vec2(0.0), vec2(1.0));
}

vec3 sat3(vec3 x) {
  return clamp(x, vec3(0.0), vec3(1.0));
}

mat2 rot2(float a) {
  float c = cos(a);
  float s = sin(a);
  return mat2(c, -s, s, c);
}

// WGSL truncating remainder (`%` semantics) for negative numbers.
float rv_mod(float x, float y) {
  float q = x / y;
  return x - y * (sign(q) * floor(abs(q)));
}

vec2 rv_mod2(vec2 x, vec2 y) {
  return vec2(rv_mod(x.x, y.x), rv_mod(x.y, y.y));
}

// ---- Hashes & noise ----

float hash11(float p) {
  p = fract(p * 0.1031);
  p *= p + 33.33;
  p *= p + p;
  return fract(p);
}

float hash21(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * 0.1031);
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.x + p3.y) * p3.z);
}

vec2 hash22(vec2 p) {
  vec3 p3 = fract(vec3(p.xyx) * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yzx + 33.33);
  return fract((p3.xx + p3.yz) * p3.zy);
}

vec3 hash33(vec3 p3) {
  p3 = fract(p3 * vec3(0.1031, 0.1030, 0.0973));
  p3 += dot(p3, p3.yxz + 33.33);
  return fract((p3.xxy + p3.yxx) * p3.zyx);
}

float noise2(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  float a = hash21(i);
  float b = hash21(i + vec2(1.0, 0.0));
  float c = hash21(i + vec2(0.0, 1.0));
  float d = hash21(i + vec2(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float fbm3(vec2 p) {
  float v = 0.0;
  float a = 0.5;
  mat2 m = mat2(0.8, -0.6, 0.6, 0.8);
  for (int i = 0; i < 3; i++) {
    v += a * noise2(p);
    p = m * p * 2.02;
    a *= 0.5;
  }
  return v;
}

float rv_rand1(float x) {
  return hash11(x);
}

float rv_rand2(vec2 p) {
  return hash21(floor(p));
}

float rv_value_noise(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 u = f * f * (3.0 - 2.0 * f);
  float a = rv_rand2(i);
  float b = rv_rand2(i + vec2(1.0, 0.0));
  float c = rv_rand2(i + vec2(0.0, 1.0));
  float d = rv_rand2(i + vec2(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

vec2 rv_gradient(vec2 i) {
  float a = rv_rand2(i) * RV_TAU;
  return vec2(cos(a), sin(a));
}

float rv_noise(vec2 p) {
  vec2 i = floor(p);
  vec2 f = fract(p);
  vec2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
  float a = dot(rv_gradient(i), f);
  float b = dot(rv_gradient(i + vec2(1.0, 0.0)), f - vec2(1.0, 0.0));
  float c = dot(rv_gradient(i + vec2(0.0, 1.0)), f - vec2(0.0, 1.0));
  float d = dot(rv_gradient(i + vec2(1.0, 1.0)), f - vec2(1.0, 1.0));
  return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

float rv_fbm(vec2 p, int octaves) {
  float sum = 0.0;
  float amp = 0.5;
  vec2 q = p;
  for (int i = 0; i < 8; i++) {
    if (i >= octaves) break;
    sum += amp * rv_noise(q);
    q = q * 2.03 + vec2(17.1, 9.3);
    amp *= 0.5;
  }
  return sum;
}

// ---- Shapes (signed distances) ----

float rv_sd_circle(vec2 p, float r) {
  return length(p) - r;
}

float rv_sd_box(vec2 p, vec2 halfSize) {
  vec2 q = abs(p) - halfSize;
  return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0);
}

float rv_sd_round_box(vec2 p, vec2 halfSize, float r) {
  return rv_sd_box(p, halfSize - vec2(r)) - r;
}

float rv_sd_segment(vec2 p, vec2 a, vec2 b) {
  vec2 pa = p - a;
  vec2 ba = b - a;
  float h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-8), 0.0, 1.0);
  return length(pa - ba * h);
}

float rv_band(float x, float a, float b, float aa) {
  if (aa == 0.0) {
    return (x >= a && x <= b) ? 1.0 : 0.0;
  }
  return smoothstep(a - aa, a + aa, x) * smoothstep(b + aa, b - aa, x);
}

vec2 rv_rotate(vec2 p, float a) {
  float c = cos(a);
  float s = sin(a);
  return vec2(c * p.x - s * p.y, s * p.x + c * p.y);
}

// ---- Colour & HDR-in-RGBA8 ----

vec3 srgbToLinear(vec3 c) {
  vec3 low = c / 12.92;
  vec3 high = pow(max((c + 0.055) / 1.055, vec3(0.0)), vec3(2.4));
  return mix(low, high, step(vec3(0.04045), c));
}

vec3 linearToSrgb(vec3 c) {
  c = max(c, vec3(0.0));
  vec3 low = c * 12.92;
  vec3 high = 1.055 * pow(max(c, vec3(0.00001)), vec3(1.0 / 2.4)) - 0.055;
  return sat3(mix(low, high, step(vec3(0.0031308), c)));
}

vec3 rv_srgb_to_linear(vec3 c) {
  return srgbToLinear(max(c, vec3(0.0)));
}

vec3 rv_linear_to_srgb(vec3 c) {
  return linearToSrgb(c);
}

float rv_luma(vec3 c) {
  return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec3 rv_linear_to_oklab(vec3 c) {
  float l = 0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b;
  float m = 0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b;
  float s = 0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b;
  vec3 lms = pow(max(vec3(l, m, s), vec3(0.0)), vec3(1.0 / 3.0));
  return vec3(
    0.2104542553 * lms.x + 0.7936177850 * lms.y - 0.0040720468 * lms.z,
    1.9779984951 * lms.x - 2.4285922050 * lms.y + 0.4505937099 * lms.z,
    0.0259040371 * lms.x + 0.7827717662 * lms.y - 0.8086757660 * lms.z
  );
}

vec3 rv_oklab_to_linear(vec3 c) {
  float l = c.x + 0.3963377774 * c.y + 0.2158037573 * c.z;
  float m = c.x - 0.1055613458 * c.y - 0.0638541728 * c.z;
  float s = c.x - 0.0894841775 * c.y - 1.2914855480 * c.z;
  vec3 lms = vec3(l * l * l, m * m * m, s * s * s);
  return vec3(
    4.0767416621 * lms.x - 3.3077115913 * lms.y + 0.2309699292 * lms.z,
    -1.2684380046 * lms.x + 2.6097574011 * lms.y - 0.3413193965 * lms.z,
    -0.0041960863 * lms.x - 0.7034186147 * lms.y + 1.7076147010 * lms.z
  );
}

vec3 rv_hue_rotate(vec3 c, float a) {
  vec3 lab = rv_linear_to_oklab(c);
  return max(rv_oklab_to_linear(vec3(lab.x, rv_rotate(lab.yz, a))), vec3(0.0));
}

// Faithful AgX display transform + Wrensch agxLook (matching HEAD post.wgsl).
vec3 rv_agx(vec3 c, float contrast, float saturation) {
  mat3 inset = mat3(
    0.842479062253094, 0.0423282422610123, 0.0423756549057051,
    0.0784335999999992, 0.878468636469772, 0.0784336,
    0.0792237451477643, 0.0791661274605434, 0.879142973793104
  );
  mat3 outset = mat3(
    1.19687900512017, -0.0528968517574562, -0.0529716355144438,
    -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
    -0.0990297440797205, -0.0989611768448433, 1.15107367264116
  );
  float minEv = -12.47393;
  float maxEv = 4.026069;
  vec3 x = inset * max(c, vec3(0.0));
  x = clamp(log2(max(x, vec3(1e-10))), vec3(minEv), vec3(maxEv));
  x = (x - minEv) / (maxEv - minEv);
  vec3 x2 = x * x;
  vec3 x4 = x2 * x2;
  x = 15.5 * x4 * x2 - 40.14 * x4 * x + 31.96 * x4 - 6.868 * x2 * x + 0.4298 * x2 + 0.1191 * x - 0.00232;
  float l = rv_luma(x);
  x = pow(max(x, vec3(0.0)), vec3(contrast));
  x = vec3(l) + saturation * (x - vec3(l));
  return clamp(outset * x, vec3(0.0), vec3(1.0));
}

// Reinhard-sqrt HDR compression for opaque RGBA8 intermediate buffers.
vec4 rvEncodeHdr(vec3 c) {
  vec3 x = max(c, vec3(0.0));
  return vec4(sqrt(x / (x + vec3(1.0))), 1.0);
}

vec3 rvDecodeHdr(vec4 p) {
  vec3 y = clamp(p.rgb, vec3(0.0), vec3(0.996));
  vec3 y2 = y * y;
  return y2 / max(vec3(1.0) - y2, vec3(1e-4));
}

// ---- Rhythm & sections ----

float rv_pulse(float phase, float sharpness) {
  return exp(-fract(phase) * sharpness);
}

float rv_decay(float t, float halfLife) {
  return exp2(-max(t, 0.0) / max(halfLife, 1e-4));
}

float rv_beat_pulse(float clockVal, float sharpness) {
  return rv_pulse(clockVal, sharpness);
}

float rv_label_hash(float label, int k) {
  int k3 = k / 3;
  int m = k - k3 * 3;
  float multiplier = m == 0 ? 0.6180339 : (m == 1 ? 0.7548777 : 0.5698403);
  return fract((label + 1.0) * multiplier + float(k3) * 0.3141593);
}

// ---- 256x256 Float24 state unpacking ----

float rvUnpackFloat24(vec4 px) {
  float r = floor(px.r * 255.0 + 0.5);
  float g = floor(px.g * 255.0 + 0.5);
  float b = floor(px.b * 255.0 + 0.5);
  float s = r >= 128.0 ? -1.0 : 1.0;
  float expBiased = r >= 128.0 ? (r - 128.0) : r;
  if (expBiased < 0.5) {
    return 0.0;
  }
  float expVal = expBiased - 63.0;
  float mant = (g * 256.0 + b) / 65536.0;
  return s * (1.0 + mant) * exp2(expVal);
}

// SkSL forbids sampler2D parameters in functions, so state reads are macros.
#define rvReadTexel(stateTex, col, row) rvUnpackFloat24(texture((stateTex), vec2((floor((col) + 0.001) + 0.5) / 256.0, (floor((row) + 0.001) + 0.5) / 256.0)))
#define rvReadStateIdx(stateTex, idx) rvReadTexel((stateTex), floor((idx) + 0.001) - floor(((idx) + 0.001) / 256.0) * 256.0, 4.0 + floor(((idx) + 0.001) / 256.0))
#define rvReadStateF(idx) rvReadStateIdx(uState, (idx))
#define rvReadStateV2(idx) vec2(rvReadStateIdx(uState, (idx)), rvReadStateIdx(uState, (idx) + 1.0))
#define rvReadStateV3(idx) vec3(rvReadStateIdx(uState, (idx)), rvReadStateIdx(uState, (idx) + 1.0), rvReadStateIdx(uState, (idx) + 2.0))
#define rvReadStateV4(idx) vec4(rvReadStateIdx(uState, (idx)), rvReadStateIdx(uState, (idx) + 1.0), rvReadStateIdx(uState, (idx) + 2.0), rvReadStateIdx(uState, (idx) + 3.0))

#define rvReadMusic(idx) rvReadTexel(uState, 128.0 + clamp((idx), 0.0, 63.0), 0.0)
#define rvReadInput(idx) rvReadTexel(uState, clamp((idx), 0.0, 31.0), 1.0)
#define rvReadParam(idx) rvReadTexel(uState, clamp((idx), 0.0, 127.0), 2.0)
#define rvReadShot(idx) rvReadTexel(uState, 64.0 + clamp((idx), 0.0, 15.0), 1.0)
#define rvReadLook(idx) rvReadTexel(uState, 80.0 + clamp((idx), 0.0, 7.0), 1.0)
#define rvReadPost(idx) rvReadTexel(uState, 88.0 + clamp((idx), 0.0, 23.0), 1.0)
#define rvReadCore(idx) rvReadTexel(uState, 112.0 + clamp((idx), 0.0, 31.0), 1.0)
#define rvReadSpectrum(u) max(rvReadTexel(uState, clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0), 0.0)
#define rvReadWaveform(u) rvReadTexel(uState, 64.0 + clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0)

// Legacy aliases kept for placeholder shaders during scene migration
#define readSpectrum(stateTex, t) max(rvReadTexel((stateTex), clamp(floor(sat(t) * 63.0 + 0.5), 0.0, 63.0), 0.0), 0.0)
#define readWaveform(stateTex, t) rvReadTexel((stateTex), 64.0 + clamp(floor(sat(t) * 63.0 + 0.5), 0.0, 63.0), 0.0)
#define readInput(stateTex, idx) rvReadTexel((stateTex), clamp((idx), 0.0, 31.0), 1.0)
#define readParam(stateTex, idx) rvReadTexel((stateTex), clamp((idx), 0.0, 127.0), 2.0)
#define readShot(stateTex, idx) rvReadTexel((stateTex), 64.0 + clamp((idx), 0.0, 15.0), 1.0)
#define readLook(stateTex, idx) rvReadTexel((stateTex), 80.0 + clamp((idx), 0.0, 7.0), 1.0)
