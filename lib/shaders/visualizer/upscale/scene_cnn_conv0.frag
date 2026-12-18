#version 300 es
// SceneCnn - Pass 0: 3 -> 4 3x3 convolution at input resolution (inW x inH).
// Output: 4 signed feature channels (requires RGBA16F).
// Uniform packing: uW0[tap * 3 + ch] holds vec4(out0..out3) for tap = ky*3 + kx
// where ky, kx in {0, 1, 2} map to dy, dx in {-1, 0, +1}.

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvSize; // 1.0 / vec2(inW, inH)
uniform mediump sampler2D uInput;
uniform mediump vec4 uW0[27];
uniform mediump vec4 uB0;

mediump vec4 evalTap(highp vec2 uv, float dx, float dy, int baseIdx) {
  mediump vec3 p = textureLod(uInput, uv + vec2(dx, dy) * uInvSize, 0.0).rgb;
  return uW0[baseIdx] * p.r + uW0[baseIdx + 1] * p.g + uW0[baseIdx + 2] * p.b;
}

void main() {
  highp vec2 uv = gl_FragCoord.xy * uInvSize;
  mediump vec4 acc = uB0;
  acc += evalTap(uv, -1.0, -1.0, 0);
  acc += evalTap(uv,  0.0, -1.0, 3);
  acc += evalTap(uv,  1.0, -1.0, 6);
  acc += evalTap(uv, -1.0,  0.0, 9);
  acc += evalTap(uv,  0.0,  0.0, 12);
  acc += evalTap(uv,  1.0,  0.0, 15);
  acc += evalTap(uv, -1.0,  1.0, 18);
  acc += evalTap(uv,  0.0,  1.0, 21);
  acc += evalTap(uv,  1.0,  1.0, 24);
  fragColor = acc;
}
