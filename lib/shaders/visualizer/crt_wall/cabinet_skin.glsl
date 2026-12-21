// Shared cabinet surface material helpers for hardware-rasterized front and
// side/top/bottom cabinet passes (1:1 port of crt_wall_view_body.glsl).

#if defined(RV_LITE) && !defined(RV_T0)
uniform sampler2D uNoiseTex;

// G channel stores 16-cell tileable gradient noise; R channel stores 28-cell
// tileable gradient noise so grime (at * 7.0) and dust (at * 4.0) share one
// texture fetch at `at * 0.25`.
float cwNoise(vec2 p) {
  return (textureLod(uNoiseTex, p * (1.0 / 16.0), 0.0).g - 0.5) * 1.5;
}
#else
float cwNoise(vec2 p) {
  return rv_noise(p);
}
#endif

void faceAxes(vec3 n, out vec3 ax0, out vec3 ax1) {
  vec3 an = abs(n);
  if (an.y > 0.5) {
    ax0 = vec3(1.0, 0.0, 0.0);
    ax1 = vec3(0.0, 0.0, 1.0);
  } else if (an.x > 0.5) {
    ax0 = vec3(0.0, 0.0, 1.0);
    ax1 = vec3(0.0, 1.0, 0.0);
  } else {
    ax0 = vec3(1.0, 0.0, 0.0);
    ax1 = vec3(0.0, 1.0, 0.0);
  }
}

vec4 samplePlastic(vec3 p, vec3 ax0, vec3 ax1, vec2 seed) {
  float surfaceP = rvReadParam(19.0);
  vec2 uv = fract(vec2(dot(p, ax0), dot(p, ax1)) / 0.4 + seed);
  vec3 rgb = textureLod(uPlastic, uv, 0.0).rgb;
  float tone = textureLod(uPlasticTone, uv, 0.0).r;
  return vec4((rgb.xy * 2.0 - 1.0) * surfaceP, mix(1.0, rgb.z, surfaceP), mix(0.5, tone, surfaceP));
}

vec2 sampleWood(vec3 p, vec3 ax0, vec3 ax1, float foot, float seed, float quality) {
  float u = dot(p, ax0);
#ifdef RV_T0
  float v = dot(p, ax1);
#else
  float v = dot(p, ax1) + 0.012 * cwNoise(vec2(u * 3.0, seed));
#endif
  if (!rvLowOnly && quality > 0.875) {
    v += 0.004 * cwNoise(vec2(u * 20.0, seed + 5.0));
  }
  float ring = fract(v * 70.0 + seed);
  float fine = 1.0 - smoothstep(0.004, 0.012, foot);
  float streak = mix(0.5, smoothstep(0.0, 0.5, ring) * smoothstep(1.0, 0.6, ring), fine);
#ifdef RV_T0
  float broad = 0.5;
#else
  float broad = 0.5 + 0.5 * cwNoise(vec2(u * 1.5, v * 12.0 + seed));
#endif
  return vec2(0.7 + 0.35 * streak + 0.25 * broad, (ring - 0.5) * 0.15 * fine);
}

vec3 roundedNormal(vec3 n, vec3 q, vec3 halfSz, vec3 ax0, vec3 ax1, float r, float foot) {
  float wide = max(r, foot * 1.5);
  float lean = r / wide;
  float eu = sat(1.0 - (dot(halfSz, abs(ax0)) - abs(dot(q, ax0))) / wide) * lean;
  float ev = sat(1.0 - (dot(halfSz, abs(ax1)) - abs(dot(q, ax1))) / wide) * lean;
  return n * sqrt(max(1.0 - eu * eu - ev * ev, 0.0)) + ax0 * sign(dot(q, ax0)) * eu + ax1 * sign(dot(q, ax1)) * ev;
}

struct Skin {
  vec3 n;
  vec3 albedo;
  float open;
  float dull;
};

Skin getSkinRast(
  vec3 p, vec3 q, vec3 halfSz, vec3 n0, vec3 ax0, vec3 ax1,
  vec2 id, Finish fin, float foot, float quality
) {
  Skin k;
  vec2 at = vec2(dot(p, ax0), dot(p, ax1)) + id * vec2(0.37, 0.71);
  if (fin.wood) {
    vec2 w = sampleWood(p, ax0, ax1, foot, cwHash(id + 0.11) * 40.0, quality);
    k.n = normalize(n0 + ax1 * w.y);
    k.albedo = fin.albedo * w.x;
    k.open = 1.0;
  } else {
    vec4 tex = samplePlastic(p, ax0, ax1, id * vec2(0.37, 0.71));
    float scratches = 0.6 + 0.9 * fin.age;
    k.n = normalize(n0 + (ax0 * tex.x + ax1 * tex.y) * scratches);
    k.albedo = fin.albedo * (0.7 + 0.6 * tex.w);
    k.open = tex.z;
  }
  k.dull = 1.0;
#ifdef RV_T0
  k.albedo *= 1.0 - 0.6 * fin.age * 0.2;
  if (n0.y > 0.5) {
    float dust = fin.age * 0.74;
#elif defined(RV_LITE)
  vec2 gd = (textureLod(uNoiseTex, at * 0.25, 0.0).rg - 0.5) * 1.5;
  k.albedo *= 1.0 - 0.6 * fin.age * smoothstep(-0.15, 0.5, gd.x * 0.6);
  if (n0.y > 0.5) {
    float dust = fin.age * (0.55 + 0.45 * smoothstep(-0.4, 0.5, gd.y));
#else
  float g = cwNoise(at * 7.0) * 0.6;
  if (!rvLowOnly && quality > 0.875) {
    g += cwNoise(at * 26.0) * 0.4;
  }
  k.albedo *= 1.0 - 0.6 * fin.age * smoothstep(-0.15, 0.5, g);
  if (n0.y > 0.5) {
    float dust = fin.age * (0.55 + 0.45 * smoothstep(-0.4, 0.5, cwNoise(at * 4.0)));
#endif
    k.albedo = mix(k.albedo, vec3(0.17, 0.16, 0.14), dust * 0.85);
    k.dull = 1.0 - dust;
  }
  float edge = min(dot(halfSz, abs(ax0)) - abs(dot(q, ax0)), dot(halfSz, abs(ax1)) - abs(dot(q, ax1)));
  if (edge < 0.027 && fin.age > 0.0) {
    float wobble = 0.0;
    float blot = 0.0;
    if (!rvLowOnly && quality > 0.625) {
      wobble = cwNoise(at * 40.0);
      blot = cwNoise(at * 9.0 + 3.0);
    }
    float rub = fin.age * (1.0 - smoothstep(0.0, 0.018 + 0.012 * wobble, edge)) * smoothstep(-0.2, 0.3, blot);
    vec3 rubTarget = fin.wood ? vec3(0.3, 0.21, 0.13) : (k.albedo * 1.6 + vec3(0.03));
    k.albedo = mix(k.albedo, rubTarget, rub);
  }
  return k;
}
