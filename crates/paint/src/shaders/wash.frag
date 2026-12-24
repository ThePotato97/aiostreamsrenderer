// An art wash drawn out from its grid, as the app's `drawWash` does it: each pixel mixes four cells in linear
// light, takes the sRGB value of its 4096-step table, and adds tiled noise of a step either way, so a dark
// gradient stretched across a screen shows no bands.
uniform HIGHEST sampler2D uPicture;
uniform mediump sampler2D uNoise;

const HIGHEST vec2 GRID = vec2(96.0, 54.0);
const HIGHEST vec2 WASH = vec2(320.0, 180.0);

// A cell's linear RGB, kept in two texels at 16 bits a channel: red and green, then blue.
HIGHEST vec3 cell(HIGHEST vec2 at) {
  HIGHEST float row = (at.y + 0.5) / GRID.y;
  HIGHEST vec4 a = texture(uPicture, vec2((2.0 * at.x + 0.5) / (2.0 * GRID.x), row));
  HIGHEST vec4 b = texture(uPicture, vec2((2.0 * at.x + 1.5) / (2.0 * GRID.x), row));
  HIGHEST vec3 hi = floor(vec3(a.x, a.z, b.x) * 255.0 + 0.5);
  HIGHEST vec3 lo = floor(vec3(a.y, a.w, b.y) * 255.0 + 0.5);
  return (hi * 256.0 + lo) / 65535.0;
}

HIGHEST vec3 toSrgb(HIGHEST vec3 c) {
  return 255.0 * mix(c * 12.92, 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, step(vec3(0.0031308), c));
}

void main() {
  HIGHEST vec2 pixel = floor(gl_FragCoord.xy);
  HIGHEST vec2 g = clamp((pixel + 0.5) * GRID / WASH - 0.5, vec2(0.0), GRID - 1.0);
  HIGHEST vec2 g0 = floor(g);
  HIGHEST vec2 f = g - g0;
  HIGHEST vec2 g1 = min(g0 + 1.0, GRID - 1.0);
  HIGHEST vec3 top = mix(cell(g0), cell(vec2(g1.x, g0.y)), f.x);
  HIGHEST vec3 bottom = mix(cell(vec2(g0.x, g1.y)), cell(g1), f.x);
  HIGHEST vec3 lin = min(vec3(1.0), mix(top, bottom, f.y));
  HIGHEST vec3 value = toSrgb(floor(lin * 4096.0) / 4096.0);
  // Noise is kept as (n + 1) * 127.5.
  HIGHEST vec2 tile = mod(pixel, 64.0);
  HIGHEST vec3 noise = texture(uNoise, (tile + 0.5) / 64.0).rgb * 2.0 - 1.0;
  oColor = vec4(clamp(floor(value + noise + 0.5), 0.0, 255.0) / 255.0, 1.0);
}
