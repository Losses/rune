#version 300 es
// Anime4K-v4.0-3D-Upscale-CNN-x2-(US) - Pass 0: Conv-4x3x3x3
// Source: https://raw.githubusercontent.com/bloc97/anime4k/HEAD/glsl/Upscale/Anime4K_3DGraphics_Upscale_x2_US.glsl
// License: MIT License, Copyright (c) 2019-2021 bloc97
// All convolution weights and biases are preserved 100% verbatim.
// Runs at input resolution (inW x inH). Output: 4 signed feature channels (requires RGBA16F).

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvSize; // 1.0 / vec2(inW, inH)
uniform mediump sampler2D uInput;

mediump vec3 fetchInput(highp vec2 uv, highp vec2 offset) {
  return textureLod(uInput, uv + offset * uInvSize, 0.0).rgb;
}

void main() {
  highp vec2 uv = gl_FragCoord.xy * uInvSize;

  mediump vec4 result = vec4(0.0033260486, 0.0027453774, 0.002706769, -0.0022023292);
  result += mat3x4(0.020295616, 0.26657984, -0.28531083, 0.041052748, 0.11729335, 0.4042445, -0.5860672, 0.098661005, 0.07756054, 0.32493782, -0.38677853, 0.029859459) * fetchInput(uv, vec2(-1.0, -1.0));
  result += mat3x4(-0.28257942, 0.46859467, 0.07703674, -0.05280326, -0.46674755, 0.6592401, 0.28513643, -0.059969574, -0.37685588, 0.54568315, 0.1845521, -0.002367634) * fetchInput(uv, vec2(-1.0,  0.0));
  result += mat3x4(-0.14898707, -0.088150576, -0.09723321, 0.48359355, -0.27636692, -0.09316871, -0.15453896, 0.68637407, -0.19012338, -0.13310172, -0.13367014, 0.61284137) * fetchInput(uv, vec2(-1.0,  1.0));
  result += mat3x4(0.36225644, 0.14732021, -0.17000826, -0.039856624, 0.50175637, 0.11733988, -0.080232985, -0.059622094, 0.3199943, 0.14199091, -0.08377198, -0.058804136) * fetchInput(uv, vec2( 0.0, -1.0));
  result += mat3x4(0.42444956, -0.7508643, 0.77660984, -0.5920436, 0.6205736, -1.1258985, 0.91925675, -0.854362, 0.5576168, -0.84702957, 0.6147012, -0.7004013) * fetchInput(uv, vec2( 0.0,  0.0));
  result += mat3x4(0.047896724, -0.018435799, -0.07901341, 0.14234425, 0.12161554, -0.03132901, -0.049536135, 0.16390118, 0.054683182, -0.054823015, -0.019946543, 0.058345634) * fetchInput(uv, vec2( 0.0,  1.0));
  result += mat3x4(-0.60845935, -0.0062592463, 0.17769416, 0.00643066, -0.8315386, 0.010405371, 0.227901, 0.054893702, -0.63039875, -0.02128892, 0.20843753, 0.054094747) * fetchInput(uv, vec2( 1.0, -1.0));
  result += mat3x4(0.24499738, -0.11924165, -0.16513842, -0.012650152, 0.21676576, -0.14322694, -0.08526706, -0.0122355, 0.26050088, -0.115822464, -0.11147918, -0.018665116) * fetchInput(uv, vec2( 1.0,  0.0));
  result += mat3x4(-0.06054074, 0.094478205, -0.23038268, 0.008782032, -0.028404612, 0.22320247, -0.4821615, -0.0055871494, -0.047503285, 0.15098651, -0.26161456, 0.029869653) * fetchInput(uv, vec2( 1.0,  1.0));

  if (any(isnan(result)) || any(isinf(result))) {
    result = vec4(0.0);
  }
  fragColor = result;
}
