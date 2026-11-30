// Gradient noise read from the shared noise texture. Include it right after
// `uniform sampler2D uNoise;` (bound by `PassInput.noise()` with bilinear
// filtering).
//
// assets/visualizer/noise.png (scripts/visualizer_noise_texture.py) holds one
// 16 x 16 cell tile of the gradient noise `rv_noise` computes, at 16 texels
// per cell, plus a copy of its first row and column so reads clamped to the
// edge still wrap. One bilinear read stands in for rv_noise's four hashed
// gradients with a sine and cosine each; the lite shaders use it.

float rvNoiseTex(vec2 p) {
  vec2 uv = (fract(p * (1.0 / 16.0)) * 256.0 + 0.5) * (1.0 / 257.0);
  return (texture(uNoise, uv).r - 0.5) * 1.5;
}

// rv_fbm over rvNoiseTex.
float rvFbmTex(vec2 p, int octaves) {
  float sum = 0.0;
  float amp = 0.5;
  vec2 q = p;
  for (int i = 0; i < 8; i++) {
    if (i >= octaves) break;
    sum += amp * rvNoiseTex(q);
    q = q * 2.03 + vec2(17.1, 9.3);
    amp *= 0.5;
  }
  return sum;
}
