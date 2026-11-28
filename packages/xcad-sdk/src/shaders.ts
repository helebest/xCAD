/**
 * WebGL2 (`#version 300 es`) shader sources for xCAD's 2-pass `DEPTH24_STENCIL8` pipeline.
 *
 * Shared invariants across all shaders:
 * - `8 KiB` Layer UBO (`u_layerMask[512]` of `uvec4` = 65,536 visibility bits for full `layer_id: u16`)
 * - 22-bit normalized `draw_order` depth mapping (`0..4,194,303` -> `[+0.9999, -0.9999]`),
 *   giving ~4 depth buffer steps per adjacent `draw_order` (`k` vs `k+1`) in 24-bit depth.
 * - ACI 7 dark/light auto-inversion and `WIPEOUT` background mask fill.
 */

const COMMON_HEADER = `#version 300 es
precision highp float;
precision highp int;

layout(std140) uniform LayerMaskBlock {
  uvec4 u_layerMask[512];
};

bool isLayerVisible(uint layerId) {
  uint wordIdx = layerId >> 5u;
  uint vecIdx = wordIdx >> 2u;
  uint comp = wordIdx & 3u;
  uint bit = layerId & 31u;
  uvec4 v = u_layerMask[vecIdx];
  uint word = (comp == 0u) ? v.x : ((comp == 1u) ? v.y : ((comp == 2u) ? v.z : v.w));
  return ((word >> bit) & 1u) != 0u;
}

float drawOrderToNdcZ(uint orderAndFlags) {
  uint drawOrder = orderAndFlags & 4194303u;
  return 0.9999 - 1.9998 * (float(drawOrder) / 4194303.0);
}

vec3 resolveAci7Color(vec3 rgb, bool isAci7, int lightBg) {
  if (!isAci7) return rgb;
  return (lightBg != 0) ? vec3(0.0, 0.0, 0.0) : vec3(1.0, 1.0, 1.0);
}
`;

export const TRI_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_v0;
layout(location = 1) in vec2 a_v1;
layout(location = 2) in vec2 a_v2;
layout(location = 3) in vec4 a_rgba;
layout(location = 4) in uint a_layerVp;
layout(location = 5) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform int u_lightBg;
uniform vec4 u_bgColor;
uniform uint u_activeViewportId;

out vec4 v_color;

void main() {
  uint layerId = a_layerVp & 65535u;
  uint viewportId = (a_layerVp >> 16u) & 255u;
  if (viewportId != u_activeViewportId || !isLayerVisible(layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_color = vec4(0.0);
    return;
  }

  vec2 pos = (gl_VertexID == 0) ? a_v0 : ((gl_VertexID == 1) ? a_v1 : a_v2);
  vec3 clip = u_rteToClip * vec3(pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isAci7 = (flags & 1u) != 0u;
  bool isWipeout = (flags & 2u) != 0u;
  if (isWipeout) {
    v_color = vec4(u_bgColor.rgb, 1.0);
  } else {
    v_color = vec4(resolveAci7Color(a_rgba.rgb, isAci7, u_lightBg), a_rgba.a);
  }
}
`;

export const TRI_FRAG_SRC = `#version 300 es
precision highp float;

in vec4 v_color;
uniform int u_forceOpaque;
out vec4 outColor;

void main() {
  if (u_forceOpaque != 0) {
    outColor = vec4(v_color.rgb, 1.0);
  } else {
    if (v_color.a <= 0.001) discard;
    outColor = v_color;
  }
}
`;

export const LINE_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_p0;
layout(location = 1) in vec2 a_p1;
layout(location = 2) in vec4 a_rgba;
layout(location = 3) in uint a_layerVpLwt;
layout(location = 4) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform vec2 u_viewportPx;
uniform float u_dpr;
uniform int u_lightBg;
uniform int u_showLineweight;
uniform uint u_activeViewportId;

out vec4 v_color;
out vec2 v_dotUv;
flat out int v_isDot;

void main() {
  uint layerId = a_layerVpLwt & 65535u;
  uint viewportId = (a_layerVpLwt >> 16u) & 255u;
  uint lwt01mm = (a_layerVpLwt >> 24u) & 255u;

  if (viewportId != u_activeViewportId || !isLayerVisible(layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_color = vec4(0.0);
    v_dotUv = vec2(0.0);
    v_isDot = 0;
    return;
  }

  vec2 c0 = (u_rteToClip * vec3(a_p0, 1.0)).xy;
  vec2 c1 = (u_rteToClip * vec3(a_p1, 1.0)).xy;
  vec2 halfVp = u_viewportPx * 0.5;
  vec2 s0 = c0 * halfVp;
  vec2 s1 = c1 * halfVp;

  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isAci7 = (flags & 1u) != 0u;
  bool isDotFlag = (flags & 8u) != 0u;

  float baseWidthPx = max(1.35 * u_dpr, 1.5);
  float widthPx = baseWidthPx;
  if (u_showLineweight != 0) {
    // Physical CAD lineweight: 1 mm ~ 3.78 CSS px at 96 DPI -> 0.01 mm * 0.0378 * dpr.
    float lwtPx = float(lwt01mm) * 0.0378 * u_dpr;
    widthPx = clamp(max(baseWidthPx, lwtPx), baseWidthPx, 24.0 * u_dpr);
  }

  vec2 delta = s1 - s0;
  float segLen = length(delta);
  bool renderAsDot = isDotFlag || segLen < 0.25;

  // 6 vertices forming 2 triangles for a quad:
  // 0: (-1,-1), 1: (+1,-1), 2: (+1,+1), 3: (-1,-1), 4: (+1,+1), 5: (-1,+1)
  vec2 corner;
  if (gl_VertexID == 0 || gl_VertexID == 3) {
    corner = vec2(-1.0, -1.0);
  } else if (gl_VertexID == 1) {
    corner = vec2(1.0, -1.0);
  } else if (gl_VertexID == 2 || gl_VertexID == 4) {
    corner = vec2(1.0, 1.0);
  } else {
    corner = vec2(-1.0, 1.0);
  }

  vec2 screenPos;
  if (renderAsDot) {
    float radius = max(widthPx * 0.65, 1.6 * u_dpr);
    screenPos = s0 + corner * radius;
    v_dotUv = corner;
    v_isDot = 1;
  } else {
    vec2 dir = delta / segLen;
    vec2 normal = vec2(-dir.y, dir.x);
    float halfW = widthPx * 0.5;
    float capExt = halfW * 0.35;
    vec2 basePt = (corner.x < 0.0) ? (s0 - dir * capExt) : (s1 + dir * capExt);
    screenPos = basePt + normal * (corner.y * halfW);
    v_dotUv = vec2(0.0);
    v_isDot = 0;
  }

  vec2 ndcXY = screenPos / halfVp;
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(ndcXY, z, 1.0);
  v_color = vec4(resolveAci7Color(a_rgba.rgb, isAci7, u_lightBg), a_rgba.a);
}
`;

export const LINE_FRAG_SRC = `#version 300 es
precision highp float;

in vec4 v_color;
in vec2 v_dotUv;
flat in int v_isDot;
uniform int u_forceOpaque;
out vec4 outColor;

void main() {
  if (v_isDot != 0 && dot(v_dotUv, v_dotUv) > 1.0) {
    discard;
  }
  if (u_forceOpaque != 0) {
    outColor = vec4(v_color.rgb, 1.0);
  } else {
    if (v_color.a <= 0.001) discard;
    outColor = v_color;
  }
}
`;

export const TEXT_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_rgba;
layout(location = 3) in uint a_layerId;
layout(location = 4) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform int u_lightBg;

out vec2 v_uv;
out vec4 v_color;

void main() {
  if (!isLayerVisible(a_layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_uv = vec2(0.0);
    v_color = vec4(0.0);
    return;
  }

  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isAci7 = (flags & 1u) != 0u;
  v_uv = a_uv;
  v_color = vec4(resolveAci7Color(a_rgba.rgb, isAci7, u_lightBg), a_rgba.a);
}
`;

export const TEXT_FRAG_SRC = `#version 300 es
precision highp float;

in vec2 v_uv;
in vec4 v_color;
uniform sampler2D u_atlas;
out vec4 outColor;

void main() {
  float cov = texture(u_atlas, v_uv).r;
  float alpha = cov * v_color.a;
  if (alpha <= 0.01) discard;
  outColor = vec4(v_color.rgb, alpha);
}
`;

export const CLIP_VERT_SRC = `#version 300 es
precision highp float;

layout(location = 0) in vec2 a_pos;
uniform mat3 u_rteToClip;

void main() {
  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  gl_Position = vec4(clip.xy, 0.0, 1.0);
}
`;

export const CLIP_FRAG_SRC = `#version 300 es
precision highp float;
out vec4 outColor;
void main() {
  outColor = vec4(1.0);
}
`;
