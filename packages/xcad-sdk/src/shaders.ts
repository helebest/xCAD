/**
 * WebGL2 (`#version 300 es`) shader sources for xCAD's 2-pass `DEPTH24_STENCIL8` pipeline.
 *
 * Shared invariants across all shaders:
 * - `8 KiB` Layer UBO (`u_layerMask[512]` of `uvec4` = 65,536 visibility bits for full `layer_id: u16`)
 * - 22-bit normalized `draw_order` depth mapping (`0..4,194,303` -> `[+0.9999, -0.9999]`),
 *   giving ~4 depth buffer steps per adjacent `draw_order` (`k` vs `k+1`) in 24-bit depth.
 * - ACI 7 dark/light auto-inversion, eye-care gray (`#252a32`) perceptual luminance guard
 *   (`DELTA_L_MIN = 0.08`), and `WIPEOUT` background mask fill.
 * - Crisp 1.0 physical pixel hairlines (`gl.LINES`) for default/thin lines and all SHX `GLYPH_STROKE`
 *   strokes, proportional `gl.POINTS` round dots, screen-space quads strictly for heavy lineweights
 *   scaled by `u_lwtScale`, and `u_showText` 0.00 ms SHX glyph-stroke culling.
 * - `TEXTURE_2D_ARRAY` multi-page `GlyphAtlas` (`sampler2DArray`) keeping `TEXT_VERTEX_STRIDE === 28 B`.
 */

/** Minimum perceptual relative luminance difference `|L_fg - L_bg|` enforced on eye-care gray theme. */
export const DELTA_L_MIN = 0.08;

/** Packed text vertex stride in bytes (`vec2 pos` + `vec2 uv` + `rgba8` + `u32 layerPage` + `u32 orderAndFlags`). */
export const TEXT_VERTEX_STRIDE = 28;

/** Packs `layerId` (u16, bits 0..15) and `atlasPage` (u8, bits 16..23) into the 32-bit `a_layerPage` attribute. */
export function packLayerAndAtlasPage(layerId: number, atlasPage: number): number {
  return ((layerId & 0xffff) | ((atlasPage & 0xff) << 16)) >>> 0;
}

const COMMON_HEADER = `#version 300 es
precision highp float;
precision highp int;

const float DELTA_L_MIN = 0.08;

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

float relativeLuminance(vec3 rgb) {
  return dot(rgb, vec3(0.2126, 0.7152, 0.0722));
}

vec3 resolveAci7Color(vec3 rgb, bool isAci7, int lightBg) {
  if (!isAci7) return rgb;
  return (lightBg != 0) ? vec3(0.0, 0.0, 0.0) : vec3(1.0, 1.0, 1.0);
}

vec3 resolveSceneColor(vec3 rgb, bool isAci7, int lightBg, vec3 bgRgb, int enforceContrast) {
  vec3 c = resolveAci7Color(rgb, isAci7, lightBg);
  if (enforceContrast == 0) return c;
  float lFg = relativeLuminance(c);
  float lBg = relativeLuminance(bgRgb);
  if (abs(lFg - lBg) < DELTA_L_MIN) {
    float targetL = (lightBg == 0)
      ? min(1.0, lBg + DELTA_L_MIN + 0.04)
      : max(0.0, lBg - DELTA_L_MIN - 0.04);
    if (lFg > 0.001) {
      float gain = targetL / lFg;
      c = clamp(c * gain, vec3(0.0), vec3(1.0));
      float postL = relativeLuminance(c);
      if (abs(postL - lBg) < DELTA_L_MIN) {
        vec3 lift = (lightBg == 0) ? vec3(1.0) : vec3(0.0);
        float denom = max(0.001, abs(relativeLuminance(lift) - postL));
        float t = clamp((DELTA_L_MIN + 0.02 - abs(postL - lBg)) / denom, 0.0, 1.0);
        c = mix(c, lift, t);
      }
    } else {
      c = vec3(targetL);
    }
  }
  return c;
}
`;

/**
 * Non-instanced 20-byte vertex shader shared by opaque `TRI0` (`gl.TRIANGLES`) and
 * opaque hairline `LIN0` (`gl.LINES`), avoiding per-instance vertex-fetch overhead on large scenes.
 */
export const FLAT_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec4 a_rgba;
layout(location = 2) in uint a_layerVp;
layout(location = 3) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform int u_lightBg;
uniform int u_enforceContrast;
uniform vec4 u_bgColor;
uniform uint u_activeViewportId;
uniform int u_allowWipeout;
uniform int u_showText;

out vec4 v_color;

void main() {
  uint layerId = a_layerVp & 65535u;
  uint viewportId = (a_layerVp >> 16u) & 255u;
  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isGlyphStroke = (u_allowWipeout == 0) && ((flags & 2u) != 0u);

  if (viewportId != u_activeViewportId || !isLayerVisible(layerId) || (u_showText == 0 && isGlyphStroke)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_color = vec4(0.0);
    return;
  }

  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  bool isAci7 = (flags & 1u) != 0u;
  bool isWipeout = (u_allowWipeout != 0) && ((flags & 2u) != 0u);
  if (isWipeout) {
    v_color = vec4(u_bgColor.rgb, 1.0);
  } else {
    v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
  }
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
uniform int u_enforceContrast;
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
    v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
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

/** Non-instanced crisp round point shader for `LINE_FLAG_DOT_POINT` (`gl.POINTS`). */
export const DOT_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec4 a_rgba;
layout(location = 2) in uint a_layerVpLwt;
layout(location = 3) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform float u_dpr;
uniform int u_lightBg;
uniform int u_enforceContrast;
uniform vec4 u_bgColor;
uniform int u_showLineweight;
uniform float u_lwtScale;
uniform int u_showText;
uniform uint u_activeViewportId;

out vec4 v_color;

void main() {
  uint layerId = a_layerVpLwt & 65535u;
  uint viewportId = (a_layerVpLwt >> 16u) & 255u;
  uint lwt01mm = (a_layerVpLwt >> 24u) & 255u;
  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isGlyphStroke = (flags & 2u) != 0u;

  if (viewportId != u_activeViewportId || !isLayerVisible(layerId) || (u_showText == 0 && isGlyphStroke)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    gl_PointSize = 0.0;
    v_color = vec4(0.0);
    return;
  }

  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  bool isAci7 = (flags & 1u) != 0u;

  float sizePx = clamp(1.25 * u_dpr, 1.25, 2.5);
  float effLwt = float(lwt01mm) * u_lwtScale;
  if (!isGlyphStroke && u_showLineweight != 0 && effLwt > 25.0) {
    float lwtPx = effLwt * 0.0378 * u_dpr;
    sizePx = clamp(max(sizePx, lwtPx), sizePx, 5.0 * u_dpr);
  }
  gl_PointSize = sizePx;

  v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
}
`;

export const DOT_FRAG_SRC = `#version 300 es
precision highp float;

in vec4 v_color;
uniform int u_forceOpaque;
out vec4 outColor;

void main() {
  vec2 d = gl_PointCoord - vec2(0.5);
  if (dot(d, d) > 0.25) {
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
uniform int u_enforceContrast;
uniform vec4 u_bgColor;
uniform int u_showLineweight;
uniform float u_lwtScale;
uniform int u_showText;
uniform uint u_activeViewportId;

out vec4 v_color;
out vec2 v_dotUv;
flat out int v_isDot;

void main() {
  uint layerId = a_layerVpLwt & 65535u;
  uint viewportId = (a_layerVpLwt >> 16u) & 255u;
  uint lwt01mm = (a_layerVpLwt >> 24u) & 255u;
  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isGlyphStroke = (flags & 2u) != 0u;

  if (viewportId != u_activeViewportId || !isLayerVisible(layerId) || (u_showText == 0 && isGlyphStroke)) {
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

  bool isAci7 = (flags & 1u) != 0u;
  bool isDotFlag = (flags & 8u) != 0u;

  // Crisp 1.0 physical pixel hairline for default/thin lines and all SHX glyph strokes;
  // scale explicit heavy lineweights (effLwt > 25) cleanly via u_lwtScale when showLineweight is enabled.
  float widthPx = 1.0;
  float effLwt = float(lwt01mm) * u_lwtScale;
  if (!isGlyphStroke && u_showLineweight != 0 && effLwt > 25.0) {
    float lwtPx = effLwt * 0.0378 * u_dpr;
    widthPx = clamp(lwtPx, 1.0, 12.0 * u_dpr);
  }

  vec2 delta = s1 - s0;
  float segLen = length(delta);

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
  if (isDotFlag) {
    float dotDiamPx = clamp(1.25 * u_dpr, 1.25, 2.5);
    if (!isGlyphStroke && u_showLineweight != 0 && effLwt > 25.0) {
      float lwtPx = effLwt * 0.0378 * u_dpr;
      dotDiamPx = clamp(max(dotDiamPx, lwtPx), dotDiamPx, 5.0 * u_dpr);
    }
    float radius = dotDiamPx * 0.5;
    screenPos = s0 + corner * radius;
    v_dotUv = corner;
    v_isDot = 1;
  } else if (segLen < 0.001) {
    // Subpixel degenerate segment: keep strictly 1px instead of inflating to a polka dot.
    screenPos = s0 + corner * (widthPx * 0.5);
    v_dotUv = vec2(0.0);
    v_isDot = 0;
  } else {
    vec2 dir = delta / segLen;
    vec2 normal = vec2(-dir.y, dir.x);
    float halfW = widthPx * 0.5;
    float capExt = (widthPx > 1.5) ? (halfW * 0.25) : 0.0;
    vec2 basePt = (corner.x < 0.0) ? (s0 - dir * capExt) : (s1 + dir * capExt);
    screenPos = basePt + normal * (corner.y * halfW);
    v_dotUv = vec2(0.0);
    v_isDot = 0;
  }

  vec2 ndcXY = screenPos / halfVp;
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(ndcXY, z, 1.0);
  v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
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
layout(location = 3) in uint a_layerPage;
layout(location = 4) in uint a_orderAndFlags;

uniform mat3 u_rteToClip;
uniform int u_lightBg;
uniform int u_enforceContrast;
uniform vec4 u_bgColor;

out vec2 v_uv;
out vec4 v_color;
flat out float v_atlasPage;

void main() {
  uint layerId = a_layerPage & 65535u;
  uint atlasPage = (a_layerPage >> 16u) & 255u;

  if (!isLayerVisible(layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_uv = vec2(0.0);
    v_color = vec4(0.0);
    v_atlasPage = 0.0;
    return;
  }

  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isAci7 = (flags & 1u) != 0u;
  v_uv = a_uv;
  v_atlasPage = float(atlasPage);
  v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
}
`;

export const TEXT_FRAG_SRC = `#version 300 es
precision highp float;
precision highp sampler2DArray;

in vec2 v_uv;
in vec4 v_color;
flat in float v_atlasPage;
uniform sampler2DArray u_atlas;
out vec4 outColor;

void main() {
  // 4-tap anisotropic supersampled box filter using screen-space UV derivatives so
  // horizontally compressed glyphs (e.g. width_factor=0.5 at 800% zoom) preserve thin
  // vertical stems while keeping every tap strictly inside the 2 px GLYPH_PADDING_PX border.
  vec2 maxOff = vec2(1.25 / 2048.0);
  vec2 dUdx = dFdx(v_uv) * 0.35;
  vec2 dUdy = dFdy(v_uv) * 0.35;

  vec2 o0 = clamp(-dUdx - dUdy, -maxOff, maxOff);
  vec2 o1 = clamp( dUdx - dUdy, -maxOff, maxOff);
  vec2 o2 = clamp(-dUdx + dUdy, -maxOff, maxOff);
  vec2 o3 = clamp( dUdx + dUdy, -maxOff, maxOff);

  float c0 = texture(u_atlas, vec3(v_uv + o0, v_atlasPage)).r;
  float c1 = texture(u_atlas, vec3(v_uv + o1, v_atlasPage)).r;
  float c2 = texture(u_atlas, vec3(v_uv + o2, v_atlasPage)).r;
  float c3 = texture(u_atlas, vec3(v_uv + o3, v_atlasPage)).r;
  float avg = 0.25 * (c0 + c1 + c2 + c3);
  float peak = max(max(c0, c1), max(c2, c3));

  // Gentle stem-coverage preservation strictly under strong minification (> 1.5 texels/px).
  vec2 fw = fwidth(v_uv);
  float minification = max(fw.x, fw.y) * 2048.0;
  float boost = smoothstep(1.5, 4.5, minification) * 0.35;
  float cov = mix(avg, max(avg, peak * 0.85), boost);

  float alpha = cov * v_color.a;
  if (alpha <= 0.01) discard;
  outColor = vec4(v_color.rgb, alpha);
}
`;

/** Textured raster quad shader for `IMG0` records (supports both Pass 1 opaque & Pass 2 blended). */
export const IMAGE_VERT_SRC = `${COMMON_HEADER}
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;

uniform mat3 u_rteToClip;
uniform uint u_layerId;
uniform uint u_orderAndFlags;

out vec2 v_uv;

void main() {
  if (!isLayerVisible(u_layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_uv = vec2(0.0);
    return;
  }
  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(u_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);
  v_uv = a_uv;
}
`;

export const IMAGE_FRAG_SRC = `#version 300 es
precision highp float;

in vec2 v_uv;
uniform sampler2D u_imageTex;
uniform float u_alpha;
uniform int u_forceOpaque;
out vec4 outColor;

void main() {
  vec4 tex = texture(u_imageTex, v_uv);
  float a = tex.a * u_alpha;
  if (u_forceOpaque != 0) {
    outColor = vec4(tex.rgb, 1.0);
  } else {
    if (a <= 0.004) discard;
    outColor = vec4(tex.rgb, a);
  }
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
