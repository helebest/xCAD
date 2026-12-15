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

/**
 * CPU mirror of the GLSL `resolveSceneColor` + Bit-7 `LITERAL_COLOR` contract shared across
 * `FLAT_VERT_SRC`, `TRI_VERT_SRC`, `DOT_VERT_SRC`, `LINE_VERT_SRC`, and `TEXT_VERT_SRC`.
 */
export function resolveSceneColorCpu(
  rgb: readonly [number, number, number],
  isAci7: boolean,
  isLiteralColor: boolean,
  lightBg: number,
  bgRgb: readonly [number, number, number, ...number[]],
  enforceContrast: number,
): [number, number, number] {
  if (isLiteralColor) {
    return [rgb[0], rgb[1], rgb[2]];
  }
  let c: [number, number, number] = isAci7
    ? lightBg !== 0
      ? [0, 0, 0]
      : [1, 1, 1]
    : [rgb[0], rgb[1], rgb[2]];
  if (enforceContrast === 0) return c;
  const relLum = (v: readonly [number, number, number, ...number[]]): number =>
    0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2];
  const lFg = relLum(c);
  const lBg = relLum(bgRgb);
  if (Math.abs(lFg - lBg) < DELTA_L_MIN) {
    const targetL =
      lightBg === 0 ? Math.min(1, lBg + DELTA_L_MIN + 0.04) : Math.max(0, lBg - DELTA_L_MIN - 0.04);
    if (lFg > 0.001) {
      const gain = targetL / lFg;
      c = [
        Math.min(1, Math.max(0, c[0] * gain)),
        Math.min(1, Math.max(0, c[1] * gain)),
        Math.min(1, Math.max(0, c[2] * gain)),
      ];
      const postL = relLum(c);
      if (Math.abs(postL - lBg) < DELTA_L_MIN) {
        const lift = lightBg === 0 ? 1 : 0;
        const denom = Math.max(0.001, Math.abs(lift - postL));
        const t = Math.min(1, Math.max(0, (DELTA_L_MIN + 0.02 - Math.abs(postL - lBg)) / denom));
        c = [
          c[0] + (lift - c[0]) * t,
          c[1] + (lift - c[1]) * t,
          c[2] + (lift - c[2]) * t,
        ];
      }
    } else {
      c = [targetL, targetL, targetL];
    }
  }
  return c;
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
flat out int v_isWipeout;

void main() {
  uint layerId = a_layerVp & 65535u;
  uint viewportId = (a_layerVp >> 16u) & 255u;
  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isGlyphStroke = (u_allowWipeout == 0) && ((flags & 2u) != 0u);

  if (viewportId != u_activeViewportId || !isLayerVisible(layerId) || (u_showText == 0 && isGlyphStroke)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_color = vec4(0.0);
    v_isWipeout = 0;
    return;
  }

  vec3 clip = u_rteToClip * vec3(a_pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  bool isAci7 = (flags & 1u) != 0u;
  bool isWipeout = (u_allowWipeout != 0) && ((flags & 2u) != 0u);
  bool isLiteralColor = (flags & 128u) != 0u;
  v_isWipeout = isWipeout ? 1 : 0;
  if (isWipeout) {
    v_color = vec4(u_bgColor.rgb, 1.0);
  } else if (isLiteralColor) {
    v_color = a_rgba;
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
flat out int v_isWipeout;

void main() {
  uint layerId = a_layerVp & 65535u;
  uint viewportId = (a_layerVp >> 16u) & 255u;
  if (viewportId != u_activeViewportId || !isLayerVisible(layerId)) {
    gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
    v_color = vec4(0.0);
    v_isWipeout = 0;
    return;
  }

  vec2 pos = (gl_VertexID == 0) ? a_v0 : ((gl_VertexID == 1) ? a_v1 : a_v2);
  vec3 clip = u_rteToClip * vec3(pos, 1.0);
  float z = drawOrderToNdcZ(a_orderAndFlags);
  gl_Position = vec4(clip.xy, z, 1.0);

  uint flags = (a_orderAndFlags >> 24u) & 255u;
  bool isAci7 = (flags & 1u) != 0u;
  bool isWipeout = (flags & 2u) != 0u;
  bool isLiteralColor = (flags & 128u) != 0u;
  v_isWipeout = isWipeout ? 1 : 0;
  if (isWipeout) {
    v_color = vec4(u_bgColor.rgb, 1.0);
  } else if (isLiteralColor) {
    v_color = a_rgba;
  } else {
    v_color = vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
  }
}
`;

export const TRI_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;

in vec4 v_color;
flat in int v_isWipeout;
uniform int u_forceOpaque;
uniform int u_renderMode;
uniform int u_wipeoutEraseAlpha;
uniform vec4 u_colorOverride;
out vec4 outColor;

void main() {
  // WIPEOUT guard runs strictly BEFORE u_forceOpaque and alpha discard so wipeouts
  // write hardware depth to occlude same-sheet geometry while emitting zero coverage/alpha.
  if ((u_renderMode != 0 || u_wipeoutEraseAlpha != 0) && v_isWipeout != 0) {
    outColor = vec4(0.0);
    return;
  }
  if (u_renderMode == 1) {
    if (u_forceOpaque != 0) {
      outColor = vec4(0.0, 1.0, 0.0, 1.0);
    } else {
      if (v_color.a <= 0.001) discard;
      outColor = vec4(0.0, v_color.a, 0.0, v_color.a);
    }
    return;
  }
  if (u_renderMode == 2) {
    if (u_forceOpaque != 0) {
      outColor = vec4(1.0, 0.0, 0.0, 1.0);
    } else {
      if (v_color.a <= 0.001) discard;
      outColor = vec4(v_color.a, 0.0, 0.0, v_color.a);
    }
    return;
  }
  vec3 rgb = (v_isWipeout == 0 && u_colorOverride.a > 0.001)
    ? mix(v_color.rgb, u_colorOverride.rgb, u_colorOverride.a)
    : v_color.rgb;
  if (u_forceOpaque != 0) {
    outColor = vec4(rgb, 1.0);
  } else {
    if (v_color.a <= 0.001) discard;
    outColor = vec4(rgb, v_color.a);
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
  bool isLiteralColor = (flags & 128u) != 0u;

  float sizePx = clamp(1.25 * u_dpr, 1.25, 2.5);
  float effLwt = float(lwt01mm) * u_lwtScale;
  if (!isGlyphStroke && u_showLineweight != 0 && effLwt > 25.0) {
    float lwtPx = effLwt * 0.0378 * u_dpr;
    sizePx = clamp(max(sizePx, lwtPx), sizePx, 5.0 * u_dpr);
  }
  gl_PointSize = sizePx;

  v_color = isLiteralColor
    ? a_rgba
    : vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
}
`;

export const DOT_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;

in vec4 v_color;
uniform int u_forceOpaque;
uniform int u_renderMode;
uniform vec4 u_colorOverride;
out vec4 outColor;

void main() {
  vec2 d = gl_PointCoord - vec2(0.5);
  if (dot(d, d) > 0.25) {
    discard;
  }
  if (u_renderMode != 0) {
    if (u_forceOpaque != 0) {
      outColor = vec4(1.0, 0.0, 0.0, 1.0);
    } else {
      if (v_color.a <= 0.001) discard;
      outColor = vec4(v_color.a, 0.0, 0.0, v_color.a);
    }
    return;
  }
  vec3 rgb = (u_colorOverride.a > 0.001)
    ? mix(v_color.rgb, u_colorOverride.rgb, u_colorOverride.a)
    : v_color.rgb;
  if (u_forceOpaque != 0) {
    outColor = vec4(rgb, 1.0);
  } else {
    if (v_color.a <= 0.001) discard;
    outColor = vec4(rgb, v_color.a);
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
  bool isLiteralColor = (flags & 128u) != 0u;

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
  v_color = isLiteralColor
    ? a_rgba
    : vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
}
`;

export const LINE_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;

in vec4 v_color;
in vec2 v_dotUv;
flat in int v_isDot;
uniform int u_forceOpaque;
uniform int u_renderMode;
uniform vec4 u_colorOverride;
out vec4 outColor;

void main() {
  if (v_isDot != 0 && dot(v_dotUv, v_dotUv) > 1.0) {
    discard;
  }
  if (u_renderMode != 0) {
    if (u_forceOpaque != 0) {
      outColor = vec4(1.0, 0.0, 0.0, 1.0);
    } else {
      if (v_color.a <= 0.001) discard;
      outColor = vec4(v_color.a, 0.0, 0.0, v_color.a);
    }
    return;
  }
  vec3 rgb = (u_colorOverride.a > 0.001)
    ? mix(v_color.rgb, u_colorOverride.rgb, u_colorOverride.a)
    : v_color.rgb;
  if (u_forceOpaque != 0) {
    outColor = vec4(rgb, 1.0);
  } else {
    if (v_color.a <= 0.001) discard;
    outColor = vec4(rgb, v_color.a);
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
  bool isLiteralColor = (flags & 128u) != 0u;
  v_uv = a_uv;
  v_atlasPage = float(atlasPage);
  v_color = isLiteralColor
    ? a_rgba
    : vec4(resolveSceneColor(a_rgba.rgb, isAci7, u_lightBg, u_bgColor.rgb, u_enforceContrast), a_rgba.a);
}
`;

export const TEXT_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;
precision highp sampler2DArray;

in vec2 v_uv;
in vec4 v_color;
flat in float v_atlasPage;
uniform sampler2DArray u_atlas;
uniform int u_renderMode;
uniform vec4 u_colorOverride;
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
  if (u_renderMode != 0) {
    outColor = vec4(alpha, 0.0, 0.0, alpha);
    return;
  }
  vec3 rgb = (u_colorOverride.a > 0.001)
    ? mix(v_color.rgb, u_colorOverride.rgb, u_colorOverride.a)
    : v_color.rgb;
  outColor = vec4(rgb, alpha);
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
precision highp int;

in vec2 v_uv;
uniform sampler2D u_imageTex;
uniform float u_alpha;
uniform int u_forceOpaque;
uniform int u_renderMode;
uniform int u_monochrome;
uniform vec4 u_colorOverride;
out vec4 outColor;

void main() {
  vec4 tex = texture(u_imageTex, v_uv);
  float a = tex.a * u_alpha;
  if (u_renderMode != 0) {
    if (u_forceOpaque != 0) {
      outColor = vec4(0.0, 1.0, 0.0, 1.0);
    } else {
      if (a <= 0.004) discard;
      outColor = vec4(0.0, a, 0.0, a);
    }
    return;
  }
  vec3 baseRgb = tex.rgb;
  if (u_monochrome != 0) {
    float lum = dot(baseRgb, vec3(0.2126, 0.7152, 0.0722));
    baseRgb = vec3(lum);
  }
  vec3 rgb = (u_monochrome == 0 && u_colorOverride.a > 0.001)
    ? mix(baseRgb, u_colorOverride.rgb, u_colorOverride.a)
    : baseRgb;
  if (u_forceOpaque != 0) {
    outColor = vec4(rgb, 1.0);
  } else {
    if (a <= 0.004) discard;
    outColor = vec4(rgb, a);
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

/** Zero-VBO full-screen triangle vertex shader for diff/overlay compositing & hotspot reduction. */
export const FULLSCREEN_QUAD_VERT_SRC = `#version 300 es
precision highp float;

out vec2 v_uv;

void main() {
  vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
  v_uv = pos * 0.5 + 0.5;
  gl_Position = vec4(pos, 0.0, 1.0);
}
`;

/**
 * Dual-channel (`R` = stroke/text, `G` = fill/raster) DPR-adaptive coverage diff compositor:
 * - Neighborhood radius `rad = clamp(int(ceil(u_dpr)), 1, 3)` suppresses MSAA subpixel false positives.
 * - Strictly prioritizes stroke (`R`) diff over fill (`G`) diff so added/removed text over solid fills is detected.
 * - Supports per-category visibility toggles, split curtain (`u_curtainX`), and `u_hotspotEncode` mask output.
 */
export const DIFF_COMPOSITE_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;

in vec2 v_uv;
uniform sampler2D u_texA;
uniform sampler2D u_texB;
uniform vec2 u_texSize;
uniform float u_dpr;
uniform vec4 u_bgColor;
uniform vec4 u_colorAdded;
uniform vec4 u_colorRemoved;
uniform vec4 u_colorUnchanged;
uniform int u_showAdded;
uniform int u_showRemoved;
uniform int u_showUnchanged;
uniform int u_curtainEnabled;
uniform float u_curtainX;
uniform int u_hotspotEncode;

out vec4 outColor;

void main() {
  ivec2 maxCoord = max(ivec2(0), ivec2(u_texSize) - ivec2(1));
  ivec2 px = clamp(ivec2(v_uv * u_texSize), ivec2(0), maxCoord);
  int rad = clamp(int(ceil(u_dpr)), 1, 3);

  vec2 covA = texelFetch(u_texA, px, 0).rg;
  vec2 covB = texelFetch(u_texB, px, 0).rg;
  vec2 maxA = covA;
  vec2 maxB = covB;

  for (int dy = -3; dy <= 3; dy += 1) {
    if (dy < -rad || dy > rad) continue;
    for (int dx = -3; dx <= 3; dx += 1) {
      if (dx < -rad || dx > rad) continue;
      if (dx == 0 && dy == 0) continue;
      ivec2 q = clamp(px + ivec2(dx, dy), ivec2(0), maxCoord);
      maxA = max(maxA, texelFetch(u_texA, q, 0).rg);
      maxB = max(maxB, texelFetch(u_texB, q, 0).rg);
    }
  }

  const float THRESH = 0.12;
  bool sA = covA.r > THRESH;
  bool sB = covB.r > THRESH;
  bool strokeAdded = sB && (maxA.r <= THRESH);
  bool strokeRemoved = sA && (maxB.r <= THRESH);
  bool strokeUnchanged = (sA && maxB.r > THRESH) || (sB && maxA.r > THRESH);

  bool fA = covA.g > THRESH;
  bool fB = covB.g > THRESH;
  bool fillAdded = fB && (maxA.g <= THRESH);
  bool fillRemoved = fA && (maxB.g <= THRESH);
  bool fillUnchanged = (fA && maxB.g > THRESH) || (fB && maxA.g > THRESH);

  bool isAdded = false;
  bool isRemoved = false;
  bool isUnchanged = false;
  float strength = 0.0;

  if (strokeAdded || strokeRemoved || strokeUnchanged) {
    isAdded = strokeAdded;
    isRemoved = strokeRemoved;
    isUnchanged = !strokeAdded && !strokeRemoved && strokeUnchanged;
    strength = isAdded ? covB.r : (isRemoved ? covA.r : max(covA.r, covB.r));
  } else if (fillAdded || fillRemoved || fillUnchanged) {
    isAdded = fillAdded;
    isRemoved = fillRemoved;
    isUnchanged = !fillAdded && !fillRemoved && fillUnchanged;
    strength = isAdded ? covB.g : (isRemoved ? covA.g : max(covA.g, covB.g));
  }

  if (u_hotspotEncode != 0) {
    float rOut = isAdded ? 1.0 : 0.0;
    float gOut = isRemoved ? 1.0 : 0.0;
    outColor = vec4(rOut, gOut, 0.0, max(rOut, gOut));
    return;
  }

  // Split curtain mode: left side displays Sheet A (Removed + Unchanged), right side Sheet B (Added + Unchanged).
  if (u_curtainEnabled != 0) {
    if (v_uv.x < u_curtainX) {
      isAdded = false;
      if (!sA && !fA) {
        isRemoved = false;
        isUnchanged = false;
      }
    } else {
      isRemoved = false;
      if (!sB && !fB) {
        isAdded = false;
        isUnchanged = false;
      }
    }
  }

  vec3 rgb = u_bgColor.rgb;
  if (isAdded && isRemoved) {
    if (u_showAdded != 0 && u_showRemoved != 0) {
      vec3 mixed = 0.5 * (u_colorAdded.rgb + u_colorRemoved.rgb);
      rgb = mix(rgb, mixed, clamp(strength, 0.0, 1.0));
    } else if (u_showAdded != 0) {
      rgb = mix(rgb, u_colorAdded.rgb, clamp(strength * u_colorAdded.a, 0.0, 1.0));
    } else if (u_showRemoved != 0) {
      rgb = mix(rgb, u_colorRemoved.rgb, clamp(strength * u_colorRemoved.a, 0.0, 1.0));
    }
  } else if (isAdded) {
    if (u_showAdded != 0) {
      rgb = mix(rgb, u_colorAdded.rgb, clamp(strength * u_colorAdded.a, 0.0, 1.0));
    }
  } else if (isRemoved) {
    if (u_showRemoved != 0) {
      rgb = mix(rgb, u_colorRemoved.rgb, clamp(strength * u_colorRemoved.a, 0.0, 1.0));
    }
  } else if (isUnchanged) {
    if (u_showUnchanged != 0) {
      rgb = mix(rgb, u_colorUnchanged.rgb, clamp(strength * u_colorUnchanged.a, 0.0, 1.0));
    }
  }

  outColor = vec4(rgb, 1.0);
}
`;

/** GPU `8×8` Max-Reduction shader downsampling `512×512` diff mask into `64×64` without diluting 1px lines. */
export const HOTSPOT_REDUCE_FRAG_SRC = `#version 300 es
precision highp float;
precision highp int;

in vec2 v_uv;
uniform sampler2D u_sourceTex;
out vec4 outColor;

void main() {
  ivec2 basePx = ivec2(floor(gl_FragCoord.xy)) * 8;
  vec4 acc = vec4(0.0);
  for (int dy = 0; dy < 8; dy += 1) {
    for (int dx = 0; dx < 8; dx += 1) {
      acc = max(acc, texelFetch(u_sourceTex, basePx + ivec2(dx, dy), 0));
    }
  }
  outColor = acc;
}
`;

/** Single-pass resolved-sheet compositor for up to 4-sheet Multi-Overlay (`u_opacityScale`, premultiplied alpha). */
export const OVERLAY_COMPOSITE_FRAG_SRC = `#version 300 es
precision highp float;

in vec2 v_uv;
uniform sampler2D u_sheetTex;
uniform float u_opacityScale;
out vec4 outColor;

void main() {
  vec4 tex = texture(u_sheetTex, v_uv);
  float a = clamp(tex.a * u_opacityScale, 0.0, 1.0);
  if (a <= 0.001) discard;
  outColor = vec4(tex.rgb * u_opacityScale, a);
}
`;
