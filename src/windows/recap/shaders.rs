//! The shaders of the recap's particles. A place is a pure function of the time since the last
//! change, so the same moment always gives the same picture.

pub(super) const FLIGHT: &str = "
layout(location=0) in vec4 aFrom; layout(location=1) in vec4 aFromCol;
layout(location=2) in vec4 aTo; layout(location=3) in vec4 aToCol;
layout(location=4) in float aDelay; layout(location=5) in vec4 aSeed;
uniform float uT, uSwirl, uTint, uFlowT; uniform vec3 uFlow, uOut, uAt; uniform vec2 uEdges[48], uSpan;
float pace(vec2 lane) { return .75 + .5 * fract(lane.x * 7.3 + lane.y * 3.1); }
vec2 within(float x) {
  float at = clamp((x - uSpan.x) / uSpan.y, 0., 1.) * 47.0;
  int k = min(int(at), 46);
  vec2 edge = mix(uEdges[k], uEdges[k + 1], at - float(k));
  return vec2(edge.x + edge.y, max(0.07, edge.y - edge.x)) * .5;
}
void flight(out vec4 p, out vec4 c) {
  float life = clamp((uT - aDelay * 0.95) / (1.90 * (.82 + .36 * aSeed.x)), 0., 1.);
  // Leaves promptly, lands softly.
  life = 1. - pow(1. - life, 1.8);
  float e = life * life * life * (life * (life * 6. - 15.) + 10.);
  vec4 to = aTo;
  if (uFlow.y > 0.) to.z = uFlow.x - uFlow.y + mod(aTo.z + uFlowT * uFlow.z * pace(aTo.xy) - uFlow.x, uFlow.y);
  float mid = 4. * e * (1. - e);
  c = mix(aFromCol, aToCol, e);
  if (uOut.y > 0.) {
    // Out of a tunnel the lanes stream on, now along x and within the outline of
    // the next picture, and settle in their places as they slow.
    float speed = uOut.z * pace(vec2(uAt.z - aFrom.z, aFrom.y - uAt.y));
    float way = to.x - aFrom.x;
    way += (ceil(max(0., 8.0 - way) / uOut.y) + step(.5, fract(aSeed.z * 57.))) * uOut.y;
    float took = min(3.2, 3. * way / speed);
    float u = min(uT / took, 1.);
    float left = way * (1. - u * u * (3. - 2. * u)) - speed * took * u * (1. - u) * (1. - u);
    float x = uOut.x - mod(uOut.x - to.x + left, uOut.y);
    float shaped = 1. - smoothstep(0., 5.0, left);
    if (uSpan.y > 0.) {
      vec2 there = within(to.x), here = within(x);
      to.y = here.x + (to.y - there.x) / there.y * here.y;
      shaped = smoothstep(0.6, 1.9, uT);
    }
    p = mix(aFrom, to, shaped);
    p.x = x;
    c = mix(aFromCol, aToCol, smoothstep(1.3, 3.0, uT));
    return;
  }
  // Racing out, the lanes take on the colours of what comes next.
  if (uTint > 0.) { p = to; c = vec4(mix(aToCol.rgb, aFromCol.rgb, uTint), aToCol.a); return; }
  p = mix(aFrom, to, e);
  float reach = min(1., distance(aFrom.xyz, to.xyz) * .7);
  // No component depends on its own axis, so the drift neither bunches nor thins the field.
  vec3 q = p.xyz * 1.35 + aSeed.y * .35;
  vec3 drift = vec3(sin(q.y * 1.7 + 1.3) + cos(q.z * 1.3), sin(q.z * 1.6 + 4.1) + cos(q.x * 1.4 + .7), sin(q.x * 1.5 + 2.2) + cos(q.y * 1.2 + 5.));
  p.xyz += drift * mid * reach * uSwirl * (.55 + .9 * aSeed.z);
  c.a *= 1. + mid * .35;
}
";

pub(super) const CAPTURE_VERTEX: &str = "
uniform vec4 uTurn; out vec4 vPos; out vec4 vCol;
void main() { flight(vPos, vCol); if (uTurn.w > 0.) vPos.xyz = vec3(vPos.z, vPos.y, -vPos.x) + uTurn.xyz; }
";

pub(super) const DRAW_VERTEX: &str = "
uniform mat4 uCam; uniform vec2 uView; uniform vec4 uLens, uPointer, uQuiet; uniform vec2 uEdge; uniform float uMirror, uMinPx, uPart;
out vec4 vCol; out float vSoft;
void main() {
  vec4 p, c; flight(p, c);
  if (uMirror > 0.) { c.a *= uMirror * exp(-p.y * 3.4); p.y = -p.y - .012; }
  vec4 clip = uCam * vec4(p.xyz, 1.);
  float w = clip.w;
  // uLens: pixels per unit at distance one, focus distance, aperture, fog
  float sharp = p.w * uLens.x / max(w, .05);
  float blur = abs(w - uLens.y) / max(w, .05) * uLens.z * uLens.x * .34;
  float px = min(sharp + blur, 96.);
  float shown = max(px, uMinPx);
  c.a *= (sharp * sharp) / (shown * shown) * exp(-max(0., w - .4) * uLens.w) * smoothstep(.04, .3, w);
  vec2 ndc = clip.xy / w;
  vec2 away = (ndc - uPointer.xy) * vec2(uView.x / uView.y, 1.);
  float near = exp(-dot(away, away) * 26.) * uPointer.z;
  // Parted in proportion, so nothing is torn open right under the pointer.
  clip.xy += away * near * .06 * w / vec2(uView.x / uView.y, 1.);
  c.a *= 1. + near * .9;
  // The field thins out behind the words, so copy never fights the picture.
  vec2 past = max(abs(ndc - uQuiet.xy) - uQuiet.zw, 0.) * vec2(uView.x / uView.y, 1.);
  c.a *= mix(.1, 1., smoothstep(0., .3, length(past)));
  c.a *= uPart * mix(.22, 1., smoothstep(0., .08, 1. - uEdge.x - ndc.y) * smoothstep(0., .08, ndc.y + 1. - uEdge.y));
  gl_Position = c.a < .0004 ? vec4(2., 2., 2., 1.) : clip;
  gl_PointSize = shown;
  vSoft = clamp(blur / max(px, .001), 0., 1.);
  vCol = vec4(c.rgb, c.a);
}
";

pub(super) const DRAW_PIXEL: &str = "
in vec4 vCol; in float vSoft; out vec4 o;
void main() {
  float d = length(gl_PointCoord - .5) * 2.;
  float a = vCol.a * mix(1.7 * smoothstep(1., .1, d), smoothstep(1., .82, d) * (.82 + .3 * d * d), vSoft);
  o = vec4(vCol.rgb * a, a);
}
";

pub(super) const LINE_VERTEX: &str = "
layout(location=0) in vec4 aPos; uniform mat4 uCam; uniform float uFade; out float vA;
void main() { gl_Position = uCam * vec4(aPos.xyz, 1.); vA = aPos.w * uFade; }
";

pub(super) const LINE_PIXEL: &str = "
in float vA; uniform vec3 uInk; uniform vec2 uView; uniform vec4 uQuiet; out vec4 o;
void main() {
  // No line runs through the words.
  vec2 past = max(abs(gl_FragCoord.xy / uView * 2. - 1. - uQuiet.xy) - uQuiet.zw, 0.) * vec2(uView.x / uView.y, 1.);
  float a = vA * smoothstep(.02, .08, length(past));
  o = vec4(uInk * a, a);
}
";

pub(super) const QUAD_VERTEX: &str = "
out vec2 uv; void main() { uv = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2.; gl_Position = vec4(uv * 2. - 1., 0., 1.); }
";

pub(super) const DOWN_PIXEL: &str = "
in vec2 uv; uniform sampler2D uTex; uniform vec2 uPx; out vec4 o;
void main() {
  o = texture(uTex, uv) * .25 + (texture(uTex, uv + uPx) + texture(uTex, uv - uPx) + texture(uTex, uv + vec2(uPx.x, -uPx.y)) + texture(uTex, uv + vec2(-uPx.x, uPx.y))) * .1875;
}
";

pub(super) const UP_PIXEL: &str = "
in vec2 uv; uniform sampler2D uTex; uniform vec2 uPx; uniform float uGain; out vec4 o;
void main() {
  vec4 s = texture(uTex, uv) * 4.;
  s += (texture(uTex, uv + vec2(uPx.x, 0.)) + texture(uTex, uv - vec2(uPx.x, 0.)) + texture(uTex, uv + vec2(0., uPx.y)) + texture(uTex, uv - vec2(0., uPx.y))) * 2.;
  s += texture(uTex, uv + uPx) + texture(uTex, uv - uPx) + texture(uTex, uv + vec2(uPx.x, -uPx.y)) + texture(uTex, uv + vec2(-uPx.x, uPx.y));
  o = s / 16. * uGain;
}
";

pub(super) const FINAL_PIXEL: &str = "
in vec2 uv; uniform sampler2D uTex, uBloom; uniform float uLight, uGain, uGlow; out vec4 o;
float noise(vec2 p) { return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453); }
// How much of the picture stays behind the labels. The page behind the
// canvas can be glass, so there is no colour to paint over it with.
uniform vec4 uPlate[12]; uniform float uPlateOn[12]; uniform float uAspect;
float room() {
  float left = 1.;
  for (int i = 0; i < 12; i++) {
    vec2 past = max(abs(uv - uPlate[i].xy) - uPlate[i].zw, 0.) * vec2(uAspect, 1.);
    left *= 1. - .84 * uPlateOn[i] * (1. - smoothstep(0., .02, length(past)));
  }
  return left;
}
void main() {
  vec4 s = texture(uTex, uv); vec4 b = texture(uBloom, uv);
  float n = (noise(gl_FragCoord.xy) - .5) / 255.;
  if (uLight > .5) {
    vec4 ink = s + b * uGlow;
    float cover = clamp(1. - exp(-ink.a * uGain) + n * 1.6, 0., 1.);
    o = vec4(ink.rgb / max(ink.a, 1e-5) * cover, cover);
  } else {
    vec3 light = 1. - exp(-(s.rgb + b.rgb * uGlow) * uGain);
    float a = max(light.r, max(light.g, light.b));
    o = vec4(max(light + n * 1.4 * step(.001, a), 0.), a);
  }
  o *= room();
}
";
