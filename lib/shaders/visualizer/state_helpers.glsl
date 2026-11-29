// Shared state-texture lookup functions and T0/T1 local tone-map finisher.
// Included immediately after `uniform sampler2D uState;` in every scene shader.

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
float rvReadInput(float idx) { return rvReadTexelFn(clamp(idx, 0.0, 31.0), 1.0); }
float rvReadParam(float idx) { return rvReadTexelFn(clamp(idx, 0.0, 127.0), 2.0); }
float rvReadShot(float idx) { return rvReadTexelFn(64.0 + clamp(idx, 0.0, 15.0), 1.0); }
float rvReadLook(float idx) { return rvReadTexelFn(80.0 + clamp(idx, 0.0, 7.0), 1.0); }
float rvReadPost(float idx) { return rvReadTexelFn(88.0 + clamp(idx, 0.0, 23.0), 1.0); }
float rvReadCore(float idx) { return rvReadTexelFn(112.0 + clamp(idx, 0.0, 31.0), 1.0); }
float rvReadSpectrum(float u) { return max(rvReadTexelFn(clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0), 0.0); }
float rvReadWaveform(float u) { return rvReadTexelFn(64.0 + clamp(floor(sat(u) * 63.0 + 0.5), 0.0, 63.0), 0.0); }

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
