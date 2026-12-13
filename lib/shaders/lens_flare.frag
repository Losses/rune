#version 460
#include <flutter/runtime_effect.glsl>

out vec4 fragColor;

uniform vec2 resolution;
uniform float u_alpha;
uniform vec2 u_mouse;

float noise(vec2 t) {
    return fract(sin(dot(t.xy, vec2(12.9898, 78.233))) * 43758.5453);
}

float falloff24(vec2 v) {
    float d2 = dot(v, v);
    if (d2 >= 0.0216) {
        return 0.0;
    }
    return max(0.01 - pow(max(d2, 1e-6), 1.2), 0.0);
}

float falloff55(vec2 v) {
    float d2 = dot(v, v);
    if (d2 >= 0.188) {
        return 0.0;
    }
    return max(0.01 - pow(max(d2, 1e-6), 2.75), 0.0);
}

float falloff16(vec2 v) {
    float d2 = dot(v, v);
    if (d2 >= 0.0032) {
        return 0.0;
    }
    return max(0.01 - pow(max(d2, 1e-6), 0.8), 0.0);
}

vec4 lensflare(vec2 uv, vec2 pos) {
    vec2 mainVec = uv - pos;

    vec2 uvd = uv * length(uv);

    uvd *= 8.0;
    pos *= 8.0;

    float f0 = 1.00 / (length(mainVec) * 200.0 + 1.0);

    vec2 v2r = uvd + 0.800 * pos;
    vec2 v2g = uvd + 0.850 * pos;
    vec2 v2b = uvd + 0.890 * pos;
    float f2r = (0.25) / (1.0 + 32.0 * dot(v2r, v2r));
    float f2g = (0.23) / (1.0 + 32.0 * dot(v2g, v2g));
    float f2b = (0.21) / (1.0 + 32.0 * dot(v2b, v2b));

    vec2 uvx = mix(uv, uvd, -0.5);

    float f4r = falloff24(uvx + 0.400 * pos) * 6.00;
    float f4g = falloff24(uvx + 0.450 * pos) * 5.00;
    float f4b = falloff24(uvx + 0.490 * pos) * 3.00;

    vec2 uvx5 = mix(uv, uvd, -0.4);

    float f5r = falloff55(uvx5 + 0.200 * pos) * 2.00;
    float f5g = falloff55(uvx5 + 0.400 * pos) * 2.00;
    float f5b = falloff55(uvx5 + 0.600 * pos) * 2.00;

    float f6r = falloff16(uvx - 0.300 * pos) * 6.00;
    float f6g = falloff16(uvx - 0.325 * pos) * 3.00;
    float f6b = falloff16(uvx - 0.350 * pos) * 5.00;

    vec3 c = vec3(
        f2r + f4r + f5r + f6r,
        f2g + f4g + f5g + f6g,
        f2b + f4b + f5b + f6b
    );
    c = c * 1.3 - vec3(length(uvd) * 0.05);
    c += vec3(f0);

    float alpha = max(c.r, max(c.g, c.b));

    return vec4(c, alpha);
}

vec4 cc(vec4 color, float factor, float factor2) {
    vec3 c = color.xyz;
    float w = color.x + color.y + color.z;
    return vec4(mix(c, vec3(w) * factor, w * factor2), color.a);
}

void main() {
    vec2 coord = FlutterFragCoord().xy;
    vec2 safeRes = max(resolution.xy, vec2(1.0));

    vec2 uv = coord / safeRes - 0.5;
    uv.x *= safeRes.x / safeRes.y;

    vec2 mouse = u_mouse.xy / safeRes - 0.5;
    mouse.x *= safeRes.x / safeRes.y;

    vec4 flareColor = vec4(1.4, 1.2, 1.0, 1.0) * lensflare(uv, mouse);

    float n = noise(coord) * 0.015;
    flareColor -= vec4(n, n, n, 0.0);
    flareColor = cc(flareColor, 0.5, 0.1);

    vec4 outColor = flareColor * u_alpha;
    float alpha = clamp(outColor.a, 0.0, 1.0);
    fragColor = vec4(clamp(outColor.rgb, vec3(0.0), vec3(alpha)), alpha);
}
