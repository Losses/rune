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
