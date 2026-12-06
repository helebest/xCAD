/*
 * xCAD WASI Bridge for LibreDWG (GPL-3.0-or-later)
 *
 * This bridge is compiled together with LibreDWG into the standalone WASI module
 * `bin/libredwg_wasi.wasm`, which is loaded dynamically at runtime inside a
 * memory- and time-bounded Wasmtime sandbox (never statically linked or embedded
 * via `include_bytes!` into Apache-2.0 crates).
 *
 * Text encoding contract:
 *   - For R2007+ drawings (`from_version >= R_2007`), `BITCODE_T` fields are
 *     UTF-16LE (`BITCODE_TU`) and are converted to UTF-8 (encoding tag = 1).
 *   - For pre-R2007 drawings (`from_version < R_2007`), `BITCODE_T` / `BITCODE_TV`
 *     bytes are forwarded verbatim (encoding tag = 0) together with
 *     `HEADER.DWGCODEPAGE` and `header.codepage` so the host decodes legacy
 *     codepages (e.g. CP936/GB18030) losslessly without garbling CJK text.
 */

#include "config.h"
#include "dwg.h"
#include "bits.h"

#include <math.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#ifndef M_PI
#define M_PI 3.14159265358979323846
#endif

#define XDW_MAGIC_0 'X'
#define XDW_MAGIC_1 'D'
#define XDW_MAGIC_2 'W'
#define XDW_MAGIC_3 '1'
#define XDW_VERSION 5

#define ENC_RAW_CODEPAGE 0
#define ENC_UTF8 1

#define ENT_LINE 1
#define ENT_LWPOLYLINE 2
#define ENT_POLYLINE_2D 3
#define ENT_CIRCLE 4
#define ENT_ARC 5
#define ENT_ELLIPSE 6
#define ENT_SPLINE 7
#define ENT_TEXT 8
#define ENT_MTEXT 9
#define ENT_INSERT 10
#define ENT_MINSERT 11
#define ENT_SOLID 12
#define ENT_HATCH 13
#define ENT_WIPEOUT 14
#define ENT_VIEWPORT 15
#define ENT_POINT 16
#define ENT_CUSTOM_PROXY 17
#define ENT_RASTER_IMAGE 18

#define MAX_CUSTOM_BLOB_BYTES (4u * 1024u * 1024u)
#define MAX_CUSTOM_HANDLES 65536u

typedef struct
{
  uint8_t *data;
  size_t len;
  size_t cap;
  int oom;
} ByteBuf;

static int
bb_reserve (ByteBuf *b, size_t extra)
{
  if (b->oom)
    return 0;
  if (extra > SIZE_MAX - b->len)
    {
      b->oom = 1;
      return 0;
    }
  size_t need = b->len + extra;
  if (need <= b->cap)
    return 1;
  size_t new_cap = b->cap ? b->cap : 4096;
  while (new_cap < need)
    {
      if (new_cap > SIZE_MAX / 2)
        {
          new_cap = need;
          break;
        }
      new_cap *= 2;
    }
  uint8_t *p = (uint8_t *)realloc (b->data, new_cap);
  if (!p)
    {
      b->oom = 1;
      return 0;
    }
  b->data = p;
  b->cap = new_cap;
  return 1;
}

static void
bb_u8 (ByteBuf *b, uint8_t v)
{
  if (bb_reserve (b, 1))
    b->data[b->len++] = v;
}

static void
bb_u16 (ByteBuf *b, uint16_t v)
{
  if (bb_reserve (b, 2))
    {
      b->data[b->len++] = (uint8_t)(v & 0xFFu);
      b->data[b->len++] = (uint8_t)((v >> 8) & 0xFFu);
    }
}

static void
bb_i16 (ByteBuf *b, int16_t v)
{
  bb_u16 (b, (uint16_t)v);
}

static void
bb_u32 (ByteBuf *b, uint32_t v)
{
  if (bb_reserve (b, 4))
    {
      b->data[b->len++] = (uint8_t)(v & 0xFFu);
      b->data[b->len++] = (uint8_t)((v >> 8) & 0xFFu);
      b->data[b->len++] = (uint8_t)((v >> 16) & 0xFFu);
      b->data[b->len++] = (uint8_t)((v >> 24) & 0xFFu);
    }
}

static void
bb_patch_u32 (ByteBuf *b, size_t offset, uint32_t v)
{
  if (!b->oom && offset + 4 <= b->len)
    {
      b->data[offset + 0] = (uint8_t)(v & 0xFFu);
      b->data[offset + 1] = (uint8_t)((v >> 8) & 0xFFu);
      b->data[offset + 2] = (uint8_t)((v >> 16) & 0xFFu);
      b->data[offset + 3] = (uint8_t)((v >> 24) & 0xFFu);
    }
}

static void
bb_u64 (ByteBuf *b, uint64_t v)
{
  if (bb_reserve (b, 8))
    {
      for (int i = 0; i < 8; i++)
        b->data[b->len++] = (uint8_t)((v >> (i * 8)) & 0xFFu);
    }
}

static void
bb_f64 (ByteBuf *b, double v)
{
  uint64_t bits = 0;
  if (!isfinite (v))
    v = 0.0;
  memcpy (&bits, &v, sizeof (bits));
  bb_u64 (b, bits);
}

static void
bb_bytes (ByteBuf *b, uint8_t enc, const uint8_t *ptr, size_t len)
{
  if (!ptr || len == 0)
    {
      bb_u8 (b, enc);
      bb_u32 (b, 0);
      return;
    }
  if (len > 16u * 1024u * 1024u)
    len = 16u * 1024u * 1024u;
  bb_u8 (b, enc);
  bb_u32 (b, (uint32_t)len);
  if (bb_reserve (b, len))
    {
      memcpy (b->data + b->len, ptr, len);
      b->len += len;
    }
}

static void
bb_cstr_raw (ByteBuf *b, const char *s)
{
  if (!s)
    bb_bytes (b, ENC_RAW_CODEPAGE, NULL, 0);
  else
    bb_bytes (b, ENC_RAW_CODEPAGE, (const uint8_t *)s, strlen (s));
}

static void
bb_cstr_utf8 (ByteBuf *b, const char *s)
{
  if (!s)
    bb_bytes (b, ENC_UTF8, NULL, 0);
  else
    bb_bytes (b, ENC_UTF8, (const uint8_t *)s, strlen (s));
}

static int
is_r2007_plus (const Dwg_Data *dwg)
{
  return dwg->header.from_version >= R_2007;
}

static void
bb_dwg_text (ByteBuf *b, const Dwg_Data *dwg, const BITCODE_T t)
{
  if (!t)
    {
      bb_bytes (b, ENC_UTF8, NULL, 0);
      return;
    }
  if (is_r2007_plus (dwg))
    {
      char *utf8 = bit_convert_TU ((BITCODE_TU)t);
      if (utf8)
        {
          bb_cstr_utf8 (b, utf8);
          free (utf8);
        }
      else
        {
          bb_bytes (b, ENC_UTF8, NULL, 0);
        }
    }
  else
    {
      bb_cstr_raw (b, (const char *)t);
    }
}

static void
bb_dwg_tv (ByteBuf *b, const Dwg_Data *dwg, const BITCODE_TV tv)
{
  (void)dwg;
  if (!tv)
    bb_bytes (b, ENC_RAW_CODEPAGE, NULL, 0);
  else
    bb_cstr_raw (b, tv);
}

static uint32_t
extract_true_color (const Dwg_Color *c)
{
  if (!c)
    return 0;
  /* DWG R2004+ true color uses method 0xC2 (ByColor) or rgb upper byte 0xC2. */
  uint8_t method = c->method ? (uint8_t)c->method : (uint8_t)((c->rgb >> 24) & 0xFFu);
  if (method == 0xC2u)
    return 0x01000000u | (c->rgb & 0x00FFFFFFu);
  return 0;
}

static int16_t
extract_aci_index (const Dwg_Color *c)
{
  if (!c)
    return 256;
  /* In LibreDWG R2004+ CMC/ENC decoding, ACI colors carry method 0xC3 with the
     ACI index in the low byte of `rgb` while `color.index` may stay 256. */
  uint8_t method = c->method ? (uint8_t)c->method : (uint8_t)((c->rgb >> 24) & 0xFFu);
  if (method == 0xC0u)
    return 256; /* ByLayer */
  if (method == 0xC1u)
    return 0; /* ByBlock */
  if (method == 0xC3u)
    {
      uint32_t low24 = c->rgb & 0x00FFFFFFu;
      if (low24 == 0x100u)
        return 256; /* ByLayer */
      if (low24 == 0u)
        return 0; /* ByBlock */
      return (int16_t)(c->rgb & 0xFFu);
    }
  return (int16_t)c->index;
}

static uint8_t
extract_alpha (const Dwg_Color *c)
{
  if (!c)
    return 255;
  if (c->alpha_type == 3)
    return (uint8_t)(c->alpha & 0xFFu);
  return 255;
}

static int16_t
convert_linewt_01mm (int raw_lw)
{
  int dxf_lw = dxf_cvt_lweight (raw_lw);
  if (dxf_lw < 0)
    return (int16_t)dxf_lw; /* -1 ByLayer, -2 ByBlock, -3 Default */
  if (dxf_lw > 255)
    dxf_lw = 255;
  return (int16_t)dxf_lw; /* dxf_cvt_lweight already returns 0.01 mm units (25 = 0.25 mm) */
}

static void
resolve_layer_name (ByteBuf *b, Dwg_Data *dwg, BITCODE_H ref)
{
  if (!ref)
    {
      bb_cstr_utf8 (b, "0");
      return;
    }
  Dwg_Object *obj = dwg_ref_object_silent (dwg, ref);
  if (obj && obj->supertype == DWG_SUPERTYPE_OBJECT
      && obj->fixedtype == DWG_TYPE_LAYER && obj->tio.object
      && obj->tio.object->tio.LAYER && obj->tio.object->tio.LAYER->name)
    {
      bb_dwg_text (b, dwg, obj->tio.object->tio.LAYER->name);
      return;
    }
  bb_cstr_utf8 (b, "0");
}

static void
resolve_ltype_name (ByteBuf *b, Dwg_Data *dwg, BITCODE_H ref, uint8_t ltype_flags)
{
  if (ltype_flags == 0)
    {
      bb_cstr_utf8 (b, "BYLAYER");
      return;
    }
  if (ltype_flags == 1)
    {
      bb_cstr_utf8 (b, "BYBLOCK");
      return;
    }
  if (ltype_flags == 2)
    {
      bb_cstr_utf8 (b, "CONTINUOUS");
      return;
    }
  if (ref)
    {
      Dwg_Object *obj = dwg_ref_object_silent (dwg, ref);
      if (obj && obj->supertype == DWG_SUPERTYPE_OBJECT
          && obj->fixedtype == DWG_TYPE_LTYPE && obj->tio.object
          && obj->tio.object->tio.LTYPE && obj->tio.object->tio.LTYPE->name)
        {
          bb_dwg_text (b, dwg, obj->tio.object->tio.LTYPE->name);
          return;
        }
    }
  bb_cstr_utf8 (b, "BYLAYER");
}

static void
resolve_style_name (ByteBuf *b, Dwg_Data *dwg, BITCODE_H ref)
{
  if (ref)
    {
      Dwg_Object *obj = dwg_ref_object_silent (dwg, ref);
      if (obj && obj->supertype == DWG_SUPERTYPE_OBJECT
          && obj->fixedtype == DWG_TYPE_STYLE && obj->tio.object
          && obj->tio.object->tio.STYLE && obj->tio.object->tio.STYLE->name)
        {
          bb_dwg_text (b, dwg, obj->tio.object->tio.STYLE->name);
          return;
        }
    }
  bb_cstr_utf8 (b, "Standard");
}

static void
resolve_style_name_or_empty (ByteBuf *b, Dwg_Data *dwg, BITCODE_H ref)
{
  if (ref)
    {
      Dwg_Object *obj = dwg_ref_object_silent (dwg, ref);
      if (obj && obj->supertype == DWG_SUPERTYPE_OBJECT
          && obj->fixedtype == DWG_TYPE_STYLE && obj->tio.object
          && obj->tio.object->tio.STYLE && obj->tio.object->tio.STYLE->name)
        {
          bb_dwg_text (b, dwg, obj->tio.object->tio.STYLE->name);
          return;
        }
    }
  bb_bytes (b, ENC_UTF8, NULL, 0);
}

static int
ascii_ci_eq (const char *a, const char *b)
{
  if (!a || !b)
    return 0;
  while (*a && *b)
    {
      unsigned char ca = (unsigned char)*a++;
      unsigned char cb = (unsigned char)*b++;
      if (ca >= 'A' && ca <= 'Z')
        ca = (unsigned char)(ca - 'A' + 'a');
      if (cb >= 'A' && cb <= 'Z')
        cb = (unsigned char)(cb - 'A' + 'a');
      if (ca != cb)
        return 0;
    }
  return *a == 0 && *b == 0;
}

static int
ascii_ci_starts_with (const char *s, const char *prefix)
{
  if (!s || !prefix)
    return 0;
  while (*prefix)
    {
      if (!*s)
        return 0;
      unsigned char ca = (unsigned char)*s++;
      unsigned char cb = (unsigned char)*prefix++;
      if (ca >= 'A' && ca <= 'Z')
        ca = (unsigned char)(ca - 'A' + 'a');
      if (cb >= 'A' && cb <= 'Z')
        cb = (unsigned char)(cb - 'A' + 'a');
      if (ca != cb)
        return 0;
    }
  return 1;
}

static size_t
format_hex_suffix (char *buf, uint64_t val)
{
  static const char hex[] = "0123456789abcdef";
  char tmp[16];
  size_t n = 0;
  do
    {
      tmp[n++] = hex[val & 0xFu];
      val >>= 4;
    }
  while (val != 0 && n < 16);
  buf[0] = '#';
  for (size_t i = 0; i < n; i++)
    buf[1 + i] = tmp[n - 1 - i];
  buf[1 + n] = '\0';
  return 1 + n;
}

/*
 * Shared canonical key writer for BLOCK_HEADER definitions AND references
 * (INSERT, MINSERT, DIMENSION, TABLE). Non-layout anonymous blocks (*D, *U, *T, *X)
 * frequently share an unnumbered name in binary DWG; qualifying them with their
 * unique handle guarantees 1:1 definition/reference matching without collisions.
 */
static void
write_block_header_key (ByteBuf *b, const Dwg_Data *dwg, const Dwg_Object *bh_obj)
{
  if (!bh_obj || bh_obj->supertype != DWG_SUPERTYPE_OBJECT
      || bh_obj->fixedtype != DWG_TYPE_BLOCK_HEADER || !bh_obj->tio.object
      || !bh_obj->tio.object->tio.BLOCK_HEADER)
    {
      bb_bytes (b, ENC_UTF8, NULL, 0);
      return;
    }
  const Dwg_Object_BLOCK_HEADER *bh = bh_obj->tio.object->tio.BLOCK_HEADER;
  if (!bh->name)
    {
      bb_bytes (b, ENC_UTF8, NULL, 0);
      return;
    }

  char *owned_utf8 = NULL;
  const char *name_str = NULL;
  uint8_t enc = ENC_RAW_CODEPAGE;
  if (is_r2007_plus (dwg))
    {
      owned_utf8 = bit_convert_TU ((BITCODE_TU)bh->name);
      name_str = owned_utf8 ? owned_utf8 : "";
      enc = ENC_UTF8;
    }
  else
    {
      name_str = (const char *)bh->name;
      enc = ENC_RAW_CODEPAGE;
    }

  int is_layout_name = ascii_ci_eq (name_str, "*Model_Space")
                       || ascii_ci_starts_with (name_str, "*Paper_Space");
  int is_anon_non_layout = !is_layout_name && (bh->anonymous || name_str[0] == '*');

  if (is_anon_non_layout && bh_obj->handle.value != 0)
    {
      char suffix[20];
      size_t slen = format_hex_suffix (suffix, (uint64_t)bh_obj->handle.value);
      size_t nlen = strlen (name_str);
      size_t total = nlen + slen;
      if (total > 16u * 1024u * 1024u)
        total = 16u * 1024u * 1024u;
      bb_u8 (b, enc);
      bb_u32 (b, (uint32_t)total);
      if (bb_reserve (b, total))
        {
          size_t c1 = nlen < total ? nlen : total;
          memcpy (b->data + b->len, name_str, c1);
          b->len += c1;
          size_t rem = total - c1;
          if (rem > 0)
            {
              memcpy (b->data + b->len, suffix, rem);
              b->len += rem;
            }
        }
    }
  else
    {
      bb_bytes (b, enc, (const uint8_t *)name_str, strlen (name_str));
    }

  free (owned_utf8);
}

static void
resolve_block_name (ByteBuf *b, Dwg_Data *dwg, BITCODE_H ref, const char *fallback_tv)
{
  if (ref)
    {
      Dwg_Object *obj = dwg_ref_object_silent (dwg, ref);
      if (obj && obj->supertype == DWG_SUPERTYPE_OBJECT
          && obj->fixedtype == DWG_TYPE_BLOCK_HEADER && obj->tio.object
          && obj->tio.object->tio.BLOCK_HEADER
          && obj->tio.object->tio.BLOCK_HEADER->name)
        {
          write_block_header_key (b, dwg, obj);
          return;
        }
    }
  if (fallback_tv)
    bb_cstr_raw (b, fallback_tv);
  else
    bb_bytes (b, ENC_UTF8, NULL, 0);
}

static void
write_entity_common (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *obj,
                     uint8_t kind, double ex, double ey, double ez)
{
  const Dwg_Object_Entity *ent = obj->tio.entity;
  bb_u8 (b, kind);
  bb_u64 (b, (uint64_t)obj->handle.value);
  resolve_layer_name (b, dwg, ent->layer);
  resolve_ltype_name (b, dwg, ent->ltype, (uint8_t)ent->ltype_flags);
  bb_i16 (b, extract_aci_index (&ent->color));
  bb_u32 (b, extract_true_color (&ent->color));
  bb_u8 (b, extract_alpha (&ent->color));
  bb_i16 (b, convert_linewt_01mm (ent->linewt));
  bb_f64 (b, ent->ltype_scale > 0.0 ? ent->ltype_scale : 1.0);
  bb_u8 (b, (uint8_t)(ent->invisible ? 1 : 0));
  bb_f64 (b, ex);
  bb_f64 (b, ey);
  bb_f64 (b, ez);
}

static int
hatch_adaptive_arc_steps (double radius, double sweep)
{
  double r = fabs (radius);
  double sw = fabs (sweep);
  if (!isfinite (r) || !isfinite (sw) || sw <= 1e-9)
    return 16;
  double tol = fmax (r * 0.0005, 0.05);
  if (r > 1e-9 && tol > r * 0.02)
    tol = r * 0.02;
  double cos_arg = 1.0 - (r > 1e-9 ? tol / r : 0.01);
  if (cos_arg < -1.0)
    cos_arg = -1.0;
  if (cos_arg > 1.0)
    cos_arg = 1.0;
  double max_step = 2.0 * acos (cos_arg);
  if (!isfinite (max_step) || max_step < (2.0 * M_PI / 64.0))
    max_step = 2.0 * M_PI / 64.0;
  int steps = (int)ceil (sw / max_step);
  if (steps < 16)
    steps = 16;
  if (steps > 64)
    steps = 64;
  return steps;
}

static int
eval_hatch_nurbs_point (int degree, const BITCODE_BD *knots,
                        const Dwg_HATCH_ControlPoint *ctrl, uint32_t nc,
                        int is_rational, double t, double *ox, double *oy)
{
  if (degree < 1 || degree > 7 || nc <= (uint32_t)degree)
    return 0;
  uint32_t n = nc - 1;
  uint32_t k = (uint32_t)degree;
  if (t >= knots[n + 1])
    {
      k = n;
    }
  else
    {
      for (uint32_t idx = (uint32_t)degree; idx <= n; idx++)
        {
          if (t >= knots[idx] && t < knots[idx + 1])
            {
              k = idx;
              break;
            }
        }
    }

  double d[8][3];
  for (int j = 0; j <= degree; j++)
    {
      const Dwg_HATCH_ControlPoint *cp = &ctrl[k - (uint32_t)degree + (uint32_t)j];
      double w = (is_rational && isfinite (cp->weight) && cp->weight > 1e-9)
                     ? cp->weight
                     : 1.0;
      d[j][0] = cp->point.x * w;
      d[j][1] = cp->point.y * w;
      d[j][2] = w;
    }

  for (int r = 1; r <= degree; r++)
    {
      for (int j = degree; j >= r; j--)
        {
          uint32_t i = k - (uint32_t)degree + (uint32_t)j;
          double denom = knots[i + (uint32_t)degree + 1 - (uint32_t)r] - knots[i];
          double alpha = (fabs (denom) > 1e-12) ? ((t - knots[i]) / denom) : 0.0;
          for (int c = 0; c < 3; c++)
            d[j][c] = (1.0 - alpha) * d[j - 1][c] + alpha * d[j][c];
        }
    }

  double w = d[degree][2];
  if (!isfinite (w) || fabs (w) <= 1e-12)
    return 0;
  double x = d[degree][0] / w;
  double y = d[degree][1] / w;
  if (!isfinite (x) || !isfinite (y))
    return 0;
  *ox = x;
  *oy = y;
  return 1;
}

static void
write_viewport_clip_boundary (ByteBuf *b, Dwg_Data *dwg, BITCODE_H clip_ref)
{
  if (!clip_ref)
    {
      bb_u32 (b, 0);
      return;
    }
  Dwg_Object *clip_obj = dwg_ref_object_silent (dwg, clip_ref);
  if (!clip_obj || clip_obj->supertype != DWG_SUPERTYPE_ENTITY
      || !clip_obj->tio.entity)
    {
      bb_u32 (b, 0);
      return;
    }
  if (clip_obj->fixedtype == DWG_TYPE_LWPOLYLINE
      && clip_obj->tio.entity->tio.LWPOLYLINE)
    {
      const Dwg_Entity_LWPOLYLINE *lw = clip_obj->tio.entity->tio.LWPOLYLINE;
      uint32_t n = lw->num_points;
      if (n == 0)
        {
          bb_u32 (b, 0);
          return;
        }
      if (n > 4096)
        n = 4096;
      size_t cnt_pos = b->len;
      bb_u32 (b, 0);
      uint32_t out_pts = 0;
      for (uint32_t i = 0; i < n && out_pts < 4096; i++)
        {
          double ax = lw->points[i].x;
          double ay = lw->points[i].y;
          double bx = lw->points[(i + 1) % n].x;
          double by = lw->points[(i + 1) % n].y;
          bb_f64 (b, ax);
          bb_f64 (b, ay);
          out_pts++;
          if (lw->bulges && i < lw->num_bulges && isfinite (lw->bulges[i])
              && fabs (lw->bulges[i]) > 1e-5)
            {
              double dx = bx - ax;
              double dy = by - ay;
              double chord = hypot (dx, dy);
              if (chord > 1e-9)
                {
                  double theta = 4.0 * atan (lw->bulges[i]);
                  double half_sin = sin (theta * 0.5);
                  if (fabs (half_sin) > 1e-9)
                    {
                      double radius = fabs (chord * 0.5 / half_sin);
                      double mid_x = 0.5 * (ax + bx);
                      double mid_y = 0.5 * (ay + by);
                      double sag = chord * 0.5 / tan (theta * 0.5);
                      double cx = mid_x + (-dy / chord) * sag;
                      double cy = mid_y + (dx / chord) * sag;
                      double start_a = atan2 (ay - cy, ax - cx);
                      int steps = (int)ceil (fabs (theta) / (2.0 * M_PI / 32.0));
                      if (steps < 4)
                        steps = 4;
                      if (steps > 64)
                        steps = 64;
                      for (int k = 1; k < steps && out_pts < 4096; k++)
                        {
                          double ang = start_a + theta * ((double)k / (double)steps);
                          bb_f64 (b, cx + radius * cos (ang));
                          bb_f64 (b, cy + radius * sin (ang));
                          out_pts++;
                        }
                    }
                }
            }
        }
      bb_patch_u32 (b, cnt_pos, out_pts);
      return;
    }
  if (clip_obj->fixedtype == DWG_TYPE_CIRCLE && clip_obj->tio.entity->tio.CIRCLE)
    {
      const Dwg_Entity_CIRCLE *c = clip_obj->tio.entity->tio.CIRCLE;
      const uint32_t segs = 32;
      bb_u32 (b, segs);
      for (uint32_t i = 0; i < segs; i++)
        {
          double a = (2.0 * M_PI * (double)i) / (double)segs;
          bb_f64 (b, c->center.x + c->radius * cos (a));
          bb_f64 (b, c->center.y + c->radius * sin (a));
        }
      return;
    }
  bb_u32 (b, 0);
}

static int
dwg_text_is_nonempty (const Dwg_Data *dwg, const BITCODE_T t)
{
  if (!t)
    return 0;
  if (is_r2007_plus (dwg))
    {
      const uint16_t *u16 = (const uint16_t *)t;
      return u16[0] != 0;
    }
  return ((const char *)t)[0] != '\0';
}

static uint32_t
emit_attrib_object (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *aobj, uint8_t *seen)
{
  if (!aobj || aobj->supertype != DWG_SUPERTYPE_ENTITY
      || aobj->fixedtype != DWG_TYPE_ATTRIB || !aobj->tio.entity
      || !aobj->tio.entity->tio.ATTRIB)
    return 0;
  if (seen && aobj->index < dwg->num_objects)
    {
      if (seen[aobj->index])
        return 0;
      seen[aobj->index] = 1;
    }
  const Dwg_Entity_ATTRIB *a = aobj->tio.entity->tio.ATTRIB;
  uint16_t attmode = (uint16_t)dwg->header_vars.ATTMODE;
  if (attmode == 0u)
    return 0; /* $ATTMODE=0 hides all ATTRIBs */
  if (attmode != 2u && (a->flags & 1u) != 0)
    return 0; /* $ATTMODE=1 (normal) hides flag-invisible ATTRIBs */

  /* R2018+ multiline ATTRIB stores its formatted payload in embedded MTEXT (`mtext_type > 1`). */
  if (a->mtext_type > 1 && dwg_text_is_nonempty (dwg, a->mtext.text))
    {
      double ex = a->mtext.extrusion.x;
      double ey = a->mtext.extrusion.y;
      double ez = a->mtext.extrusion.z;
      if (ex == 0.0 && ey == 0.0 && ez == 0.0)
        {
          ex = a->extrusion.x;
          ey = a->extrusion.y;
          ez = a->extrusion.z;
        }
      double xdx = a->mtext.x_axis_dir.x;
      double xdy = a->mtext.x_axis_dir.y;
      double xdz = a->mtext.x_axis_dir.z;
      if (xdx == 0.0 && xdy == 0.0 && xdz == 0.0)
        {
          xdx = cos (a->rotation);
          xdy = sin (a->rotation);
          xdz = 0.0;
        }
      double th = a->mtext.text_height > 0.0 ? a->mtext.text_height : a->height;
      uint16_t att = a->mtext.attachment ? (uint16_t)a->mtext.attachment : 1u;
      BITCODE_H st = a->mtext.style ? a->mtext.style : a->style;
      write_entity_common (b, dwg, aobj, ENT_MTEXT, ex, ey, ez);
      bb_f64 (b, a->mtext.ins_pt.x);
      bb_f64 (b, a->mtext.ins_pt.y);
      bb_f64 (b, a->mtext.ins_pt.z);
      bb_f64 (b, xdx);
      bb_f64 (b, xdy);
      bb_f64 (b, xdz);
      bb_f64 (b, th);
      bb_f64 (b, a->mtext.rect_width);
      bb_u16 (b, att);
      resolve_style_name (b, dwg, st);
      bb_dwg_text (b, dwg, a->mtext.text);
      return 1;
    }

  if (!dwg_text_is_nonempty (dwg, a->text_value))
    return 0;
  write_entity_common (b, dwg, aobj, ENT_TEXT, a->extrusion.x,
                       a->extrusion.y, a->extrusion.z);
  bb_f64 (b, a->ins_pt.x);
  bb_f64 (b, a->ins_pt.y);
  bb_f64 (b, a->alignment_pt.x);
  bb_f64 (b, a->alignment_pt.y);
  bb_f64 (b, a->elevation);
  bb_f64 (b, a->height);
  bb_f64 (b, a->rotation);
  bb_f64 (b, a->width_factor > 0.0 ? a->width_factor : 1.0);
  bb_f64 (b, a->oblique_angle);
  bb_u16 (b, (uint16_t)a->horiz_alignment);
  bb_u16 (b, (uint16_t)a->vert_alignment);
  resolve_style_name (b, dwg, a->style);
  bb_dwg_text (b, dwg, a->text_value);
  return 1;
}

static uint32_t
emit_owned_attribs (ByteBuf *b, Dwg_Data *dwg, BITCODE_B has_attribs,
                    BITCODE_BL num_owned, BITCODE_H *attribs,
                    BITCODE_H first_attrib, BITCODE_H last_attrib, uint8_t *seen)
{
  if (!has_attribs)
    return 0;
  uint32_t count = 0;
  if (num_owned > 0 && attribs)
    {
      BITCODE_BL limit = num_owned < 4096 ? num_owned : 4096;
      for (BITCODE_BL i = 0; i < limit; i++)
        {
          Dwg_Object *ao = dwg_ref_object_silent (dwg, attribs[i]);
          count += emit_attrib_object (b, dwg, ao, seen);
        }
      return count;
    }
  if (first_attrib)
    {
      Dwg_Object *ao = dwg_ref_object_silent (dwg, first_attrib);
      Dwg_Object *last_ao = last_attrib ? dwg_ref_object_silent (dwg, last_attrib) : NULL;
      uint32_t guard = 0;
      while (ao && guard < 4096)
        {
          guard++;
          if (ao->fixedtype == DWG_TYPE_ATTRIB)
            count += emit_attrib_object (b, dwg, ao, seen);
          if (ao->fixedtype == DWG_TYPE_SEQEND || (last_ao && ao->index == last_ao->index))
            break;
          if (ao->supertype == DWG_SUPERTYPE_ENTITY && ao->tio.entity
              && ao->tio.entity->next_entity)
            ao = dwg_ref_object_silent (dwg, ao->tio.entity->next_entity);
          else if (ao->index + 1 < dwg->num_objects
                   && (!last_ao || ao->index < last_ao->index))
            ao = &dwg->object[ao->index + 1];
          else
            break;
        }
    }
  return count;
}

static void
bb_raw_blob (ByteBuf *b, const uint8_t *ptr, size_t len, size_t max_len)
{
  if (!ptr || len == 0 || len > max_len)
    {
      bb_u32 (b, 0);
      return;
    }
  bb_u32 (b, (uint32_t)len);
  if (bb_reserve (b, len))
    {
      memcpy (b->data + b->len, ptr, len);
      b->len += len;
    }
}

static uint16_t
map_dwg_version_code (Dwg_Version_Type ver)
{
  if (ver <= R_14)
    return 21;
  if (ver <= R_2002)
    return 23;
  if (ver <= R_2004)
    return 25;
  if (ver <= R_2007)
    return 27;
  if (ver <= R_2010)
    return 29;
  if (ver <= R_2013)
    return 31;
  return 33;
}

static uint8_t
raw_get_bit (const uint8_t *buf, uint32_t bit_pos)
{
  return (uint8_t)((buf[bit_pos >> 3] >> (7u - (bit_pos & 7u))) & 1u);
}

static uint16_t
raw_get_u16_le (const uint8_t *buf, uint32_t bit_pos)
{
  uint8_t lo = 0;
  uint8_t hi = 0;
  for (uint32_t i = 0; i < 8u; i++)
    lo = (uint8_t)((lo << 1) | raw_get_bit (buf, bit_pos + i));
  for (uint32_t i = 0; i < 8u; i++)
    hi = (uint8_t)((hi << 1) | raw_get_bit (buf, bit_pos + 8u + i));
  return (uint16_t)lo | (uint16_t)((uint16_t)hi << 8);
}

static int
try_probe_r2007_string_stream (const uint8_t *buf, uint32_t flag_pos,
                               uint32_t *out_start, uint32_t *out_end)
{
  if (!buf || flag_pos < 16u)
    return 0;
  if (raw_get_bit (buf, flag_pos) == 0)
    return 0;
  uint32_t size_start = flag_pos - 16u;
  uint16_t lo = raw_get_u16_le (buf, size_start);
  uint32_t total_bits = (uint32_t)(lo & 0x7FFFu);
  if ((lo & 0x8000u) != 0)
    {
      if (size_start < 16u)
        return 0;
      size_start -= 16u;
      uint16_t hi = raw_get_u16_le (buf, size_start);
      total_bits |= ((uint32_t)(hi & 0x7FFFu) << 15);
    }
  if (total_bits == 0 || total_bits > size_start)
    return 0;
  *out_end = size_start;
  *out_start = size_start - total_bits;
  return 1;
}

static void
locate_r2007_string_stream (const uint8_t *buf, uint32_t num_bits,
                            int allow_proxy_trailer, uint8_t *has_str,
                            uint32_t *str_start, uint32_t *str_end)
{
  *has_str = 0;
  *str_start = 0;
  *str_end = 0;
  if (!buf || num_bits == 0)
    return;
  if (try_probe_r2007_string_stream (buf, num_bits - 1u, str_start, str_end))
    {
      *has_str = 1;
      return;
    }
  if (allow_proxy_trailer && num_bits > 6u
      && try_probe_r2007_string_stream (buf, num_bits - 6u, str_start, str_end))
    {
      *has_str = 1;
    }
}

static void
write_class_dxfname (ByteBuf *b, const Dwg_Data *dwg, uint32_t class_id,
                     const char *fallback_dxfname)
{
  const Dwg_Class *cls = NULL;
  if (dwg->dwg_class && dwg->num_classes > 0)
    {
      if (class_id >= 500u)
        {
          uint32_t idx = class_id - 500u;
          if (idx < (uint32_t)dwg->num_classes && dwg->dwg_class[idx].number == class_id)
            cls = &dwg->dwg_class[idx];
        }
      if (!cls)
        {
          for (BITCODE_BS i = 0; i < dwg->num_classes; i++)
            {
              if ((uint32_t)dwg->dwg_class[i].number == class_id)
                {
                  cls = &dwg->dwg_class[i];
                  break;
                }
            }
        }
      if (!cls && class_id >= 500u)
        {
          uint32_t idx = class_id - 500u;
          if (idx < (uint32_t)dwg->num_classes)
            cls = &dwg->dwg_class[idx];
        }
    }
  if (cls)
    {
      if (cls->dxfname && cls->dxfname[0] != '\0')
        {
          if (is_r2007_plus (dwg))
            bb_cstr_utf8 (b, cls->dxfname);
          else
            bb_cstr_raw (b, cls->dxfname);
          return;
        }
      if (is_r2007_plus (dwg) && cls->dxfname_u)
        {
          char *utf8 = bit_convert_TU (cls->dxfname_u);
          if (utf8)
            {
              bb_cstr_utf8 (b, utf8);
              free (utf8);
              return;
            }
        }
    }
  if (fallback_dxfname && fallback_dxfname[0] != '\0'
      && strcmp (fallback_dxfname, "UNKNOWN_ENT") != 0
      && strcmp (fallback_dxfname, "ACAD_PROXY_ENTITY") != 0)
    {
      bb_cstr_utf8 (b, fallback_dxfname);
      return;
    }
  bb_bytes (b, ENC_UTF8, NULL, 0);
}

static uint32_t
count_common_entity_handles (const Dwg_Data *dwg, const Dwg_Object_Entity *ent)
{
  /* Exact match to LibreDWG common_entity_handle_data.spec */
  Dwg_Version_Type ver = dwg->header.from_version;
  uint32_t skip = 0;
  if (ent->entmode == 0)
    skip += 1u; /* ownerhandle */
  if (ent->num_reactors <= 100000u)
    skip += (uint32_t)ent->num_reactors;
  if (!ent->is_xdic_missing)
    skip += 1u; /* xdicobjhandle */
  if (ver >= R_13b1 && ver <= R_14)
    {
      skip += 1u; /* layer */
      if (!ent->isbylayerlt)
        skip += 1u; /* ltype */
    }
  if (ver >= R_13b1 && ver <= R_2000)
    {
      if (!ent->nolinks)
        skip += 2u; /* prev_entity, next_entity */
    }
  if (ver >= R_2004a)
    {
      if ((ent->color.flag & 0x40u) != 0)
        skip += 1u; /* color.handle */
    }
  if (ver >= R_2000b)
    {
      skip += 1u; /* layer */
      if (ent->ltype_flags == 3)
        skip += 1u; /* ltype */
    }
  if (ver >= R_2007a)
    {
      if (ent->material_flags == 3)
        skip += 1u; /* material */
      if (ent->shadow_flags == 3)
        skip += 1u; /* shadow */
    }
  if (ver >= R_2000b)
    {
      if (ent->plotstyle_flags == 3)
        skip += 1u; /* plotstyle */
    }
  if (ver >= R_2010b)
    {
      if (ent->has_full_visualstyle)
        skip += 1u;
      if (ent->has_face_visualstyle)
        skip += 1u;
      if (ent->has_edge_visualstyle)
        skip += 1u;
    }
  return skip;
}

static uint64_t
resolve_relative_handle (uint64_t obj_handle, const Dwg_Handle *h)
{
  if (!h)
    return 0;
  if (h->size == 0 && h->code < 6)
    return 0;
  switch (h->code)
    {
    case 6:
      return obj_handle + 1u;
    case 8:
      return obj_handle > 0 ? (obj_handle - 1u) : 0;
    case 10:
      return obj_handle + (uint64_t)h->value;
    case 12:
      return obj_handle >= (uint64_t)h->value ? (obj_handle - (uint64_t)h->value) : 0;
    default:
      return (uint64_t)h->value;
    }
}

static uint32_t
emit_custom_unknown_entity (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *obj)
{
  const Dwg_Object_Entity *ent = obj->tio.entity;
  const uint8_t *preview_ptr = NULL;
  size_t preview_len = 0;
  if (ent->preview_exists && ent->preview && ent->preview_size >= 8u
      && ent->preview_size <= MAX_CUSTOM_BLOB_BYTES)
    {
      preview_ptr = (const uint8_t *)ent->preview;
      preview_len = (size_t)ent->preview_size;
    }

  uint8_t *clean_bits = NULL;
  uint32_t data_bits_len = 0;
  size_t data_bytes_len = 0;
  uint8_t has_str = 0;
  uint32_t str_start = 0;
  uint32_t str_end = 0;
  uint64_t *custom_handles = NULL;
  uint32_t num_custom_handles = 0;
  uint16_t ver_code = map_dwg_version_code (dwg->header.from_version);

  if (obj->unknown_bits && obj->num_unknown_bits > 0)
    {
      size_t total_bits = (size_t)obj->num_unknown_bits;
      size_t total_bytes = (total_bits + 7u) / 8u;
      if (total_bytes <= MAX_CUSTOM_BLOB_BYTES)
        {
          clean_bits = (uint8_t *)malloc (total_bytes);
          if (clean_bits)
            {
              memcpy (clean_bits, obj->unknown_bits, total_bytes);
              if ((total_bits & 7u) != 0)
                {
                  /* Normalize LibreDWG bit_read_bits trailing LSB-first byte back to MSB-first. */
                  uint8_t last = clean_bits[total_bytes - 1u];
                  uint8_t rev = 0;
                  for (int bi = 0; bi < 8; bi++)
                    rev |= (uint8_t)(((last >> bi) & 1u) << (7 - bi));
                  clean_bits[total_bytes - 1u] = rev;
                }
              size_t obj_total_bits = (size_t)obj->size * 8u;
              size_t hdl_bits_len = (obj->hdlpos <= obj_total_bits)
                                        ? (obj_total_bits - obj->hdlpos)
                                        : 0u;
              size_t d_bits = (hdl_bits_len <= total_bits) ? (total_bits - hdl_bits_len) : total_bits;
              data_bits_len = (uint32_t)d_bits;
              data_bytes_len = (d_bits + 7u) / 8u;

              if (ver_code >= 27u && data_bits_len > 0)
                {
                  locate_r2007_string_stream (clean_bits, data_bits_len, 0, &has_str, &str_start,
                                              &str_end);
                }

              if (hdl_bits_len >= 8u && d_bits < total_bits)
                {
                  Bit_Chain hc;
                  memset (&hc, 0, sizeof (hc));
                  hc.chain = clean_bits;
                  hc.size = total_bytes;
                  hc.version = dwg->header.version;
                  hc.from_version = dwg->header.from_version;
                  bit_set_position (&hc, d_bits);

                  uint32_t skip_common = count_common_entity_handles (dwg, ent);
                  int skip_ok = 1;
                  for (uint32_t si = 0; si < skip_common; si++)
                    {
                      if (bit_position (&hc) + 8u > total_bits)
                        {
                          skip_ok = 0;
                          break;
                        }
                      Dwg_Handle tmp_h;
                      memset (&tmp_h, 0, sizeof (tmp_h));
                      if (bit_read_H (&hc, &tmp_h))
                        {
                          skip_ok = 0;
                          break;
                        }
                    }

                  if (skip_ok)
                    {
                      size_t cap = 16;
                      custom_handles = (uint64_t *)malloc (cap * sizeof (uint64_t));
                      if (custom_handles)
                        {
                          while (bit_position (&hc) + 8u <= total_bits
                                 && num_custom_handles < MAX_CUSTOM_HANDLES)
                            {
                              Dwg_Handle ch;
                              memset (&ch, 0, sizeof (ch));
                              if (bit_read_H (&hc, &ch))
                                break;
                              if (num_custom_handles >= cap)
                                {
                                  size_t ncap = cap * 2u;
                                  if (ncap > MAX_CUSTOM_HANDLES)
                                    ncap = MAX_CUSTOM_HANDLES;
                                  uint64_t *np = (uint64_t *)realloc (
                                      custom_handles, ncap * sizeof (uint64_t));
                                  if (!np)
                                    break;
                                  custom_handles = np;
                                  cap = ncap;
                                }
                              custom_handles[num_custom_handles++]
                                  = resolve_relative_handle ((uint64_t)obj->handle.value, &ch);
                            }
                        }
                    }
                }
            }
        }
    }

  write_entity_common (b, dwg, obj, ENT_CUSTOM_PROXY, 0.0, 0.0, 1.0);
  write_class_dxfname (b, dwg, (uint32_t)obj->type, obj->dxfname);
  bb_u16 (b, ver_code);
  bb_u8 (b, 0u); /* original_data_format: 0 = DWG bitstream */
  bb_raw_blob (b, preview_ptr, preview_len, MAX_CUSTOM_BLOB_BYTES);
  bb_u32 (b, data_bits_len);
  bb_raw_blob (b, clean_bits, data_bytes_len, MAX_CUSTOM_BLOB_BYTES);
  bb_u8 (b, has_str);
  bb_u32 (b, str_start);
  bb_u32 (b, str_end);
  bb_u32 (b, num_custom_handles);
  for (uint32_t hi = 0; hi < num_custom_handles; hi++)
    bb_u64 (b, custom_handles[hi]);

  free (custom_handles);
  free (clean_bits);
  return 1;
}

static void
write_layer_table_order (ByteBuf *b, Dwg_Data *dwg)
{
  const Dwg_Object_LAYER_CONTROL *lc = NULL;
  if (dwg->header_vars.LAYER_CONTROL_OBJECT)
    {
      Dwg_Object *lco = dwg_ref_object_silent (dwg, dwg->header_vars.LAYER_CONTROL_OBJECT);
      if (lco && lco->supertype == DWG_SUPERTYPE_OBJECT
          && lco->fixedtype == DWG_TYPE_LAYER_CONTROL && lco->tio.object)
        lc = lco->tio.object->tio.LAYER_CONTROL;
    }
  if (!lc)
    {
      for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
        {
          const Dwg_Object *o = &dwg->object[i];
          if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_LAYER_CONTROL
              && o->tio.object && o->tio.object->tio.LAYER_CONTROL)
            {
              lc = o->tio.object->tio.LAYER_CONTROL;
              break;
            }
        }
    }
  if (!lc || !lc->entries || lc->num_entries == 0)
    {
      bb_u32 (b, 0);
      return;
    }
  uint32_t n = lc->num_entries > 65536u ? 65536u : (uint32_t)lc->num_entries;
  bb_u32 (b, n);
  for (uint32_t i = 0; i < n; i++)
    {
      Dwg_Object *lo = lc->entries[i] ? dwg_ref_object_silent (dwg, lc->entries[i]) : NULL;
      if (lo && lo->supertype == DWG_SUPERTYPE_OBJECT && lo->fixedtype == DWG_TYPE_LAYER
          && lo->tio.object && lo->tio.object->tio.LAYER
          && dwg_text_is_nonempty (dwg, lo->tio.object->tio.LAYER->name))
        {
          bb_dwg_text (b, dwg, lo->tio.object->tio.LAYER->name);
        }
      else
        {
          bb_cstr_utf8 (b, "0");
        }
    }
}

static int
dwg_text_ascii_ci_eq (const Dwg_Data *dwg, const BITCODE_T t, const char *target)
{
  if (!t || !target)
    return 0;
  if (is_r2007_plus (dwg))
    {
      char *utf8 = bit_convert_TU ((BITCODE_TU)t);
      if (!utf8)
        return 0;
      int eq = ascii_ci_eq (utf8, target);
      free (utf8);
      return eq;
    }
  return ascii_ci_eq ((const char *)t, target);
}

static void
write_linetype_table_order (ByteBuf *b, Dwg_Data *dwg)
{
  const Dwg_Object_LTYPE_CONTROL *ltc = NULL;
  if (dwg->header_vars.LTYPE_CONTROL_OBJECT)
    {
      Dwg_Object *ltco = dwg_ref_object_silent (dwg, dwg->header_vars.LTYPE_CONTROL_OBJECT);
      if (ltco && ltco->supertype == DWG_SUPERTYPE_OBJECT
          && ltco->fixedtype == DWG_TYPE_LTYPE_CONTROL && ltco->tio.object)
        ltc = ltco->tio.object->tio.LTYPE_CONTROL;
    }
  if (!ltc)
    {
      for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
        {
          const Dwg_Object *o = &dwg->object[i];
          if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_LTYPE_CONTROL
              && o->tio.object && o->tio.object->tio.LTYPE_CONTROL)
            {
              ltc = o->tio.object->tio.LTYPE_CONTROL;
              break;
            }
        }
    }

  size_t cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t out_cnt = 0;
  bb_cstr_utf8 (b, "BYBLOCK");
  bb_cstr_utf8 (b, "BYLAYER");
  out_cnt = 2;

  if (ltc && ltc->entries && ltc->num_entries > 0)
    {
      uint32_t n = ltc->num_entries > 65536u ? 65536u : (uint32_t)ltc->num_entries;
      for (uint32_t i = 0; i < n; i++)
        {
          Dwg_Object *lto = ltc->entries[i] ? dwg_ref_object_silent (dwg, ltc->entries[i]) : NULL;
          if (lto && lto->supertype == DWG_SUPERTYPE_OBJECT && lto->fixedtype == DWG_TYPE_LTYPE
              && lto->tio.object && lto->tio.object->tio.LTYPE
              && dwg_text_is_nonempty (dwg, lto->tio.object->tio.LTYPE->name))
            {
              BITCODE_T lt_name = lto->tio.object->tio.LTYPE->name;
              if (i < 2u
                  && (dwg_text_ascii_ci_eq (dwg, lt_name, "BYBLOCK")
                      || dwg_text_ascii_ci_eq (dwg, lt_name, "BYLAYER")))
                {
                  continue;
                }
              bb_dwg_text (b, dwg, lt_name);
            }
          else
            {
              bb_cstr_utf8 (b, "BYLAYER");
            }
          out_cnt++;
        }
    }
  bb_patch_u32 (b, cnt_pos, out_cnt);
}

static uint32_t
emit_entity (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *obj, int is_layout_block,
             int16_t *vp_seq, uint8_t *seen)
{
  if (!obj || obj->supertype != DWG_SUPERTYPE_ENTITY || !obj->tio.entity)
    return 0;
  const Dwg_Object_Entity *ent = obj->tio.entity;

  switch (obj->fixedtype)
    {
    case DWG_TYPE_LINE:
      {
        const Dwg_Entity_LINE *e = ent->tio.LINE;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_LINE, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->start.x);
        bb_f64 (b, e->start.y);
        bb_f64 (b, e->start.z);
        bb_f64 (b, e->end.x);
        bb_f64 (b, e->end.y);
        bb_f64 (b, e->end.z);
        return 1;
      }
    case DWG_TYPE_LWPOLYLINE:
      {
        const Dwg_Entity_LWPOLYLINE *e = ent->tio.LWPOLYLINE;
        if (!e || e->num_points == 0 || !e->points)
          return 0;
        write_entity_common (b, dwg, obj, ENT_LWPOLYLINE, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_u16 (b, (uint16_t)e->flag);
        bb_f64 (b, e->elevation);
        bb_f64 (b, e->const_width);
        uint32_t n = e->num_points;
        if (n > 200000)
          n = 200000;
        bb_u32 (b, n);
        for (uint32_t i = 0; i < n; i++)
          {
            double bulge = (e->bulges && i < e->num_bulges) ? e->bulges[i] : 0.0;
            bb_f64 (b, e->points[i].x);
            bb_f64 (b, e->points[i].y);
            bb_f64 (b, bulge);
          }
        int has_widths = 0;
        if (e->widths && e->num_widths > 0)
          {
            uint32_t nw = e->num_widths < n ? e->num_widths : n;
            for (uint32_t i = 0; i < nw; i++)
              {
                double sw = e->widths[i].start;
                double ew = e->widths[i].end;
                if ((isfinite (sw) && sw > 0.0) || (isfinite (ew) && ew > 0.0))
                  {
                    has_widths = 1;
                    break;
                  }
              }
          }
        if (has_widths)
          {
            bb_u8 (b, 1);
            for (uint32_t i = 0; i < n; i++)
              {
                double sw = (e->widths && i < e->num_widths && isfinite (e->widths[i].start)
                             && e->widths[i].start > 0.0)
                                ? e->widths[i].start
                                : 0.0;
                double ew = (e->widths && i < e->num_widths && isfinite (e->widths[i].end)
                             && e->widths[i].end > 0.0)
                                ? e->widths[i].end
                                : 0.0;
                bb_f64 (b, sw);
                bb_f64 (b, ew);
              }
          }
        else
          {
            bb_u8 (b, 0);
          }
        return 1;
      }
    case DWG_TYPE_POLYLINE_2D:
      {
        const Dwg_Entity_POLYLINE_2D *e = ent->tio.POLYLINE_2D;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_POLYLINE_2D, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_u16 (b, (uint16_t)e->flag);
        bb_f64 (b, e->elevation);
        size_t count_pos = b->len;
        bb_u32 (b, 0);
        uint32_t count = 0;
        double *widths = NULL;
        size_t widths_cap = 0;
        int has_widths = 0;
        if (e->num_owned > 0 && e->vertex)
          {
            for (BITCODE_BL i = 0; i < e->num_owned && count < 200000; i++)
              {
                Dwg_Object *vo = dwg_ref_object_silent (dwg, e->vertex[i]);
                if (vo && vo->supertype == DWG_SUPERTYPE_ENTITY
                    && vo->fixedtype == DWG_TYPE_VERTEX_2D && vo->tio.entity
                    && vo->tio.entity->tio.VERTEX_2D)
                  {
                    const Dwg_Entity_VERTEX_2D *v = vo->tio.entity->tio.VERTEX_2D;
                    bb_f64 (b, v->point.x);
                    bb_f64 (b, v->point.y);
                    bb_f64 (b, v->bulge);
                    double sw = (isfinite (v->start_width) && v->start_width > 0.0)
                                    ? v->start_width
                                    : 0.0;
                    double ew = (isfinite (v->end_width) && v->end_width > 0.0)
                                    ? v->end_width
                                    : 0.0;
                    if (sw > 0.0 || ew > 0.0)
                      has_widths = 1;
                    if ((size_t)count + 1u > widths_cap)
                      {
                        size_t next_cap = widths_cap ? widths_cap * 2u : 16u;
                        double *nw = (double *)realloc (widths, next_cap * 2u * sizeof (double));
                        if (nw)
                          {
                            widths = nw;
                            widths_cap = next_cap;
                          }
                      }
                    if (widths && (size_t)count < widths_cap)
                      {
                        widths[(size_t)count * 2u + 0u] = sw;
                        widths[(size_t)count * 2u + 1u] = ew;
                      }
                    count++;
                  }
              }
          }
        else if (e->first_vertex)
          {
            Dwg_Object *vo = dwg_ref_object_silent (dwg, e->first_vertex);
            Dwg_Object *last_vo = e->last_vertex
                                      ? dwg_ref_object_silent (dwg, e->last_vertex)
                                      : NULL;
            uint32_t guard = 0;
            while (vo && guard < 200000)
              {
                guard++;
                if (vo->supertype == DWG_SUPERTYPE_ENTITY
                    && vo->fixedtype == DWG_TYPE_VERTEX_2D && vo->tio.entity
                    && vo->tio.entity->tio.VERTEX_2D)
                  {
                    const Dwg_Entity_VERTEX_2D *v = vo->tio.entity->tio.VERTEX_2D;
                    bb_f64 (b, v->point.x);
                    bb_f64 (b, v->point.y);
                    bb_f64 (b, v->bulge);
                    double sw = (isfinite (v->start_width) && v->start_width > 0.0)
                                    ? v->start_width
                                    : 0.0;
                    double ew = (isfinite (v->end_width) && v->end_width > 0.0)
                                    ? v->end_width
                                    : 0.0;
                    if (sw > 0.0 || ew > 0.0)
                      has_widths = 1;
                    if ((size_t)count + 1u > widths_cap)
                      {
                        size_t next_cap = widths_cap ? widths_cap * 2u : 16u;
                        double *nw = (double *)realloc (widths, next_cap * 2u * sizeof (double));
                        if (nw)
                          {
                            widths = nw;
                            widths_cap = next_cap;
                          }
                      }
                    if (widths && (size_t)count < widths_cap)
                      {
                        widths[(size_t)count * 2u + 0u] = sw;
                        widths[(size_t)count * 2u + 1u] = ew;
                      }
                    count++;
                  }
                if (vo->fixedtype == DWG_TYPE_SEQEND
                    || (last_vo && vo->index == last_vo->index))
                  break;
                if (vo->supertype == DWG_SUPERTYPE_ENTITY && vo->tio.entity
                    && vo->tio.entity->next_entity)
                  {
                    vo = dwg_ref_object_silent (dwg, vo->tio.entity->next_entity);
                  }
                else if (vo->index + 1 < dwg->num_objects
                         && (!last_vo || vo->index < last_vo->index))
                  {
                    /* R13-R2000 nolinks fallback: walk sequential object indices until last_vertex / SEQEND. */
                    vo = &dwg->object[vo->index + 1];
                  }
                else
                  break;
              }
          }
        bb_patch_u32 (b, count_pos, count);
        if (has_widths && widths && (size_t)count <= widths_cap)
          {
            bb_u8 (b, 1);
            for (uint32_t wi = 0; wi < count; wi++)
              {
                bb_f64 (b, widths[(size_t)wi * 2u + 0u]);
                bb_f64 (b, widths[(size_t)wi * 2u + 1u]);
              }
          }
        else
          {
            bb_u8 (b, 0);
          }
        free (widths);
        return 1;
      }
    case DWG_TYPE_CIRCLE:
      {
        const Dwg_Entity_CIRCLE *e = ent->tio.CIRCLE;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_CIRCLE, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->center.x);
        bb_f64 (b, e->center.y);
        bb_f64 (b, e->center.z);
        bb_f64 (b, e->radius);
        return 1;
      }
    case DWG_TYPE_ARC:
      {
        const Dwg_Entity_ARC *e = ent->tio.ARC;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_ARC, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->center.x);
        bb_f64 (b, e->center.y);
        bb_f64 (b, e->center.z);
        bb_f64 (b, e->radius);
        bb_f64 (b, e->start_angle);
        bb_f64 (b, e->end_angle);
        return 1;
      }
    case DWG_TYPE_ELLIPSE:
      {
        const Dwg_Entity_ELLIPSE *e = ent->tio.ELLIPSE;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_ELLIPSE, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->center.x);
        bb_f64 (b, e->center.y);
        bb_f64 (b, e->center.z);
        bb_f64 (b, e->sm_axis.x);
        bb_f64 (b, e->sm_axis.y);
        bb_f64 (b, e->sm_axis.z);
        bb_f64 (b, e->axis_ratio);
        bb_f64 (b, e->start_angle);
        bb_f64 (b, e->end_angle);
        return 1;
      }
    case DWG_TYPE_SPLINE:
      {
        const Dwg_Entity_SPLINE *e = ent->tio.SPLINE;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_SPLINE, 0.0, 0.0, 1.0);
        bb_u16 (b, (uint16_t)e->degree);
        bb_u8 (b, (uint8_t)(e->closed_b ? 1 : 0));
        uint32_t nk = (e->knots && e->num_knots <= 100000) ? e->num_knots : 0;
        bb_u32 (b, nk);
        for (uint32_t i = 0; i < nk; i++)
          bb_f64 (b, e->knots[i]);
        uint32_t nc = (e->ctrl_pts && e->num_ctrl_pts <= 100000) ? e->num_ctrl_pts : 0;
        bb_u32 (b, nc);
        for (uint32_t i = 0; i < nc; i++)
          {
            bb_f64 (b, e->ctrl_pts[i].x);
            bb_f64 (b, e->ctrl_pts[i].y);
            bb_f64 (b, e->ctrl_pts[i].z);
            bb_f64 (b, e->weighted ? e->ctrl_pts[i].w : 1.0);
          }
        uint32_t nf = (e->fit_pts && e->num_fit_pts <= 100000) ? e->num_fit_pts : 0;
        bb_u32 (b, nf);
        for (uint32_t i = 0; i < nf; i++)
          {
            bb_f64 (b, e->fit_pts[i].x);
            bb_f64 (b, e->fit_pts[i].y);
            bb_f64 (b, e->fit_pts[i].z);
          }
        return 1;
      }
    case DWG_TYPE_TEXT:
      {
        const Dwg_Entity_TEXT *e = ent->tio.TEXT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_TEXT, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->ins_pt.x);
        bb_f64 (b, e->ins_pt.y);
        bb_f64 (b, e->alignment_pt.x);
        bb_f64 (b, e->alignment_pt.y);
        bb_f64 (b, e->elevation);
        bb_f64 (b, e->height);
        bb_f64 (b, e->rotation);
        bb_f64 (b, e->width_factor > 0.0 ? e->width_factor : 1.0);
        bb_f64 (b, e->oblique_angle);
        bb_u16 (b, (uint16_t)e->horiz_alignment);
        bb_u16 (b, (uint16_t)e->vert_alignment);
        resolve_style_name (b, dwg, e->style);
        bb_dwg_text (b, dwg, e->text_value);
        return 1;
      }
    case DWG_TYPE_MTEXT:
      {
        const Dwg_Entity_MTEXT *e = ent->tio.MTEXT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_MTEXT, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->ins_pt.x);
        bb_f64 (b, e->ins_pt.y);
        bb_f64 (b, e->ins_pt.z);
        bb_f64 (b, e->x_axis_dir.x);
        bb_f64 (b, e->x_axis_dir.y);
        bb_f64 (b, e->x_axis_dir.z);
        bb_f64 (b, e->text_height);
        bb_f64 (b, e->rect_width);
        bb_u16 (b, (uint16_t)e->attachment);
        resolve_style_name (b, dwg, e->style);
        bb_dwg_text (b, dwg, e->text);
        return 1;
      }
    case DWG_TYPE_INSERT:
      {
        const Dwg_Entity_INSERT *e = ent->tio.INSERT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_INSERT, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        resolve_block_name (b, dwg, e->block_header, e->block_name);
        bb_f64 (b, e->ins_pt.x);
        bb_f64 (b, e->ins_pt.y);
        bb_f64 (b, e->ins_pt.z);
        bb_f64 (b, e->scale.x);
        bb_f64 (b, e->scale.y);
        bb_f64 (b, e->scale.z);
        bb_f64 (b, e->rotation);
        bb_u16 (b, e->num_cols ? (uint16_t)e->num_cols : 1);
        bb_u16 (b, e->num_rows ? (uint16_t)e->num_rows : 1);
        bb_f64 (b, e->col_spacing);
        bb_f64 (b, e->row_spacing);
        size_t attr_cnt_pos = b->len;
        bb_u32 (b, 0);
        uint32_t na = emit_owned_attribs (b, dwg, e->has_attribs, e->num_owned, e->attribs,
                                          e->first_attrib, e->last_attrib, seen);
        bb_patch_u32 (b, attr_cnt_pos, na);
        return 1;
      }
    case DWG_TYPE_MINSERT:
      {
        const Dwg_Entity_MINSERT *e = ent->tio.MINSERT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_MINSERT, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        resolve_block_name (b, dwg, e->block_header, NULL);
        bb_f64 (b, e->ins_pt.x);
        bb_f64 (b, e->ins_pt.y);
        bb_f64 (b, e->ins_pt.z);
        bb_f64 (b, e->scale.x);
        bb_f64 (b, e->scale.y);
        bb_f64 (b, e->scale.z);
        bb_f64 (b, e->rotation);
        bb_u16 (b, e->num_cols ? (uint16_t)e->num_cols : 1);
        bb_u16 (b, e->num_rows ? (uint16_t)e->num_rows : 1);
        bb_f64 (b, e->col_spacing);
        bb_f64 (b, e->row_spacing);
        size_t attr_cnt_pos = b->len;
        bb_u32 (b, 0);
        uint32_t na = emit_owned_attribs (b, dwg, e->has_attribs, e->num_owned, e->attribs,
                                          e->first_attrib, e->last_attrib, seen);
        bb_patch_u32 (b, attr_cnt_pos, na);
        return 1;
      }
    case DWG_TYPE_ATTRIB:
      {
        /* Standalone ATTRIB (not already emitted via its owning INSERT). Pass NULL for seen
           because the caller already marked obj->index in seen. */
        return emit_attrib_object (b, dwg, obj, NULL);
      }
    case DWG_TYPE_DIMENSION_ORDINATE:
    case DWG_TYPE_DIMENSION_LINEAR:
    case DWG_TYPE_DIMENSION_ALIGNED:
    case DWG_TYPE_DIMENSION_ANG3PT:
    case DWG_TYPE_DIMENSION_ANG2LN:
    case DWG_TYPE_DIMENSION_RADIUS:
    case DWG_TYPE_DIMENSION_DIAMETER:
      {
        const Dwg_DIMENSION_common *d = ent->tio.DIMENSION_common;
        if (!d || !d->block)
          return 0;
        /* Anonymous *D... dimension blocks are already authored in WCS (normal +Z). */
        write_entity_common (b, dwg, obj, ENT_INSERT, 0.0, 0.0, 1.0);
        resolve_block_name (b, dwg, d->block, NULL);
        bb_f64 (b, 0.0);
        bb_f64 (b, 0.0);
        bb_f64 (b, 0.0);
        bb_f64 (b, 1.0);
        bb_f64 (b, 1.0);
        bb_f64 (b, 1.0);
        bb_f64 (b, 0.0);
        bb_u16 (b, 1);
        bb_u16 (b, 1);
        bb_f64 (b, 0.0);
        bb_f64 (b, 0.0);
        bb_u32 (b, 0); /* num_attribs */
        return 1;
      }
    case DWG_TYPE_TABLE:
      {
        const Dwg_Entity_TABLE *t = ent->tio.TABLE;
        if (!t || !t->block_header)
          return 0;
        write_entity_common (b, dwg, obj, ENT_INSERT, t->extrusion.x,
                             t->extrusion.y, t->extrusion.z);
        resolve_block_name (b, dwg, t->block_header, NULL);
        bb_f64 (b, t->ins_pt.x);
        bb_f64 (b, t->ins_pt.y);
        bb_f64 (b, t->ins_pt.z);
        bb_f64 (b, t->scale.x != 0.0 ? t->scale.x : 1.0);
        bb_f64 (b, t->scale.y != 0.0 ? t->scale.y : 1.0);
        bb_f64 (b, t->scale.z != 0.0 ? t->scale.z : 1.0);
        bb_f64 (b, t->rotation);
        bb_u16 (b, 1);
        bb_u16 (b, 1);
        bb_f64 (b, 0.0);
        bb_f64 (b, 0.0);
        size_t attr_cnt_pos = b->len;
        bb_u32 (b, 0);
        uint32_t na = emit_owned_attribs (b, dwg, t->has_attribs, t->num_owned, t->attribs,
                                          t->first_attrib, t->last_attrib, seen);
        bb_patch_u32 (b, attr_cnt_pos, na);
        return 1;
      }
    case DWG_TYPE_LEADER:
      {
        const Dwg_Entity_LEADER *e = ent->tio.LEADER;
        if (!e || e->num_points < 2 || !e->points)
          return 0;
        /* Emit 3D WCS segments directly as ENT_LINE so Z coordinates survive ViewportProjection. */
        uint32_t n = e->num_points > 4096 ? 4096 : e->num_points;
        uint32_t emitted = 0;
        for (uint32_t i = 0; i + 1 < n; i++)
          {
            write_entity_common (b, dwg, obj, ENT_LINE, 0.0, 0.0, 1.0);
            bb_f64 (b, e->points[i].x);
            bb_f64 (b, e->points[i].y);
            bb_f64 (b, e->points[i].z);
            bb_f64 (b, e->points[i + 1].x);
            bb_f64 (b, e->points[i + 1].y);
            bb_f64 (b, e->points[i + 1].z);
            emitted++;
          }
        return emitted;
      }
    case DWG_TYPE__3DFACE:
      {
        const Dwg_Entity__3DFACE *e = ent->tio._3DFACE;
        if (!e)
          return 0;
        /* Emit visible 3D WCS edges honoring invis_flags bits 1|2|4|8. */
        const BITCODE_3BD pts[4] = { e->corner1, e->corner2, e->corner3, e->corner4 };
        int has4 = (fabs (e->corner4.x - e->corner3.x) > 1e-9
                    || fabs (e->corner4.y - e->corner3.y) > 1e-9
                    || fabs (e->corner4.z - e->corner3.z) > 1e-9);
        uint32_t edge_count = has4 ? 4u : 3u;
        uint32_t emitted = 0;
        for (uint32_t ei = 0; ei < edge_count; ei++)
          {
            if ((e->invis_flags & (1u << ei)) != 0)
              continue;
            const BITCODE_3BD *a = &pts[ei];
            const BITCODE_3BD *c = &pts[(ei + 1u) % edge_count];
            if (fabs (c->x - a->x) <= 1e-12 && fabs (c->y - a->y) <= 1e-12
                && fabs (c->z - a->z) <= 1e-12)
              continue;
            write_entity_common (b, dwg, obj, ENT_LINE, 0.0, 0.0, 1.0);
            bb_f64 (b, a->x);
            bb_f64 (b, a->y);
            bb_f64 (b, a->z);
            bb_f64 (b, c->x);
            bb_f64 (b, c->y);
            bb_f64 (b, c->z);
            emitted++;
          }
        return emitted;
      }
    case DWG_TYPE_SOLID:
      {
        const Dwg_Entity_SOLID *e = ent->tio.SOLID;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_SOLID, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->elevation);
        bb_f64 (b, e->corner1.x);
        bb_f64 (b, e->corner1.y);
        bb_f64 (b, e->corner2.x);
        bb_f64 (b, e->corner2.y);
        bb_f64 (b, e->corner3.x);
        bb_f64 (b, e->corner3.y);
        bb_f64 (b, e->corner4.x);
        bb_f64 (b, e->corner4.y);
        return 1;
      }
    case DWG_TYPE_HATCH:
      {
        const Dwg_Entity_HATCH *e = ent->tio.HATCH;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_HATCH, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_u8 (b, (uint8_t)(e->is_solid_fill ? 1 : 0));
        bb_f64 (b, e->elevation);
        bb_dwg_tv (b, dwg, e->name);
        uint32_t np = (e->paths && e->num_paths <= 4096) ? e->num_paths : 0;
        bb_u32 (b, np);
        for (uint32_t pi = 0; pi < np; pi++)
          {
            const Dwg_HATCH_Path *p = &e->paths[pi];
            int is_poly = (p->flag & 2u) != 0;
            bb_u8 (b, (uint8_t)(is_poly ? 1 : 0));
            bb_u8 (b, (uint8_t)(p->closed ? 1 : 0));
            if (is_poly && p->polyline_paths)
              {
                uint32_t nv = p->num_segs_or_paths;
                if (nv > 100000)
                  nv = 100000;
                bb_u32 (b, nv);
                for (uint32_t vi = 0; vi < nv; vi++)
                  {
                    bb_f64 (b, p->polyline_paths[vi].point.x);
                    bb_f64 (b, p->polyline_paths[vi].point.y);
                    bb_f64 (b, p->bulges_present ? p->polyline_paths[vi].bulge : 0.0);
                  }
              }
            else if (!is_poly && p->segs)
              {
                size_t edge_cnt_pos = b->len;
                bb_u32 (b, 0);
                uint32_t out_edges = 0;
                uint32_t ns = p->num_segs_or_paths;
                if (ns > 20000)
                  ns = 20000;
                for (uint32_t si = 0; si < ns; si++)
                  {
                    const Dwg_HATCH_PathSeg *s = &p->segs[si];
                    size_t pts_cnt_pos = b->len;
                    bb_u32 (b, 0);
                    uint32_t out_pts = 0;
                    if (s->curve_type == 1)
                      {
                        bb_f64 (b, s->first_endpoint.x);
                        bb_f64 (b, s->first_endpoint.y);
                        bb_f64 (b, s->second_endpoint.x);
                        bb_f64 (b, s->second_endpoint.y);
                        out_pts = 2;
                      }
                    else if (s->curve_type == 2)
                      {
                        double sa = s->start_angle;
                        double ea = s->end_angle;
                        if (s->is_ccw)
                          {
                            if (ea <= sa)
                              ea += 2.0 * M_PI;
                          }
                        else
                          {
                            sa = 2.0 * M_PI - sa;
                            ea = 2.0 * M_PI - ea;
                            if (ea >= sa)
                              ea -= 2.0 * M_PI;
                          }
                        int steps = hatch_adaptive_arc_steps (s->radius, ea - sa);
                        for (int k = 0; k <= steps; k++)
                          {
                            double a = sa + (ea - sa) * ((double)k / (double)steps);
                            bb_f64 (b, s->center.x + s->radius * cos (a));
                            bb_f64 (b, s->center.y + s->radius * sin (a));
                            out_pts++;
                          }
                      }
                    else if (s->curve_type == 3)
                      {
                        double a_len = hypot (s->endpoint.x, s->endpoint.y);
                        if (a_len > 1e-9)
                          {
                            double ratio = fabs (s->minor_major_ratio);
                            if (ratio < 1e-6)
                              ratio = 1e-6;
                            double b_len = a_len * ratio;
                            double rot = atan2 (s->endpoint.y, s->endpoint.x);
                            double cr = cos (rot), sr = sin (rot);
                            double sa = s->start_angle;
                            double ea = s->end_angle;
                            if (s->is_ccw)
                              {
                                if (ea <= sa)
                                  ea += 2.0 * M_PI;
                              }
                            else
                              {
                                sa = 2.0 * M_PI - sa;
                                ea = 2.0 * M_PI - ea;
                                if (ea >= sa)
                                  ea -= 2.0 * M_PI;
                              }
                            double sweep_polar = ea - sa;
                            double t_start = atan2 (sin (sa), ratio * cos (sa));
                            double t_sweep;
                            if (fabs (sweep_polar) >= 2.0 * M_PI - 1e-12)
                              {
                                t_sweep = (sweep_polar >= 0.0) ? (2.0 * M_PI) : (-2.0 * M_PI);
                              }
                            else
                              {
                                double t_end = atan2 (sin (ea), ratio * cos (ea));
                                double dt = t_end - t_start;
                                if (sweep_polar > 0.0)
                                  {
                                    if (dt <= 0.0)
                                      dt += 2.0 * M_PI;
                                    if (dt > 2.0 * M_PI)
                                      dt -= 2.0 * M_PI;
                                  }
                                else
                                  {
                                    if (dt >= 0.0)
                                      dt -= 2.0 * M_PI;
                                    if (dt < -2.0 * M_PI)
                                      dt += 2.0 * M_PI;
                                  }
                                t_sweep = dt;
                              }
                            int steps = hatch_adaptive_arc_steps (fmax (a_len, b_len), t_sweep);
                            for (int k = 0; k <= steps; k++)
                              {
                                double t = t_start + t_sweep * ((double)k / (double)steps);
                                double lx = a_len * cos (t);
                                double ly = b_len * sin (t);
                                bb_f64 (b, s->center.x + lx * cr - ly * sr);
                                bb_f64 (b, s->center.y + lx * sr + ly * cr);
                                out_pts++;
                              }
                          }
                      }
                    else if (s->curve_type == 4)
                      {
                        int evaluated = 0;
                        if (s->control_points && s->num_control_points >= 2 && s->knots)
                          {
                            uint32_t nc = s->num_control_points;
                            if (nc > 4096)
                              nc = 4096;
                            int deg = (int)s->degree;
                            if (deg < 1)
                              deg = 1;
                            if (deg > 7)
                              deg = 7;
                            if (nc > (uint32_t)deg && s->num_knots > nc + (uint32_t)deg)
                              {
                                double t_min = s->knots[deg];
                                double t_max = s->knots[nc];
                                if (isfinite (t_min) && isfinite (t_max) && t_max > t_min)
                                  {
                                    int steps = (int)(nc * 4);
                                    if (steps < 16)
                                      steps = 16;
                                    if (steps > 128)
                                      steps = 128;
                                    for (int k = 0; k <= steps; k++)
                                      {
                                        double t = (k == steps)
                                                       ? t_max
                                                       : t_min
                                                             + (t_max - t_min)
                                                                   * ((double)k / (double)steps);
                                        double ox = 0.0, oy = 0.0;
                                        if (eval_hatch_nurbs_point (
                                                deg, s->knots, s->control_points, nc,
                                                s->is_rational ? 1 : 0, t, &ox, &oy))
                                          {
                                            bb_f64 (b, ox);
                                            bb_f64 (b, oy);
                                            out_pts++;
                                            evaluated = 1;
                                          }
                                      }
                                  }
                              }
                          }
                        if (!evaluated && s->fitpts && s->num_fitpts > 0)
                          {
                            uint32_t nf = s->num_fitpts > 4096 ? 4096 : s->num_fitpts;
                            for (uint32_t fi = 0; fi < nf; fi++)
                              {
                                bb_f64 (b, s->fitpts[fi].x);
                                bb_f64 (b, s->fitpts[fi].y);
                                out_pts++;
                              }
                          }
                        else if (!evaluated && s->control_points && s->num_control_points > 0)
                          {
                            uint32_t nc = s->num_control_points > 4096 ? 4096 : s->num_control_points;
                            for (uint32_t ci = 0; ci < nc; ci++)
                              {
                                bb_f64 (b, s->control_points[ci].point.x);
                                bb_f64 (b, s->control_points[ci].point.y);
                                out_pts++;
                              }
                          }
                      }
                    bb_patch_u32 (b, pts_cnt_pos, out_pts);
                    out_edges++;
                  }
                bb_patch_u32 (b, edge_cnt_pos, out_edges);
              }
            else
              {
                bb_u32 (b, 0);
              }
          }
        bb_u8 (b, (uint8_t)(e->style <= 2 ? e->style : 0));
        bb_u8 (b, (uint8_t)(e->pattern_type <= 2 ? e->pattern_type : 1));
        bb_u8 (b, (uint8_t)(e->double_flag ? 1 : 0));
        bb_f64 (b, e->angle);
        bb_f64 (b, e->scale_spacing);
        uint32_t nd = 0;
        if (!e->is_solid_fill && e->deflines)
          {
            nd = e->num_deflines > 256 ? 256 : (uint32_t)e->num_deflines;
          }
        bb_u32 (b, nd);
        for (uint32_t di = 0; di < nd; di++)
          {
            const Dwg_HATCH_DefLine *dl = &e->deflines[di];
            bb_f64 (b, dl->angle);
            bb_f64 (b, dl->pt0.x);
            bb_f64 (b, dl->pt0.y);
            bb_f64 (b, dl->offset.x);
            bb_f64 (b, dl->offset.y);
            uint32_t ndash = 0;
            if (dl->dashes)
              {
                ndash = dl->num_dashes > 64 ? 64 : (uint32_t)dl->num_dashes;
              }
            bb_u32 (b, ndash);
            for (uint32_t dj = 0; dj < ndash; dj++)
              {
                bb_f64 (b, dl->dashes[dj]);
              }
          }
        return 1;
      }
    case DWG_TYPE_WIPEOUT:
      {
        const Dwg_Entity_WIPEOUT *e = ent->tio.WIPEOUT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_WIPEOUT, 0.0, 0.0, 1.0);
        bb_f64 (b, e->pt0.x);
        bb_f64 (b, e->pt0.y);
        bb_f64 (b, e->pt0.z);
        bb_f64 (b, e->uvec.x);
        bb_f64 (b, e->uvec.y);
        bb_f64 (b, e->uvec.z);
        bb_f64 (b, e->vvec.x);
        bb_f64 (b, e->vvec.y);
        bb_f64 (b, e->vvec.z);
        bb_f64 (b, e->image_size.x);
        bb_f64 (b, e->image_size.y);
        bb_u16 (b, (uint16_t)e->clip_boundary_type);
        uint32_t nv = (e->clip_verts && e->num_clip_verts <= 4096) ? e->num_clip_verts : 0;
        bb_u32 (b, nv);
        for (uint32_t i = 0; i < nv; i++)
          {
            bb_f64 (b, e->clip_verts[i].x);
            bb_f64 (b, e->clip_verts[i].y);
          }
        return 1;
      }
    case DWG_TYPE_VIEWPORT:
      {
        const Dwg_Entity_VIEWPORT *e = ent->tio.VIEWPORT;
        if (!e)
          return 0;
        /* LibreDWG dwg_decode() leaves VIEWPORT.id == 0 and on_off == 0 (fixup only runs in dwg_read_file).
           Assign sequential per-layout viewport ids (1, 2, ...) and on_off = 1 for owned/active viewports. */
        int16_t vp_id = (int16_t)e->id;
        int16_t vp_on_off = (int16_t)e->on_off;
        if (vp_id == 0 && vp_on_off == 0)
          {
            if (ent->entmode == 0 && !is_layout_block)
              {
                vp_id = 0;
                vp_on_off = 0;
              }
            else if (vp_seq)
              {
                (*vp_seq)++;
                vp_id = *vp_seq;
                vp_on_off = 1;
              }
          }
        write_entity_common (b, dwg, obj, ENT_VIEWPORT, 0.0, 0.0, 1.0);
        bb_i16 (b, vp_id);
        bb_i16 (b, vp_on_off);
        bb_u32 (b, (uint32_t)e->status_flag);
        bb_f64 (b, e->center.x);
        bb_f64 (b, e->center.y);
        bb_f64 (b, e->center.z);
        bb_f64 (b, e->width);
        bb_f64 (b, e->height);
        bb_f64 (b, e->view_target.x);
        bb_f64 (b, e->view_target.y);
        bb_f64 (b, e->view_target.z);
        bb_f64 (b, e->VIEWDIR.x);
        bb_f64 (b, e->VIEWDIR.y);
        bb_f64 (b, e->VIEWDIR.z);
        bb_f64 (b, e->VIEWCTR.x);
        bb_f64 (b, e->VIEWCTR.y);
        bb_f64 (b, e->VIEWTWIST);
        bb_f64 (b, e->VIEWSIZE);
        uint32_t nf = (e->frozen_layers && e->num_frozen_layers <= 4096) ? e->num_frozen_layers : 0;
        bb_u32 (b, nf);
        for (uint32_t i = 0; i < nf; i++)
          resolve_layer_name (b, dwg, e->frozen_layers[i]);
        write_viewport_clip_boundary (b, dwg, e->clip_boundary);
        return 1;
      }
    case DWG_TYPE_POINT:
      {
        const Dwg_Entity_POINT *e = ent->tio.POINT;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_POINT, e->extrusion.x,
                             e->extrusion.y, e->extrusion.z);
        bb_f64 (b, e->x);
        bb_f64 (b, e->y);
        bb_f64 (b, e->z);
        return 1;
      }
    case DWG_TYPE_IMAGE:
      {
        const Dwg_Entity_IMAGE *e = ent->tio.IMAGE;
        if (!e)
          return 0;
        write_entity_common (b, dwg, obj, ENT_RASTER_IMAGE, 0.0, 0.0, 1.0);
        bb_f64 (b, e->pt0.x);
        bb_f64 (b, e->pt0.y);
        bb_f64 (b, e->pt0.z);
        bb_f64 (b, e->uvec.x);
        bb_f64 (b, e->uvec.y);
        bb_f64 (b, e->uvec.z);
        bb_f64 (b, e->vvec.x);
        bb_f64 (b, e->vvec.y);
        bb_f64 (b, e->vvec.z);
        bb_f64 (b, e->image_size.x);
        bb_f64 (b, e->image_size.y);
        bb_u64 (b, e->imagedef ? (uint64_t)e->imagedef->absolute_ref : 0u);
        bb_u16 (b, (uint16_t)e->display_props);
        bb_u8 (b, (uint8_t)(e->clipping ? 1 : 0));
        bb_u8 (b, (uint8_t)e->clip_boundary_type);
        bb_u8 (b, (uint8_t)(e->clip_mode ? 1 : 0));
        bb_u8 (b, (uint8_t)e->fade);
        uint32_t nv = (e->clip_verts && e->num_clip_verts <= 4096u) ? (uint32_t)e->num_clip_verts : 0u;
        bb_u32 (b, nv);
        for (uint32_t i = 0; i < nv; i++)
          {
            bb_f64 (b, e->clip_verts[i].x);
            bb_f64 (b, e->clip_verts[i].y);
          }
        return 1;
      }
    case DWG_TYPE_PROXY_ENTITY:
      {
        const Dwg_Entity_PROXY_ENTITY *p = ent->tio.PROXY_ENTITY;
        if (!p)
          return 0;
        uint16_t ver_code = (uint16_t)(p->dwg_version & 0xFFFFu);
        if (ver_code == 0)
          ver_code = map_dwg_version_code (dwg->header.from_version);
        uint8_t orig_fmt = p->from_dxf ? 1u : 0u;

        const uint8_t *gfx_ptr = NULL;
        size_t gfx_len = 0;
        if (p->proxy_graphics && p->proxy_graphics_size >= 8u
            && p->proxy_graphics_size <= MAX_CUSTOM_BLOB_BYTES)
          {
            gfx_ptr = (const uint8_t *)p->proxy_graphics;
            gfx_len = (size_t)p->proxy_graphics_size;
          }
        else if (ent->preview_exists && ent->preview && ent->preview_size >= 8u
                 && ent->preview_size <= MAX_CUSTOM_BLOB_BYTES)
          {
            gfx_ptr = (const uint8_t *)ent->preview;
            gfx_len = (size_t)ent->preview_size;
          }

        const uint8_t *data_ptr = NULL;
        uint32_t data_nbits = 0;
        size_t data_nbytes = 0;
        if (p->data && p->data_numbits > 0)
          {
            size_t nb = ((size_t)p->data_numbits + 7u) / 8u;
            if (nb <= MAX_CUSTOM_BLOB_BYTES)
              {
                data_ptr = (const uint8_t *)p->data;
                data_nbits = (uint32_t)p->data_numbits;
                data_nbytes = nb;
              }
          }

        uint8_t has_str = 0;
        uint32_t str_start = 0;
        uint32_t str_end = 0;
        if (ver_code >= 27u && orig_fmt == 0 && data_ptr && data_nbits > 0)
          {
            locate_r2007_string_stream (data_ptr, data_nbits, 1, &has_str, &str_start, &str_end);
          }

        write_entity_common (b, dwg, obj, ENT_CUSTOM_PROXY, 0.0, 0.0, 1.0);
        write_class_dxfname (b, dwg, (uint32_t)p->class_id, obj->dxfname);
        bb_u16 (b, ver_code);
        bb_u8 (b, orig_fmt);
        bb_raw_blob (b, gfx_ptr, gfx_len, MAX_CUSTOM_BLOB_BYTES);
        bb_u32 (b, data_nbits);
        bb_raw_blob (b, data_ptr, data_nbytes, MAX_CUSTOM_BLOB_BYTES);
        bb_u8 (b, has_str);
        bb_u32 (b, str_start);
        bb_u32 (b, str_end);
        uint32_t nh = (p->objids && p->num_objids > 0)
                          ? (p->num_objids > MAX_CUSTOM_HANDLES ? MAX_CUSTOM_HANDLES : (uint32_t)p->num_objids)
                          : 0u;
        bb_u32 (b, nh);
        for (uint32_t hi = 0; hi < nh; hi++)
          bb_u64 (b, p->objids[hi] ? (uint64_t)p->objids[hi]->absolute_ref : 0u);
        return 1;
      }
    case DWG_TYPE_UNKNOWN_ENT:
      {
        return emit_custom_unknown_entity (b, dwg, obj);
      }
    default:
      {
        if (obj->type >= 500u
            && ((obj->unknown_bits && obj->num_unknown_bits > 0)
                || (ent->preview_exists && ent->preview && ent->preview_size >= 8u)))
          {
            return emit_custom_unknown_entity (b, dwg, obj);
          }
        return 0;
      }
    }
}

static int
cstr_eq_ascii_ci (const char *a, const char *b)
{
  if (!a || !b)
    return 0;
  while (*a && *b)
    {
      unsigned char ca = (unsigned char)*a++;
      unsigned char cb = (unsigned char)*b++;
      if (ca >= 'A' && ca <= 'Z')
        ca = (unsigned char)(ca - 'A' + 'a');
      if (cb >= 'A' && cb <= 'Z')
        cb = (unsigned char)(cb - 'A' + 'a');
      if (ca != cb)
        return 0;
    }
  return *a == 0 && *b == 0;
}

static int
block_header_name_eq (const Dwg_Data *dwg, const Dwg_Object_BLOCK_HEADER *bh,
                      const char *target)
{
  if (!bh || !bh->name)
    return 0;
  if (is_r2007_plus (dwg))
    {
      char *utf8 = bit_convert_TU ((BITCODE_TU)bh->name);
      if (!utf8)
        return 0;
      int eq = cstr_eq_ascii_ci (utf8, target);
      free (utf8);
      return eq;
    }
  return cstr_eq_ascii_ci ((const char *)bh->name, target);
}

/* One-pass O(N) entity-to-owner index so block emission never rescans dwg->object[] per block. */
typedef struct
{
  uint64_t owner_handle;
  BITCODE_BL obj_index;
} OwnerEntry;

typedef struct
{
  OwnerEntry *by_owner;
  size_t by_owner_len;
  BITCODE_BL *mspace_nolink;
  size_t mspace_len;
  BITCODE_BL *pspace_nolink;
  size_t pspace_len;
} OwnerIndex;

static int
cmp_owner_entry (const void *a, const void *b)
{
  const OwnerEntry *ea = (const OwnerEntry *)a;
  const OwnerEntry *eb = (const OwnerEntry *)b;
  if (ea->owner_handle < eb->owner_handle)
    return -1;
  if (ea->owner_handle > eb->owner_handle)
    return 1;
  if (ea->obj_index < eb->obj_index)
    return -1;
  if (ea->obj_index > eb->obj_index)
    return 1;
  return 0;
}

static void
owner_index_build (OwnerIndex *idx, const Dwg_Data *dwg)
{
  memset (idx, 0, sizeof (*idx));
  if (dwg->num_objects == 0)
    return;

  size_t n_owner = 0, n_ms = 0, n_ps = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype != DWG_SUPERTYPE_ENTITY || !o->tio.entity)
        continue;
      const Dwg_Object_Entity *e = o->tio.entity;
      if (e->ownerhandle && e->ownerhandle->absolute_ref != 0)
        n_owner++;
      else if (e->entmode == 2)
        n_ms++;
      else if (e->entmode == 1)
        n_ps++;
    }

  if (n_owner > 0)
    idx->by_owner = (OwnerEntry *)malloc (n_owner * sizeof (OwnerEntry));
  if (n_ms > 0)
    idx->mspace_nolink = (BITCODE_BL *)malloc (n_ms * sizeof (BITCODE_BL));
  if (n_ps > 0)
    idx->pspace_nolink = (BITCODE_BL *)malloc (n_ps * sizeof (BITCODE_BL));

  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype != DWG_SUPERTYPE_ENTITY || !o->tio.entity)
        continue;
      const Dwg_Object_Entity *e = o->tio.entity;
      if (e->ownerhandle && e->ownerhandle->absolute_ref != 0)
        {
          if (idx->by_owner && idx->by_owner_len < n_owner)
            {
              idx->by_owner[idx->by_owner_len].owner_handle
                  = (uint64_t)e->ownerhandle->absolute_ref;
              idx->by_owner[idx->by_owner_len].obj_index = i;
              idx->by_owner_len++;
            }
        }
      else if (e->entmode == 2)
        {
          if (idx->mspace_nolink && idx->mspace_len < n_ms)
            idx->mspace_nolink[idx->mspace_len++] = i;
        }
      else if (e->entmode == 1)
        {
          if (idx->pspace_nolink && idx->pspace_len < n_ps)
            idx->pspace_nolink[idx->pspace_len++] = i;
        }
    }

  if (idx->by_owner && idx->by_owner_len > 1)
    qsort (idx->by_owner, idx->by_owner_len, sizeof (OwnerEntry), cmp_owner_entry);
}

static void
owner_index_free (OwnerIndex *idx)
{
  free (idx->by_owner);
  free (idx->mspace_nolink);
  free (idx->pspace_nolink);
  memset (idx, 0, sizeof (*idx));
}

static size_t
owner_index_lower_bound (const OwnerIndex *idx, uint64_t handle)
{
  size_t lo = 0, hi = idx->by_owner_len;
  while (lo < hi)
    {
      size_t mid = lo + (hi - lo) / 2;
      if (idx->by_owner[mid].owner_handle < handle)
        lo = mid + 1;
      else
        hi = mid;
    }
  return lo;
}

static void
emit_block_entities (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *bh_obj,
                     const OwnerIndex *oidx, uint8_t *seen, int is_layout_block)
{
  const Dwg_Object_BLOCK_HEADER *bh = bh_obj->tio.object->tio.BLOCK_HEADER;
  size_t count_pos = b->len;
  bb_u32 (b, 0);
  uint32_t emitted = 0;
  int16_t vp_seq = 0;

  if (bh->num_owned > 0 && bh->entities)
    {
      /* R2004+ blocks carry explicit entity handle arrays; skip O(N) fallback scan. */
      for (BITCODE_BL i = 0; i < bh->num_owned; i++)
        {
          Dwg_Object *eobj = dwg_ref_object_silent (dwg, bh->entities[i]);
          if (eobj && (!seen || (eobj->index < dwg->num_objects && !seen[eobj->index])))
            {
              if (seen && eobj->index < dwg->num_objects)
                seen[eobj->index] = 1;
              emitted += emit_entity (b, dwg, eobj, is_layout_block, &vp_seq, seen);
            }
        }
      bb_patch_u32 (b, count_pos, emitted);
      return;
    }

  if (bh->first_entity)
    {
      Dwg_Object *eobj = dwg_ref_object_silent (dwg, bh->first_entity);
      uint32_t guard = 0;
      while (eobj && guard < 500000)
        {
          guard++;
          if (!seen || (eobj->index < dwg->num_objects && !seen[eobj->index]))
            {
              if (seen && eobj->index < dwg->num_objects)
                seen[eobj->index] = 1;
              emitted += emit_entity (b, dwg, eobj, is_layout_block, &vp_seq, seen);
            }
          if (bh->last_entity
              && eobj->handle.value == bh->last_entity->absolute_ref)
            break;
          if (eobj->supertype == DWG_SUPERTYPE_ENTITY && eobj->tio.entity
              && eobj->tio.entity->next_entity)
            eobj = dwg_ref_object_silent (dwg, eobj->tio.entity->next_entity);
          else
            break;
        }
    }

  /* O(log N + K) lookup via prebuilt OwnerIndex for R13-R2000 ownerhandle / nolinks entities. */
  uint64_t bh_handle = (uint64_t)bh_obj->handle.value;
  if (oidx->by_owner && oidx->by_owner_len > 0)
    {
      size_t pos = owner_index_lower_bound (oidx, bh_handle);
      while (pos < oidx->by_owner_len && oidx->by_owner[pos].owner_handle == bh_handle)
        {
          BITCODE_BL oi = oidx->by_owner[pos].obj_index;
          if (!seen || (oi < dwg->num_objects && !seen[oi]))
            {
              if (seen && oi < dwg->num_objects)
                seen[oi] = 1;
              emitted += emit_entity (b, dwg, &dwg->object[oi], is_layout_block, &vp_seq, seen);
            }
          pos++;
        }
    }

  if (block_header_name_eq (dwg, bh, "*Model_Space") && oidx->mspace_nolink)
    {
      for (size_t k = 0; k < oidx->mspace_len; k++)
        {
          BITCODE_BL oi = oidx->mspace_nolink[k];
          if (!seen || (oi < dwg->num_objects && !seen[oi]))
            {
              if (seen && oi < dwg->num_objects)
                seen[oi] = 1;
              emitted += emit_entity (b, dwg, &dwg->object[oi], is_layout_block, &vp_seq, seen);
            }
        }
    }
  else if (block_header_name_eq (dwg, bh, "*Paper_Space") && oidx->pspace_nolink)
    {
      for (size_t k = 0; k < oidx->pspace_len; k++)
        {
          BITCODE_BL oi = oidx->pspace_nolink[k];
          if (!seen || (oi < dwg->num_objects && !seen[oi]))
            {
              if (seen && oi < dwg->num_objects)
                seen[oi] = 1;
              emitted += emit_entity (b, dwg, &dwg->object[oi], is_layout_block, &vp_seq, seen);
            }
        }
    }

  bb_patch_u32 (b, count_pos, emitted);
}

static void
write_style_ttf_family (ByteBuf *b, Dwg_Data *dwg, const Dwg_Object *o)
{
  if (!o || o->supertype != DWG_SUPERTYPE_OBJECT || !o->tio.object
      || !o->tio.object->eed || o->tio.object->num_eed == 0)
    {
      bb_bytes (b, ENC_UTF8, NULL, 0);
      return;
    }
  BITCODE_BL limit = o->tio.object->num_eed > 4096u ? 4096u : o->tio.object->num_eed;
  for (BITCODE_BL i = 0; i < limit; i++)
    {
      const Dwg_Eed *eed = &o->tio.object->eed[i];
      if (!eed->data || eed->data->code != 0)
        continue;
      Dwg_Object_Ref ref;
      memset (&ref, 0, sizeof (ref));
      ref.handleref = eed->handle;
      if (!dwg_resolve_handleref (&ref, o) || ref.absolute_ref == 0)
        continue;
      Dwg_Object *app = dwg_resolve_handle_silent (dwg, ref.absolute_ref);
      if (!app || app->supertype != DWG_SUPERTYPE_OBJECT
          || app->fixedtype != DWG_TYPE_APPID || !app->tio.object
          || !app->tio.object->tio.APPID)
        continue;
      if (!dwg_text_ascii_ci_eq (dwg, app->tio.object->tio.APPID->name, "ACAD"))
        continue;

      if (eed->data->u.eed_0.is_tu)
        {
          uint16_t ulen = eed->data->u.eed_0_r2007.length;
          if (ulen > 0 && ulen <= 1024u)
            {
              DWGCHAR *tmp = (DWGCHAR *)calloc ((size_t)ulen + 1u, sizeof (DWGCHAR));
              if (tmp)
                {
                  memcpy (tmp, eed->data->u.eed_0_r2007.string, (size_t)ulen * sizeof (DWGCHAR));
                  char *utf8 = bit_convert_TU (tmp);
                  free (tmp);
                  if (utf8)
                    {
                      bb_cstr_utf8 (b, utf8);
                      free (utf8);
                      return;
                    }
                }
            }
        }
      else
        {
          uint16_t rlen = eed->data->u.eed_0.length;
          if (rlen > 0 && rlen <= 1024u)
            {
              size_t actual = 0;
              while (actual < (size_t)rlen && eed->data->u.eed_0.string[actual] != '\0')
                actual++;
              if (actual > 0)
                {
                  bb_bytes (b, ENC_RAW_CODEPAGE,
                            (const uint8_t *)eed->data->u.eed_0.string, actual);
                  return;
                }
            }
        }
      break;
    }
  bb_bytes (b, ENC_UTF8, NULL, 0);
}

static BITCODE_H
dict_find_entry (Dwg_Data *dwg, BITCODE_H dict_ref, const char *key)
{
  if (!dict_ref || !key)
    return NULL;
  Dwg_Object *dobj = dwg_ref_object_silent (dwg, dict_ref);
  if (!dobj || dobj->supertype != DWG_SUPERTYPE_OBJECT
      || dobj->fixedtype != DWG_TYPE_DICTIONARY || !dobj->tio.object
      || !dobj->tio.object->tio.DICTIONARY)
    return NULL;
  const Dwg_Object_DICTIONARY *d = dobj->tio.object->tio.DICTIONARY;
  if (!d->texts || !d->itemhandles || d->numitems == 0)
    return NULL;
  BITCODE_BL n = d->numitems > 65536u ? 65536u : d->numitems;
  for (BITCODE_BL i = 0; i < n; i++)
    {
      if (d->texts[i] && dwg_text_ascii_ci_eq (dwg, d->texts[i], key))
        return d->itemhandles[i];
    }
  return NULL;
}

static int
bit_tu_terminated_in_area (const uint8_t *area, size_t area_len, const uint8_t *p)
{
  if (!area || !p || area_len < 2u)
    return 0;
  uintptr_t base = (uintptr_t)area;
  uintptr_t end = base + (uintptr_t)area_len;
  uintptr_t ptr = (uintptr_t)p;
  if (end < base || ptr < base || ptr >= end)
    return 0;
  size_t rem = (size_t)(end - ptr);
  for (size_t off = 0; off + 2u <= rem; off += 2u)
    {
      if (p[off] == 0u && p[off + 1u] == 0u)
        return 1;
    }
  return 0;
}

static void
bb_ltype_dash_text (ByteBuf *b, const Dwg_Data *dwg, const Dwg_Object_LTYPE *lt,
                    const BITCODE_T text)
{
  if (!lt || !lt->strings_area || !text)
    {
      bb_bytes (b, ENC_UTF8, NULL, 0);
      return;
    }
  const uint8_t *area = (const uint8_t *)lt->strings_area;
  const uint8_t *p = (const uint8_t *)text;
  if (is_r2007_plus (dwg))
    {
      if (!bit_tu_terminated_in_area (area, 512u, p))
        {
          bb_bytes (b, ENC_UTF8, NULL, 0);
          return;
        }
      size_t rem = (size_t)(((uintptr_t)area + 512u) - (uintptr_t)p);
      uint16_t aligned_tu[256];
      size_t units = 0;
      for (size_t off = 0; off + 2u <= rem && units < 255u; off += 2u)
        {
          uint16_t u = (uint16_t)p[off] | ((uint16_t)p[off + 1u] << 8);
          aligned_tu[units++] = u;
          if (u == 0u)
            break;
        }
      aligned_tu[units] = 0u;
      char *utf8 = bit_convert_TU ((BITCODE_TU)aligned_tu);
      if (utf8)
        {
          bb_cstr_utf8 (b, utf8);
          free (utf8);
        }
      else
        {
          bb_bytes (b, ENC_UTF8, NULL, 0);
        }
    }
  else
    {
      uintptr_t base = (uintptr_t)area;
      uintptr_t end = base + 256u;
      uintptr_t ptr = (uintptr_t)p;
      if (end < base || ptr < base || ptr >= end)
        {
          bb_bytes (b, ENC_RAW_CODEPAGE, NULL, 0);
          return;
        }
      size_t rem = (size_t)(end - ptr);
      size_t len = strnlen ((const char *)p, rem);
      bb_bytes (b, ENC_RAW_CODEPAGE, p, len);
    }
}

static char
ascii_upper_char (char c)
{
  return (c >= 'a' && c <= 'z') ? (char)(c - ('a' - 'A')) : c;
}

static int
resbuf_str_ascii_ci_eq (const Dwg_Resbuf *rb, const char *target)
{
  if (!rb || !target)
    return 0;
  size_t tlen = strlen (target);
  if (rb->value.str.is_tu)
    {
      if (!rb->value.str.u.wdata)
        return 0;
      size_t start = 0;
      size_t end = (size_t)rb->value.str.size;
      while (start < end
             && (rb->value.str.u.wdata[start] == ' '
                 || rb->value.str.u.wdata[start] == '\t'
                 || rb->value.str.u.wdata[start] == '\r'
                 || rb->value.str.u.wdata[start] == '\n'))
        start++;
      while (end > start
             && (rb->value.str.u.wdata[end - 1u] == 0
                 || rb->value.str.u.wdata[end - 1u] == ' '
                 || rb->value.str.u.wdata[end - 1u] == '\t'
                 || rb->value.str.u.wdata[end - 1u] == '\r'
                 || rb->value.str.u.wdata[end - 1u] == '\n'))
        end--;
      if (end - start != tlen)
        return 0;
      for (size_t i = 0; i < tlen; i++)
        {
          uint16_t ch = (uint16_t)rb->value.str.u.wdata[start + i];
          if (ch > 0x7Fu)
            return 0;
          if (ascii_upper_char ((char)ch) != ascii_upper_char (target[i]))
            return 0;
        }
      return 1;
    }
  else
    {
      if (!rb->value.str.u.data)
        return 0;
      size_t start = 0;
      size_t end = (size_t)rb->value.str.size;
      while (start < end
             && (rb->value.str.u.data[start] == ' '
                 || rb->value.str.u.data[start] == '\t'
                 || rb->value.str.u.data[start] == '\r'
                 || rb->value.str.u.data[start] == '\n'))
        start++;
      while (end > start
             && (rb->value.str.u.data[end - 1u] == '\0'
                 || rb->value.str.u.data[end - 1u] == ' '
                 || rb->value.str.u.data[end - 1u] == '\t'
                 || rb->value.str.u.data[end - 1u] == '\r'
                 || rb->value.str.u.data[end - 1u] == '\n'))
        end--;
      if (end - start != tlen)
        return 0;
      for (size_t i = 0; i < tlen; i++)
        {
          if (ascii_upper_char (rb->value.str.u.data[start + i])
              != ascii_upper_char (target[i]))
            return 0;
        }
      return 1;
    }
}

static void
emit_insert_spatial_filters (ByteBuf *b, Dwg_Data *dwg)
{
  static const double ident_row12[12] = {
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0
  };
  size_t sf_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t sf_cnt = 0;

  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype != DWG_SUPERTYPE_ENTITY || !o->tio.entity
          || (o->fixedtype != DWG_TYPE_INSERT && o->fixedtype != DWG_TYPE_MINSERT)
          || o->handle.value == 0)
        continue;
      const Dwg_Object_Entity *ent = o->tio.entity;
      if (ent->is_xdic_missing || !ent->xdicobjhandle)
        continue;
      BITCODE_H filter_dict = dict_find_entry (dwg, ent->xdicobjhandle, "ACAD_FILTER");
      BITCODE_H sf_ref = dict_find_entry (dwg, filter_dict, "SPATIAL");
      if (!sf_ref)
        continue;
      Dwg_Object *sf_obj = dwg_ref_object_silent (dwg, sf_ref);
      if (!sf_obj || sf_obj->supertype != DWG_SUPERTYPE_OBJECT
          || sf_obj->fixedtype != DWG_TYPE_SPATIAL_FILTER || !sf_obj->tio.object
          || !sf_obj->tio.object->tio.SPATIAL_FILTER)
        continue;
      const Dwg_Object_SPATIAL_FILTER *sf = sf_obj->tio.object->tio.SPATIAL_FILTER;

      uint8_t clip_enabled = sf->display_boundary_on ? 1u : 0u;
      uint8_t inverted = 0u;

      /* Optional ACAD_XREC_ROUNDTRIP XRECORD for inverted clip boundary override. */
      double *sec_pts = NULL;
      uint32_t sec_npts = 0;
      double *fb_pts = NULL;
      uint32_t fb_npts = 0;
      int saw_102_section = 0;
      int has_inv_section = 0;
      int in_inv_section = 0;
      if (!sf_obj->tio.object->is_xdic_missing && sf_obj->tio.object->xdicobjhandle)
        {
          BITCODE_H xrec_ref = dict_find_entry (dwg, sf_obj->tio.object->xdicobjhandle,
                                                "ACAD_XREC_ROUNDTRIP");
          Dwg_Object *xobj = xrec_ref ? dwg_ref_object_silent (dwg, xrec_ref) : NULL;
          if (xobj && xobj->supertype == DWG_SUPERTYPE_OBJECT
              && xobj->fixedtype == DWG_TYPE_XRECORD && xobj->tio.object
              && xobj->tio.object->tio.XRECORD)
            {
              const Dwg_Object_XRECORD *xr = xobj->tio.object->tio.XRECORD;
              int have_flag = 0;
              int first_flag = 0;
              int32_t expected_pts = -1;
              uint32_t sec_cap = 0;
              uint32_t fb_cap = 0;
              uint32_t guard = 0;
              for (const Dwg_Resbuf *rb = xr->xdata; rb && guard < 65536u; rb = rb->nextrb, guard++)
                {
                  if (rb->type == 102)
                    {
                      saw_102_section = 1;
                      if (resbuf_str_ascii_ci_eq (rb, "ACAD_INVERTEDCLIP_ROUNDTRIP"))
                        {
                          has_inv_section = 1;
                          in_inv_section = 1;
                        }
                      else
                        {
                          in_inv_section = 0;
                        }
                    }
                  else if (!saw_102_section && !have_flag && (rb->type == 70 || rb->type == 1070))
                    {
                      have_flag = 1;
                      first_flag = (int)rb->value.i16;
                    }
                  else if (!saw_102_section && expected_pts < 0 && (rb->type == 90 || rb->type == 1071))
                    {
                      expected_pts = rb->value.i32 > 65536 ? 65536 : rb->value.i32;
                    }
                  else if (rb->type == 10 || rb->type == 1010)
                    {
                      if (in_inv_section)
                        {
                          if (sec_npts < 65536u)
                            {
                              if (sec_npts >= sec_cap)
                                {
                                  uint32_t next_cap = sec_cap ? sec_cap * 2u : 8u;
                                  double *np = (double *)realloc (
                                      sec_pts, (size_t)next_cap * 2u * sizeof (double));
                                  if (!np)
                                    break;
                                  sec_pts = np;
                                  sec_cap = next_cap;
                                }
                              sec_pts[(size_t)sec_npts * 2u + 0u] = rb->value.pt[0];
                              sec_pts[(size_t)sec_npts * 2u + 1u] = rb->value.pt[1];
                              sec_npts++;
                            }
                        }
                      else if (!saw_102_section
                               && (expected_pts < 0 || (int32_t)fb_npts < expected_pts)
                               && fb_npts < 65536u)
                        {
                          if (fb_npts >= fb_cap)
                            {
                              uint32_t next_cap = fb_cap ? fb_cap * 2u : 8u;
                              double *np = (double *)realloc (
                                  fb_pts, (size_t)next_cap * 2u * sizeof (double));
                              if (!np)
                                break;
                              fb_pts = np;
                              fb_cap = next_cap;
                            }
                          fb_pts[(size_t)fb_npts * 2u + 0u] = rb->value.pt[0];
                          fb_pts[(size_t)fb_npts * 2u + 1u] = rb->value.pt[1];
                          fb_npts++;
                        }
                    }
                }
              if (has_inv_section || (!saw_102_section && have_flag && first_flag == 1))
                inverted = 1u;
            }
        }

      const double *override_pts = has_inv_section ? sec_pts : fb_pts;
      uint32_t override_npts = has_inv_section ? sec_npts : fb_npts;

      bb_u64 (b, (uint64_t)o->handle.value);
      bb_u8 (b, clip_enabled);
      bb_u8 (b, inverted);
      if (inverted && override_pts && override_npts >= 2u)
        {
          bb_u32 (b, override_npts);
          for (uint32_t p = 0; p < override_npts; p++)
            {
              bb_f64 (b, override_pts[(size_t)p * 2u + 0u]);
              bb_f64 (b, override_pts[(size_t)p * 2u + 1u]);
            }
        }
      else
        {
          uint32_t npts = (sf->clip_verts && sf->num_clip_verts > 0)
                              ? (sf->num_clip_verts > 65536u ? 65536u : (uint32_t)sf->num_clip_verts)
                              : 0u;
          bb_u32 (b, npts);
          for (uint32_t p = 0; p < npts; p++)
            {
              bb_f64 (b, sf->clip_verts[p].x);
              bb_f64 (b, sf->clip_verts[p].y);
            }
        }
      free (sec_pts);
      free (fb_pts);

      const double *inv_m = sf->inverse_transform ? sf->inverse_transform : ident_row12;
      const double *clip_m = sf->transform ? sf->transform : ident_row12;
      for (int k = 0; k < 12; k++)
        bb_f64 (b, inv_m[k]);
      for (int k = 0; k < 12; k++)
        bb_f64 (b, clip_m[k]);
      sf_cnt++;
    }
  bb_patch_u32 (b, sf_cnt_pos, sf_cnt);
}

static int
serialize_dwg (Dwg_Data *dwg, ByteBuf *b)
{
  bb_u8 (b, XDW_MAGIC_0);
  bb_u8 (b, XDW_MAGIC_1);
  bb_u8 (b, XDW_MAGIC_2);
  bb_u8 (b, XDW_MAGIC_3);
  bb_u16 (b, XDW_VERSION);
  bb_u16 (b, (uint16_t)dwg->header.from_version);
  bb_u16 (b, (uint16_t)dwg->header.codepage);
  bb_u8 (b, (uint8_t)(is_r2007_plus (dwg) ? 1 : 0));
  bb_u8 (b, (uint8_t)(dwg->header_vars.PSLTSCALE ? 1 : 0));
  bb_u8 (b, (uint8_t)(dwg->header_vars.MEASUREMENT ? 1 : 0));
  bb_u8 (b, 0);
  bb_u16 (b, (uint16_t)dwg->header_vars.INSUNITS);
  bb_f64 (b, dwg->header_vars.LTSCALE > 0.0 ? dwg->header_vars.LTSCALE : 1.0);
  bb_f64 (b, dwg->header_vars.EXTMIN.x);
  bb_f64 (b, dwg->header_vars.EXTMIN.y);
  bb_f64 (b, dwg->header_vars.EXTMIN.z);
  bb_f64 (b, dwg->header_vars.EXTMAX.x);
  bb_f64 (b, dwg->header_vars.EXTMAX.y);
  bb_f64 (b, dwg->header_vars.EXTMAX.z);
  bb_dwg_tv (b, dwg, dwg->header_vars.DWGCODEPAGE);

  /* XDW v5 header extensions */
  bb_u8 (b, (uint8_t)(dwg->header_vars.MIRRTEXT ? 1 : 0));
  bb_u8 (b, (uint8_t)dwg->header_vars.XCLIPFRAME);
  bb_u8 (b, (uint8_t)(dwg->header_vars.ATTMODE <= 2 ? dwg->header_vars.ATTMODE : 1));
  bb_f64 (b, dwg->header_vars.PEXTMIN.x);
  bb_f64 (b, dwg->header_vars.PEXTMIN.y);
  bb_f64 (b, dwg->header_vars.PEXTMIN.z);
  bb_f64 (b, dwg->header_vars.PEXTMAX.x);
  bb_f64 (b, dwg->header_vars.PEXTMAX.y);
  bb_f64 (b, dwg->header_vars.PEXTMAX.z);

  /* 1. Layers */
  size_t lyr_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t lyr_cnt = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_LAYER
          && o->tio.object && o->tio.object->tio.LAYER)
        {
          const Dwg_Object_LAYER *l = o->tio.object->tio.LAYER;
          bb_u64 (b, (uint64_t)o->handle.value);
          bb_dwg_text (b, dwg, l->name);
          uint16_t flags = 0;
          if (l->off || l->color.index < 0)
            flags |= 1u;
          if (l->frozen)
            flags |= 2u;
          if (l->locked)
            flags |= 4u;
          if (l->plotflag)
            flags |= 8u;
          bb_u16 (b, flags);
          bb_i16 (b, extract_aci_index (&l->color));
          bb_u32 (b, extract_true_color (&l->color));
          bb_i16 (b, convert_linewt_01mm (l->linewt));
          resolve_ltype_name (b, dwg, l->ltype, 3);
          lyr_cnt++;
        }
    }
  bb_patch_u32 (b, lyr_cnt_pos, lyr_cnt);

  /* 2. Linetypes */
  size_t lt_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t lt_cnt = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_LTYPE
          && o->tio.object && o->tio.object->tio.LTYPE)
        {
          const Dwg_Object_LTYPE *lt = o->tio.object->tio.LTYPE;
          bb_u64 (b, (uint64_t)o->handle.value);
          bb_dwg_text (b, dwg, lt->name);
          bb_f64 (b, lt->pattern_len);
          uint32_t nd = (lt->dashes && lt->numdashes <= 64) ? lt->numdashes : 0;
          bb_u32 (b, nd);
          for (uint32_t d = 0; d < nd; d++)
            {
              uint16_t sf = (uint16_t)lt->dashes[d].shape_flag;
              bb_f64 (b, lt->dashes[d].length);
              bb_u16 (b, sf);
              if ((sf & 0x06u) != 0)
                {
                  bb_u8 (b, 1);
                  bb_u16 (b, (uint16_t)lt->dashes[d].complex_shapecode);
                  resolve_style_name_or_empty (b, dwg, lt->dashes[d].style);
                  bb_f64 (b, lt->dashes[d].scale > 0.0 ? lt->dashes[d].scale : 1.0);
                  bb_f64 (b, lt->dashes[d].rotation);
                  bb_f64 (b, lt->dashes[d].x_offset);
                  bb_f64 (b, lt->dashes[d].y_offset);
                  if ((sf & 0x02u) != 0 && lt->dashes[d].text)
                    bb_ltype_dash_text (b, dwg, lt, lt->dashes[d].text);
                  else
                    bb_bytes (b, ENC_UTF8, NULL, 0);
                }
              else
                {
                  bb_u8 (b, 0);
                }
            }
          lt_cnt++;
        }
    }
  bb_patch_u32 (b, lt_cnt_pos, lt_cnt);

  /* 3. Text Styles */
  size_t st_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t st_cnt = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_STYLE
          && o->tio.object && o->tio.object->tio.STYLE)
        {
          const Dwg_Object_STYLE *st = o->tio.object->tio.STYLE;
          bb_u64 (b, (uint64_t)o->handle.value);
          bb_dwg_text (b, dwg, st->name);
          bb_dwg_text (b, dwg, st->font_file);
          bb_dwg_text (b, dwg, st->bigfont_file);
          bb_f64 (b, st->width_factor > 0.0 ? st->width_factor : 1.0);
          bb_f64 (b, st->oblique_angle);
          bb_f64 (b, (isfinite (st->text_size) && st->text_size >= 0.0) ? st->text_size : 0.0);
          write_style_ttf_family (b, dwg, o);
          st_cnt++;
        }
    }
  bb_patch_u32 (b, st_cnt_pos, st_cnt);

  /* 4. 0-based Layer & Linetype symbol table order (XDW v4) */
  write_layer_table_order (b, dwg);
  write_linetype_table_order (b, dwg);

  /* 5. IMAGEDEF dictionary (handle -> file_path) (XDW v4) */
  size_t imgdef_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t imgdef_cnt = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype == DWG_SUPERTYPE_OBJECT && o->fixedtype == DWG_TYPE_IMAGEDEF
          && o->tio.object && o->tio.object->tio.IMAGEDEF)
        {
          const Dwg_Object_IMAGEDEF *id = o->tio.object->tio.IMAGEDEF;
          bb_u64 (b, (uint64_t)o->handle.value);
          bb_dwg_text (b, dwg, id->file_path);
          imgdef_cnt++;
        }
    }
  bb_patch_u32 (b, imgdef_cnt_pos, imgdef_cnt);

  /* 6. Block headers (Model, Paper layouts, and user blocks) */
  OwnerIndex oidx;
  owner_index_build (&oidx, dwg);
  uint8_t *seen = dwg->num_objects > 0 ? (uint8_t *)calloc (dwg->num_objects, 1) : NULL;

  size_t blk_cnt_pos = b->len;
  bb_u32 (b, 0);
  uint32_t blk_cnt = 0;
  for (BITCODE_BL i = 0; i < dwg->num_objects; i++)
    {
      const Dwg_Object *o = &dwg->object[i];
      if (o->supertype == DWG_SUPERTYPE_OBJECT
          && o->fixedtype == DWG_TYPE_BLOCK_HEADER && o->tio.object
          && o->tio.object->tio.BLOCK_HEADER)
        {
          const Dwg_Object_BLOCK_HEADER *bh = o->tio.object->tio.BLOCK_HEADER;
          bb_u64 (b, (uint64_t)o->handle.value);
          write_block_header_key (b, dwg, o);
          bb_f64 (b, bh->base_pt.x);
          bb_f64 (b, bh->base_pt.y);
          bb_f64 (b, bh->base_pt.z);

          const Dwg_Object_LAYOUT *lay = NULL;
          if (bh->layout)
            {
              Dwg_Object *lo = dwg_ref_object_silent (dwg, bh->layout);
              if (lo && lo->supertype == DWG_SUPERTYPE_OBJECT
                  && lo->fixedtype == DWG_TYPE_LAYOUT && lo->tio.object)
                lay = lo->tio.object->tio.LAYOUT;
            }
          int is_layout_blk = 0;
          if (lay)
            {
              is_layout_blk = 1;
              bb_u8 (b, 1);
              bb_dwg_text (b, dwg, lay->layout_name);
              int is_paper = (lay->tab_order != 0);
              bb_u8 (b, (uint8_t)(is_paper ? 1 : 0));
              bb_i16 (b, (int16_t)lay->tab_order);
            }
          else
            {
              is_layout_blk = block_header_name_eq (dwg, bh, "*Model_Space")
                              || block_header_name_eq (dwg, bh, "*Paper_Space");
              bb_u8 (b, 0);
              bb_bytes (b, ENC_UTF8, NULL, 0);
              bb_u8 (b, 0);
              bb_i16 (b, 0);
            }

          emit_block_entities (b, dwg, o, &oidx, seen, is_layout_blk);
          blk_cnt++;
        }
    }
  bb_patch_u32 (b, blk_cnt_pos, blk_cnt);
  free (seen);
  owner_index_free (&oidx);

  /* 7. INSERT / MINSERT spatial filters (XDW v5) */
  emit_insert_spatial_filters (b, dwg);

  return b->oom ? -2 : 0;
}

__attribute__ ((export_name ("xcad_alloc"))) uint8_t *
xcad_alloc (uint32_t size)
{
  if (size > 256u * 1024u * 1024u)
    return NULL;
  if (size == 0)
    size = 1;
  return (uint8_t *)malloc (size);
}

__attribute__ ((export_name ("xcad_free"))) void
xcad_free (uint8_t *ptr)
{
  free (ptr);
}

/*
 * Decodes an in-memory DWG buffer and writes an XDW1 binary IR stream into a
 * freshly allocated buffer whose pointer and length are stored in `out_ptr`
 * and `out_len`. Returns 0 on success, non-zero error code on failure.
 */
__attribute__ ((export_name ("xcad_parse_dwg"))) int32_t
xcad_parse_dwg (const uint8_t *dwg_ptr, uint32_t dwg_len, uint32_t *out_ptr,
                uint32_t *out_len)
{
  if (!dwg_ptr || dwg_len < 6 || !out_ptr || !out_len)
    return -1;
  *out_ptr = 0;
  *out_len = 0;

  Dwg_Data *dwg = (Dwg_Data *)calloc (1, sizeof (Dwg_Data));
  if (!dwg)
    return -2;
  dwg->opts = 0; /* quiet logging inside sandbox */

  Bit_Chain dat;
  memset (&dat, 0, sizeof (dat));
  dat.chain = (unsigned char *)dwg_ptr;
  dat.size = (size_t)dwg_len;
  dat.byte = 0;
  dat.bit = 0;

  int err = dwg_decode (&dat, dwg);
  if (err >= DWG_ERR_CRITICAL)
    {
      dwg_free (dwg);
      free (dwg);
      return (int32_t)err;
    }

  ByteBuf out;
  memset (&out, 0, sizeof (out));
  int ser_err = serialize_dwg (dwg, &out);
  dwg_free (dwg);
  free (dwg);

  if (ser_err != 0 || !out.data)
    {
      free (out.data);
      return ser_err ? ser_err : -3;
    }

  *out_ptr = (uint32_t)(uintptr_t)out.data;
  *out_len = (uint32_t)out.len;
  return 0;
}
