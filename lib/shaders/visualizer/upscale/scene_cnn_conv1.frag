#version 300 es
// SceneCnn - Pass 1: 8 (CReLU of conv0) -> 4 3x3 convolution at input resolution (inW x inH).
// Output: 4 signed luma residuals packed for 2x Depth-to-Space (requires RGBA16F).
// Uniform packing: uW1[tap * 8 + ch] holds vec4(out0..out3) for tap = ky*3 + kx
// where ch 0..3 = max(conv0, 0) and ch 4..7 = max(-conv0, 0).

precision mediump float;
precision highp int;
precision mediump sampler2D;

layout(location = 0) out mediump vec4 fragColor;

uniform highp vec2 uInvSize; // 1.0 / vec2(inW, inH)
uniform mediump sampler2D uConv0;
uniform mediump vec4 uW1[72];
uniform mediump vec4 uB1;

mediump vec4 evalTap(highp vec2 uv, float dx, float dy, int baseIdx) {
  mediump vec4 f = textureLod(uConv0, uv + vec2(dx, dy) * uInvSize, 0.0);
  mediump vec4 p = max(f, vec4(0.0));
  mediump vec4 n = max(-f, vec4(0.0));
  return uW1[baseIdx] * p.x
       + uW1[baseIdx + 1] * p.y
       + uW1[baseIdx + 2] * p.z
       + uW1[baseIdx + 3] * p.w
       + uW1[baseIdx + 4] * n.x
       + uW1[baseIdx + 5] * n.y
       + uW1[baseIdx + 6] * n.z
       + uW1[baseIdx + 7] * n.w;
}

void main() {
  highp vec2 uv = gl_FragCoord.xy * uInvSize;
  mediump vec4 acc = uB1;
  acc += evalTap(uv, -1.0, -1.0, 0);
  acc += evalTap(uv,  0.0, -1.0, 8);
  acc += evalTap(uv,  1.0, -1.0, 16);
  acc += evalTap(uv, -1.0,  0.0, 24);
  acc += evalTap(uv,  0.0,  0.0, 32);
  acc += evalTap(uv,  1.0,  0.0, 40);
  acc += evalTap(uv, -1.0,  1.0, 48);
  acc += evalTap(uv,  0.0,  1.0, 56);
  acc += evalTap(uv,  1.0,  1.0, 64);
  fragColor = acc;
}
