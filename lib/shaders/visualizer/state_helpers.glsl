// Shared state lookups and T0/T1 local tone-map finisher.
// Included immediately after `uniform sampler2D uState;` in every scene shader,
// so the two uniform arrays below always start at float 22, right after the
// standard uniforms (`kSceneFrameUniformOffset` in shader_graph_renderer.dart).
// A shader that reads no state texture defines `RV_NO_STATE` before including
// this file and declares no `uState`: the texture readers below are left out,
// while the uniform arrays and their macros keep the same layout.
//
// Per-frame data and the leading scene state floats arrive as uniform arrays:
// a uniform read is one load, while a state texel costs a texture fetch plus a
// Float24 decode. SkSL accepts an array subscript only when it is a literal, a
// loop index, or arithmetic of the two, so these reads are macros and must be
// called that way; impellerc rejects anything else at build time. State that is
// found through data (tile lists, ids, plan rows) comes from `uState`.

// Params 0..127, inputs 128..159, shot 160..175, look 176..183, post 184..207,
// core scalars 208..239 (`kSceneFrameFloats` in shader_graph_renderer.dart).
uniform vec4 uFrame[60];
// Scene state floats 0..543 (`kSceneHeadFloats` in shader_graph_renderer.dart).
uniform vec4 uHead[136];

// T0 and T1 (frame quality below 0.6) take the scenes' low-detail paths. The
// lite shaders run only there, so they fold the test to `true` at compile time
// and drop the code for higher tiers; `rvLowOnly` lets code with no quality at
// hand skip paths that only higher tiers reach.
#ifdef RV_LITE
#define rvLowQuality(q) true
const bool rvLowOnly = true;
#else
#define rvLowQuality(q) ((q) < 0.6)
const bool rvLowOnly = false;
#endif

#define RV_FRAME(i) uFrame[(i) / 4][(i) - 4 * ((i) / 4)]
#define rvReadParam(idx) RV_FRAME(int(idx))
#define rvReadInput(idx) RV_FRAME(128 + int(idx))
#define rvReadShot(idx) RV_FRAME(160 + int(idx))
#define rvReadLook(idx) RV_FRAME(176 + int(idx))
#define rvReadPost(idx) RV_FRAME(184 + int(idx))
#define rvReadCore(idx) RV_FRAME(208 + int(idx))

// Scene state float `i` (`i < 544`). Vec4-aligned blocks read `uHead[i / 4]`
// directly, which is a single load.
#define rvHeadF(i) uHead[(i) / 4][(i) - 4 * ((i) / 4)]
#define rvHeadV2(i) vec2(rvHeadF(i), rvHeadF((i) + 1))
#define rvHeadV3(i) vec3(rvHeadF(i), rvHeadF((i) + 1), rvHeadF((i) + 2))

#ifndef RV_NO_STATE
float rvReadTexelFn(float col, float row) {
  vec2 uv = vec2(
    (floor(col + 0.001) + 0.5) / 256.0,
    (floor(row + 0.001) + 0.5) / max(uTierInfo.w, 32.0)
  );
  return rvUnpackFloat24(texture(uState, uv));
}

float rvReadStateF(float idx) {
  float k = floor(idx + 0.001);
  float r = floor(k / 256.0);
  return rvReadTexelFn(k - r * 256.0, 4.0 + r);
}

vec2 rvReadStateV2(float idx) {
  return vec2(rvReadStateF(idx), rvReadStateF(idx + 1.0));
}

vec3 rvReadStateV3(float idx) {
  return vec3(rvReadStateF(idx), rvReadStateF(idx + 1.0), rvReadStateF(idx + 2.0));
}

vec4 rvReadStateV4(float idx) {
  return vec4(
    rvReadStateF(idx),
    rvReadStateF(idx + 1.0),
    rvReadStateF(idx + 2.0),
    rvReadStateF(idx + 3.0)
  );
}

float rvReadMusic(float idx) { return rvReadTexelFn(128.0 + clamp(idx, 0.0, 63.0), 0.0); }
float rvReadSpectrum(float u) { return max(rvReadTexelFn(clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0), 0.0); }
float rvReadWaveform(float u) { return rvReadTexelFn(64.0 + clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0); }
#endif

// T0/T1 (uTierInfo.x < 1.5): apply AgX tone-mapping, vignette, and IGN
// dithering directly so cross-pass HDR encoding and composite.frag can be
// skipped. T2/T3 (uTierInfo.x >= 1.5): encode linear HDR into RGBA8.
vec4 rvFinishScene(vec3 linearCol, vec2 uv) {
#ifdef RV_LITE
  float exposure = rvReadPost(0.0);
  float vignette = rvReadPost(5.0);
  float contrast = max(rvReadPost(7.0), 0.1);
  float saturation = rvReadPost(8.0);
  vec3 display = rv_agx(linearCol * exp2(exposure), contrast, saturation);
  if (vignette > 0.001) {
    float corner = length((uv - 0.5) * vec2(1.0, 0.8)) * 1.6;
    display *= 1.0 - vignette * smoothstep(0.35, 1.0, corner);
  }
  float ign = fract(52.9829189 * fract(dot(FlutterFragCoord().xy, vec2(0.06711056, 0.00583715))));
  return vec4(sat3(display + (ign - 0.5) / 255.0), 1.0);
#else
  if (uTierInfo.x < 1.5) {
    float exposure = rvReadPost(0.0);
    float vignette = rvReadPost(5.0);
    float contrast = max(rvReadPost(7.0), 0.1);
    float saturation = rvReadPost(8.0);
    vec3 display = rv_agx(linearCol * exp2(exposure), contrast, saturation);
    if (vignette > 0.001) {
      float corner = length((uv - 0.5) * vec2(1.0, 0.8)) * 1.6;
      display *= 1.0 - vignette * smoothstep(0.35, 1.0, corner);
    }
    float ign = fract(52.9829189 * fract(dot(FlutterFragCoord().xy, vec2(0.06711056, 0.00583715))));
    return vec4(sat3(display + (ign - 0.5) / 255.0), 1.0);
  }
  return rvEncodeHdr(linearCol);
#endif
}
