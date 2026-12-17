// Per-frame uniform arrays (`uFrame`, `uHead`) and scalar accessor macros.
// Included directly by vertex and `RV_NO_STATE` fragment shaders so they do
// not pull in `uState` texture fetch helpers or fragment-only tone-mappers.

// Params 0..127, inputs 128..159, shot 160..175, look 176..183, post 184..207,
// core scalars 208..239 (`kSceneFrameFloats` in scene_uniforms.dart).
uniform vec4 uFrame[60];
// Scene state floats 0..543 (`kSceneHeadFloats` in scene_uniforms.dart).
uniform vec4 uHead[136];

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
