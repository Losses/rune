#version 460 core
#include "prelude.glsl"

layout(location = 0) out vec4 fragColor;

uniform vec2 uSize;
uniform vec2 uSceneSize;
uniform vec4 uPostA;       // x=exposure, y=bloomIntensity, z=vignette, w=saturation
uniform vec4 uPostB;       // x=contrast, y=grain, z=rcasStrength, w=chromatic
uniform vec4 uTransA;      // x=kind(-1 none), y=progress, z=seed, w=hasCover
uniform vec4 uTransColor;  // rgba transition tint/flash color
uniform vec4 uTransCutin;  // x=seconds, y=bandSec, z=holdSec, w=tearSec
uniform vec4 uTransExtra;  // transition-specific extra vec4
uniform vec4 uLensA;       // x=flare, y=leak, z=leakX, w=leakY
uniform float uBypassToneMap;

uniform sampler2D uScene;
uniform sampler2D uBloom;
uniform sampler2D uHeld;
uniform sampler2D uCover;

// Simple 5-tap RCAS sharpening adapted from AMD FidelityFX RCAS.
vec3 applyRcas(vec2 uv, vec2 invSize, vec3 center, float strength) {
  if (strength <= 0.001) {
    return center;
  }
  vec3 n = textureLod(uScene, sat2(uv + vec2(0.0, -invSize.y)), 0.0).rgb;
  vec3 s = textureLod(uScene, sat2(uv + vec2(0.0,  invSize.y)), 0.0).rgb;
  vec3 w = textureLod(uScene, sat2(uv + vec2(-invSize.x, 0.0)), 0.0).rgb;
  vec3 e = textureLod(uScene, sat2(uv + vec2( invSize.x, 0.0)), 0.0).rgb;

  vec3 mn = min(center, min(min(n, s), min(w, e)));
  vec3 mx = max(center, max(max(n, s), max(w, e)));
  vec3 hitMin = mn / max(4.0 * mx, vec3(0.0001));
  vec3 hitMax = (1.0 - mx) / max(4.0 * (1.0 - mn), vec3(0.0001));
  vec3 lobe = max(-hitMin, -hitMax);
  float peak = mix(-0.1875, -0.02, sat(1.0 - strength));
  float wLobe = max(min(max(max(lobe.r, lobe.g), lobe.b), 0.0), peak) * sat(strength);
  return sat3((center + wLobe * (n + s + w + e)) / (1.0 + 4.0 * wLobe));
}

vec3 postProcess(vec2 uv, vec2 invSize, vec3 rawSceneRgb) {
  vec3 rcas = applyRcas(uv, invSize, rawSceneRgb, uPostB.z);
  vec3 col = rvDecodeHdr(vec4(rcas, 1.0));

  if (uPostB.w > 0.001) {
    vec2 dir = (uv - 0.5) * uPostB.w * 12.0;
    float rC = rvDecodeHdr(textureLod(uScene, sat2(uv + dir), 0.0)).r;
    float bC = rvDecodeHdr(textureLod(uScene, sat2(uv - dir), 0.0)).b;
    col.r = mix(col.r, rC, 0.6);
    col.b = mix(col.b, bC, 0.6);
  }

  if (uPostA.y > 0.001) {
    vec3 bloom = rvDecodeHdr(textureLod(uBloom, uv, 0.0));
    col += bloom * uPostA.y;
  }

  if (uLensA.x > 0.001) {
    vec3 flareTap =
        rvDecodeHdr(textureLod(uBloom, sat2(uv + vec2(0.06, 0.0)), 0.0)) * 0.35 +
        rvDecodeHdr(textureLod(uBloom, sat2(uv - vec2(0.06, 0.0)), 0.0)) * 0.35 +
        rvDecodeHdr(textureLod(uBloom, sat2(uv + vec2(0.14, 0.0)), 0.0)) * 0.15 +
        rvDecodeHdr(textureLod(uBloom, sat2(uv - vec2(0.14, 0.0)), 0.0)) * 0.15;
    vec3 streakCol = flareTap * mix(vec3(1.0), max(uTransColor.rgb, vec3(0.25)), 0.35);
    col += streakCol * uLensA.x * 0.45;
  }
  if (uLensA.y > 0.001) {
    float d = length(uv - uLensA.zw);
    col += vec3(1.0, 0.65, 0.35) * smoothstep(0.65, 0.0, d) * uLensA.y * 0.45;
  }

  col *= exp2(uPostA.x);
  vec3 display = rv_agx(col, uPostB.x, uPostA.w);

  if (uPostA.z > 0.001) {
    float corner = length((uv - 0.5) * vec2(1.0, 0.8)) * 1.6;
    display *= 1.0 - uPostA.z * smoothstep(0.35, 1.0, corner);
  }

  if (uPostB.y > 0.0005) {
    float g = (hash21(uv * uSize + fract(uTransCutin.x) * 137.0) - 0.5) * uPostB.y;
    display = sat3(display + g * (1.2 - rv_luma(display)));
  }
  return display;
}

vec3 applyTransition(vec2 uv, vec3 freshCol, vec3 heldCol) {
  float kind = uTransA.x;
  float p = sat(uTransA.y);
  vec3 flood = uTransColor.rgb;

  if (kind < 0.5) {
    // KIND_FADE (0)
    return mix(freshCol, flood, p);
  }
  if (kind < 1.5) {
    // KIND_DISSOLVE (1)
    return mix(heldCol, freshCol, p);
  }
  if (kind < 2.5) {
    // KIND_FLASH (2)
    return mix(freshCol, flood, p);
  }
  if (kind < 3.5) {
    // KIND_GLITCH (3)
    float row = floor(uv.y * 28.0);
    float rnd = hash21(vec2(row, floor(uTransA.z + uTransExtra.y * 4.0)));
    float activeRow = step(1.0 - uTransExtra.x, rnd);
    vec2 shift = vec2((rnd - 0.5) * 0.14 * activeRow, 0.0);
    vec3 src = mix(heldCol, freshCol, sat(uTransExtra.y + activeRow * 0.35));
    vec3 shifted = textureLod(uScene, sat2(uv + shift), 0.0).rgb;
    if (uBypassToneMap <= 0.5) {
      shifted = rv_agx(rvDecodeHdr(vec4(shifted, 1.0)) * exp2(uPostA.x), uPostB.x, uPostA.w);
    }
    return mix(src, mix(shifted, flood, 0.35), activeRow * 0.8);
  }
  if (kind < 4.5) {
    // KIND_MOSAIC (4)
    float cells = mix(48.0, 8.0, sin(p * PI));
    vec2 cellUv = (floor(uv * cells) + 0.5) / cells;
    vec3 mHeld = textureLod(uHeld, cellUv, 0.0).rgb;
    vec3 mFresh = textureLod(uScene, cellUv, 0.0).rgb;
    if (uBypassToneMap <= 0.5) {
      mFresh = rv_agx(rvDecodeHdr(vec4(mFresh, 1.0)) * exp2(uPostA.x), uPostB.x, uPostA.w);
    }
    return mix(mHeld, mFresh, smoothstep(0.35, 0.65, p));
  }
  if (kind < 5.5) {
    // KIND_FADE_HELD (5)
    return mix(heldCol, flood, p);
  }
  if (kind < 6.5) {
    // KIND_FLASH_HELD (6)
    return mix(heldCol, mix(flood, uTransExtra.rgb, uTransExtra.a * (1.0 - p)), p);
  }
  if (kind < 7.5) {
    // KIND_CUTIN (7)
    float openP = sat(uTransCutin.x / max(uTransCutin.y, 0.001));
    float diag = uv.x * 0.25 + uv.y;
    float halfW = 0.22 * smoothstep(0.0, 1.0, openP);
    if (uTransExtra.z > 0.5) {
      halfW *= 1.0 - smoothstep(0.0, max(uTransCutin.w, 0.001), uTransCutin.x - uTransCutin.y - uTransCutin.z);
    }
    float inBand = step(abs(diag - 0.625), halfW);
    vec3 bandCol = uTransA.w > 0.5
      ? textureLod(uCover, vec2(uv.x, uv.y), 0.0).rgb
      : mix(heldCol * 0.6, flood, 0.7);
    return mix(freshCol, bandCol, inBand);
  }
  if (kind < 8.5) {
    // KIND_PUNCH (8)
    vec2 scaled = (uv - 0.5) / max(uTransExtra.x, 1.0) + 0.5;
    vec2 split = vec2(uTransExtra.z * uTransCutin.x, 0.0);
    float r = textureLod(uScene, sat2(scaled + split), 0.0).r;
    float g = textureLod(uScene, sat2(scaled), 0.0).g;
    float b = textureLod(uScene, sat2(scaled - split), 0.0).b;
    vec3 punched = vec3(r, g, b);
    if (uBypassToneMap <= 0.5) {
      punched = rv_agx(rvDecodeHdr(vec4(punched, 1.0)) * exp2(uPostA.x), uPostB.x, uPostA.w);
    }
    return mix(punched, flood, uTransExtra.w);
  }
  // KIND_FLASH_RISE (9)
  vec3 washed = mix(freshCol, uTransExtra.rgb, sat(p / max(uTransExtra.a, 0.05)) * 0.45);
  return mix(washed, flood, smoothstep(uTransExtra.a, 1.0, p));
}

void main() {
  vec2 invOutSize = 1.0 / max(uSize, vec2(1.0));
  vec2 uv = FlutterFragCoord().xy * invOutSize;
  vec2 invSceneSize = 1.0 / max(uSceneSize, vec2(1.0));
  vec3 rawScene = textureLod(uScene, uv, 0.0).rgb;
  // A scene that already wrote display colours skips the post chain.
  vec3 finalCol = uBypassToneMap >= 0.5 ? rawScene : postProcess(uv, invSceneSize, rawScene);

  if (uTransA.x >= -0.5) {
    vec3 heldCol = textureLod(uHeld, uv, 0.0).rgb;
    finalCol = applyTransition(uv, finalCol, heldCol);
  }

  float ign = fract(52.9829189 * fract(dot(FlutterFragCoord().xy, vec2(0.06711056, 0.00583715))));
  finalCol += (ign - 0.5) / 255.0;
  fragColor = vec4(sat3(finalCol), 1.0);
}
