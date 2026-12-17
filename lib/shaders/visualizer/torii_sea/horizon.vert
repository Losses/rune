#version 460 core
layout(location = 0) in vec2 aVertId;
layout(location = 1) in vec4 aV01;
layout(location = 2) in vec4 aV23;
layout(location = 3) in vec4 aV4;

void main() {
  int id = int(aVertId.x + 0.5);
  vec2 pos = aV01.xy;
  if (id == 1) {
    pos = aV01.zw;
  } else if (id == 2) {
    pos = aV23.xy;
  } else if (id == 3) {
    pos = aV23.zw;
  } else if (id == 4) {
    pos = aV4.xy;
  }
  gl_Position = vec4(pos, 1.0, 1.0);
}
