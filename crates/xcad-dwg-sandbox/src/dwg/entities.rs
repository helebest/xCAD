//! Native DWG graphical entity decoders (`AcDb:AcDbObjects` entity records -> `CadEntity`).

use super::bits::{
    decode_dwg_lineweight, locate_r2007_string_stream, DwgBitReader, DwgColorValue, DwgRelease,
};
use super::header_classes::{DwgClassDef, HandleIndex, ParsedHeader};
use super::objects::{open_object_frame, DwgObjectKind, DwgObjectStore, RawObjectFrame};
use super::{check_deadline, DwgContainer};
use crate::ir::{
    chain_hatch_loop_multi_cycles, finalize_user_defined_hatch_deflines, CadCustomEntity,
    CadDocument, CadEmbeddedRaster, CadEntity, CadEntityCommon, CadEntityKind, CadHatchDefLine,
    CadHatchLoop, CadLineweight, CadPolylineVertex, CadRasterImage, CadViewport, SandboxError,
};
use encoding_rs::Encoding;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::time::Instant;

const MAX_REACTORS: usize = 100_000;
const MAX_CUSTOM_BLOB_BYTES: usize = 4 * 1024 * 1024;
const MAX_CUSTOM_HANDLES: usize = 65_536;
const MAX_LWPOLY_POINTS: usize = 200_000;
const MAX_POLY2D_VERTS: usize = 200_000;
const MAX_SPLINE_ITEMS: usize = 100_000;
const MAX_HATCH_PATHS: usize = 4_096;
const MAX_HATCH_EDGES: usize = 20_000;
const MAX_HATCH_VERTS: usize = 100_000;
const MAX_HATCH_DEFLINES: usize = 256;
const MAX_HATCH_DEFLINES_WIRE: usize = 16_384;
const MAX_HATCH_DASHES_RETAINED: usize = 64;
const MAX_HATCH_DASHES_WIRE: usize = 4_096;
const MAX_ATTRIBS_PER_INSERT: usize = 4_096;
const MAX_VIEWPORT_FROZEN_LAYERS: usize = 4_096;
const MAX_CLIP_VERTS: usize = 4_096;
const MAX_BLOCK_CHAIN_GUARD: usize = 500_000;
const DEFAULT_MAX_DECODED_VERTICES: usize = 20_000_000;

/// Aggregate runtime safety budget enforced across entity and geometry decoding.
#[derive(Clone, Debug)]
pub struct DecodeBudget {
    pub deadline: Option<Instant>,
    pub remaining_entities: usize,
    pub remaining_vertices: usize,
    pub remaining_bytes: usize,
    pub remaining_ole_bytes: usize,
}

impl DecodeBudget {
    #[must_use]
    pub fn new(deadline: Option<Instant>, max_entities: usize, max_bytes: usize) -> Self {
        Self {
            deadline,
            remaining_entities: max_entities.max(1),
            remaining_vertices: DEFAULT_MAX_DECODED_VERTICES,
            remaining_bytes: max_bytes,
            remaining_ole_bytes: crate::ole::MAX_OLE2_DOC_BYTES,
        }
    }

    pub fn charge_ole_bytes(&mut self, bytes: usize) -> Result<(), SandboxError> {
        if bytes > self.remaining_ole_bytes {
            return Err(SandboxError::MemoryLimitExceeded(
                "cumulative OLE2FRAME binary payload exceeded 128 MiB safety budget".into(),
            ));
        }
        self.remaining_ole_bytes -= bytes;
        Ok(())
    }

    pub fn check_deadline(&self, stage: &str) -> Result<(), SandboxError> {
        check_deadline(self.deadline, stage)
    }

    pub fn charge_bytes(&mut self, bytes: usize) -> Result<(), SandboxError> {
        if bytes > self.remaining_bytes {
            return Err(SandboxError::MemoryLimitExceeded(
                "decoded DWG geometry exceeded configured memory budget".into(),
            ));
        }
        self.remaining_bytes -= bytes;
        Ok(())
    }

    pub fn charge_entities(&mut self, count: usize) -> Result<(), SandboxError> {
        if count > self.remaining_entities {
            return Err(SandboxError::MemoryLimitExceeded(
                "decoded DWG entity count exceeded configured safety budget".into(),
            ));
        }
        self.charge_bytes(count.saturating_mul(std::mem::size_of::<CadEntity>()))?;
        self.remaining_entities -= count;
        Ok(())
    }

    pub fn charge_decoded_entities(&mut self, entities: &[CadEntity]) -> Result<(), SandboxError> {
        self.charge_entities(entities.len())?;
        let extra_bytes: usize = entities
            .iter()
            .map(estimate_entity_non_vertex_heap_bytes)
            .fold(0usize, usize::saturating_add);
        self.charge_bytes(extra_bytes)
    }

    pub fn charge_vertices(&mut self, count: usize) -> Result<(), SandboxError> {
        if count > self.remaining_vertices {
            return Err(SandboxError::MemoryLimitExceeded(
                "decoded DWG vertex count exceeded safety budget".into(),
            ));
        }
        self.charge_bytes(count.saturating_mul(std::mem::size_of::<CadPolylineVertex>()))?;
        self.remaining_vertices -= count;
        Ok(())
    }
}

fn propagate_fatal_or_skip<T>(res: Result<T, SandboxError>) -> Result<Option<T>, SandboxError> {
    match res {
        Ok(v) => Ok(Some(v)),
        Err(err @ SandboxError::Timeout(_)) | Err(err @ SandboxError::MemoryLimitExceeded(_)) => {
            Err(err)
        }
        Err(_) => Ok(None),
    }
}

/// Common entity header flags controlling leading handles in a DWG handle stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommonEntityHandleFlags {
    /// Numeric DWG version code (`21=R14, 23=R2000, 25=R2004, 27=R2007, 29=R2010, 31=R2013, 33=R2018+`).
    pub dwg_version_code: u16,
    pub entmode: u8,
    pub num_reactors: u32,
    pub is_xdic_missing: bool,
    pub isbylayerlt: bool,
    pub nolinks: bool,
    pub color_flag: u16,
    pub ltype_flags: u8,
    pub material_flags: u8,
    pub shadow_flags: u8,
    pub plotstyle_flags: u8,
    pub has_full_visualstyle: bool,
    pub has_face_visualstyle: bool,
    pub has_edge_visualstyle: bool,
}

/// Counts leading common entity handles preceding entity-specific handles in a DWG handle stream.
#[must_use]
pub fn count_common_entity_handles(f: &CommonEntityHandleFlags) -> usize {
    let mut skip = 0usize;
    if f.entmode == 0 {
        skip += 1;
    }
    skip += (f.num_reactors as usize).min(MAX_REACTORS);
    if !f.is_xdic_missing {
        skip += 1;
    }
    if f.dwg_version_code <= 21 {
        skip += 1; // layer
        if !f.isbylayerlt {
            skip += 1; // ltype
        }
    }
    if f.dwg_version_code <= 23 && !f.nolinks {
        skip += 2; // prev_entity, next_entity
    }
    if f.dwg_version_code >= 25 && (f.color_flag & 0x40) != 0 {
        skip += 1; // color.handle
    }
    if f.dwg_version_code >= 23 {
        skip += 1; // layer
        if f.ltype_flags == 3 {
            skip += 1; // ltype
        }
    }
    if f.dwg_version_code >= 27 {
        if f.material_flags == 3 {
            skip += 1; // material
        }
        if f.shadow_flags == 3 {
            skip += 1; // shadow
        }
    }
    if f.dwg_version_code >= 23 && f.plotstyle_flags == 3 {
        skip += 1; // plotstyle
    }
    if f.dwg_version_code >= 29 {
        if f.has_full_visualstyle {
            skip += 1;
        }
        if f.has_face_visualstyle {
            skip += 1;
        }
        if f.has_edge_visualstyle {
            skip += 1;
        }
    }
    skip
}

/// Skips leading common entity handles in `[hdl_start_bit..total_bits)` and resolves remaining
/// custom handles to 64-bit absolute values (preserving `0` null slots).
#[must_use]
pub fn extract_unknown_entity_custom_handles(
    bits: &[u8],
    hdl_start_bit: usize,
    total_bits: usize,
    obj_handle: u64,
    flags: &CommonEntityHandleFlags,
) -> Vec<u64> {
    let limit_bits = total_bits.min(bits.len().saturating_mul(8));
    if hdl_start_bit >= limit_bits {
        return Vec::new();
    }
    let mut reader = DwgBitReader::with_bit_range(bits, hdl_start_bit, limit_bits);
    let skip_common = count_common_entity_handles(flags);
    for _ in 0..skip_common {
        if reader.remaining_bits() < 8 || reader.read_h().is_err() {
            return Vec::new();
        }
    }
    read_remaining_handles(&mut reader, obj_handle)
}

fn read_remaining_handles(reader: &mut DwgBitReader<'_>, obj_handle: u64) -> Vec<u64> {
    let mut out = Vec::new();
    while reader.remaining_bits() >= 8 && out.len() < MAX_CUSTOM_HANDLES {
        let Ok(href) = reader.read_h() else {
            break;
        };
        out.push(href.resolve(obj_handle));
    }
    out
}

/// Extracts an arbitrary bit slice `[start_bit..end_bit)` from `buf` into a newly packed MSB-first
/// byte vector, returning `(packed_bytes, bit_len)`.
fn extract_bit_slice_msb(buf: &[u8], start_bit: usize, end_bit: usize) -> (Vec<u8>, u32) {
    let max_bits = buf.len().saturating_mul(8);
    let end = end_bit.min(max_bits);
    if start_bit >= end {
        return (Vec::new(), 0);
    }
    let nbits = end - start_bit;
    let nbytes = nbits.div_ceil(8);
    if nbytes > MAX_CUSTOM_BLOB_BYTES {
        return (Vec::new(), 0);
    }
    if (start_bit & 7) == 0 {
        let s = start_bit >> 3;
        let mut out = buf[s..s + nbytes].to_vec();
        let rem = nbits & 7;
        if rem != 0 {
            if let Some(last) = out.last_mut() {
                let mask = !((1u8 << (8 - rem)) - 1);
                *last &= mask;
            }
        }
        return (out, nbits as u32);
    }
    let mut out = vec![0u8; nbytes];
    let shift = start_bit & 7;
    let inv_shift = 8 - shift;
    let first_byte = start_bit >> 3;
    for (i, slot) in out.iter_mut().enumerate() {
        let b0 = buf.get(first_byte + i).copied().unwrap_or(0);
        let b1 = buf.get(first_byte + i + 1).copied().unwrap_or(0);
        *slot = (b0 << shift) | (b1 >> inv_shift);
    }
    let rem = nbits & 7;
    if rem != 0 {
        if let Some(last) = out.last_mut() {
            let mask = !((1u8 << (8 - rem)) - 1);
            *last &= mask;
        }
    }
    (out, nbits as u32)
}

/// Shared read-only context for decoding DWG entities across blocks and layouts.
pub struct EntityDecodeContext<'a> {
    pub release: DwgRelease,
    pub legacy_enc: &'static Encoding,
    pub header: &'a ParsedHeader,
    pub classes: &'a [DwgClassDef],
    pub handles: &'a HandleIndex,
    pub container: &'a DwgContainer,
    pub store: &'a DwgObjectStore,
}

/// Pre-scanned entity ownership and linkage metadata for R2000 fallback and `INSERT` spatial filters.
#[derive(Debug, Default)]
pub struct EntityIndex {
    pub handle_to_pos: HashMap<u64, usize>,
    pub by_owner: HashMap<u64, Vec<u64>>,
    pub mspace_nolink: Vec<u64>,
    pub pspace_nolink: Vec<u64>,
    pub insert_xdics: Vec<(u64, u64)>,
}

impl EntityIndex {
    /// Estimates heap bytes retained by the entity index maps and vectors.
    #[must_use]
    pub fn estimated_heap_bytes(&self) -> usize {
        let mut total = self
            .handle_to_pos
            .capacity()
            .saturating_mul(std::mem::size_of::<(u64, usize)>());
        total = total.saturating_add(
            self.by_owner
                .capacity()
                .saturating_mul(std::mem::size_of::<(u64, Vec<u64>)>()),
        );
        for v in self.by_owner.values() {
            total = total.saturating_add(v.capacity().saturating_mul(std::mem::size_of::<u64>()));
        }
        total = total
            .saturating_add(
                self.mspace_nolink
                    .capacity()
                    .saturating_mul(std::mem::size_of::<u64>()),
            )
            .saturating_add(
                self.pspace_nolink
                    .capacity()
                    .saturating_mul(std::mem::size_of::<u64>()),
            )
            .saturating_add(
                self.insert_xdics
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(u64, u64)>()),
            );
        total
    }
}

/// Estimates owned non-vertex heap bytes of a decoded [`CadEntity`] (strings, proxy blobs,
/// frozen layer lists, deflines, attributes — excluding `CadEntity` struct size and
/// `CadPolylineVertex` / spline vertex payloads already charged by `charge_entities`/`charge_vertices`).
#[must_use]
fn estimate_entity_non_vertex_heap_bytes(ent: &CadEntity) -> usize {
    let mut bytes = ent
        .common
        .layer
        .capacity()
        .saturating_add(ent.common.linetype.capacity())
        .saturating_add(ent.common.owner_block.capacity())
        .saturating_add(ent.common.layout_name.capacity());
    match &ent.kind {
        CadEntityKind::Hatch {
            pattern_name,
            loops,
            def_lines,
            ..
        } => {
            bytes = bytes
                .saturating_add(pattern_name.capacity())
                .saturating_add(
                    loops
                        .capacity()
                        .saturating_mul(std::mem::size_of::<CadHatchLoop>()),
                )
                .saturating_add(
                    def_lines
                        .capacity()
                        .saturating_mul(std::mem::size_of::<CadHatchDefLine>()),
                );
            for dl in def_lines {
                bytes = bytes.saturating_add(
                    dl.dashes
                        .capacity()
                        .saturating_mul(std::mem::size_of::<f64>()),
                );
            }
        }
        CadEntityKind::Text {
            style, raw_text, ..
        }
        | CadEntityKind::MText {
            style, raw_text, ..
        } => {
            bytes = bytes
                .saturating_add(style.capacity())
                .saturating_add(raw_text.capacity());
        }
        CadEntityKind::Insert {
            block_name,
            attribs,
            ..
        } => {
            bytes = bytes.saturating_add(block_name.capacity());
            for a in attribs {
                bytes = bytes.saturating_add(estimate_entity_heap_bytes(a));
            }
        }
        CadEntityKind::Viewport(vp) => {
            bytes = bytes
                .saturating_add(
                    vp.frozen_layers
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                )
                .saturating_add(
                    vp.clip_polygon
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[f64; 2]>()),
                );
            for l in &vp.frozen_layers {
                bytes = bytes.saturating_add(l.capacity());
            }
        }
        CadEntityKind::Wipeout { boundary, .. } => {
            bytes = bytes.saturating_add(
                boundary
                    .capacity()
                    .saturating_mul(std::mem::size_of::<[f64; 2]>()),
            );
        }
        CadEntityKind::RasterImage(img) => {
            bytes = bytes.saturating_add(
                img.clip_verts
                    .capacity()
                    .saturating_mul(std::mem::size_of::<[f64; 2]>()),
            );
        }
        CadEntityKind::CustomProxy(cp) => {
            bytes = bytes
                .saturating_add(cp.dxf_class_name.capacity())
                .saturating_add(cp.proxy_graphics.capacity())
                .saturating_add(cp.entity_bits.capacity())
                .saturating_add(
                    cp.linked_handles
                        .capacity()
                        .saturating_mul(std::mem::size_of::<u64>()),
                );
        }
        CadEntityKind::Ole2Frame(ole) => {
            bytes = bytes.saturating_add(
                ole.vector_entities
                    .capacity()
                    .saturating_mul(std::mem::size_of::<CadEntity>()),
            );
            for ve in &ole.vector_entities {
                bytes = bytes.saturating_add(estimate_entity_non_vertex_heap_bytes(ve));
            }
            bytes = bytes.saturating_add(
                ole.texts
                    .capacity()
                    .saturating_mul(std::mem::size_of::<crate::ir::CadOleText>()),
            );
            for t in &ole.texts {
                bytes = bytes
                    .saturating_add(t.text.capacity())
                    .saturating_add(t.font_family.capacity());
            }
            bytes = bytes.saturating_add(
                ole.raster_images
                    .capacity()
                    .saturating_mul(std::mem::size_of::<CadRasterImage>()),
            );
        }
        _ => {}
    }
    bytes
}

/// Estimates owned heap bytes of a decoded [`CadEntity`] (for accurate clone & layout budget charging).
#[must_use]
pub(crate) fn estimate_entity_heap_bytes(ent: &CadEntity) -> usize {
    let mut bytes = std::mem::size_of::<CadEntity>()
        .saturating_add(ent.common.layer.capacity())
        .saturating_add(ent.common.linetype.capacity())
        .saturating_add(ent.common.owner_block.capacity())
        .saturating_add(ent.common.layout_name.capacity());
    match &ent.kind {
        CadEntityKind::LwPolyline { vertices, .. } => {
            bytes = bytes.saturating_add(
                vertices
                    .capacity()
                    .saturating_mul(std::mem::size_of::<CadPolylineVertex>()),
            );
        }
        CadEntityKind::Spline {
            knots,
            control_points,
            fit_points,
            ..
        } => {
            bytes = bytes
                .saturating_add(knots.capacity().saturating_mul(std::mem::size_of::<f64>()))
                .saturating_add(
                    control_points
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[f64; 4]>()),
                )
                .saturating_add(
                    fit_points
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[f64; 3]>()),
                );
        }
        CadEntityKind::Hatch {
            pattern_name,
            loops,
            def_lines,
            ..
        } => {
            bytes = bytes
                .saturating_add(pattern_name.capacity())
                .saturating_add(
                    loops
                        .capacity()
                        .saturating_mul(std::mem::size_of::<CadHatchLoop>()),
                );
            for lp in loops {
                bytes = bytes.saturating_add(
                    lp.vertices
                        .capacity()
                        .saturating_mul(std::mem::size_of::<CadPolylineVertex>()),
                );
            }
            bytes = bytes.saturating_add(
                def_lines
                    .capacity()
                    .saturating_mul(std::mem::size_of::<CadHatchDefLine>()),
            );
            for dl in def_lines {
                bytes = bytes.saturating_add(
                    dl.dashes
                        .capacity()
                        .saturating_mul(std::mem::size_of::<f64>()),
                );
            }
        }
        CadEntityKind::Text {
            style, raw_text, ..
        }
        | CadEntityKind::MText {
            style, raw_text, ..
        } => {
            bytes = bytes
                .saturating_add(style.capacity())
                .saturating_add(raw_text.capacity());
        }
        CadEntityKind::Insert {
            block_name,
            attribs,
            ..
        } => {
            bytes = bytes.saturating_add(block_name.capacity());
            for a in attribs {
                bytes = bytes.saturating_add(estimate_entity_heap_bytes(a));
            }
        }
        CadEntityKind::Viewport(vp) => {
            bytes = bytes
                .saturating_add(
                    vp.frozen_layers
                        .capacity()
                        .saturating_mul(std::mem::size_of::<String>()),
                )
                .saturating_add(
                    vp.clip_polygon
                        .capacity()
                        .saturating_mul(std::mem::size_of::<[f64; 2]>()),
                );
            for l in &vp.frozen_layers {
                bytes = bytes.saturating_add(l.capacity());
            }
        }
        CadEntityKind::Wipeout { boundary, .. } => {
            bytes = bytes.saturating_add(
                boundary
                    .capacity()
                    .saturating_mul(std::mem::size_of::<[f64; 2]>()),
            );
        }
        CadEntityKind::RasterImage(img) => {
            bytes = bytes.saturating_add(
                img.clip_verts
                    .capacity()
                    .saturating_mul(std::mem::size_of::<[f64; 2]>()),
            );
        }
        CadEntityKind::CustomProxy(cp) => {
            bytes = bytes
                .saturating_add(cp.dxf_class_name.capacity())
                .saturating_add(cp.proxy_graphics.capacity())
                .saturating_add(cp.entity_bits.capacity())
                .saturating_add(
                    cp.linked_handles
                        .capacity()
                        .saturating_mul(std::mem::size_of::<u64>()),
                );
        }
        CadEntityKind::Ole2Frame(ole) => {
            for ve in &ole.vector_entities {
                bytes = bytes.saturating_add(estimate_entity_heap_bytes(ve));
            }
            for t in &ole.texts {
                bytes = bytes
                    .saturating_add(std::mem::size_of::<crate::ir::CadOleText>())
                    .saturating_add(t.text.capacity())
                    .saturating_add(t.font_family.capacity());
            }
            bytes = bytes.saturating_add(
                ole.raster_images
                    .capacity()
                    .saturating_mul(std::mem::size_of::<CadRasterImage>()),
            );
        }
        _ => {}
    }
    bytes
}

struct CommonEntityHeader {
    entmode: u8,
    owner_handle: u64,
    xdic_handle: u64,
    next_entity: u64,
    layer_handle: u64,
    ltype_handle: u64,
    ltype_flags: u8,
    color: DwgColorValue,
    ltype_scale: f64,
    invisible: bool,
    lineweight: CadLineweight,
    preview: Vec<u8>,
    after_common_bit_pos: usize,
}

fn read_common_entity_header(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    capture_preview: bool,
) -> Result<CommonEntityHeader, SandboxError> {
    let preview_exists = frame.dat.read_b()?;
    let mut preview = Vec::new();
    if preview_exists {
        let preview_size = if release.is_r2010_plus() {
            frame.dat.read_bll()? as usize
        } else {
            frame.dat.read_rl()? as usize
        };
        if preview_size > frame.body.len() {
            return Err(SandboxError::MalformedInput(format!(
                "entity preview_size {preview_size} exceeds object size {}",
                frame.body.len()
            )));
        }
        if capture_preview && preview_size <= MAX_CUSTOM_BLOB_BYTES {
            preview = frame.dat.read_bytes(preview_size)?;
        } else {
            frame.dat.skip_bits(preview_size.saturating_mul(8))?;
        }
    }

    let entmode = frame.dat.read_bb()?;
    let num_reactors = (frame.dat.read_bl()? as usize).min(MAX_REACTORS);
    let is_xdic_missing = if release.is_r2004_plus() {
        frame.dat.read_b()?
    } else {
        false
    };
    let nolinks = if !release.is_r2004_plus() {
        frame.dat.read_b()?
    } else {
        true
    };
    if release.is_r2013_plus() {
        let _has_ds_data = frame.dat.read_b()?;
    }

    let color = frame.dat.read_enc(release)?;
    let ltype_scale = frame.dat.read_bd()?;

    let ltype_flags = frame.dat.read_bb()?;
    let (material_flags, plotstyle_flags, shadow_flags) = if release.is_r2007_plus() {
        let mf = frame.dat.read_bb()?;
        let pf = frame.dat.read_bb()?;
        let sf = frame.dat.read_rc()?;
        (mf, pf, sf)
    } else {
        let pf = frame.dat.read_bb()?;
        (0u8, pf, 0u8)
    };

    let (has_full_vs, has_face_vs, has_edge_vs) = if release.is_r2010_plus() {
        (
            frame.dat.read_b()?,
            frame.dat.read_b()?,
            frame.dat.read_b()?,
        )
    } else {
        (false, false, false)
    };

    let invisible = frame.dat.read_bs()? != 0;
    let linewt_raw = frame.dat.read_rc()?;
    let lineweight = decode_dwg_lineweight(linewt_raw);
    let after_common_bit_pos = frame.dat.bit_pos();

    // Parse common entity handles in `hdl_dat` (exact spec order).
    let mut owner_handle = 0u64;
    if entmode == 0 && frame.hdl_dat.remaining_bits() >= 8 {
        owner_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
    }
    for _ in 0..num_reactors {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        let _ = frame.hdl_dat.read_h()?;
    }
    let mut xdic_handle = 0u64;
    if !is_xdic_missing && frame.hdl_dat.remaining_bits() >= 8 {
        xdic_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
    }
    let mut next_entity = 0u64;
    if !release.is_r2004_plus() && !nolinks {
        if frame.hdl_dat.remaining_bits() >= 8 {
            let _prev = frame.hdl_dat.read_h()?;
        }
        if frame.hdl_dat.remaining_bits() >= 8 {
            next_entity = frame.hdl_dat.read_h()?.resolve(frame.handle);
        }
    }
    if release.is_r2004_plus() && (color.flag & 0x40) != 0 && frame.hdl_dat.remaining_bits() >= 8 {
        let _color_hdl = frame.hdl_dat.read_h()?;
    }
    let layer_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let ltype_handle = if ltype_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    if release.is_r2007_plus() {
        if material_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
        if shadow_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
    }
    if plotstyle_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if release.is_r2010_plus() {
        if has_full_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
        if has_face_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
        if has_edge_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
    }

    Ok(CommonEntityHeader {
        entmode,
        owner_handle,
        xdic_handle,
        next_entity,
        layer_handle,
        ltype_handle,
        ltype_flags,
        color,
        ltype_scale,
        invisible,
        lineweight,
        preview,
        after_common_bit_pos,
    })
}

fn make_entity_common(
    ctx: &EntityDecodeContext<'_>,
    handle: u64,
    hdr: &CommonEntityHeader,
    extrusion: [f64; 3],
    in_paper_space: bool,
    owner_block: &str,
) -> CadEntityCommon {
    let alpha = if hdr.color.alpha_type == 3 {
        hdr.color.alpha
    } else {
        255
    };
    CadEntityCommon {
        handle,
        layer: ctx.store.resolve_layer_name(hdr.layer_handle),
        linetype: ctx
            .store
            .resolve_ltype_name(hdr.ltype_handle, hdr.ltype_flags),
        color: hdr.color.to_cad_color(),
        alpha,
        alpha_by_block: false,
        lineweight: hdr.lineweight,
        ltscale: if hdr.ltype_scale > 0.0 && hdr.ltype_scale.is_finite() {
            hdr.ltype_scale
        } else {
            1.0
        },
        invisible: hdr.invisible,
        extrusion,
        in_paper_space,
        owner_block: owner_block.to_string(),
        owner_handle: None,
        layout_name: String::new(),
        hatch_pattern_transform: None,
        literal_color: false,
    }
}

fn charge_index_bytes(remaining_bytes: &mut usize, bytes: usize) -> Result<(), SandboxError> {
    if bytes > *remaining_bytes {
        return Err(SandboxError::MemoryLimitExceeded(
            "DWG entity index exceeded configured memory budget".into(),
        ));
    }
    *remaining_bytes -= bytes;
    Ok(())
}

/// Scans entity headers in `AcDb:AcDbObjects` to build owner lookup tables and collect `INSERT`
/// xdic handles while charging incremental heap growth against `remaining_bytes`.
pub fn build_entity_index(
    ctx: &EntityDecodeContext<'_>,
    deadline: Option<Instant>,
    remaining_bytes: &mut usize,
) -> Result<EntityIndex, SandboxError> {
    let pos_map_bytes = ctx
        .handles
        .ordered
        .len()
        .saturating_mul(std::mem::size_of::<(u64, usize)>());
    charge_index_bytes(remaining_bytes, pos_map_bytes)?;
    let mut index = EntityIndex {
        handle_to_pos: HashMap::with_capacity(ctx.handles.ordered.len()),
        ..Default::default()
    };

    // On R2004+, `BLOCK_HEADER.owned_entity_handles` is authoritative whenever any block
    // carries explicit ownership lists; falling back on individual empty blocks would resurrect
    // erased/detached entities whose stale `owner_handle` still points at an emptied block.
    // Enable R2004+ owner/space fallback only when *no* block carries `owned_entity_handles`.
    let all_blocks_lack_owned = ctx
        .store
        .blocks
        .iter()
        .all(|b| b.owned_entity_handles.is_empty());
    let need_owner_fallback = !ctx.release.is_r2004_plus() || all_blocks_lack_owned;

    // Collect handles explicitly claimed by any block's `owned_entity_handles` so fallback
    // never steals entities belonging to another block/layout.
    let mut explicitly_owned: HashSet<u64> = HashSet::new();
    if need_owner_fallback {
        for bh in &ctx.store.blocks {
            for &h in &bh.owned_entity_handles {
                if h != 0 {
                    explicitly_owned.insert(h);
                }
            }
        }
    }

    for (pos, &(handle, offset)) in ctx.handles.ordered.iter().enumerate() {
        if (pos & 0x3FF) == 0 {
            check_deadline(deadline, "DWG entity index scan")?;
        }
        index.handle_to_pos.insert(handle, pos);
        let Ok(mut frame) = open_object_frame(
            &ctx.container.objects_section,
            offset,
            ctx.release,
            ctx.classes,
        ) else {
            continue;
        };
        if frame.handle != handle {
            continue;
        }
        let is_insert = matches!(frame.kind, DwgObjectKind::Insert | DwgObjectKind::MInsert);
        if !is_insert && (!need_owner_fallback || !frame.kind.is_entity()) {
            continue;
        }
        let Ok(hdr) = read_common_entity_header(&mut frame, ctx.release, false) else {
            continue;
        };
        if is_insert && hdr.xdic_handle != 0 {
            charge_index_bytes(remaining_bytes, std::mem::size_of::<(u64, u64)>())?;
            index.insert_xdics.push((frame.handle, hdr.xdic_handle));
        }
        if need_owner_fallback && !explicitly_owned.contains(&frame.handle) {
            if matches!(frame.kind, DwgObjectKind::Vertex2d | DwgObjectKind::SeqEnd) {
                continue;
            }
            if hdr.entmode == 0 && hdr.owner_handle != 0 {
                charge_index_bytes(remaining_bytes, std::mem::size_of::<u64>())?;
                index
                    .by_owner
                    .entry(hdr.owner_handle)
                    .or_default()
                    .push(frame.handle);
            } else if hdr.entmode == 2 {
                charge_index_bytes(remaining_bytes, std::mem::size_of::<u64>())?;
                index.mspace_nolink.push(frame.handle);
            } else if hdr.entmode == 1 {
                charge_index_bytes(remaining_bytes, std::mem::size_of::<u64>())?;
                index.pspace_nolink.push(frame.handle);
            }
        }
    }
    Ok(index)
}

fn open_entity_by_handle<'a>(
    ctx: &'a EntityDecodeContext<'a>,
    handle: u64,
) -> Option<RawObjectFrame<'a>> {
    let offset = ctx.handles.map.get(&handle).copied()?;
    let frame = open_object_frame(
        &ctx.container.objects_section,
        offset,
        ctx.release,
        ctx.classes,
    )
    .ok()?;
    if frame.handle == handle && frame.kind.is_entity() {
        Some(frame)
    } else {
        None
    }
}

/// Decodes all graphical entities belonging to a single `BLOCK_HEADER`.
#[allow(clippy::too_many_arguments)]
pub fn decode_block_entities(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    block_idx: usize,
    block_key: &str,
    is_layout_block: bool,
    in_paper_space: bool,
    seen: &mut HashSet<u64>,
    polyline_vertex_widths: &mut BTreeMap<u64, Vec<[f64; 2]>>,
    mtext_line_spacing: &mut BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
    embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    image_defs: &mut BTreeMap<u64, String>,
    budget: &mut DecodeBudget,
) -> Result<Vec<CadEntity>, SandboxError> {
    let Some(bh) = ctx.store.blocks.get(block_idx) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut vp_seq: i16 = 0;

    // 1. R2004+ explicit owned entity handle array.
    if !bh.owned_entity_handles.is_empty() {
        for (idx, &eh) in bh.owned_entity_handles.iter().enumerate() {
            if (idx & 0xFF) == 0 {
                budget.check_deadline("DWG block entity decode")?;
            }
            if eh == 0 || !seen.insert(eh) {
                continue;
            }
            if let Some(mut frame) = open_entity_by_handle(ctx, eh) {
                if let Some(mut decoded) = propagate_fatal_or_skip(decode_entity_frame(
                    ctx,
                    entity_index,
                    &mut frame,
                    block_key,
                    is_layout_block,
                    in_paper_space,
                    &mut vp_seq,
                    seen,
                    polyline_vertex_widths,
                    mtext_line_spacing,
                    embedded_rasters,
                    image_defs,
                    budget,
                ))? {
                    budget.charge_decoded_entities(&decoded)?;
                    out.append(&mut decoded);
                }
            }
        }
        return Ok(out);
    }

    // 2. R2000 first_entity..last_entity linked chain.
    if bh.first_entity != 0 {
        let mut cur = bh.first_entity;
        for step in 0..MAX_BLOCK_CHAIN_GUARD {
            if (step & 0xFF) == 0 {
                budget.check_deadline("DWG block entity chain")?;
            }
            if cur == 0 {
                break;
            }
            let Some(mut frame) = open_entity_by_handle(ctx, cur) else {
                break;
            };
            let next_after = if seen.insert(cur) {
                let mut next_h = 0u64;
                if let Some((mut decoded, nh)) =
                    propagate_fatal_or_skip(decode_entity_frame_with_next(
                        ctx,
                        entity_index,
                        &mut frame,
                        block_key,
                        is_layout_block,
                        in_paper_space,
                        &mut vp_seq,
                        seen,
                        polyline_vertex_widths,
                        mtext_line_spacing,
                        embedded_rasters,
                        image_defs,
                        budget,
                    ))?
                {
                    budget.charge_decoded_entities(&decoded)?;
                    out.append(&mut decoded);
                    next_h = nh;
                }
                next_h
            } else {
                read_common_entity_header(&mut frame, ctx.release, false)
                    .map(|h| h.next_entity)
                    .unwrap_or(0)
            };
            if bh.last_entity != 0 && cur == bh.last_entity {
                break;
            }
            cur = next_after;
        }
    }

    // 3. Owner-handle fallback.
    if let Some(owned) = entity_index.by_owner.get(&bh.handle) {
        for (idx, &eh) in owned.iter().enumerate() {
            if (idx & 0xFF) == 0 {
                budget.check_deadline("DWG block owner fallback")?;
            }
            if eh == 0 || !seen.insert(eh) {
                continue;
            }
            if let Some(mut frame) = open_entity_by_handle(ctx, eh) {
                if let Some(mut decoded) = propagate_fatal_or_skip(decode_entity_frame(
                    ctx,
                    entity_index,
                    &mut frame,
                    block_key,
                    is_layout_block,
                    in_paper_space,
                    &mut vp_seq,
                    seen,
                    polyline_vertex_widths,
                    mtext_line_spacing,
                    embedded_rasters,
                    image_defs,
                    budget,
                ))? {
                    budget.charge_decoded_entities(&decoded)?;
                    out.append(&mut decoded);
                }
            }
        }
    }

    // 4. Nolinks entmode=2 (*Model_Space) / entmode=1 (*Paper_Space) fallback.
    let space_list = if bh.name.eq_ignore_ascii_case("*Model_Space") {
        Some(entity_index.mspace_nolink.as_slice())
    } else if bh.name.eq_ignore_ascii_case("*Paper_Space") {
        Some(entity_index.pspace_nolink.as_slice())
    } else {
        None
    };
    if let Some(list) = space_list {
        for (idx, &eh) in list.iter().enumerate() {
            if (idx & 0xFF) == 0 {
                budget.check_deadline("DWG space fallback")?;
            }
            if eh == 0 || !seen.insert(eh) {
                continue;
            }
            if let Some(mut frame) = open_entity_by_handle(ctx, eh) {
                if let Some(mut decoded) = propagate_fatal_or_skip(decode_entity_frame(
                    ctx,
                    entity_index,
                    &mut frame,
                    block_key,
                    is_layout_block,
                    in_paper_space,
                    &mut vp_seq,
                    seen,
                    polyline_vertex_widths,
                    mtext_line_spacing,
                    embedded_rasters,
                    image_defs,
                    budget,
                ))? {
                    budget.charge_decoded_entities(&decoded)?;
                    out.append(&mut decoded);
                }
            }
        }
    }

    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_entity_frame(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    block_key: &str,
    is_layout_block: bool,
    in_paper_space: bool,
    vp_seq: &mut i16,
    seen: &mut HashSet<u64>,
    polyline_vertex_widths: &mut BTreeMap<u64, Vec<[f64; 2]>>,
    mtext_line_spacing: &mut BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
    embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    image_defs: &mut BTreeMap<u64, String>,
    budget: &mut DecodeBudget,
) -> Result<Vec<CadEntity>, SandboxError> {
    let (entities, _next) = decode_entity_frame_with_next(
        ctx,
        entity_index,
        frame,
        block_key,
        is_layout_block,
        in_paper_space,
        vp_seq,
        seen,
        polyline_vertex_widths,
        mtext_line_spacing,
        embedded_rasters,
        image_defs,
        budget,
    )?;
    Ok(entities)
}

#[allow(clippy::too_many_arguments)]
fn decode_entity_frame_with_next(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    block_key: &str,
    is_layout_block: bool,
    in_paper_space: bool,
    vp_seq: &mut i16,
    seen: &mut HashSet<u64>,
    polyline_vertex_widths: &mut BTreeMap<u64, Vec<[f64; 2]>>,
    mtext_line_spacing: &mut BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
    embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    image_defs: &mut BTreeMap<u64, String>,
    budget: &mut DecodeBudget,
) -> Result<(Vec<CadEntity>, u64), SandboxError> {
    let capture_preview = matches!(
        frame.kind,
        DwgObjectKind::ProxyEntity | DwgObjectKind::CustomEntity(_)
    );
    let hdr = read_common_entity_header(frame, ctx.release, capture_preview)?;
    let next_entity = hdr.next_entity;

    let entities = match &frame.kind {
        DwgObjectKind::Line => {
            vec![decode_line(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::LwPolyline => {
            match decode_lwpolyline(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                polyline_vertex_widths,
                budget,
            )? {
                Some(e) => vec![e],
                None => Vec::new(),
            }
        }
        DwgObjectKind::Polyline2d => {
            vec![decode_polyline_2d(
                ctx,
                entity_index,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                polyline_vertex_widths,
                budget,
            )?]
        }
        DwgObjectKind::Circle => {
            vec![decode_circle(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Arc => {
            vec![decode_arc(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Ellipse => {
            vec![decode_ellipse(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Spline => {
            vec![decode_spline(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                budget,
            )?]
        }
        DwgObjectKind::Text => {
            vec![decode_text(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::MText => {
            vec![decode_mtext(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                mtext_line_spacing,
            )?]
        }
        DwgObjectKind::Attrib => {
            match decode_attrib_entity(ctx, frame, &hdr, in_paper_space, block_key)? {
                Some(e) => vec![e],
                None => Vec::new(),
            }
        }
        DwgObjectKind::Insert => {
            vec![decode_insert(
                ctx,
                entity_index,
                frame,
                &hdr,
                false,
                in_paper_space,
                block_key,
                seen,
            )?]
        }
        DwgObjectKind::MInsert => {
            vec![decode_insert(
                ctx,
                entity_index,
                frame,
                &hdr,
                true,
                in_paper_space,
                block_key,
                seen,
            )?]
        }
        DwgObjectKind::Dimension(raw_type) => {
            match decode_dimension(ctx, frame, &hdr, *raw_type, in_paper_space, block_key)? {
                Some(e) => vec![e],
                None => Vec::new(),
            }
        }
        DwgObjectKind::AcadTable => {
            match decode_acad_table(
                ctx,
                entity_index,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                seen,
            )? {
                Some(e) => vec![e],
                None => Vec::new(),
            }
        }
        DwgObjectKind::Leader => decode_leader(ctx, frame, &hdr, in_paper_space, block_key)?,
        DwgObjectKind::Face3d => decode_face3d(ctx, frame, &hdr, in_paper_space, block_key)?,
        DwgObjectKind::Solid => {
            vec![decode_solid(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Hatch => {
            vec![decode_hatch(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                budget,
            )?]
        }
        DwgObjectKind::Wipeout => {
            vec![decode_wipeout(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Image => {
            vec![decode_image(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::Ole2Frame => {
            match decode_ole2frame(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
                embedded_rasters,
                image_defs,
                budget,
            )? {
                Some(e) => vec![e],
                None => Vec::new(),
            }
        }
        DwgObjectKind::Viewport => {
            vec![decode_viewport(
                ctx,
                frame,
                &hdr,
                is_layout_block,
                in_paper_space,
                block_key,
                vp_seq,
                budget,
            )?]
        }
        DwgObjectKind::Point => {
            vec![decode_point(ctx, frame, &hdr, in_paper_space, block_key)?]
        }
        DwgObjectKind::ProxyEntity => {
            vec![decode_proxy_entity(
                ctx,
                frame,
                &hdr,
                in_paper_space,
                block_key,
            )?]
        }
        DwgObjectKind::CustomEntity(dxf_name) => {
            let name = dxf_name.clone();
            vec![decode_custom_entity(
                ctx,
                frame,
                &hdr,
                &name,
                in_paper_space,
                block_key,
            )]
        }
        _ => Vec::new(),
    };

    Ok((entities, next_entity))
}

fn decode_line(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let z_is_zero = frame.dat.read_b()?;
    let sx = frame.dat.read_rd()?;
    let ex = frame.dat.read_dd(sx)?;
    let sy = frame.dat.read_rd()?;
    let ey = frame.dat.read_dd(sy)?;
    let (sz, ez) = if z_is_zero {
        (0.0, 0.0)
    } else {
        let z0 = frame.dat.read_rd()?;
        let z1 = frame.dat.read_dd(z0)?;
        (z0, z1)
    };
    let _thickness = frame.dat.read_bt()?;
    let extrusion = frame.dat.read_be()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Line {
            start: [sx, sy, sz],
            end: [ex, ey, ez],
        },
    })
}

fn decode_lwpolyline(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    polyline_vertex_widths: &mut BTreeMap<u64, Vec<[f64; 2]>>,
    budget: &mut DecodeBudget,
) -> Result<Option<CadEntity>, SandboxError> {
    let flag = frame.dat.read_bs()?;
    let const_width = if (flag & 4) != 0 {
        frame.dat.read_bd()?
    } else {
        0.0
    };
    let elevation = if (flag & 8) != 0 {
        frame.dat.read_bd()?
    } else {
        0.0
    };
    let _thickness = if (flag & 2) != 0 {
        frame.dat.read_bd()?
    } else {
        0.0
    };
    let extrusion = if (flag & 1) != 0 {
        frame.dat.read_3bd()?
    } else {
        [0.0, 0.0, 1.0]
    };

    let num_points = frame.dat.read_bl()? as usize;
    if num_points > MAX_LWPOLY_POINTS {
        return Err(SandboxError::MalformedInput(format!(
            "LWPOLYLINE num_points {num_points} exceeds limit {MAX_LWPOLY_POINTS}"
        )));
    }
    let num_bulges = if (flag & 16) != 0 {
        let n = frame.dat.read_bl()? as usize;
        if n > MAX_LWPOLY_POINTS {
            return Err(SandboxError::MalformedInput(format!(
                "LWPOLYLINE num_bulges {n} exceeds limit {MAX_LWPOLY_POINTS}"
            )));
        }
        n
    } else {
        0
    };
    let num_vertexids = if ctx.release.is_r2010_plus() && (flag & 1024) != 0 {
        let n = frame.dat.read_bl()? as usize;
        if n > MAX_LWPOLY_POINTS {
            return Err(SandboxError::MalformedInput(format!(
                "LWPOLYLINE num_vertexids {n} exceeds limit {MAX_LWPOLY_POINTS}"
            )));
        }
        n
    } else {
        0
    };
    let num_widths = if (flag & 32) != 0 {
        let n = frame.dat.read_bl()? as usize;
        if n > MAX_LWPOLY_POINTS {
            return Err(SandboxError::MalformedInput(format!(
                "LWPOLYLINE num_widths {n} exceeds limit {MAX_LWPOLY_POINTS}"
            )));
        }
        n
    } else {
        0
    };

    if num_points == 0 {
        return Ok(None);
    }
    budget.charge_vertices(num_points)?;

    let mut pts = Vec::with_capacity(num_points.min(4096));
    let mut prev_x = 0.0;
    let mut prev_y = 0.0;
    for i in 0..num_points {
        let [x, y] = if i == 0 {
            frame.dat.read_2rd()?
        } else {
            [frame.dat.read_dd(prev_x)?, frame.dat.read_dd(prev_y)?]
        };
        prev_x = x;
        prev_y = y;
        pts.push((x, y));
    }

    let mut bulges = Vec::with_capacity(num_bulges.min(4096));
    for _ in 0..num_bulges {
        bulges.push(frame.dat.read_bd()?);
    }
    for _ in 0..num_vertexids {
        let _ = frame.dat.read_bl()?;
    }

    let mut widths = Vec::with_capacity(num_widths.min(4096));
    for _ in 0..num_widths {
        let sw = frame.dat.read_bd()?.max(0.0);
        let ew = frame.dat.read_bd()?.max(0.0);
        widths.push([sw, ew]);
    }
    if !widths.is_empty() && frame.handle != 0 {
        let mut full = Vec::with_capacity(num_points);
        let mut has_nonzero_width = false;
        for i in 0..num_points {
            let w = widths.get(i).copied().unwrap_or([0.0, 0.0]);
            if w[0] > 0.0 || w[1] > 0.0 {
                has_nonzero_width = true;
            }
            full.push(w);
        }
        if has_nonzero_width {
            polyline_vertex_widths.insert(frame.handle, full);
        }
    }

    let vertices: Vec<CadPolylineVertex> = pts
        .into_iter()
        .enumerate()
        .map(|(i, (x, y))| CadPolylineVertex {
            x,
            y,
            bulge: bulges.get(i).copied().unwrap_or(0.0),
        })
        .collect();
    let (closed, plinegen) = CadDocument::decode_dwg_lwpolyline_flags(flag);
    Ok(Some(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::LwPolyline {
            closed,
            plinegen,
            elevation,
            const_width,
            vertices,
        },
    }))
}

struct DecodedVertex2d {
    x: f64,
    y: f64,
    bulge: f64,
    start_width: f64,
    end_width: f64,
}

fn decode_vertex_2d_handle(
    ctx: &EntityDecodeContext<'_>,
    handle: u64,
) -> Option<(DwgObjectKind, Option<DecodedVertex2d>, u64)> {
    let mut frame = open_entity_by_handle(ctx, handle)?;
    let kind = frame.kind.clone();
    let hdr = read_common_entity_header(&mut frame, ctx.release, false).ok()?;
    if kind != DwgObjectKind::Vertex2d {
        return Some((kind, None, hdr.next_entity));
    }
    let _flag = frame.dat.read_rc().ok()?;
    let pt = frame.dat.read_3bd().ok()?;
    let mut start_width = frame.dat.read_bd().ok()?;
    let end_width = if start_width < 0.0 {
        start_width = -start_width;
        start_width
    } else {
        frame.dat.read_bd().ok()?
    };
    let bulge = frame.dat.read_bd().ok()?;
    if ctx.release.is_r2010_plus() {
        let _id = frame.dat.read_bl().ok()?;
    }
    let _tangent = frame.dat.read_bd().ok()?;
    Some((
        kind,
        Some(DecodedVertex2d {
            x: pt[0],
            y: pt[1],
            bulge,
            start_width,
            end_width,
        }),
        hdr.next_entity,
    ))
}

#[allow(clippy::too_many_arguments)]
fn decode_polyline_2d(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    polyline_vertex_widths: &mut BTreeMap<u64, Vec<[f64; 2]>>,
    budget: &mut DecodeBudget,
) -> Result<CadEntity, SandboxError> {
    let flag = frame.dat.read_bs()?;
    let _curve_type = frame.dat.read_bs()?;
    let _default_sw = frame.dat.read_bd()?;
    let _default_ew = frame.dat.read_bd()?;
    let _thickness = frame.dat.read_bt()?;
    let elevation = frame.dat.read_bd()?;
    let extrusion = frame.dat.read_be()?;

    let mut vertices = Vec::new();
    let mut widths = Vec::new();
    let mut has_widths = false;

    if ctx.release.is_r2004_plus() {
        let num_owned = (frame.dat.read_bl()? as usize).min(MAX_POLY2D_VERTS);
        for v_idx in 0..num_owned {
            if (v_idx & 0xFF) == 0 {
                budget.check_deadline("DWG POLYLINE_2D vertex decode")?;
            }
            if frame.hdl_dat.remaining_bits() < 8 {
                break;
            }
            let vh = frame.hdl_dat.read_h()?.resolve(frame.handle);
            if let Some((_, Some(v), _)) = decode_vertex_2d_handle(ctx, vh) {
                let sw = v.start_width.max(0.0);
                let ew = v.end_width.max(0.0);
                if sw > 0.0 || ew > 0.0 {
                    has_widths = true;
                }
                vertices.push(CadPolylineVertex {
                    x: v.x,
                    y: v.y,
                    bulge: v.bulge,
                });
                widths.push([sw, ew]);
            }
        }
    } else {
        let first_v = if frame.hdl_dat.remaining_bits() >= 8 {
            frame.hdl_dat.read_h()?.resolve(frame.handle)
        } else {
            0
        };
        let last_v = if frame.hdl_dat.remaining_bits() >= 8 {
            frame.hdl_dat.read_h()?.resolve(frame.handle)
        } else {
            0
        };
        let last_pos = entity_index.handle_to_pos.get(&last_v).copied();
        let mut cur = first_v;
        for v_idx in 0..MAX_POLY2D_VERTS {
            if (v_idx & 0xFF) == 0 {
                budget.check_deadline("DWG POLYLINE_2D vertex decode")?;
            }
            if cur == 0 {
                break;
            }
            let Some((kind, maybe_v, next_h)) = decode_vertex_2d_handle(ctx, cur) else {
                break;
            };
            if let Some(v) = maybe_v {
                let sw = v.start_width.max(0.0);
                let ew = v.end_width.max(0.0);
                if sw > 0.0 || ew > 0.0 {
                    has_widths = true;
                }
                vertices.push(CadPolylineVertex {
                    x: v.x,
                    y: v.y,
                    bulge: v.bulge,
                });
                widths.push([sw, ew]);
            }
            if kind == DwgObjectKind::SeqEnd || (last_v != 0 && cur == last_v) {
                break;
            }
            if next_h != 0 {
                cur = next_h;
            } else if let Some(&pos) = entity_index.handle_to_pos.get(&cur) {
                if last_pos.is_none_or(|lp| pos < lp) {
                    if let Some(&(next_seq_h, _)) = ctx.handles.ordered.get(pos + 1) {
                        cur = next_seq_h;
                        continue;
                    }
                }
                break;
            } else {
                break;
            }
        }
    }

    if has_widths && frame.handle != 0 {
        polyline_vertex_widths.insert(frame.handle, widths);
    }
    budget.charge_vertices(vertices.len())?;

    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::LwPolyline {
            closed: (flag & 0x01) != 0,
            plinegen: (flag & 0x80) != 0,
            elevation,
            const_width: 0.0,
            vertices,
        },
    })
}

fn decode_circle(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let center = frame.dat.read_3bd()?;
    let radius = frame.dat.read_bd()?.abs();
    let _thickness = frame.dat.read_bt()?;
    let extrusion = frame.dat.read_be()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Circle { center, radius },
    })
}

fn decode_arc(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let center = frame.dat.read_3bd()?;
    let radius = frame.dat.read_bd()?.abs();
    let _thickness = frame.dat.read_bt()?;
    let extrusion = frame.dat.read_be()?;
    let start_angle_rad = frame.dat.read_bd()?;
    let end_angle_rad = frame.dat.read_bd()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Arc {
            center,
            radius,
            start_angle_rad,
            end_angle_rad,
        },
    })
}

fn decode_ellipse(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let center = frame.dat.read_3bd()?;
    let major_axis = frame.dat.read_3bd()?;
    let extrusion = frame.dat.read_3bd()?;
    let axis_ratio = frame.dat.read_bd()?;
    let start_param = frame.dat.read_bd()?;
    let end_param = frame.dat.read_bd()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Ellipse {
            center,
            major_axis,
            axis_ratio,
            start_param,
            end_param,
        },
    })
}

fn decode_spline(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    budget: &mut DecodeBudget,
) -> Result<CadEntity, SandboxError> {
    let mut scenario = frame.dat.read_bl()?;
    if ctx.release.is_r2013_plus() {
        let splineflags = frame.dat.read_bl()?;
        let knotparam = frame.dat.read_bl()?;
        if (splineflags & 1) != 0 {
            scenario = 2;
        }
        if knotparam == 15 {
            scenario = 1;
        }
    }
    let degree = frame.dat.read_bl()? as u16;
    let mut closed = false;
    let mut knots = Vec::new();
    let mut control_points = Vec::new();
    let mut fit_points = Vec::new();

    if (scenario & 1) != 0 {
        let _rational = frame.dat.read_b()?;
        closed = frame.dat.read_b()?;
        let _periodic = frame.dat.read_b()?;
        let _knot_tol = frame.dat.read_bd()?;
        let _ctrl_tol = frame.dat.read_bd()?;
        let num_knots = frame.dat.read_bl()? as usize;
        let num_ctrl = frame.dat.read_bl()? as usize;
        if num_knots > MAX_SPLINE_ITEMS || num_ctrl > MAX_SPLINE_ITEMS {
            return Err(SandboxError::MalformedInput(format!(
                "SPLINE counts (knots={num_knots}, ctrl={num_ctrl}) exceed limit {MAX_SPLINE_ITEMS}"
            )));
        }
        budget.charge_bytes(num_knots.saturating_mul(std::mem::size_of::<f64>()))?;
        budget.charge_vertices(num_ctrl)?;
        let weighted = frame.dat.read_b()?;
        knots.reserve(num_knots.min(4096));
        for _ in 0..num_knots {
            knots.push(frame.dat.read_bd()?);
        }
        control_points.reserve(num_ctrl.min(4096));
        for _ in 0..num_ctrl {
            let p = frame.dat.read_3bd()?;
            let w = if weighted { frame.dat.read_bd()? } else { 1.0 };
            control_points.push([p[0], p[1], p[2], w]);
        }
    } else {
        let _fit_tol = frame.dat.read_bd()?;
        let _beg_tan = frame.dat.read_3bd()?;
        let _end_tan = frame.dat.read_3bd()?;
        let num_fit = frame.dat.read_bl()? as usize;
        if num_fit > MAX_SPLINE_ITEMS {
            return Err(SandboxError::MalformedInput(format!(
                "SPLINE fit point count {num_fit} exceeds limit {MAX_SPLINE_ITEMS}"
            )));
        }
        budget.charge_vertices(num_fit)?;
        fit_points.reserve(num_fit.min(4096));
        for _ in 0..num_fit {
            fit_points.push(frame.dat.read_3bd()?);
        }
    }

    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Spline {
            degree,
            closed,
            knots,
            control_points,
            fit_points,
        },
    })
}

struct AcDbTextBody {
    ins_pt: [f64; 3],
    align_pt: [f64; 2],
    extrusion: [f64; 3],
    oblique_rad: f64,
    rotation_rad: f64,
    height: f64,
    width_factor: f64,
    text_value: String,
    horiz_align: u16,
    vert_align: u16,
}

fn read_acdb_text_body(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<AcDbTextBody, SandboxError> {
    let dataflags = frame.dat.read_rc()?;
    let elevation = if (dataflags & 0x01) == 0 {
        frame.dat.read_rd()?
    } else {
        0.0
    };
    let [ix, iy] = frame.dat.read_2rd()?;
    let (ax, ay) = if (dataflags & 0x02) == 0 {
        (frame.dat.read_dd(ix)?, frame.dat.read_dd(iy)?)
    } else {
        (0.0, 0.0)
    };
    let extrusion = frame.dat.read_be()?;
    let _thickness = frame.dat.read_bt()?;
    let oblique_rad = if (dataflags & 0x04) == 0 {
        frame.dat.read_rd()?
    } else {
        0.0
    };
    let rotation_rad = if (dataflags & 0x08) == 0 {
        frame.dat.read_rd()?
    } else {
        0.0
    };
    let height = frame.dat.read_rd()?;
    let width_factor = if (dataflags & 0x10) == 0 {
        frame.dat.read_rd()?
    } else {
        1.0
    };
    let text_value = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _generation = if (dataflags & 0x20) == 0 {
        frame.dat.read_bs()?
    } else {
        0
    };
    let horiz_align = if (dataflags & 0x40) == 0 {
        frame.dat.read_bs()?
    } else {
        0
    };
    let vert_align = if (dataflags & 0x80) == 0 {
        frame.dat.read_bs()?
    } else {
        0
    };
    Ok(AcDbTextBody {
        ins_pt: [ix, iy, elevation],
        align_pt: [ax, ay],
        extrusion,
        oblique_rad,
        rotation_rad,
        height,
        width_factor,
        text_value,
        horiz_align,
        vert_align,
    })
}

fn decode_text(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let body = read_acdb_text_body(frame, ctx.release, ctx.legacy_enc)?;
    let style_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            body.extrusion,
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Text {
            ins_pt: body.ins_pt,
            align_pt: body.align_pt,
            height: crate::ir::resolve_effective_local_text_height(
                body.height,
                ctx.store.resolve_style_fixed_height(style_handle),
                crate::ir::DEFAULT_FALLBACK_TEXT_HEIGHT,
            ),
            rotation_rad: body.rotation_rad,
            width_factor: if body.width_factor > 0.0 {
                body.width_factor
            } else {
                1.0
            },
            oblique_rad: body.oblique_rad,
            horiz_align: body.horiz_align,
            vert_align: body.vert_align,
            style: ctx.store.resolve_style_name(style_handle),
            raw_text: body.text_value,
        },
    })
}

fn decode_mtext(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    mtext_line_spacing: &mut BTreeMap<u64, crate::ir::CadMTextLineSpacing>,
) -> Result<CadEntity, SandboxError> {
    let ins_pt = frame.dat.read_3bd()?;
    let extrusion = frame.dat.read_3bd()?;
    let x_axis_dir = frame.dat.read_3bd()?;
    let rect_width = frame.dat.read_bd()?;
    if ctx.release.is_r2007_plus() {
        let _rect_height = frame.dat.read_bd()?;
    }
    let text_height = frame.dat.read_bd()?;
    let attachment = frame.dat.read_bs()?;
    let _flow_dir = frame.dat.read_bs()?;
    let _extents_height = frame.dat.read_bd()?;
    let _extents_width = frame.dat.read_bd()?;
    let raw_text = frame
        .dat
        .read_text(ctx.release, frame.str_dat.as_mut(), ctx.legacy_enc)?;
    if frame.dat.remaining_bits() >= 4 {
        if let (Ok(raw_ls_style), Ok(raw_ls_factor)) = (frame.dat.read_bs(), frame.dat.read_bd()) {
            let ls_style = if raw_ls_style == 2 { 2 } else { 1 };
            let ls_factor = if raw_ls_factor.is_finite() && raw_ls_factor > 0.0 {
                raw_ls_factor.clamp(0.25, 4.0)
            } else {
                1.0
            };
            if frame.handle != 0 && (ls_style != 1 || (ls_factor - 1.0).abs() > 1.0e-6) {
                mtext_line_spacing.insert(
                    frame.handle,
                    crate::ir::CadMTextLineSpacing {
                        style: ls_style,
                        factor: ls_factor,
                    },
                );
            }
        }
    }
    let style_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::MText {
            ins_pt,
            x_axis_dir,
            height: crate::ir::resolve_effective_local_text_height(
                text_height,
                ctx.store.resolve_style_fixed_height(style_handle),
                crate::ir::DEFAULT_FALLBACK_TEXT_HEIGHT,
            ),
            rect_width: rect_width.max(0.0),
            attachment,
            style: ctx.store.resolve_style_name(style_handle),
            raw_text,
        },
    })
}

struct EmbeddedMText {
    ins_pt: [f64; 3],
    extrusion: [f64; 3],
    x_axis_dir: [f64; 3],
    rect_width: f64,
    text_height: f64,
    attachment: u16,
    text: String,
    style_handle: u64,
}

fn read_embedded_mtext(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
    legacy_enc: &'static Encoding,
) -> Result<EmbeddedMText, SandboxError> {
    // Embedded common entity part (R2018+ AcDbMTextObjectEmbedded): compact raw color `BS`
    // (no extended ENC/color-book handle) and `material_flags -> shadow_flags -> plotstyle_flags`.
    let entmode = frame.dat.read_bb()?;
    let num_reactors = (frame.dat.read_bl()? as usize).min(MAX_REACTORS);
    let is_xdic_missing = frame.dat.read_b()?;
    let _has_ds_data = frame.dat.read_b()?;
    let _color_bs = frame.dat.read_bs()?;
    let _ltype_scale = frame.dat.read_bd()?;
    let ltype_flags = frame.dat.read_bb()?;
    let material_flags = frame.dat.read_bb()?;
    let shadow_flags = frame.dat.read_rc()?;
    let plotstyle_flags = frame.dat.read_bb()?;
    let has_full_vs = frame.dat.read_b()?;
    let has_face_vs = frame.dat.read_b()?;
    let has_edge_vs = frame.dat.read_b()?;
    let _invisible = frame.dat.read_bs()?;
    let _linewt = frame.dat.read_rc()?;

    // Embedded common entity handles in `hdl_dat`.
    if entmode == 0 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    for _ in 0..num_reactors {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        let _ = frame.hdl_dat.read_h()?;
    }
    if release.is_r2004_plus() && !is_xdic_missing && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if frame.hdl_dat.remaining_bits() >= 8 {
        let _layer = frame.hdl_dat.read_h()?;
    }
    if ltype_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if material_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if shadow_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if plotstyle_flags == 3 && frame.hdl_dat.remaining_bits() >= 8 {
        let _ = frame.hdl_dat.read_h()?;
    }
    if release.is_r2010_plus() {
        if has_full_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
        if has_face_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
        if has_edge_vs && frame.hdl_dat.remaining_bits() >= 8 {
            let _ = frame.hdl_dat.read_h()?;
        }
    }

    // Embedded MTEXT body.
    let ins_pt = frame.dat.read_3bd()?;
    let extrusion = frame.dat.read_3bd()?;
    let x_axis_dir = frame.dat.read_3bd()?;
    let rect_width = frame.dat.read_bd()?;
    let _rect_height = frame.dat.read_bd()?;
    let text_height = frame.dat.read_bd()?;
    let attachment = frame.dat.read_bs()?;
    let _flow_dir = frame.dat.read_bs()?;
    let _extents_height = frame.dat.read_bd()?;
    let _extents_width = frame.dat.read_bd()?;
    let text = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let style_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let _linespace_style = frame.dat.read_bs()?;
    let _linespace_factor = frame.dat.read_bd()?;
    let _unknown_b0 = frame.dat.read_b()?;
    let bg_fill_flag = frame.dat.read_bl()?;
    let bg_mask = if release.is_r2018_plus() { 17 } else { 1 };
    if (bg_fill_flag & bg_mask) != 0 {
        let _bg_scale = frame.dat.read_bd()?;
        let _bg_color = frame
            .dat
            .read_cmc(release, frame.str_dat.as_mut(), legacy_enc)?;
        let _bg_trans = frame.dat.read_bl()?;
    }
    let is_not_annotative = frame.dat.read_b()?;
    if is_not_annotative {
        let _cls_ver = frame.dat.read_bs()?;
        let _def_flag = frame.dat.read_b()?;
        if frame.hdl_dat.remaining_bits() >= 8 {
            let _appid = frame.hdl_dat.read_h()?;
        }
        let _ignore_att = frame.dat.read_bl()?;
        let _xdir2 = frame.dat.read_3bd()?;
        let _ins2 = frame.dat.read_3bd()?;
        let _rw2 = frame.dat.read_bd()?;
        let _rh2 = frame.dat.read_bd()?;
        let _ew2 = frame.dat.read_bd()?;
        let _eh2 = frame.dat.read_bd()?;
        let col_type = frame.dat.read_bs()?;
        if col_type == 1 || col_type == 2 {
            let count = (frame.dat.read_bl()? as usize).min(4096);
            let _col_w = frame.dat.read_bd()?;
            let _gutter = frame.dat.read_bd()?;
            let auto_h = frame.dat.read_b()?;
            let _flow_rev = frame.dat.read_b()?;
            if !auto_h && col_type == 2 {
                for _ in 0..count {
                    let _ = frame.dat.read_bd()?;
                }
            }
        }
    }

    Ok(EmbeddedMText {
        ins_pt,
        extrusion,
        x_axis_dir,
        rect_width,
        text_height,
        attachment,
        text,
        style_handle,
    })
}

fn decode_attrib_entity(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<Option<CadEntity>, SandboxError> {
    let body = read_acdb_text_body(frame, ctx.release, ctx.legacy_enc)?;
    if ctx.release.is_r2010_plus() {
        let _is_locked_in_block = frame.dat.read_rc()?;
    }
    let style_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let mut embedded: Option<EmbeddedMText> = None;
    let mut mtext_type = 1u8;
    if ctx.release.is_r2018_plus() {
        mtext_type = frame.dat.read_rc()?;
        if mtext_type > 1 {
            embedded = Some(read_embedded_mtext(frame, ctx.release, ctx.legacy_enc)?);
            let annotative_data_size = usize::from(frame.dat.read_bs()?);
            if annotative_data_size > 0 {
                let need_bits = annotative_data_size.saturating_mul(8);
                if need_bits > frame.dat.remaining_bits() {
                    return Err(SandboxError::MalformedInput(format!(
                        "R2018 ATTRIB annotative_data_size {annotative_data_size} exceeds bitstream"
                    )));
                }
                frame.dat.skip_bits(need_bits)?;
                if annotative_data_size > 1 {
                    if frame.hdl_dat.remaining_bits() >= 8 {
                        let _annotative_app = frame.hdl_dat.read_h()?;
                    }
                    let _annotative_short = frame.dat.read_bs()?;
                }
            }
        }
    }
    let _tag = frame
        .dat
        .read_text(ctx.release, frame.str_dat.as_mut(), ctx.legacy_enc)?;
    let _field_length = frame.dat.read_bs()?;
    let flags = frame.dat.read_rc()?;
    if ctx.release.is_r2007_plus() {
        let _lock_pos = frame.dat.read_b()?;
    }

    let attmode = ctx.header.header.attmode;
    if attmode == 0 {
        return Ok(None);
    }
    if attmode != 2 && (flags & 1) != 0 {
        return Ok(None);
    }

    if mtext_type > 1 {
        if let Some(em) = embedded {
            if !em.text.is_empty() {
                let extrusion = if em.extrusion == [0.0, 0.0, 0.0] {
                    body.extrusion
                } else {
                    em.extrusion
                };
                let x_axis_dir = if em.x_axis_dir == [0.0, 0.0, 0.0] {
                    [body.rotation_rad.cos(), body.rotation_rad.sin(), 0.0]
                } else {
                    em.x_axis_dir
                };
                let st_h = if em.style_handle != 0 {
                    em.style_handle
                } else {
                    style_handle
                };
                let raw_th = if em.text_height.is_finite() && em.text_height > 0.0 {
                    em.text_height
                } else if body.height.is_finite() && body.height > 0.0 {
                    body.height
                } else {
                    0.0
                };
                let th = crate::ir::resolve_effective_local_text_height(
                    raw_th,
                    ctx.store.resolve_style_fixed_height(st_h),
                    crate::ir::DEFAULT_FALLBACK_TEXT_HEIGHT,
                );
                return Ok(Some(CadEntity {
                    common: make_entity_common(
                        ctx,
                        frame.handle,
                        hdr,
                        extrusion,
                        in_paper_space,
                        block_key,
                    ),
                    kind: CadEntityKind::MText {
                        ins_pt: em.ins_pt,
                        x_axis_dir,
                        height: th,
                        rect_width: em.rect_width.max(0.0),
                        attachment: if em.attachment != 0 { em.attachment } else { 1 },
                        style: ctx.store.resolve_style_name(st_h),
                        raw_text: em.text,
                    },
                }));
            }
        }
    }

    if body.text_value.is_empty() {
        return Ok(None);
    }
    Ok(Some(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            body.extrusion,
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Text {
            ins_pt: body.ins_pt,
            align_pt: body.align_pt,
            height: crate::ir::resolve_effective_local_text_height(
                body.height,
                ctx.store.resolve_style_fixed_height(style_handle),
                crate::ir::DEFAULT_FALLBACK_TEXT_HEIGHT,
            ),
            rotation_rad: body.rotation_rad,
            width_factor: if body.width_factor > 0.0 {
                body.width_factor
            } else {
                1.0
            },
            oblique_rad: body.oblique_rad,
            horiz_align: body.horiz_align,
            vert_align: body.vert_align,
            style: ctx.store.resolve_style_name(style_handle),
            raw_text: body.text_value,
        },
    }))
}

fn read_insert_scale(dat: &mut DwgBitReader<'_>) -> Result<[f64; 3], SandboxError> {
    let scale_flag = dat.read_bb()?;
    match scale_flag {
        3 => Ok([1.0, 1.0, 1.0]),
        1 => {
            let sy = dat.read_dd(1.0)?;
            let sz = dat.read_dd(1.0)?;
            Ok([1.0, sy, sz])
        }
        2 => {
            let sx = dat.read_rd()?;
            Ok([sx, sx, sx])
        }
        _ => {
            let sx = dat.read_rd()?;
            let sy = dat.read_dd(sx)?;
            let sz = dat.read_dd(sx)?;
            Ok([sx, sy, sz])
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_owned_attribs(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    has_attribs: bool,
    num_owned: usize,
    in_paper_space: bool,
    block_key: &str,
    seen: &mut HashSet<u64>,
) -> Result<Vec<CadEntity>, SandboxError> {
    if !has_attribs {
        return Ok(Vec::new());
    }
    let mut attribs = Vec::new();
    if ctx.release.is_r2004_plus() {
        for _ in 0..num_owned.min(MAX_ATTRIBS_PER_INSERT) {
            if frame.hdl_dat.remaining_bits() < 8 {
                break;
            }
            let ah = frame.hdl_dat.read_h()?.resolve(frame.handle);
            if ah == 0 || !seen.insert(ah) {
                continue;
            }
            if let Some(mut aframe) = open_entity_by_handle(ctx, ah) {
                if aframe.kind == DwgObjectKind::Attrib {
                    if let Ok(ahdr) = read_common_entity_header(&mut aframe, ctx.release, false) {
                        if let Ok(Some(ent)) =
                            decode_attrib_entity(ctx, &mut aframe, &ahdr, in_paper_space, block_key)
                        {
                            attribs.push(ent);
                        }
                    }
                }
            }
        }
    } else {
        let first_a = if frame.hdl_dat.remaining_bits() >= 8 {
            frame.hdl_dat.read_h()?.resolve(frame.handle)
        } else {
            0
        };
        let last_a = if frame.hdl_dat.remaining_bits() >= 8 {
            frame.hdl_dat.read_h()?.resolve(frame.handle)
        } else {
            0
        };
        let last_pos = entity_index.handle_to_pos.get(&last_a).copied();
        let mut cur = first_a;
        for _ in 0..MAX_ATTRIBS_PER_INSERT {
            if cur == 0 {
                break;
            }
            let Some(mut aframe) = open_entity_by_handle(ctx, cur) else {
                break;
            };
            let kind = aframe.kind.clone();
            let Ok(ahdr) = read_common_entity_header(&mut aframe, ctx.release, false) else {
                break;
            };
            let next_h = ahdr.next_entity;
            if kind == DwgObjectKind::Attrib && seen.insert(cur) {
                if let Ok(Some(ent)) =
                    decode_attrib_entity(ctx, &mut aframe, &ahdr, in_paper_space, block_key)
                {
                    attribs.push(ent);
                }
            }
            if kind == DwgObjectKind::SeqEnd || (last_a != 0 && cur == last_a) {
                break;
            }
            if next_h != 0 {
                cur = next_h;
            } else if let Some(&pos) = entity_index.handle_to_pos.get(&cur) {
                if last_pos.is_none_or(|lp| pos < lp) {
                    if let Some(&(next_seq_h, _)) = ctx.handles.ordered.get(pos + 1) {
                        cur = next_seq_h;
                        continue;
                    }
                }
                break;
            } else {
                break;
            }
        }
    }
    Ok(attribs)
}

#[allow(clippy::too_many_arguments)]
fn decode_insert(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    is_minsert: bool,
    in_paper_space: bool,
    block_key: &str,
    seen: &mut HashSet<u64>,
) -> Result<CadEntity, SandboxError> {
    let ins_pt = frame.dat.read_3bd()?;
    let scale = read_insert_scale(&mut frame.dat)?;
    let rotation_rad = frame.dat.read_bd()?;
    let extrusion = frame.dat.read_3bd()?;
    let has_attribs = frame.dat.read_b()?;
    let num_owned = if ctx.release.is_r2004_plus() && has_attribs {
        frame.dat.read_bl()? as usize
    } else {
        0
    };
    let (num_cols, num_rows, col_spacing, row_spacing) = if is_minsert {
        (
            frame.dat.read_bs()?.max(1),
            frame.dat.read_bs()?.max(1),
            frame.dat.read_bd()?,
            frame.dat.read_bd()?,
        )
    } else {
        (1, 1, 0.0, 0.0)
    };

    let block_header_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let block_name = ctx
        .store
        .canonical_block_key(block_header_handle)
        .unwrap_or_default();
    let attribs = decode_owned_attribs(
        ctx,
        entity_index,
        frame,
        has_attribs,
        num_owned,
        in_paper_space,
        block_key,
        seen,
    )?;

    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Insert {
            block_name,
            ins_pt,
            scale,
            rotation_rad,
            num_cols,
            num_rows,
            col_spacing,
            row_spacing,
            attribs,
        },
    })
}

struct DimensionTransform {
    extrusion: [f64; 3],
    ins_pt: [f64; 3],
    scale: [f64; 3],
    rotation_rad: f64,
}

impl Default for DimensionTransform {
    fn default() -> Self {
        Self {
            extrusion: [0.0, 0.0, 1.0],
            ins_pt: [0.0, 0.0, 0.0],
            scale: [1.0, 1.0, 1.0],
            rotation_rad: 0.0,
        }
    }
}

fn parse_dimension_common(
    release: DwgRelease,
    frame: &mut RawObjectFrame<'_>,
    legacy_enc: &'static Encoding,
) -> Result<DimensionTransform, SandboxError> {
    if release.is_r2010_plus() {
        let _class_version = frame.dat.read_rc()?;
    }
    let raw_extrusion = frame.dat.read_3bd()?;
    let extrusion = if raw_extrusion.iter().all(|v| v.is_finite())
        && (raw_extrusion[0].abs() > 1e-12
            || raw_extrusion[1].abs() > 1e-12
            || raw_extrusion[2].abs() > 1e-12)
    {
        raw_extrusion
    } else {
        [0.0, 0.0, 1.0]
    };
    let _text_midpt = frame.dat.read_2rd()?;
    let raw_elevation = frame.dat.read_bd()?;
    let elevation = if raw_elevation.is_finite() {
        raw_elevation
    } else {
        0.0
    };
    let _flags_1 = frame.dat.read_rc()?;
    let _user_text = frame
        .dat
        .read_text(release, frame.str_dat.as_mut(), legacy_enc)?;
    let _text_rot = frame.dat.read_bd()?;
    let _horiz_dir = frame.dat.read_bd()?;
    let raw_scale = frame.dat.read_3bd()?;
    let scale = [
        if raw_scale[0].is_finite() && raw_scale[0] != 0.0 {
            raw_scale[0]
        } else {
            1.0
        },
        if raw_scale[1].is_finite() && raw_scale[1] != 0.0 {
            raw_scale[1]
        } else {
            1.0
        },
        if raw_scale[2].is_finite() && raw_scale[2] != 0.0 {
            raw_scale[2]
        } else {
            1.0
        },
    ];
    let raw_rot = frame.dat.read_bd()?;
    let rotation_rad = if raw_rot.is_finite() { raw_rot } else { 0.0 };
    let _attachment = frame.dat.read_bs()?;
    let _lspace_style = frame.dat.read_bs()?;
    let _lspace_factor = frame.dat.read_bd()?;
    let _act_measurement = frame.dat.read_bd()?;
    if release.is_r2007_plus() {
        let _unknown = frame.dat.read_b()?;
        let _flip_arrow1 = frame.dat.read_b()?;
        let _flip_arrow2 = frame.dat.read_b()?;
    }
    let clone_ins_pt = frame.dat.read_2rd()?;
    let ins_pt = [
        if clone_ins_pt[0].is_finite() {
            clone_ins_pt[0]
        } else {
            0.0
        },
        if clone_ins_pt[1].is_finite() {
            clone_ins_pt[1]
        } else {
            0.0
        },
        elevation,
    ];
    Ok(DimensionTransform {
        extrusion,
        ins_pt,
        scale,
        rotation_rad,
    })
}

fn decode_dimension(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    _raw_type: u16,
    in_paper_space: bool,
    block_key: &str,
) -> Result<Option<CadEntity>, SandboxError> {
    // All DIMENSION subtypes place `dimstyle` then `block` right after common entity handles in `hdl_dat`.
    if frame.hdl_dat.remaining_bits() < 16 {
        return Ok(None);
    }
    let _dimstyle = frame.hdl_dat.read_h()?;
    let block_handle = frame.hdl_dat.read_h()?.resolve(frame.handle);
    if block_handle == 0 {
        return Ok(None);
    }
    let Some(block_name) = ctx.store.canonical_block_key(block_handle) else {
        return Ok(None);
    };
    let dim_xform = parse_dimension_common(ctx.release, frame, ctx.legacy_enc).unwrap_or_default();
    Ok(Some(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            dim_xform.extrusion,
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Insert {
            block_name,
            ins_pt: dim_xform.ins_pt,
            scale: dim_xform.scale,
            rotation_rad: dim_xform.rotation_rad,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs: Vec::new(),
        },
    }))
}

fn read_acad_table_scale(dat: &mut DwgBitReader<'_>) -> Result<[f64; 3], SandboxError> {
    let scale_flag = dat.read_bb()?;
    match scale_flag {
        3 => Ok([1.0, 1.0, 1.0]),
        0 | 1 => {
            let sy = dat.read_dd(1.0)?;
            let sz = dat.read_dd(1.0)?;
            Ok([1.0, sy, sz])
        }
        2 => {
            let sx = dat.read_rd()?;
            Ok([sx, sx, sx])
        }
        _ => unreachable!("read_bb only returns 0..=3"),
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_acad_table(
    ctx: &EntityDecodeContext<'_>,
    entity_index: &EntityIndex,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    seen: &mut HashSet<u64>,
) -> Result<Option<CadEntity>, SandboxError> {
    let ins_pt = frame.dat.read_3bd()?;
    let raw_scale = read_acad_table_scale(&mut frame.dat)?;
    let scale = [
        if raw_scale[0] != 0.0 {
            raw_scale[0]
        } else {
            1.0
        },
        if raw_scale[1] != 0.0 {
            raw_scale[1]
        } else {
            1.0
        },
        if raw_scale[2] != 0.0 {
            raw_scale[2]
        } else {
            1.0
        },
    ];
    let rotation_rad = frame.dat.read_bd()?;
    let extrusion = frame.dat.read_3bd()?;
    let has_attribs = frame.dat.read_b()?;
    let num_owned = if ctx.release.is_r2004_plus() && has_attribs {
        frame.dat.read_bl()? as usize
    } else {
        0
    };
    let block_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    if block_handle == 0 {
        return Ok(None);
    }
    let Some(block_name) = ctx.store.canonical_block_key(block_handle) else {
        return Ok(None);
    };
    let attribs = decode_owned_attribs(
        ctx,
        entity_index,
        frame,
        has_attribs,
        num_owned,
        in_paper_space,
        block_key,
        seen,
    )?;
    Ok(Some(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Insert {
            block_name,
            ins_pt,
            scale,
            rotation_rad,
            num_cols: 1,
            num_rows: 1,
            col_spacing: 0.0,
            row_spacing: 0.0,
            attribs,
        },
    }))
}

fn decode_leader(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<Vec<CadEntity>, SandboxError> {
    let _unknown_b1 = frame.dat.read_b()?;
    let _annot_type = frame.dat.read_bs()?;
    let _path_type = frame.dat.read_bs()?;
    let num_points = (frame.dat.read_bl()? as usize).min(4096);
    if num_points < 2 {
        return Ok(Vec::new());
    }
    let mut pts = Vec::with_capacity(num_points);
    for _ in 0..num_points {
        pts.push(frame.dat.read_3bd()?);
    }
    let mut out = Vec::with_capacity(num_points - 1);
    for pair in pts.windows(2) {
        out.push(CadEntity {
            common: make_entity_common(
                ctx,
                frame.handle,
                hdr,
                [0.0, 0.0, 1.0],
                in_paper_space,
                block_key,
            ),
            kind: CadEntityKind::Line {
                start: pair[0],
                end: pair[1],
            },
        });
    }
    Ok(out)
}

fn decode_face3d(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<Vec<CadEntity>, SandboxError> {
    let has_no_flags = frame.dat.read_b()?;
    let z_is_zero = frame.dat.read_b()?;
    let c1x = frame.dat.read_rd()?;
    let c1y = frame.dat.read_rd()?;
    let c1z = if z_is_zero { 0.0 } else { frame.dat.read_rd()? };
    let c1 = [c1x, c1y, c1z];
    let c2 = [
        frame.dat.read_dd(c1[0])?,
        frame.dat.read_dd(c1[1])?,
        frame.dat.read_dd(c1[2])?,
    ];
    let c3 = [
        frame.dat.read_dd(c2[0])?,
        frame.dat.read_dd(c2[1])?,
        frame.dat.read_dd(c2[2])?,
    ];
    let c4 = [
        frame.dat.read_dd(c3[0])?,
        frame.dat.read_dd(c3[1])?,
        frame.dat.read_dd(c3[2])?,
    ];
    let invis_flags = if !has_no_flags {
        frame.dat.read_bs()?
    } else {
        0
    };

    let pts = [c1, c2, c3, c4];
    let has4 = (c4[0] - c3[0]).abs() > 1e-9
        || (c4[1] - c3[1]).abs() > 1e-9
        || (c4[2] - c3[2]).abs() > 1e-9;
    let edge_count = if has4 { 4 } else { 3 };
    let mut out = Vec::with_capacity(edge_count);
    for ei in 0..edge_count {
        if (invis_flags & (1u16 << ei)) != 0 {
            continue;
        }
        let a = pts[ei];
        let b = pts[(ei + 1) % edge_count];
        if (b[0] - a[0]).abs() <= 1e-12
            && (b[1] - a[1]).abs() <= 1e-12
            && (b[2] - a[2]).abs() <= 1e-12
        {
            continue;
        }
        out.push(CadEntity {
            common: make_entity_common(
                ctx,
                frame.handle,
                hdr,
                [0.0, 0.0, 1.0],
                in_paper_space,
                block_key,
            ),
            kind: CadEntityKind::Line { start: a, end: b },
        });
    }
    Ok(out)
}

fn decode_solid(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let _thickness = frame.dat.read_bt()?;
    let elevation = frame.dat.read_bd()?;
    let c1 = frame.dat.read_2rd()?;
    let c2 = frame.dat.read_2rd()?;
    let c3 = frame.dat.read_2rd()?;
    let c4 = frame.dat.read_2rd()?;
    let extrusion = frame.dat.read_be()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Solid {
            elevation,
            corners: [c1, c2, c3, c4],
        },
    })
}

/// Computes chord subdivision count for circular/elliptical HATCH edges using both uniform angular
/// spacing (`TAU / 48.0`) and Euclidean circle chord-sagitta error (`delta = r * (1 - cos(step / 2))`),
/// clamped to `[16, 64]` so large-radius shallow arcs preserve sub-unit accuracy under zoom.
fn hatch_arc_subdivision_steps(sweep_rad: f64, radius: f64) -> usize {
    const MIN_STEPS: usize = 16;
    const MAX_STEPS: usize = 64;
    const MAX_CHORD_SAGITTA: f64 = 0.05;
    let sweep = sweep_rad.abs();
    if !sweep.is_finite() || sweep <= 1e-9 {
        return MIN_STEPS;
    }
    let angular_steps = (sweep / (TAU / 48.0)).ceil() as usize;
    let sagitta_steps = if radius.is_finite() && radius > MAX_CHORD_SAGITTA {
        let cos_half = (1.0 - MAX_CHORD_SAGITTA / radius).clamp(-1.0, 1.0);
        let max_step = 2.0 * cos_half.acos();
        if max_step.is_finite() && max_step > 1e-6 {
            (sweep / max_step).ceil() as usize
        } else {
            MAX_STEPS
        }
    } else {
        MIN_STEPS
    };
    angular_steps.max(sagitta_steps).clamp(MIN_STEPS, MAX_STEPS)
}

/// Evaluates a 2D rational B-spline curve at parameter `u` via the textbook Cox-de Boor
/// basis recurrence relation.
fn sample_rational_bspline_2d(
    degree: usize,
    knots: &[f64],
    ctrl: &[(f64, f64, f64)],
    is_rational: bool,
    u: f64,
) -> Option<[f64; 2]> {
    let n_ctrl = ctrl.len();
    if !(1..=7).contains(&degree) || n_ctrl <= degree || knots.len() <= n_ctrl + degree {
        return None;
    }
    // Locate active knot span `span` in `degree..n_ctrl` where `knots[span] <= u < knots[span + 1]`.
    let last_span = n_ctrl - 1;
    let span = if u >= knots[n_ctrl] {
        last_span
    } else {
        let mut lo = degree;
        let mut hi = last_span;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if u < knots[mid + 1] {
                hi = mid;
            } else {
                lo = mid + 1;
            }
        }
        lo
    };

    // Cox-de Boor recurrence for the `degree + 1` non-zero basis functions at `u`.
    let mut basis = [0.0f64; 8];
    let mut left = [0.0f64; 8];
    let mut right = [0.0f64; 8];
    basis[0] = 1.0;
    for j in 1..=degree {
        left[j] = u - knots[span + 1 - j];
        right[j] = knots[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            let denom = right[r + 1] + left[j - r];
            let temp = if denom.abs() > 1e-15 {
                basis[r] / denom
            } else {
                0.0
            };
            basis[r] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        basis[j] = saved;
    }

    let mut sum_x = 0.0;
    let mut sum_y = 0.0;
    let mut sum_w = 0.0;
    for (j, &nb) in basis.iter().enumerate().take(degree + 1) {
        let (cx, cy, raw_w) = ctrl[span - degree + j];
        let w = if is_rational && raw_w.is_finite() && raw_w > 1e-12 {
            raw_w
        } else {
            1.0
        };
        let bw = nb * w;
        sum_x += bw * cx;
        sum_y += bw * cy;
        sum_w += bw;
    }

    if !sum_w.is_finite() || sum_w.abs() <= 1e-15 {
        return None;
    }
    let x = sum_x / sum_w;
    let y = sum_y / sum_w;
    if x.is_finite() && y.is_finite() {
        Some([x, y])
    } else {
        None
    }
}

fn decode_hatch(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    budget: &mut DecodeBudget,
) -> Result<CadEntity, SandboxError> {
    if ctx.release.is_r2004_plus() {
        let is_gradient = frame.dat.read_bl()?;
        let _reserved = frame.dat.read_bl()?;
        let _grad_angle = frame.dat.read_bd()?;
        let _grad_shift = frame.dat.read_bd()?;
        let _single_color = frame.dat.read_bl()?;
        let _grad_tint = frame.dat.read_bd()?;
        let num_colors = frame.dat.read_bl()? as usize;
        if num_colors > 1000 && (is_gradient != 0 || num_colors > 10_000) {
            return Err(SandboxError::MalformedInput(format!(
                "invalid HATCH gradient num_colors {num_colors}"
            )));
        }
        for _ in 0..num_colors.min(1000) {
            let _shift_val = frame.dat.read_bd()?;
            let _color = frame
                .dat
                .read_cmc(ctx.release, frame.str_dat.as_mut(), ctx.legacy_enc)?;
        }
        let _grad_name =
            frame
                .dat
                .read_text(ctx.release, frame.str_dat.as_mut(), ctx.legacy_enc)?;
    }

    let elevation = frame.dat.read_bd()?;
    let mut extrusion = frame.dat.read_3bd()?;
    if extrusion[0] == 0.0 && extrusion[1] == 0.0 {
        extrusion[2] = if extrusion[2] <= 0.0 { -1.0 } else { 1.0 };
    }
    let pattern_name = frame
        .dat
        .read_text(ctx.release, frame.str_dat.as_mut(), ctx.legacy_enc)?;
    let is_solid = frame.dat.read_b()?;
    let _is_associative = frame.dat.read_b()?;
    let num_paths = frame.dat.read_bl()? as usize;
    if num_paths > MAX_HATCH_PATHS {
        return Err(SandboxError::MalformedInput(format!(
            "HATCH num_paths {num_paths} exceeds limit {MAX_HATCH_PATHS}"
        )));
    }

    let mut loops = Vec::with_capacity(num_paths.min(64));
    let mut has_derived = false;
    for path_idx in 0..num_paths {
        if (path_idx & 0x3F) == 0 {
            budget.check_deadline("DWG HATCH path decode")?;
        }
        let path_flag = frame.dat.read_bl()?;
        if (path_flag & 0x04) != 0 {
            has_derived = true;
        }
        let is_poly = (path_flag & 0x02) != 0;
        let extracted_loops: Vec<(bool, Vec<CadPolylineVertex>)> = if is_poly {
            let bulges_present = frame.dat.read_b()?;
            let closed = frame.dat.read_b()?;
            let nv = frame.dat.read_bl()? as usize;
            if nv > MAX_HATCH_VERTS {
                return Err(SandboxError::MalformedInput(format!(
                    "HATCH polyline path vertex count {nv} exceeds limit {MAX_HATCH_VERTS}"
                )));
            }
            budget.charge_vertices(nv)?;
            let mut verts = Vec::with_capacity(nv.min(1024));
            for _ in 0..nv {
                let [x, y] = frame.dat.read_2rd()?;
                let bulge = if bulges_present {
                    frame.dat.read_bd()?
                } else {
                    0.0
                };
                verts.push(CadPolylineVertex { x, y, bulge });
            }
            vec![(closed, verts)]
        } else {
            let num_segs = frame.dat.read_bl()? as usize;
            if num_segs > MAX_HATCH_EDGES {
                return Err(SandboxError::MalformedInput(format!(
                    "HATCH edge path segment count {num_segs} exceeds limit {MAX_HATCH_EDGES}"
                )));
            }
            let mut edges: Vec<Vec<CadPolylineVertex>> = Vec::with_capacity(num_segs.min(256));
            for seg_idx in 0..num_segs {
                if (seg_idx & 0xFF) == 0 {
                    budget.check_deadline("DWG HATCH edge decode")?;
                }
                let curve_type = frame.dat.read_rc()?;
                let mut edge_pts: Vec<CadPolylineVertex> = Vec::new();
                match curve_type {
                    1 => {
                        let p0 = frame.dat.read_2rd()?;
                        let p1 = frame.dat.read_2rd()?;
                        budget.charge_vertices(2)?;
                        edge_pts.push(CadPolylineVertex {
                            x: p0[0],
                            y: p0[1],
                            bulge: 0.0,
                        });
                        edge_pts.push(CadPolylineVertex {
                            x: p1[0],
                            y: p1[1],
                            bulge: 0.0,
                        });
                    }
                    2 => {
                        let c = frame.dat.read_2rd()?;
                        let r = frame.dat.read_bd()?;
                        let mut sa = frame.dat.read_bd()?;
                        let mut ea = frame.dat.read_bd()?;
                        let is_ccw = frame.dat.read_b()?;
                        if is_ccw {
                            if ea <= sa {
                                ea += TAU;
                            }
                        } else {
                            sa = TAU - sa;
                            ea = TAU - ea;
                            if ea >= sa {
                                ea -= TAU;
                            }
                        }
                        let steps = hatch_arc_subdivision_steps(ea - sa, r.abs());
                        budget.charge_vertices(steps + 1)?;
                        edge_pts.reserve(steps + 1);
                        for k in 0..=steps {
                            let a = sa + (ea - sa) * (k as f64 / steps as f64);
                            edge_pts.push(CadPolylineVertex {
                                x: c[0] + r * a.cos(),
                                y: c[1] + r * a.sin(),
                                bulge: 0.0,
                            });
                        }
                    }
                    3 => {
                        let c = frame.dat.read_2rd()?;
                        let ep = frame.dat.read_2rd()?;
                        let ratio_raw = frame.dat.read_bd()?;
                        let mut sa = frame.dat.read_bd()?;
                        let mut ea = frame.dat.read_bd()?;
                        let is_ccw = frame.dat.read_b()?;
                        let a_len = ep[0].hypot(ep[1]);
                        if a_len > 1e-9 {
                            let ratio = ratio_raw.abs().max(1e-6);
                            let b_len = a_len * ratio;
                            let rot = ep[1].atan2(ep[0]);
                            let (sr, cr) = rot.sin_cos();
                            if is_ccw {
                                if ea <= sa {
                                    ea += TAU;
                                }
                            } else {
                                sa = TAU - sa;
                                ea = TAU - ea;
                                if ea >= sa {
                                    ea -= TAU;
                                }
                            }
                            let sweep_polar = ea - sa;
                            let t_start = sa.sin().atan2(ratio * sa.cos());
                            let t_sweep = if sweep_polar.abs() >= TAU - 1e-12 {
                                if sweep_polar >= 0.0 {
                                    TAU
                                } else {
                                    -TAU
                                }
                            } else {
                                let t_end = ea.sin().atan2(ratio * ea.cos());
                                let mut dt = t_end - t_start;
                                if sweep_polar > 0.0 {
                                    if dt <= 0.0 {
                                        dt += TAU;
                                    }
                                    if dt > TAU {
                                        dt -= TAU;
                                    }
                                } else {
                                    if dt >= 0.0 {
                                        dt -= TAU;
                                    }
                                    if dt < -TAU {
                                        dt += TAU;
                                    }
                                }
                                dt
                            };
                            let steps = hatch_arc_subdivision_steps(t_sweep, a_len.max(b_len));
                            budget.charge_vertices(steps + 1)?;
                            edge_pts.reserve(steps + 1);
                            for k in 0..=steps {
                                let t = t_start + t_sweep * (k as f64 / steps as f64);
                                let lx = a_len * t.cos();
                                let ly = b_len * t.sin();
                                edge_pts.push(CadPolylineVertex {
                                    x: c[0] + lx * cr - ly * sr,
                                    y: c[1] + lx * sr + ly * cr,
                                    bulge: 0.0,
                                });
                            }
                        }
                    }
                    4 => {
                        let degree = (frame.dat.read_bl()? as usize).clamp(1, 7);
                        let is_rational = frame.dat.read_b()?;
                        let _is_periodic = frame.dat.read_b()?;
                        let num_knots = frame.dat.read_bl()? as usize;
                        let num_ctrl = frame.dat.read_bl()? as usize;
                        if num_knots > 10_000 || num_ctrl > 10_000 {
                            return Err(SandboxError::MalformedInput(format!(
                                "HATCH spline edge counts (knots={num_knots}, ctrl={num_ctrl}) exceed limit"
                            )));
                        }
                        let mut knots = Vec::with_capacity(num_knots.min(256));
                        for _ in 0..num_knots {
                            knots.push(frame.dat.read_bd()?);
                        }
                        let mut ctrl = Vec::with_capacity(num_ctrl.min(256));
                        for _ in 0..num_ctrl {
                            let pt = frame.dat.read_2rd()?;
                            let w = if is_rational {
                                frame.dat.read_bd()?
                            } else {
                                1.0
                            };
                            ctrl.push((pt[0], pt[1], w));
                        }
                        let mut fitpts = Vec::new();
                        if ctx.release.is_r2010_plus() {
                            let num_fit = frame.dat.read_bl()? as usize;
                            if num_fit > 4_096 {
                                return Err(SandboxError::MalformedInput(format!(
                                    "HATCH spline num_fit {num_fit} exceeds limit 4096"
                                )));
                            }
                            if num_fit > 0 {
                                for _ in 0..num_fit {
                                    fitpts.push(frame.dat.read_2rd()?);
                                }
                                let _start_tan = frame.dat.read_2rd()?;
                                let _end_tan = frame.dat.read_2rd()?;
                            }
                        }
                        let mut evaluated = false;
                        if ctrl.len() > degree && knots.len() > ctrl.len() + degree {
                            let u_min = knots[degree];
                            let u_max = knots[ctrl.len()];
                            if u_min.is_finite() && u_max.is_finite() && u_max > u_min {
                                let steps = (ctrl.len() * 4).clamp(16, 128);
                                budget.charge_vertices(steps + 1)?;
                                edge_pts.reserve(steps + 1);
                                for k in 0..=steps {
                                    let u = if k == steps {
                                        u_max
                                    } else {
                                        u_min + (u_max - u_min) * (k as f64 / steps as f64)
                                    };
                                    if let Some([ox, oy]) = sample_rational_bspline_2d(
                                        degree,
                                        &knots,
                                        &ctrl,
                                        is_rational,
                                        u,
                                    ) {
                                        edge_pts.push(CadPolylineVertex {
                                            x: ox,
                                            y: oy,
                                            bulge: 0.0,
                                        });
                                        evaluated = true;
                                    }
                                }
                            }
                        }
                        if !evaluated {
                            if !fitpts.is_empty() {
                                budget.charge_vertices(fitpts.len())?;
                                for [fx, fy] in fitpts {
                                    edge_pts.push(CadPolylineVertex {
                                        x: fx,
                                        y: fy,
                                        bulge: 0.0,
                                    });
                                }
                            } else if !ctrl.is_empty() {
                                budget.charge_vertices(ctrl.len())?;
                                for (cx, cy, _) in ctrl {
                                    edge_pts.push(CadPolylineVertex {
                                        x: cx,
                                        y: cy,
                                        bulge: 0.0,
                                    });
                                }
                            }
                        }
                    }
                    _ => break,
                }
                if !edge_pts.is_empty() {
                    edges.push(edge_pts);
                }
            }
            chain_hatch_loop_multi_cycles(edges, path_flag as i32)
                .into_iter()
                .map(|verts| (true, verts))
                .collect()
        };

        let num_boundary_handles = frame.dat.read_bl()? as usize;
        if num_boundary_handles > 10_000 {
            return Err(SandboxError::MalformedInput(format!(
                "HATCH num_boundary_handles {num_boundary_handles} exceeds limit 10000"
            )));
        }
        for _ in 0..num_boundary_handles {
            if frame.hdl_dat.remaining_bits() < 8 {
                break;
            }
            let _ = frame.hdl_dat.read_h()?;
        }
        for (closed, vertices) in extracted_loops {
            if !vertices.is_empty() {
                loops.push(CadHatchLoop { closed, vertices });
            }
        }
    }

    let hatch_style_raw = frame.dat.read_bs()?;
    let pattern_type_raw = frame.dat.read_bs()?;
    let mut pattern_angle_rad = 0.0;
    let mut scale_spacing = 1.0;
    let mut double_flag = false;
    let mut def_lines = Vec::new();
    if !is_solid {
        pattern_angle_rad = frame.dat.read_bd()?;
        scale_spacing = frame.dat.read_bd()?;
        double_flag = frame.dat.read_b()?;
        let num_deflines = frame.dat.read_bs()? as usize;
        if num_deflines > MAX_HATCH_DEFLINES_WIRE {
            return Err(SandboxError::MalformedInput(format!(
                "HATCH num_deflines {num_deflines} exceeds wire limit {MAX_HATCH_DEFLINES_WIRE}"
            )));
        }
        def_lines.reserve(num_deflines.min(MAX_HATCH_DEFLINES));
        for dl_idx in 0..num_deflines {
            if (dl_idx & 0xFF) == 0 {
                budget.check_deadline("DWG HATCH deflines decode")?;
            }
            let angle_rad = frame.dat.read_bd()?;
            let base_pt = [frame.dat.read_bd()?, frame.dat.read_bd()?];
            let offset = [frame.dat.read_bd()?, frame.dat.read_bd()?];
            let num_dashes = frame.dat.read_bs()? as usize;
            if num_dashes > MAX_HATCH_DASHES_WIRE {
                return Err(SandboxError::MalformedInput(format!(
                    "HATCH defline num_dashes {num_dashes} exceeds wire limit {MAX_HATCH_DASHES_WIRE}"
                )));
            }
            let retain_dashes = def_lines.len() < MAX_HATCH_DEFLINES;
            let mut dashes = if retain_dashes {
                Vec::with_capacity(num_dashes.min(MAX_HATCH_DASHES_RETAINED))
            } else {
                Vec::new()
            };
            for dash_idx in 0..num_dashes {
                if (dash_idx & 0xFF) == 0 && dash_idx > 0 {
                    budget.check_deadline("DWG HATCH defline dashes decode")?;
                }
                let d = frame.dat.read_bd()?;
                if retain_dashes && dashes.len() < MAX_HATCH_DASHES_RETAINED {
                    dashes.push(d);
                }
            }
            if def_lines.len() < MAX_HATCH_DEFLINES {
                def_lines.push(CadHatchDefLine {
                    angle_rad,
                    base_pt,
                    offset,
                    dashes,
                });
            }
        }
    }
    if has_derived && frame.dat.remaining_bits() >= 2 {
        let _pixel_size = frame.dat.read_bd().ok();
    }

    let pattern_type = (pattern_type_raw & 0xFF) as u8;
    finalize_user_defined_hatch_deflines(
        is_solid,
        pattern_type,
        double_flag,
        pattern_angle_rad,
        scale_spacing,
        &mut def_lines,
    );

    let mut common =
        make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key);
    if !is_solid && def_lines.is_empty() {
        common.hatch_pattern_transform = Some((scale_spacing, pattern_angle_rad));
    }

    Ok(CadEntity {
        common,
        kind: CadEntityKind::Hatch {
            is_solid,
            hatch_style: if hatch_style_raw <= 2 {
                hatch_style_raw as u8
            } else {
                0
            },
            elevation,
            pattern_name,
            loops,
            def_lines,
        },
    })
}

struct ImageCommonFields {
    pt0: [f64; 3],
    uvec: [f64; 3],
    vvec: [f64; 3],
    image_size: [f64; 2],
    imagedef_handle: u64,
    display_props: u16,
    clipping: bool,
    fade: u8,
    clip_mode: bool,
    clip_boundary_type: u16,
    clip_verts: Vec<[f64; 2]>,
}

fn read_image_common_fields(
    frame: &mut RawObjectFrame<'_>,
    release: DwgRelease,
) -> Result<ImageCommonFields, SandboxError> {
    let class_version = frame.dat.read_bl()?;
    if class_version > 10 {
        return Err(SandboxError::MalformedInput(format!(
            "invalid IMAGE/WIPEOUT class_version {class_version}"
        )));
    }
    let pt0 = frame.dat.read_3bd()?;
    let uvec = frame.dat.read_3bd()?;
    let vvec = frame.dat.read_3bd()?;
    let img_sz = frame.dat.read_2rd()?;
    let imagedef_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let display_props = frame.dat.read_bs()?;
    let clipping = frame.dat.read_b()?;
    let _brightness = frame.dat.read_rc()?;
    let _contrast = frame.dat.read_rc()?;
    let fade = frame.dat.read_rc()?;
    if frame.hdl_dat.remaining_bits() >= 8 {
        let _imagedefreactor = frame.hdl_dat.read_h()?;
    }
    let clip_mode = if release.is_r2010_plus() {
        frame.dat.read_b()?
    } else {
        false
    };
    let clip_boundary_type = frame.dat.read_bs()?;
    let num_clip_verts = if clip_boundary_type == 1 {
        2usize
    } else {
        (frame.dat.read_bl()? as usize).min(MAX_CLIP_VERTS)
    };
    let mut clip_verts = Vec::with_capacity(num_clip_verts.min(256));
    for _ in 0..num_clip_verts {
        clip_verts.push(frame.dat.read_2rd()?);
    }
    Ok(ImageCommonFields {
        pt0,
        uvec,
        vvec,
        image_size: img_sz,
        imagedef_handle,
        display_props,
        clipping,
        fade,
        clip_mode,
        clip_boundary_type,
        clip_verts,
    })
}

fn decode_wipeout(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let f = read_image_common_fields(frame, ctx.release)?;
    let verts = if f.clip_boundary_type == 1 && f.clip_verts.len() == 2 {
        let a = f.clip_verts[0];
        let b = f.clip_verts[1];
        vec![[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]]
    } else {
        f.clip_verts
    };
    let boundary = verts
        .into_iter()
        .map(|cv| {
            let ux = cv[0] + 0.5;
            let vy = 0.5 - cv[1];
            [
                f.pt0[0] + ux * f.uvec[0] + vy * f.vvec[0],
                f.pt0[1] + ux * f.uvec[1] + vy * f.vvec[1],
            ]
        })
        .collect();
    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Wipeout {
            boundary,
            elevation: f.pt0[2],
        },
    })
}

fn decode_image(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let f = read_image_common_fields(frame, ctx.release)?;
    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::RasterImage(CadRasterImage {
            ins_pt: f.pt0,
            u_vec: f.uvec,
            v_vec: f.vvec,
            image_size: f.image_size,
            imagedef_handle: f.imagedef_handle,
            display_flags: f.display_props,
            clipping_enabled: f.clipping,
            clip_boundary_type: (f.clip_boundary_type & 0xFF) as u8,
            clip_inverted: f.clip_mode,
            fade: f.fade,
            clip_verts: f.clip_verts,
        }),
    })
}

#[allow(clippy::too_many_arguments)]
fn decode_ole2frame(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
    embedded_rasters: &mut Vec<CadEmbeddedRaster>,
    image_defs: &mut BTreeMap<u64, String>,
    budget: &mut DecodeBudget,
) -> Result<Option<CadEntity>, SandboxError> {
    let _flag = frame.dat.read_bs()?;
    // R2000+ carries `mode: BS` (1=link, 2=embedded, 3=static) before `data_length: BL`.
    let _mode = frame.dat.read_bs()?;
    let data_len = usize::try_from(frame.dat.read_bl()?).unwrap_or(usize::MAX);
    if data_len == 0 || data_len > crate::ole::MAX_OLE2_ENTITY_BYTES {
        return Ok(None);
    }
    budget.charge_ole_bytes(data_len)?;
    let data = frame
        .dat
        .read_bytes_capped(data_len, crate::ole::MAX_OLE2_ENTITY_BYTES)?;
    if frame.dat.remaining_bits() >= 8 {
        let _ = frame.dat.read_rc();
    }
    let common = make_entity_common(
        ctx,
        frame.handle,
        hdr,
        [0.0, 0.0, 1.0],
        in_paper_space,
        block_key,
    );
    let rasters_before = embedded_rasters.len();
    let Some(ole_frame) = crate::ole::decode_ole2frame_payload(
        frame.handle,
        &common,
        &data,
        None,
        embedded_rasters,
        image_defs,
    ) else {
        return Ok(None);
    };
    let ole_verts: usize = ole_frame
        .vector_entities
        .iter()
        .map(|e| match &e.kind {
            CadEntityKind::LwPolyline { vertices, .. } => vertices.len(),
            CadEntityKind::Hatch { loops, .. } => loops.iter().map(|l| l.vertices.len()).sum(),
            CadEntityKind::Line { .. } => 2,
            _ => 0,
        })
        .fold(0usize, usize::saturating_add);
    budget.charge_vertices(ole_verts)?;
    let new_raster_bytes: usize = embedded_rasters[rasters_before..]
        .iter()
        .map(|r| r.raw_bytes.len().saturating_add(r.virtual_name.len()))
        .fold(0usize, usize::saturating_add);
    budget.charge_bytes(new_raster_bytes)?;
    Ok(Some(CadEntity {
        common,
        kind: CadEntityKind::Ole2Frame(ole_frame),
    }))
}

fn resolve_viewport_clip_polygon(
    ctx: &EntityDecodeContext<'_>,
    clip_handle: u64,
    budget: &mut DecodeBudget,
) -> Result<Vec<[f64; 2]>, SandboxError> {
    if clip_handle == 0 {
        return Ok(Vec::new());
    }
    budget.check_deadline("DWG VIEWPORT clip boundary decode")?;
    let Some(mut frame) = open_entity_by_handle(ctx, clip_handle) else {
        return Ok(Vec::new());
    };
    let Ok(hdr) = read_common_entity_header(&mut frame, ctx.release, false) else {
        return Ok(Vec::new());
    };
    match frame.kind {
        DwgObjectKind::LwPolyline => {
            let mut dummy_widths = BTreeMap::new();
            let Some(CadEntity {
                kind: CadEntityKind::LwPolyline { vertices, .. },
                ..
            }) = propagate_fatal_or_skip(decode_lwpolyline(
                ctx,
                &mut frame,
                &hdr,
                false,
                "",
                &mut dummy_widths,
                budget,
            ))?
            .flatten()
            else {
                return Ok(Vec::new());
            };
            let n = vertices.len().min(MAX_CLIP_VERTS);
            if n == 0 {
                return Ok(Vec::new());
            }
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                if out.len() >= MAX_CLIP_VERTS {
                    break;
                }
                let a = &vertices[i];
                let b = &vertices[(i + 1) % n];
                out.push([a.x, a.y]);
                if a.bulge.is_finite() && a.bulge.abs() > 1e-5 {
                    let dx = b.x - a.x;
                    let dy = b.y - a.y;
                    let chord = dx.hypot(dy);
                    if chord > 1e-9 {
                        let theta = 4.0 * a.bulge.atan();
                        let half_sin = (theta * 0.5).sin();
                        if half_sin.abs() > 1e-9 {
                            let radius = (chord * 0.5 / half_sin).abs();
                            let mid_x = 0.5 * (a.x + b.x);
                            let mid_y = 0.5 * (a.y + b.y);
                            let sag = chord * 0.5 / (theta * 0.5).tan();
                            let cx = mid_x + (-dy / chord) * sag;
                            let cy = mid_y + (dx / chord) * sag;
                            let start_a = (a.y - cy).atan2(a.x - cx);
                            let steps =
                                ((theta.abs() / (2.0 * PI / 32.0)).ceil() as usize).clamp(4, 64);
                            for k in 1..steps {
                                if out.len() >= MAX_CLIP_VERTS {
                                    break;
                                }
                                let ang = start_a + theta * (k as f64 / steps as f64);
                                out.push([cx + radius * ang.cos(), cy + radius * ang.sin()]);
                            }
                        }
                    }
                }
            }
            Ok(out)
        }
        DwgObjectKind::Circle => {
            let Ok(CadEntity {
                kind: CadEntityKind::Circle { center, radius },
                ..
            }) = decode_circle(ctx, &mut frame, &hdr, false, "")
            else {
                return Ok(Vec::new());
            };
            const SEGS: usize = 32;
            Ok((0..SEGS)
                .map(|i| {
                    let a = (2.0 * PI * i as f64) / SEGS as f64;
                    [center[0] + radius * a.cos(), center[1] + radius * a.sin()]
                })
                .collect())
        }
        _ => Ok(Vec::new()),
    }
}

#[allow(clippy::too_many_arguments)]
fn decode_viewport(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    is_layout_block: bool,
    in_paper_space: bool,
    block_key: &str,
    vp_seq: &mut i16,
    budget: &mut DecodeBudget,
) -> Result<CadEntity, SandboxError> {
    let center = frame.dat.read_3bd()?;
    let width = frame.dat.read_bd()?.abs();
    let height = frame.dat.read_bd()?.abs();

    let model_target = frame.dat.read_3bd()?;
    let view_dir = frame.dat.read_3bd()?;
    let view_twist_rad = frame.dat.read_bd()?;
    let view_height_dcs = frame.dat.read_bd()?;
    let _lens_len = frame.dat.read_bd()?;
    let _frontz = frame.dat.read_bd()?;
    let _backz = frame.dat.read_bd()?;
    let _snapang = frame.dat.read_bd()?;
    let viewctr = frame.dat.read_2rd()?;
    let _snapbase = frame.dat.read_2rd()?;
    let _snapunit = frame.dat.read_2rd()?;
    let _gridunit = frame.dat.read_2rd()?;
    let _circle_zoom = frame.dat.read_bs()?;
    if ctx.release.is_r2007_plus() {
        let _grid_major = frame.dat.read_bs()?;
    }
    let num_frozen_layers = frame.dat.read_bl()? as usize;
    if num_frozen_layers > 65_536 {
        return Err(SandboxError::MalformedInput(format!(
            "VIEWPORT num_frozen_layers {num_frozen_layers} exceeds wire limit 65536"
        )));
    }
    let status_flags = frame.dat.read_bl()?;

    let mut frozen_layers = Vec::with_capacity(num_frozen_layers.min(64));
    for _ in 0..num_frozen_layers {
        if frame.hdl_dat.remaining_bits() < 8 {
            break;
        }
        let lh = frame.hdl_dat.read_h()?.resolve(frame.handle);
        if frozen_layers.len() < MAX_VIEWPORT_FROZEN_LAYERS {
            frozen_layers.push(ctx.store.resolve_layer_name(lh));
        }
    }
    let clip_boundary_handle = if frame.hdl_dat.remaining_bits() >= 8 {
        frame.hdl_dat.read_h()?.resolve(frame.handle)
    } else {
        0
    };
    let clip_polygon = resolve_viewport_clip_polygon(ctx, clip_boundary_handle, budget)?;

    let (vp_id, vp_on_off) = if hdr.entmode == 0 && !is_layout_block {
        (0i16, 0i16)
    } else {
        *vp_seq = vp_seq.saturating_add(1);
        (*vp_seq, 1i16)
    };

    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::Viewport(CadViewport {
            id: vp_id,
            active: vp_on_off > 0 && (status_flags & 0x20000) == 0,
            status_flags,
            paper_center: [center[0], center[1]],
            paper_size: [width, height],
            model_target,
            view_dir,
            view_center_dcs: viewctr,
            view_height_dcs: if view_height_dcs > 0.0 {
                view_height_dcs
            } else {
                height.max(1.0)
            },
            view_twist_rad,
            frozen_layers,
            clip_polygon,
        }),
    })
}

fn decode_point(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let pos = frame.dat.read_3bd()?;
    let _thickness = frame.dat.read_bt()?;
    let extrusion = frame.dat.read_be()?;
    let _x_ang = frame.dat.read_bd()?;
    Ok(CadEntity {
        common: make_entity_common(ctx, frame.handle, hdr, extrusion, in_paper_space, block_key),
        kind: CadEntityKind::Point { pos },
    })
}

fn resolve_class_dxf_name(classes: &[DwgClassDef], class_id: u32) -> String {
    if class_id >= 500 {
        let idx = (class_id - 500) as usize;
        if let Some(c) = classes
            .get(idx)
            .filter(|c| u32::from(c.class_num) == class_id)
        {
            return c.dxf_name.clone();
        }
    }
    if let Some(c) = classes.iter().find(|c| u32::from(c.class_num) == class_id) {
        return c.dxf_name.clone();
    }
    if class_id >= 500 {
        if let Some(c) = classes.get((class_id - 500) as usize) {
            return c.dxf_name.clone();
        }
    }
    String::new()
}

fn decode_proxy_entity(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    in_paper_space: bool,
    block_key: &str,
) -> Result<CadEntity, SandboxError> {
    let class_id = frame.dat.read_bl()?;
    let dwg_version_raw = if ctx.release.is_r2018_plus() {
        let ver = frame.dat.read_bl()?;
        let _maint = frame.dat.read_bl()?;
        ver & 0xFFFF
    } else {
        let combined = frame.dat.read_bl()?;
        combined & 0xFF
    };
    let from_dxf = frame.dat.read_b()?;
    let ver_code = if dwg_version_raw != 0 {
        (dwg_version_raw & 0xFF) as u16
    } else {
        ctx.release.dwg_version_code()
    };

    let (entity_bits, num_entity_bits) =
        extract_bit_slice_msb(frame.body, frame.dat.bit_pos(), frame.bitsize);
    let (has_string_stream, str_start_bit, str_end_bit) =
        if ver_code >= 27 && !from_dxf && num_entity_bits > 0 {
            locate_r2007_string_stream(&entity_bits, num_entity_bits, true)
        } else {
            (false, 0, 0)
        };
    let linked_handles = read_remaining_handles(&mut frame.hdl_dat, frame.handle);
    let proxy_graphics = if hdr.preview.len() >= 8 {
        hdr.preview.clone()
    } else {
        Vec::new()
    };

    Ok(CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::CustomProxy(CadCustomEntity {
            dxf_class_name: resolve_class_dxf_name(ctx.classes, class_id),
            dwg_version_code: ver_code,
            original_data_format: if from_dxf { 1 } else { 0 },
            proxy_graphics,
            entity_bits,
            num_entity_bits,
            has_string_stream,
            str_start_bit,
            str_end_bit,
            linked_handles,
        }),
    })
}

fn decode_custom_entity(
    ctx: &EntityDecodeContext<'_>,
    frame: &mut RawObjectFrame<'_>,
    hdr: &CommonEntityHeader,
    dxf_class_name: &str,
    in_paper_space: bool,
    block_key: &str,
) -> CadEntity {
    let ver_code = ctx.release.dwg_version_code();
    let (entity_bits, num_entity_bits) =
        extract_bit_slice_msb(frame.body, hdr.after_common_bit_pos, frame.bitsize);
    let (has_string_stream, str_start_bit, str_end_bit) = if ver_code >= 27 && num_entity_bits > 0 {
        locate_r2007_string_stream(&entity_bits, num_entity_bits, false)
    } else {
        (false, 0, 0)
    };
    let linked_handles = read_remaining_handles(&mut frame.hdl_dat, frame.handle);
    let proxy_graphics = if hdr.preview.len() >= 8 {
        hdr.preview.clone()
    } else {
        Vec::new()
    };

    CadEntity {
        common: make_entity_common(
            ctx,
            frame.handle,
            hdr,
            [0.0, 0.0, 1.0],
            in_paper_space,
            block_key,
        ),
        kind: CadEntityKind::CustomProxy(CadCustomEntity {
            dxf_class_name: dxf_class_name.to_string(),
            dwg_version_code: ver_code,
            original_data_format: 0,
            proxy_graphics,
            entity_bits,
            num_entity_bits,
            has_string_stream,
            str_start_bit,
            str_end_bit,
            linked_handles,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dwg::container_r2000::unpack_r2000;
    use crate::dwg::header_classes::{decode_classes, decode_handles, decode_header};
    use crate::dwg::objects::decode_non_graphical_objects;
    use crate::ir::CadEntityKind;

    #[test]
    fn common_entity_handle_count_matches_r2000_and_r2010_rules() {
        let f_r2000 = CommonEntityHandleFlags {
            dwg_version_code: 23,
            entmode: 0,
            num_reactors: 2,
            is_xdic_missing: false,
            nolinks: false,
            ltype_flags: 3,
            plotstyle_flags: 3,
            ..Default::default()
        };
        assert_eq!(count_common_entity_handles(&f_r2000), 9);

        let f_r2010 = CommonEntityHandleFlags {
            dwg_version_code: 29,
            entmode: 2,
            num_reactors: 0,
            is_xdic_missing: true,
            color_flag: 0x40,
            ltype_flags: 0,
            material_flags: 3,
            shadow_flags: 0,
            plotstyle_flags: 0,
            has_full_visualstyle: true,
            ..Default::default()
        };
        assert_eq!(count_common_entity_handles(&f_r2010), 4);
    }

    #[test]
    fn extract_unknown_handles_skips_common_and_resolves_relative_codes() {
        let raw: Vec<u8> = vec![
            0x51, 0x10, // layer (common)
            0x60, // +1
            0x80, // -1
            0xA1, 0x04, // +4
            0xC1, 0x03, // -3
            0x00, // null
        ];
        let flags = CommonEntityHandleFlags {
            dwg_version_code: 29,
            entmode: 2,
            is_xdic_missing: true,
            ..Default::default()
        };
        let handles = extract_unknown_entity_custom_handles(&raw, 0, raw.len() * 8, 0x100, &flags);
        assert_eq!(handles, vec![0x101, 0x0FF, 0x104, 0x0FD, 0]);
    }

    #[test]
    fn extract_bit_slice_msb_handles_unaligned_offsets() {
        // 0b1011_0100, 0b1100_1010 -> bits [3..11] = 1_0100_110 = 0xA6
        let src = [0b1011_0100u8, 0b1100_1010u8];
        let (out, nbits) = extract_bit_slice_msb(&src, 3, 11);
        assert_eq!(nbits, 8);
        assert_eq!(out, vec![0b1010_0110u8]);

        // Unaligned partial byte: bits [3..8] = 1_0100 -> 0b1010_0000
        let (out2, nbits2) = extract_bit_slice_msb(&src, 3, 8);
        assert_eq!(nbits2, 5);
        assert_eq!(out2, vec![0b1010_0000u8]);
    }

    #[test]
    fn decodes_model_space_entities_from_r2000_cp936_fixture() {
        let bytes = include_bytes!("../../tests/fixtures/sample_r2000_cp936.dwg");
        let container = unpack_r2000(bytes, 16 * 1024 * 1024, None).expect("unpack r2000");
        let header = decode_header(&container).expect("header");
        let classes = decode_classes(&container, header.legacy_encoding).expect("classes");
        let handles = decode_handles(&container, 100_000, None).expect("handles");
        let mut budget_bytes = 64 * 1024 * 1024;
        let store = decode_non_graphical_objects(
            &container,
            &header,
            &classes,
            &handles,
            None,
            &mut budget_bytes,
        )
        .expect("object store");
        let ctx = EntityDecodeContext {
            release: container.release,
            legacy_enc: header.legacy_encoding,
            header: &header,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };
        let entity_index = build_entity_index(&ctx, None, &mut budget_bytes).expect("entity index");
        let mspace_idx = store
            .blocks
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("*Model_Space"))
            .expect("model space block");
        let mut seen = HashSet::new();
        let mut widths = BTreeMap::new();
        let mut mtext_ls = BTreeMap::new();
        let mut rasters = Vec::new();
        let mut img_defs = BTreeMap::new();
        let mut budget = DecodeBudget::new(None, 100_000, 64 * 1024 * 1024);
        let entities = decode_block_entities(
            &ctx,
            &entity_index,
            mspace_idx,
            "*Model_Space",
            true,
            false,
            &mut seen,
            &mut widths,
            &mut mtext_ls,
            &mut rasters,
            &mut img_defs,
            &mut budget,
        )
        .expect("decode mspace");
        assert!(!entities.is_empty(), "expected entities in R2000 fixture");
        let has_cjk_text = entities.iter().any(|e| match &e.kind {
            CadEntityKind::Text { raw_text, .. } | CadEntityKind::MText { raw_text, .. } => {
                raw_text
                    .chars()
                    .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
            }
            _ => false,
        });
        assert!(
            has_cjk_text,
            "expected CP936 Chinese text entity in R2000 fixture"
        );
    }

    #[test]
    fn decodes_paper_viewport_from_r2000_paper_vp_fixture() {
        let bytes = include_bytes!("../../tests/fixtures/sample_r2000_paper_vp.dwg");
        let container = unpack_r2000(bytes, 16 * 1024 * 1024, None).expect("unpack r2000");
        let header = decode_header(&container).expect("header");
        let classes = decode_classes(&container, header.legacy_encoding).expect("classes");
        let handles = decode_handles(&container, 100_000, None).expect("handles");
        let mut budget_bytes = 64 * 1024 * 1024;
        let store = decode_non_graphical_objects(
            &container,
            &header,
            &classes,
            &handles,
            None,
            &mut budget_bytes,
        )
        .expect("object store");
        let ctx = EntityDecodeContext {
            release: container.release,
            legacy_enc: header.legacy_encoding,
            header: &header,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };
        let entity_index = build_entity_index(&ctx, None, &mut budget_bytes).expect("entity index");
        let pspace_idx = store
            .blocks
            .iter()
            .position(|b| b.name.eq_ignore_ascii_case("*Paper_Space"))
            .expect("paper space block");
        let mut seen = HashSet::new();
        let mut widths = BTreeMap::new();
        let mut mtext_ls = BTreeMap::new();
        let mut rasters = Vec::new();
        let mut img_defs = BTreeMap::new();
        let mut budget = DecodeBudget::new(None, 100_000, 64 * 1024 * 1024);
        let entities = decode_block_entities(
            &ctx,
            &entity_index,
            pspace_idx,
            "*Paper_Space",
            true,
            true,
            &mut seen,
            &mut widths,
            &mut mtext_ls,
            &mut rasters,
            &mut img_defs,
            &mut budget,
        )
        .expect("decode pspace");
        let has_vp = entities
            .iter()
            .any(|e| matches!(e.kind, CadEntityKind::Viewport(_)));
        assert!(has_vp, "expected VIEWPORT entity in paper_vp fixture");
    }

    struct EntityBitWriter {
        buf: Vec<u8>,
        bit_pos: usize,
    }

    impl EntityBitWriter {
        fn new() -> Self {
            Self {
                buf: Vec::new(),
                bit_pos: 0,
            }
        }
        fn write_bit(&mut self, b: bool) {
            let byte_idx = self.bit_pos / 8;
            let bit_off = 7 - (self.bit_pos % 8);
            if byte_idx >= self.buf.len() {
                self.buf.push(0);
            }
            if b {
                self.buf[byte_idx] |= 1 << bit_off;
            }
            self.bit_pos += 1;
        }
        fn write_bb(&mut self, v: u8) {
            self.write_bit((v & 2) != 0);
            self.write_bit((v & 1) != 0);
        }
        fn write_rc(&mut self, v: u8) {
            for i in (0..8).rev() {
                self.write_bit(((v >> i) & 1) != 0);
            }
        }
        fn write_bytes(&mut self, bytes: &[u8]) {
            for &b in bytes {
                self.write_rc(b);
            }
        }
        fn write_rs(&mut self, v: u16) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_rl(&mut self, v: u32) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_rd(&mut self, v: f64) {
            self.write_bytes(&v.to_le_bytes());
        }
        fn write_bs(&mut self, v: u16) {
            if v == 0 {
                self.write_bb(2);
            } else if v == 256 {
                self.write_bb(3);
            } else if v < 256 {
                self.write_bb(1);
                self.write_rc(v as u8);
            } else {
                self.write_bb(0);
                self.write_rs(v);
            }
        }
        fn write_bl(&mut self, v: u32) {
            if v == 0 {
                self.write_bb(2);
            } else if v < 256 {
                self.write_bb(1);
                self.write_rc(v as u8);
            } else {
                self.write_bb(0);
                self.write_rl(v);
            }
        }
        fn write_bd(&mut self, v: f64) {
            if v == 0.0 {
                self.write_bb(2);
            } else if v == 1.0 {
                self.write_bb(1);
            } else {
                self.write_bb(0);
                self.write_rd(v);
            }
        }
        fn write_3bd(&mut self, p: [f64; 3]) {
            self.write_bd(p[0]);
            self.write_bd(p[1]);
            self.write_bd(p[2]);
        }
        fn write_tu(&mut self, s: &str) {
            let units: Vec<u16> = s.encode_utf16().collect();
            self.write_bs(units.len() as u16);
            for u in units {
                self.write_rs(u);
            }
        }
        fn finish(self) -> Vec<u8> {
            self.buf
        }
    }

    #[test]
    fn decode_attrib_r2018_embedded_mtext_and_annotative_trailer_preserve_attmode_flags() {
        let build_r2018_attrib_streams = |flags_byte: u8| -> (Vec<u8>, Vec<u8>, Vec<u8>) {
            let mut dw = EntityBitWriter::new();
            // AcDbTextBody: dataflags = 0xFF (defaults for elevation/align/oblique/rot/width/gen/halign/valign)
            dw.write_rc(0xFF);
            dw.write_rd(10.0); // ins_x
            dw.write_rd(20.0); // ins_y
            dw.write_bit(true); // BE = (0,0,1)
            dw.write_bit(true); // BT = 0.0
            dw.write_rd(3.5); // height
            dw.write_rc(0); // is_locked_in_block (R2010+)
            dw.write_rc(2); // mtext_type = 2 (R2018 multiline ATTRIB)

            // Embedded AcDbMTextObjectEmbedded compact header:
            dw.write_bb(2); // entmode = 2
            dw.write_bl(0); // num_reactors
            dw.write_bit(true); // is_xdic_missing
            dw.write_bit(false); // has_ds_data
            dw.write_bs(7); // raw color BS (NO ENC, NO 0x40 color handle)
            dw.write_bd(1.0); // ltype_scale
            dw.write_bb(0); // ltype_flags
            dw.write_bb(0); // material_flags
            dw.write_rc(0); // shadow_flags (BEFORE plotstyle_flags!)
            dw.write_bb(0); // plotstyle_flags
            dw.write_bit(false); // has_full_vs
            dw.write_bit(false); // has_face_vs
            dw.write_bit(false); // has_edge_vs
            dw.write_bs(0); // invisible
            dw.write_rc(29); // linewt
                             // Embedded MTEXT body:
            dw.write_3bd([10.0, 20.0, 0.0]); // ins_pt
            dw.write_3bd([0.0, 0.0, 1.0]); // extrusion
            dw.write_3bd([1.0, 0.0, 0.0]); // x_axis_dir
            dw.write_bd(50.0); // rect_width
            dw.write_bd(12.0); // rect_height
            dw.write_bd(3.5); // text_height
            dw.write_bs(1); // attachment
            dw.write_bs(1); // flow_dir
            dw.write_bd(10.0); // extents_height
            dw.write_bd(40.0); // extents_width
            dw.write_bs(1); // linespace_style
            dw.write_bd(1.0); // linespace_factor
            dw.write_bit(false); // unknown_b0
            dw.write_bl(0); // bg_fill_flag
            dw.write_bit(false); // is_not_annotative

            // R2018 ATTRIB trailing annotative payload BEFORE tag / field_length / flags:
            dw.write_bs(4); // annotative_data_size = 4 (> 1 -> 4 raw bytes + handle + short)
            dw.write_bytes(&[0xDE, 0xAD, 0xBE, 0xEF]);
            dw.write_bs(0); // annotative_short

            // ATTRIB trailing fields:
            dw.write_bs(16); // field_length
            dw.write_rc(flags_byte); // flags (bit 0 = invisible)
            dw.write_bit(false); // lock_pos (R2007+)

            let mut sw = EntityBitWriter::new();
            sw.write_tu("SINGLE_FALLBACK"); // AcDbTextBody text_value
            sw.write_tu("R2018 Multiline Attrib"); // Embedded MTEXT text
            sw.write_tu("ATTR_TAG"); // ATTRIB tag

            // hdl_dat order: ATTRIB style_handle (0x66), embedded layer (0x10), embedded style (0x77),
            // annotative_app handle (0x88)
            let hdl = vec![0x41u8, 0x66, 0x41, 0x10, 0x41, 0x77, 0x41, 0x88];
            (dw.finish(), sw.finish(), hdl)
        };

        let container = DwgContainer {
            release: DwgRelease::R2018,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        let classes = Vec::new();
        let handles = HandleIndex {
            map: HashMap::new(),
            ordered: Vec::new(),
            invalid_offset_count: 0,
        };
        let mut store = DwgObjectStore::default();
        store.styles.push(super::super::objects::DecodedStyle {
            handle: 0x77,
            name: "MTEXT_STYLE".to_string(),
            font_file: String::new(),
            bigfont_file: String::new(),
            width_factor: 1.0,
            oblique_rad: 0.0,
            fixed_height: 0.0,
            eed: Vec::new(),
        });
        store.style_by_handle.insert(0x77, 0);
        let hdr = CommonEntityHeader {
            entmode: 2,
            owner_handle: 0,
            xdic_handle: 0,
            next_entity: 0,
            layer_handle: 0,
            ltype_handle: 0,
            ltype_flags: 0,
            color: DwgColorValue::default(),
            ltype_scale: 1.0,
            invisible: false,
            lineweight: CadLineweight::ByLayer,
            preview: Vec::new(),
            after_common_bit_pos: 0,
        };

        // 1. flags=1 (invisible) with ATTMODE=1 -> hidden (Ok(None))
        let h1 = crate::ir::CadHeader {
            attmode: 1,
            ..Default::default()
        };
        let parsed_h1 = ParsedHeader {
            header: h1,
            legacy_encoding: encoding_rs::WINDOWS_1252,
            block_control_handle: 0,
            layer_control_handle: 0,
            style_control_handle: 0,
            ltype_control_handle: 0,
            appid_control_handle: 0,
            block_record_mspace: 0,
            block_record_pspace: 0,
        };
        let ctx1 = EntityDecodeContext {
            release: DwgRelease::R2018,
            legacy_enc: encoding_rs::WINDOWS_1252,
            header: &parsed_h1,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };
        let (dat_inv, str_inv, hdl_inv) = build_r2018_attrib_streams(1);
        let mut frame_inv = RawObjectFrame {
            raw_type: 2,
            kind: DwgObjectKind::Attrib,
            handle: 0x200,
            body: &dat_inv,
            bitsize: dat_inv.len() * 8,
            dat: DwgBitReader::new(&dat_inv),
            str_dat: Some(DwgBitReader::new(&str_inv)),
            hdl_dat: DwgBitReader::new(&hdl_inv),
            eed: Vec::new(),
        };
        assert!(
            decode_attrib_entity(&ctx1, &mut frame_inv, &hdr, false, "")
                .expect("decode invisible attrib")
                .is_none(),
            "flags=1 invisible ATTRIB must be hidden when ATTMODE=1"
        );

        // 2. flags=1 with ATTMODE=2 -> visible multiline MText with embedded style "MTEXT_STYLE"
        let h2 = crate::ir::CadHeader {
            attmode: 2,
            ..Default::default()
        };
        let parsed_h2 = ParsedHeader {
            header: h2,
            ..parsed_h1
        };
        let ctx2 = EntityDecodeContext {
            header: &parsed_h2,
            ..ctx1
        };
        let mut frame_vis = RawObjectFrame {
            raw_type: 2,
            kind: DwgObjectKind::Attrib,
            handle: 0x201,
            body: &dat_inv,
            bitsize: dat_inv.len() * 8,
            dat: DwgBitReader::new(&dat_inv),
            str_dat: Some(DwgBitReader::new(&str_inv)),
            hdl_dat: DwgBitReader::new(&hdl_inv),
            eed: Vec::new(),
        };
        let ent = decode_attrib_entity(&ctx2, &mut frame_vis, &hdr, false, "")
            .expect("decode visible attrib")
            .expect("ATTMODE=2 forces flags=1 ATTRIB visible");
        match ent.kind {
            CadEntityKind::MText {
                raw_text,
                style,
                height,
                ..
            } => {
                assert_eq!(raw_text, "R2018 Multiline Attrib");
                assert_eq!(style, "MTEXT_STYLE");
                assert!((height - 3.5).abs() < 1e-9);
            }
            other => panic!("expected multiline MText, got {other:?}"),
        }
    }

    #[test]
    fn hatch_rational_bspline_and_control_polygon_fallback_work_cleanly() {
        // Exact quadratic rational B-spline representation of a unit quarter circle in Q1:
        // P0=(1,0,w=1), P1=(1,1,w=sqrt(2)/2), P2=(0,1,w=1), knots=[0,0,0,1,1,1]
        let w1 = std::f64::consts::FRAC_1_SQRT_2;
        let ctrl = [(1.0, 0.0, 1.0), (1.0, 1.0, w1), (0.0, 1.0, 1.0)];
        let knots = [0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        for step in 0..=16 {
            let u = step as f64 / 16.0;
            let [x, y] = sample_rational_bspline_2d(2, &knots, &ctrl, true, u)
                .expect("rational b-spline must evaluate");
            let r = x.hypot(y);
            assert!(
                (r - 1.0).abs() < 1e-6,
                "NURBS point ({x},{y}) off unit circle: r={r}"
            );
        }
        let mid = sample_rational_bspline_2d(2, &knots, &ctrl, true, 0.5).expect("midpoint");
        assert!((mid[0] - w1).abs() < 1e-6 && (mid[1] - w1).abs() < 1e-6);

        // Degenerate empty-knot curve returns None so caller falls back to control polygon.
        assert!(sample_rational_bspline_2d(3, &[], &ctrl, false, 0.5).is_none());
    }

    #[test]
    fn lwpolyline_rejects_excessive_wire_count_and_enforces_vertex_budget() {
        let container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        let header = ParsedHeader {
            header: crate::ir::CadHeader::default(),
            legacy_encoding: encoding_rs::WINDOWS_1252,
            block_control_handle: 0,
            layer_control_handle: 0,
            style_control_handle: 0,
            ltype_control_handle: 0,
            appid_control_handle: 0,
            block_record_mspace: 0,
            block_record_pspace: 0,
        };
        let classes = Vec::new();
        let handles = HandleIndex {
            map: HashMap::new(),
            ordered: Vec::new(),
            invalid_offset_count: 0,
        };
        let store = DwgObjectStore::default();
        let ctx = EntityDecodeContext {
            release: DwgRelease::R2010,
            legacy_enc: encoding_rs::WINDOWS_1252,
            header: &header,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };
        let hdr = CommonEntityHeader {
            entmode: 2,
            owner_handle: 0,
            xdic_handle: 0,
            next_entity: 0,
            layer_handle: 0,
            ltype_handle: 0,
            ltype_flags: 0,
            color: DwgColorValue::default(),
            ltype_scale: 1.0,
            invisible: false,
            lineweight: CadLineweight::ByLayer,
            preview: Vec::new(),
            after_common_bit_pos: 0,
        };

        // 1. Wire count exceeding MAX_LWPOLY_POINTS must fail with MalformedInput
        let mut bad = EntityBitWriter::new();
        bad.write_bs(0); // flag
        bad.write_bl((MAX_LWPOLY_POINTS + 10) as u32);
        let bad_bytes = bad.finish();
        let mut bad_frame = RawObjectFrame {
            raw_type: 77,
            kind: DwgObjectKind::LwPolyline,
            handle: 0x300,
            body: &bad_bytes,
            bitsize: bad_bytes.len() * 8,
            dat: DwgBitReader::new(&bad_bytes),
            str_dat: None,
            hdl_dat: DwgBitReader::new(&[]),
            eed: Vec::new(),
        };
        let mut widths = BTreeMap::new();
        let mut budget = DecodeBudget::new(None, 1000, 1024 * 1024);
        assert!(matches!(
            decode_lwpolyline(
                &ctx,
                &mut bad_frame,
                &hdr,
                false,
                "",
                &mut widths,
                &mut budget
            ),
            Err(SandboxError::MalformedInput(_))
        ));

        // 2. Valid 2-vertex LWPOLYLINE with per-vertex widths: succeeds with normal budget,
        //    and returns MemoryLimitExceeded when vertex budget is exhausted.
        let mut good = EntityBitWriter::new();
        good.write_bs(32); // flag: has per-vertex widths
        good.write_bl(2); // num_points = 2
        good.write_bl(1); // num_widths = 1 (second vertex defaults to [0, 0])
                          // vertex 0 (2RD)
        good.write_rd(0.0);
        good.write_rd(0.0);
        // vertex 1 (2DD: bb=3 -> raw 8-byte double for x=10.0, bb=0 -> default 0.0 for y)
        good.write_bb(3);
        good.write_rd(10.0);
        good.write_bb(0);
        // width 0: start=1.5, end=2.5
        good.write_bd(1.5);
        good.write_bd(2.5);
        let good_bytes = good.finish();

        let mut ok_frame = RawObjectFrame {
            raw_type: 77,
            kind: DwgObjectKind::LwPolyline,
            handle: 0x301,
            body: &good_bytes,
            bitsize: good_bytes.len() * 8,
            dat: DwgBitReader::new(&good_bytes),
            str_dat: None,
            hdl_dat: DwgBitReader::new(&[]),
            eed: Vec::new(),
        };
        let mut ok_widths = BTreeMap::new();
        let mut ok_budget = DecodeBudget::new(None, 1000, 1024 * 1024);
        let ent = decode_lwpolyline(
            &ctx,
            &mut ok_frame,
            &hdr,
            false,
            "",
            &mut ok_widths,
            &mut ok_budget,
        )
        .expect("decode lwpoly")
        .expect("some entity");
        assert!(matches!(ent.kind, CadEntityKind::LwPolyline { .. }));
        assert_eq!(
            ok_widths.get(&0x301).map(|v| v.as_slice()),
            Some(&[[1.5, 2.5], [0.0, 0.0]][..])
        );

        let mut tiny_frame = RawObjectFrame {
            raw_type: 77,
            kind: DwgObjectKind::LwPolyline,
            handle: 0x302,
            body: &good_bytes,
            bitsize: good_bytes.len() * 8,
            dat: DwgBitReader::new(&good_bytes),
            str_dat: None,
            hdl_dat: DwgBitReader::new(&[]),
            eed: Vec::new(),
        };
        let mut tiny_budget = DecodeBudget {
            deadline: None,
            remaining_entities: 100,
            remaining_vertices: 1,
            remaining_bytes: 1024 * 1024,
            remaining_ole_bytes: crate::ole::MAX_OLE2_DOC_BYTES,
        };
        assert!(matches!(
            decode_lwpolyline(
                &ctx,
                &mut tiny_frame,
                &hdr,
                false,
                "",
                &mut ok_widths,
                &mut tiny_budget,
            ),
            Err(SandboxError::MemoryLimitExceeded(_))
        ));
    }

    #[test]
    fn read_acad_table_scale_decodes_all_four_bb_flags() {
        // flag 0: X=1.0 implicit, sy=DD(1.0)=2.5, sz=DD(1.0)=1.0
        let mut w0 = EntityBitWriter::new();
        w0.write_bb(0);
        w0.write_bb(3);
        w0.write_rd(2.5);
        w0.write_bb(0);
        let b0 = w0.finish();
        assert_eq!(
            read_acad_table_scale(&mut DwgBitReader::new(&b0)).expect("flag 0"),
            [1.0, 2.5, 1.0]
        );

        // flag 1: X=1.0 implicit, sy=DD(1.0)=3.0, sz=DD(1.0)=4.0
        let mut w1 = EntityBitWriter::new();
        w1.write_bb(1);
        w1.write_bb(3);
        w1.write_rd(3.0);
        w1.write_bb(3);
        w1.write_rd(4.0);
        let b1 = w1.finish();
        assert_eq!(
            read_acad_table_scale(&mut DwgBitReader::new(&b1)).expect("flag 1"),
            [1.0, 3.0, 4.0]
        );

        // flag 2: uniform [sx, sx, sx]
        let mut w2 = EntityBitWriter::new();
        w2.write_bb(2);
        w2.write_rd(1.75);
        let b2 = w2.finish();
        assert_eq!(
            read_acad_table_scale(&mut DwgBitReader::new(&b2)).expect("flag 2"),
            [1.75, 1.75, 1.75]
        );

        // flag 3: identity [1.0, 1.0, 1.0]
        let mut w3 = EntityBitWriter::new();
        w3.write_bb(3);
        let b3 = w3.finish();
        assert_eq!(
            read_acad_table_scale(&mut DwgBitReader::new(&b3)).expect("flag 3"),
            [1.0, 1.0, 1.0]
        );
    }

    #[test]
    fn decode_hatch_retains_64_dashes_and_discards_excess_wire_dashes() {
        let mut dw = EntityBitWriter::new();
        // R2004+ gradient prefix
        dw.write_bl(0); // is_gradient
        dw.write_bl(0); // reserved
        dw.write_bd(0.0); // angle
        dw.write_bd(0.0); // shift
        dw.write_bl(0); // single_color
        dw.write_bd(0.0); // tint
        dw.write_bl(0); // num_colors
        dw.write_bd(0.0); // elevation
        dw.write_3bd([0.0, 0.0, 1.0]); // extrusion
        dw.write_bit(false); // is_solid = false
        dw.write_bit(false); // is_associative
        dw.write_bl(1); // num_paths = 1
        dw.write_bl(2); // path_flag: polyline path
        dw.write_bit(false); // bulges_present
        dw.write_bit(true); // closed
        dw.write_bl(3); // 3 vertices
        for [x, y] in [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]] {
            dw.write_rd(x);
            dw.write_rd(y);
        }
        dw.write_bl(0); // num_boundary_handles
        dw.write_bs(0); // hatch_style
        dw.write_bs(1); // pattern_type
        dw.write_bd(0.0); // pattern_angle
        dw.write_bd(1.0); // scale_spacing
        dw.write_bit(false); // double_flag
        dw.write_bs(1); // num_deflines = 1
        dw.write_bd(0.0); // angle
        dw.write_bd(0.0);
        dw.write_bd(0.0); // base_pt
        dw.write_bd(0.0);
        dw.write_bd(1.0); // offset
        dw.write_bs(80); // num_dashes = 80 (> 64 retained cap, <= 4096 wire cap)
        for i in 0..80 {
            dw.write_bd(if i % 2 == 0 { 1.0 } else { -0.5 });
        }
        let dat_bytes = dw.finish();

        let mut sw = EntityBitWriter::new();
        sw.write_tu(""); // grad_name
        sw.write_tu("CUSTOM_DASH"); // pattern_name
        let str_bytes = sw.finish();

        let container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: Vec::new(),
            template_section: Vec::new(),
        };
        let header = ParsedHeader {
            header: crate::ir::CadHeader::default(),
            legacy_encoding: encoding_rs::WINDOWS_1252,
            block_control_handle: 0,
            layer_control_handle: 0,
            style_control_handle: 0,
            ltype_control_handle: 0,
            appid_control_handle: 0,
            block_record_mspace: 0,
            block_record_pspace: 0,
        };
        let classes = Vec::new();
        let handles = HandleIndex {
            map: HashMap::new(),
            ordered: Vec::new(),
            invalid_offset_count: 0,
        };
        let store = DwgObjectStore::default();
        let ctx = EntityDecodeContext {
            release: DwgRelease::R2010,
            legacy_enc: encoding_rs::WINDOWS_1252,
            header: &header,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };
        let hdr = CommonEntityHeader {
            entmode: 2,
            owner_handle: 0,
            xdic_handle: 0,
            next_entity: 0,
            layer_handle: 0,
            ltype_handle: 0,
            ltype_flags: 0,
            color: DwgColorValue::default(),
            ltype_scale: 1.0,
            invisible: false,
            lineweight: CadLineweight::ByLayer,
            preview: Vec::new(),
            after_common_bit_pos: 0,
        };
        let mut frame = RawObjectFrame {
            raw_type: 78,
            kind: DwgObjectKind::Hatch,
            handle: 0x400,
            body: &dat_bytes,
            bitsize: dat_bytes.len() * 8,
            dat: DwgBitReader::new(&dat_bytes),
            str_dat: Some(DwgBitReader::new(&str_bytes)),
            hdl_dat: DwgBitReader::new(&[]),
            eed: Vec::new(),
        };
        let mut budget = DecodeBudget::new(None, 1000, 1024 * 1024);
        let ent = decode_hatch(&ctx, &mut frame, &hdr, false, "", &mut budget)
            .expect("80-dash HATCH defline must succeed by retaining first 64 dashes");
        match ent.kind {
            CadEntityKind::Hatch { def_lines, .. } => {
                assert_eq!(def_lines.len(), 1);
                assert_eq!(def_lines[0].dashes.len(), MAX_HATCH_DASHES_RETAINED);
            }
            other => panic!("expected Hatch, got {other:?}"),
        }
    }

    #[test]
    fn open_entity_by_handle_rejects_mismatched_handle_offset() {
        // Record in objects_section has embedded handle 0x30 (LINE), but HandleIndex maps 0x99 -> 0.
        let mut dw = EntityBitWriter::new();
        dw.write_bb(0);
        dw.write_rc(19); // BOT = 19 (LINE)
        dw.write_rc(0x01);
        dw.write_rc(0x30); // embedded handle = 0x30
        dw.write_bs(0); // EED
        let body = dw.finish();
        let mut obj_sec = Vec::new();
        obj_sec.extend_from_slice(&(body.len() as u16).to_le_bytes());
        obj_sec.push(0); // UMC hdl_bits = 0
        obj_sec.extend_from_slice(&body);

        let container = DwgContainer {
            release: DwgRelease::R2010,
            maint_version: 0,
            codepage: 30,
            header_section: Vec::new(),
            classes_section: Vec::new(),
            handles_section: Vec::new(),
            objects_section: obj_sec,
            template_section: Vec::new(),
        };
        let header = ParsedHeader {
            header: crate::ir::CadHeader::default(),
            legacy_encoding: encoding_rs::WINDOWS_1252,
            block_control_handle: 0,
            layer_control_handle: 0,
            style_control_handle: 0,
            ltype_control_handle: 0,
            appid_control_handle: 0,
            block_record_mspace: 0,
            block_record_pspace: 0,
        };
        let classes = Vec::new();
        let mut map = HashMap::new();
        map.insert(0x30, 0);
        map.insert(0x99, 0);
        let handles = HandleIndex {
            map,
            ordered: vec![(0x30, 0), (0x99, 0)],
            invalid_offset_count: 0,
        };
        let store = DwgObjectStore::default();
        let ctx = EntityDecodeContext {
            release: DwgRelease::R2010,
            legacy_enc: encoding_rs::WINDOWS_1252,
            header: &header,
            classes: &classes,
            handles: &handles,
            container: &container,
            store: &store,
        };

        assert!(open_entity_by_handle(&ctx, 0x30).is_some());
        assert!(
            open_entity_by_handle(&ctx, 0x99).is_none(),
            "mismatched handle 0x99 pointing to object 0x30 must be rejected"
        );
    }

    #[test]
    fn r15_decode_dimension_parses_r2000_r2010_and_r2018_common_transform() {
        let mut store = DwgObjectStore::default();
        store.blocks.push(crate::dwg::objects::DecodedBlockHeader {
            handle: 0x55,
            name: "*D63".to_string(),
            anonymous: true,
            base_pt: [0.0; 3],
            owned_entity_handles: Vec::new(),
            first_entity: 0,
            last_entity: 0,
            layout_handle: 0,
        });
        store.block_by_handle.insert(0x55, 0);

        let header = ParsedHeader {
            header: crate::ir::CadHeader::default(),
            legacy_encoding: encoding_rs::WINDOWS_1252,
            block_control_handle: 0,
            layer_control_handle: 0,
            style_control_handle: 0,
            ltype_control_handle: 0,
            appid_control_handle: 0,
            block_record_mspace: 0,
            block_record_pspace: 0,
        };
        let classes = Vec::new();
        let handles = HandleIndex {
            map: HashMap::new(),
            ordered: Vec::new(),
            invalid_offset_count: 0,
        };
        let hdr = CommonEntityHeader {
            entmode: 0,
            color: DwgColorValue::default(),
            ltype_scale: 1.0,
            ltype_flags: 0,
            invisible: false,
            lineweight: CadLineweight::ByLayer,
            layer_handle: 0,
            ltype_handle: 0,
            owner_handle: 0,
            next_entity: 0,
            xdic_handle: 0,
            preview: Vec::new(),
            after_common_bit_pos: 0,
        };

        for release in [DwgRelease::R2000, DwgRelease::R2010, DwgRelease::R2018] {
            let mut dw = EntityBitWriter::new();
            if release.is_r2010_plus() {
                dw.write_rc(0); // class_version
            }
            // extrusion (3BD) = [0, 0, -1]
            dw.write_bd(0.0);
            dw.write_bd(0.0);
            dw.write_bd(-1.0);
            // text_midpt (2RD)
            dw.write_rd(120.0);
            dw.write_rd(45.0);
            // elevation (BD) -> propagates into clone_ins_pt.z
            dw.write_bd(5.5);
            // flags_1 (RC)
            dw.write_rc(0x20);
            // user_text: TV inline for < R2007, TU in str_dat for R2007+
            let mut sw = EntityBitWriter::new();
            if release.is_r2007_plus() {
                sw.write_bs(2);
                sw.write_rs(b'<' as u16);
                sw.write_rs(b'>' as u16);
            } else {
                dw.write_bs(3);
                dw.write_bytes(b"<>\0");
            }
            // text_rot (BD) & horiz_dir (BD) — must NOT be mistaken for ins_rotation!
            dw.write_bd(0.3);
            dw.write_bd(0.7);
            // ins_scale (3BD) with 0.0 components -> guarded to 1.0!
            dw.write_bd(0.0);
            dw.write_bd(2.0);
            dw.write_bd(0.0);
            // ins_rotation (BD) = PI/2
            dw.write_bd(std::f64::consts::FRAC_PI_2);
            // attachment (BS), lspace_style (BS), lspace_factor (BD), act_measurement (BD)
            dw.write_bs(5);
            dw.write_bs(1);
            dw.write_bd(1.0);
            dw.write_bd(3000.0);
            if release.is_r2007_plus() {
                // unknown (B), flip_arrow1 (B), flip_arrow2 (B)
                dw.write_bit(false);
                dw.write_bit(false);
                dw.write_bit(false);
            }
            // clone_ins_pt (2RD)
            dw.write_rd(-16850.648538);
            dw.write_rd(12202.406535);
            let dat_bits = dw.bit_pos;
            let dat_bytes = dw.finish();
            let str_bits = sw.bit_pos;
            let str_bytes = sw.finish();

            // Handle stream: dimstyle (handle 0x40), anonymous block (handle 0x55)
            let hdl_bytes = vec![0x41u8, 0x40, 0x41, 0x55];
            let mut frame = RawObjectFrame {
                raw_type: 21,
                kind: DwgObjectKind::Dimension(21),
                handle: 0x439,
                body: &dat_bytes,
                bitsize: dat_bits,
                dat: DwgBitReader::with_bit_range(&dat_bytes, 0, dat_bits),
                str_dat: if release.is_r2007_plus() {
                    Some(DwgBitReader::with_bit_range(&str_bytes, 0, str_bits))
                } else {
                    None
                },
                hdl_dat: DwgBitReader::new(&hdl_bytes),
                eed: Vec::new(),
            };
            let container = DwgContainer {
                release,
                maint_version: 0,
                codepage: 30,
                header_section: Vec::new(),
                classes_section: Vec::new(),
                handles_section: Vec::new(),
                objects_section: Vec::new(),
                template_section: Vec::new(),
            };
            let ctx = EntityDecodeContext {
                release,
                legacy_enc: encoding_rs::WINDOWS_1252,
                header: &header,
                classes: &classes,
                handles: &handles,
                container: &container,
                store: &store,
            };

            let ent = decode_dimension(&ctx, &mut frame, &hdr, 21, false, "B1")
                .expect("decode_dimension ok")
                .expect("expected Insert for *D63");
            assert_eq!(
                ent.common.extrusion,
                [0.0, 0.0, -1.0],
                "release={release:?}"
            );
            match ent.kind {
                CadEntityKind::Insert {
                    block_name,
                    ins_pt,
                    scale,
                    rotation_rad,
                    ..
                } => {
                    assert_eq!(block_name, "*D63#55");
                    assert!((ins_pt[0] - (-16850.648538)).abs() < 1e-6);
                    assert!((ins_pt[1] - 12202.406535).abs() < 1e-6);
                    assert!((ins_pt[2] - 5.5).abs() < 1e-9);
                    assert!((scale[0] - 1.0).abs() < 1e-9);
                    assert!((scale[1] - 2.0).abs() < 1e-9);
                    assert!((scale[2] - 1.0).abs() < 1e-9);
                    assert!((rotation_rad - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
                }
                other => panic!("expected Insert, got {other:?}"),
            }
        }
    }

    #[test]
    fn r27_dwg_ole2frame_type74_decodes_r2000_r2010_and_r2018_without_r2007_string_truncation() {
        use crate::ole::{
            build_test_ole2_blob, cfb::build_test_cfb_v3, emf::build_test_emf_table,
            wmf::build_test_wmfc_wrapped_emf,
        };

        let corners = [
            [10.0, 210.0, 0.0],
            [410.0, 210.0, 0.0],
            [410.0, 10.0, 0.0],
            [10.0, 10.0, 0.0],
        ];
        let wmfc = build_test_wmfc_wrapped_emf(&build_test_emf_table());
        let cfb = build_test_cfb_v3(&[("CONTENTS", &wmfc)]);
        let ole_blob = build_test_ole2_blob(corners, 0x02, &cfb);

        for release in [DwgRelease::R2000, DwgRelease::R2010, DwgRelease::R2018] {
            // 1. Verify open_object_frame framing on fixed type 74 AND dynamic class-resolved
            //    raw_type >= 500 ("OLE2FRAME") with exact hdlstream_size padding so the LSB 1 of
            //    unknown=0x03 lands strictly at bit `bitsize - 1`.
            if release.is_r2010_plus() {
                let dyn_classes = [DwgClassDef {
                    class_num: 500,
                    proxy_flags: 0,
                    app_name: "ObjectDBX Classes".to_string(),
                    cpp_name: "AcDbOle2Frame".to_string(),
                    dxf_name: "OLE2FRAME".to_string(),
                    was_zombie: false,
                    item_class_id: 0x01F2,
                }];
                for (raw_ty, cls_slice) in [(74u16, &[][..]), (500u16, &dyn_classes[..])] {
                    let mut obj_w = EntityBitWriter::new();
                    if raw_ty < 256 {
                        obj_w.write_bb(0);
                        obj_w.write_rc(raw_ty as u8);
                    } else {
                        obj_w.write_bb(1);
                        obj_w.write_rc((raw_ty - 0x1F0) as u8);
                    }
                    obj_w.write_rc(0x01);
                    obj_w.write_rc(0x74);
                    obj_w.write_bs(0); // EED size = 0
                    obj_w.write_bs(2); // flag
                    obj_w.write_bs(2); // mode = embedded
                    obj_w.write_bl(ole_blob.len() as u32);
                    obj_w.write_bytes(&ole_blob);
                    obj_w.write_rc(0x03); // unknown = 3 (LSB == 1 right at bitsize - 1!)
                    let data_bits = obj_w.bit_pos;
                    let body = obj_w.finish();
                    let pad_bits = body.len() * 8 - data_bits;

                    let mut record = Vec::new();
                    let sz = body.len();
                    if sz < 0x8000 {
                        record.extend_from_slice(&(sz as u16).to_le_bytes());
                    } else {
                        let lo = ((sz & 0x7FFF) as u16) | 0x8000;
                        let hi = (sz >> 15) as u16;
                        record.extend_from_slice(&lo.to_le_bytes());
                        record.extend_from_slice(&hi.to_le_bytes());
                    }
                    // UMC hdlstream_size = pad_bits so bitsize_u64 == data_bits (bit bitsize-1 == 1!)
                    record.push(pad_bits as u8);
                    record.extend_from_slice(&body);
                    record.extend_from_slice(&[0u8; 2]);
                    let mut opened = open_object_frame(&record, 0, release, cls_slice)
                        .expect("R2010+ OLE2FRAME frame must open cleanly");
                    assert_eq!(opened.kind, DwgObjectKind::Ole2Frame);
                    assert_eq!(opened.bitsize, data_bits);
                    assert!(
                        opened.str_dat.is_none(),
                        "raw_type={raw_ty} ending in unknown=0x03 at bitsize-1 must NOT falsely open R2007+ string stream"
                    );
                    assert_eq!(opened.dat.read_bs().unwrap(), 2);
                    assert_eq!(opened.dat.read_bs().unwrap(), 2);
                    let got_len = opened.dat.read_bl().unwrap() as usize;
                    assert_eq!(got_len, ole_blob.len());
                    let got_blob = opened
                        .dat
                        .read_bytes_capped(got_len, crate::ole::MAX_OLE2_ENTITY_BYTES)
                        .expect("full OLE2FRAME payload must remain intact without truncation");
                    assert_eq!(got_blob, ole_blob);
                    assert_eq!(opened.dat.read_rc().unwrap(), 0x03);
                }
            }

            // 2. Direct decode_ole2frame across R2000, R2010, R2018.
            let mut dw = EntityBitWriter::new();
            dw.write_bs(2);
            dw.write_bs(2);
            dw.write_bl(ole_blob.len() as u32);
            dw.write_bytes(&ole_blob);
            dw.write_rc(0x03);
            let dbits = dw.bit_pos;
            let dbytes = dw.finish();
            let mut frame = RawObjectFrame {
                raw_type: 74,
                kind: DwgObjectKind::Ole2Frame,
                handle: 0x740 + u64::from(release.dwg_version_code()),
                body: &dbytes,
                bitsize: dbits,
                dat: DwgBitReader::with_bit_range(&dbytes, 0, dbits),
                str_dat: None,
                hdl_dat: DwgBitReader::new(&[]),
                eed: Vec::new(),
            };
            let header = ParsedHeader {
                header: crate::ir::CadHeader::default(),
                legacy_encoding: encoding_rs::WINDOWS_1252,
                block_control_handle: 0,
                layer_control_handle: 0,
                style_control_handle: 0,
                ltype_control_handle: 0,
                appid_control_handle: 0,
                block_record_mspace: 0,
                block_record_pspace: 0,
            };
            let classes: Vec<DwgClassDef> = Vec::new();
            let handles = HandleIndex {
                map: HashMap::new(),
                ordered: Vec::new(),
                invalid_offset_count: 0,
            };
            let store = DwgObjectStore::default();
            let container = DwgContainer {
                release,
                maint_version: 0,
                codepage: 30,
                header_section: Vec::new(),
                classes_section: Vec::new(),
                handles_section: Vec::new(),
                objects_section: Vec::new(),
                template_section: Vec::new(),
            };
            let ctx = EntityDecodeContext {
                release,
                legacy_enc: encoding_rs::WINDOWS_1252,
                header: &header,
                classes: &classes,
                handles: &handles,
                container: &container,
                store: &store,
            };
            let hdr = CommonEntityHeader {
                entmode: 2,
                owner_handle: 0,
                xdic_handle: 0,
                next_entity: 0,
                layer_handle: 0,
                ltype_handle: 0,
                ltype_flags: 0,
                color: DwgColorValue::default(),
                ltype_scale: 1.0,
                invisible: false,
                lineweight: CadLineweight::ByLayer,
                preview: Vec::new(),
                after_common_bit_pos: 0,
            };
            let mut rasters = Vec::new();
            let mut defs = BTreeMap::new();
            let mut budget = DecodeBudget::new(None, 10_000, 64 * 1024 * 1024);
            let ent = decode_ole2frame(
                &ctx,
                &mut frame,
                &hdr,
                false,
                "*Model_Space",
                &mut rasters,
                &mut defs,
                &mut budget,
            )
            .expect("decode_ole2frame must not error")
            .expect("decode_ole2frame must produce CadEntity");
            match ent.kind {
                CadEntityKind::Ole2Frame(ole) => {
                    assert!(ole.decoded_ok, "release={release:?}");
                    assert!(ole.has_vector_content, "release={release:?}");
                    assert!(ole.texts.iter().any(|t| t.text == "设备清单"));
                    assert!(ole.texts.iter().any(|t| t.text == "R27_EMF_OK"));
                }
                other => panic!("expected Ole2Frame, got {other:?}"),
            }
        }
    }
}
