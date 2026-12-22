#version 460
#include <flutter/runtime_effect.glsl>

// The cover wall: the covers in grey, tinted by the slowly moving colour field,
// evaluated and composited in a single pass.

out vec4 fragColor;

uniform vec2 u_inv_resolution;

uniform float u_time;
uniform vec2 u_mouse_scaled;

uniform vec4 u_params;
uniform vec4 u_params2;

uniform vec3 u_color;
uniform vec3 u_color2;

uniform float u_is_dark;

// Precomputed YIQ hue-shift matrices (M_YIQToRGB * R(cos, sin) * M_RGBToYIQ)
// for the slow sway (sin(u_time) * MPI / 30) and the final shift by
// u_params.z degrees, uniform across every pixel.
uniform mat3 u_hue_sway;
uniform mat3 u_hue_turn;

// The gradients of the Perlin noise at the corners of the lattice cells the
// window covers. The noise is read at (scale_uv, u_time); scale_uv stays
// within (-1, 1) while u_params2.y (the scale) is below 2, so x and y lie in
// the cells from -1 to 1, and the time is the same for every pixel. The app
// computes the gradients of the 3 x 3 corners (x and y from -1 to 1) at
// floor(u_time) (u_lattice0_*) and the next integer (u_lattice1_*), normalized,
// with the hash this shader used to compute for every pixel. The names give
// x then y: m is -1, o is 0, p is 1.
uniform vec3 u_lattice0_mm;
uniform vec3 u_lattice0_om;
uniform vec3 u_lattice0_pm;
uniform vec3 u_lattice0_mo;
uniform vec3 u_lattice0_oo;
uniform vec3 u_lattice0_po;
uniform vec3 u_lattice0_mp;
uniform vec3 u_lattice0_op;
uniform vec3 u_lattice0_pp;
uniform vec3 u_lattice1_mm;
uniform vec3 u_lattice1_om;
uniform vec3 u_lattice1_pm;
uniform vec3 u_lattice1_mo;
uniform vec3 u_lattice1_oo;
uniform vec3 u_lattice1_po;
uniform vec3 u_lattice1_mp;
uniform vec3 u_lattice1_op;
uniform vec3 u_lattice1_pp;

uniform sampler2D image;

const float MPI = 6.28318530718;

// cos mix
vec3 palette(in float t, in vec3 a, in vec3 b, in vec3 c, in vec3 d, in float e) {
    return a + b * cos(6.28318 * (c * t + d)) * e;
}

// hue shift using precomputed 3x3 YIQ rotation matrix
vec3 hueShift(vec3 color, mat3 matrix) {
    return matrix * color;
}

// noise
vec3 fade(vec3 t) { return t * t * t * (t * (t * 6.0 - 15.0) + 10.0); }

// Classic Perlin noise at (P, t), with the corner gradients from the lattice
// uniforms.
float cnoise(vec2 P, float t) {
    vec3 Pf0 = vec3(fract(P), fract(t));
    vec3 Pf1 = Pf0 - vec3(1.0);
    vec2 cell = floor(P) + vec2(1.0);

    // cell.x and cell.y are 0 or 1 because scale_uv stays in (-1, 1) while
    // u_params2.y < 2, so select the 2x2 cell corners directly instead of
    // blending each corner through nested mix() calls.
    bool cx = cell.x > 0.5;
    bool cy = cell.y > 0.5;
    vec3 g000, g100, g010, g110;
    vec3 g001, g101, g011, g111;
    if (cy) {
        if (cx) {
            g000 = u_lattice0_oo; g100 = u_lattice0_po;
            g010 = u_lattice0_op; g110 = u_lattice0_pp;
            g001 = u_lattice1_oo; g101 = u_lattice1_po;
            g011 = u_lattice1_op; g111 = u_lattice1_pp;
        } else {
            g000 = u_lattice0_mo; g100 = u_lattice0_oo;
            g010 = u_lattice0_mp; g110 = u_lattice0_op;
            g001 = u_lattice1_mo; g101 = u_lattice1_oo;
            g011 = u_lattice1_mp; g111 = u_lattice1_op;
        }
    } else {
        if (cx) {
            g000 = u_lattice0_om; g100 = u_lattice0_pm;
            g010 = u_lattice0_oo; g110 = u_lattice0_po;
            g001 = u_lattice1_om; g101 = u_lattice1_pm;
            g011 = u_lattice1_oo; g111 = u_lattice1_po;
        } else {
            g000 = u_lattice0_mm; g100 = u_lattice0_om;
            g010 = u_lattice0_mo; g110 = u_lattice0_oo;
            g001 = u_lattice1_mm; g101 = u_lattice1_om;
            g011 = u_lattice1_mo; g111 = u_lattice1_oo;
        }
    }

    vec4 n0 = vec4(
        dot(g000, Pf0),
        dot(g100, vec3(Pf1.x, Pf0.yz)),
        dot(g010, vec3(Pf0.x, Pf1.y, Pf0.z)),
        dot(g110, vec3(Pf1.xy, Pf0.z))
    );
    vec4 n1 = vec4(
        dot(g001, vec3(Pf0.xy, Pf1.z)),
        dot(g101, vec3(Pf1.x, Pf0.y, Pf1.z)),
        dot(g011, vec3(Pf0.x, Pf1.yz)),
        dot(g111, Pf1)
    );

    vec3 fade_xyz = fade(Pf0);
    vec4 n_z = mix(n0, n1, fade_xyz.z);
    vec2 n_yz = mix(n_z.xy, n_z.zw, fade_xyz.y);
    float n_xyz = mix(n_yz.x, n_yz.y, fade_xyz.x);
    return 2.2 * n_xyz;
}

// Animation parameters
const vec3 amplitude = vec3(0.3, 0.3, 0.3);
const vec3 frequency = vec3(0.5, 0.5, 0.5);
const vec3 phase_shift = vec3(0.2, 0.2, 0.2);

void main() {
    // params
    float MULT_X = u_params.x;
    float MULT_Y = u_params.y;
    float HUE = u_params.z; // 0 / 360
    float BRIGHTNESS = u_params.w;
    float MOUSE_BRIGHTNESS = u_params2.x; // -1 / 1 -- -1 being black and 100% power
    float SCALE = u_params2.y;
    float NOISE_FACTOR = u_params2.z;
    float BW = u_params2.w;

    // shader
    vec2 uv = FlutterFragCoord().xy * u_inv_resolution;

    vec2 scale_uv = uv;
    scale_uv -= vec2(.5);
    scale_uv *= SCALE;

    // noise
    float noise = cnoise(scale_uv, u_time) * NOISE_FACTOR;

    // mouse
    float c_d = distance(scale_uv.x, .5);
    c_d = smoothstep(0., .6, c_d);
    vec2 m_uv = scale_uv * (c_d + cos(scale_uv.x * MULT_X) * noise - sin(scale_uv.y * MULT_Y) * noise);

    // mouse
    float dist = distance(m_uv, u_mouse_scaled);

    dist = 1. - dist;
    dist = smoothstep(.3, 1., dist);

    // # COMPUTE
    vec3 current_color = u_color;
    vec3 col;

    if (u_is_dark > .5) {
        col = palette(
            u_time + cos((m_uv.x) + (m_uv.y)),
            current_color, amplitude, frequency, phase_shift, 1.0
        );

        vec3 shift_col = hueShift(col, u_hue_sway);

        col = mix(
            col,
            shift_col * col + (dist * MOUSE_BRIGHTNESS),
            dist
        );

        // final shift
        col = hueShift(col, u_hue_turn);
        col *= BRIGHTNESS;

        float bw_col = (col.r + col.g + col.b) * .3;
        col = mix(col, vec3(bw_col), BW);
        col = vec3(1.) - col;
    } else {
        col = mix(
            current_color,
            u_color2,
            dist
        );
    }

    col = clamp(col, 0.0, 1.0);

    vec4 imageColor = texture(image, uv);
    float luminance = imageColor.r * 0.299 + imageColor.g * 0.587 + imageColor.b * 0.114;

    if (u_is_dark > .5) {
        fragColor = vec4(vec3(luminance) * col, imageColor.a);
    } else {
        float alpha = (1.0 - luminance) * imageColor.a;
        fragColor = vec4(col * alpha, alpha);
    }
}
