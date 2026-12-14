in vec2 aP;
out vec2 vUV;
uniform float uZ;
void main(){ vUV = aP * 0.5 + 0.5; gl_Position = vec4(aP, uZ, 1.0); }
