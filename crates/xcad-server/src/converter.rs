use std::fmt;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use xcad_core::{
    aci_to_rgba, compute_rte_origin, compute_xcf_checksum, decode_header_and_raw_chunks,
    pack_order_and_flags, read_str, wcs_to_rte, XcfCompression, XcfEntityRecord, XcfHeader,
    XcfLayerRecord, XcfLayoutEntry, XcfLineRecord, XcfMode, XcfScene, XcfSceneHead, XcfStringPool,
    XcfTextRecord, XcfTriRecord, LAYER_FLAG_ACI7, LAYER_FLAG_PLOTTABLE, LAYER_FLAG_VISIBLE,
    LINE_FLAG_ACI7, TRI_FLAG_TRANSLUCENT, XCF_MAGIC,
};

use xcad_dwg_sandbox::{parse_cad_bytes, CadDocument, DwgSandboxConfig, SandboxError};
use xcad_storage::CURRENT_XCF_ENCODER_VERSION;
use xcad_vectorizer::{
    vectorize_document, vectorize_single_layout_bundle_with_encoder_version, VectorizeError,
    VectorizeOptions,
};

/// Output for a single converted CAD layout ready for XCPK storage.
#[derive(Clone, Debug)]
pub struct ConvertedLayout {
    pub name: String,
    pub is_paper: bool,
    pub xcf_raw_bytes: Vec<u8>,
    pub prim_count: u32,
}

/// Output of `DrawingConverter::convert`.
#[derive(Clone, Debug)]
pub struct ConversionOutput {
    pub source_format: String,
    pub layouts: Vec<ConvertedLayout>,
}

/// Single Hilbert spatial tile ready for `vol=2` Zstd persistence.
#[derive(Clone, Debug)]
pub struct ConvertedTile {
    pub tile_id: u16,
    pub hilbert_code: u32,
    pub bbox_rte: [f32; 4],
    pub prim_count: u32,
    pub etag_xxh3: u64,
    pub xcf_raw_bytes: Vec<u8>,
}

/// Complete M2c converted layout bundle (`Compact` or `LOD0` + `TILE_0..K-1` + `search.xcf`).
#[derive(Clone, Debug)]
pub struct ConvertedLayoutBundle {
    pub name: String,
    pub is_paper: bool,
    pub primary_mode: u8,
    pub primary_xcf_raw_bytes: Vec<u8>,
    pub prim_count: u32,
    pub tiles: Vec<ConvertedTile>,
    pub search_xcf_raw_bytes: Option<Vec<u8>>,
}

/// Parsed drawing source prior to layout-level vectorization.
#[derive(Clone, Debug)]
pub enum ParsedDrawing {
    Cad(Arc<CadDocument>),
    PreConverted {
        source_format: String,
        layouts: Vec<ConvertedLayoutBundle>,
        expected_rasters: Vec<String>,
    },
}

/// Error returned by a `DrawingConverter` implementation.
#[derive(Clone, Debug)]
pub enum ConvertError {
    BadInput(String),
    Internal(String),
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadInput(msg) => write!(f, "invalid drawing input: {msg}"),
            Self::Internal(msg) => write!(f, "drawing conversion error: {msg}"),
        }
    }
}

impl std::error::Error for ConvertError {}

/// Pluggable CAD-to-XCF conversion contract (`M1a` synthetic/passthrough, `M1b/M2c` sandbox+vectorizer).
pub trait DrawingConverter: Send + Sync + 'static {
    fn convert(&self, filename: &str, source_path: &Path)
        -> Result<ConversionOutput, ConvertError>;

    /// Parses a source upload from disk into either a normalized `CadDocument` (supporting
    /// incremental per-layout progressive vectorization) or a pre-converted bundle.
    fn parse_source(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ParsedDrawing, ConvertError> {
        let out = self.convert(filename, source_path)?;
        Ok(ParsedDrawing::PreConverted {
            source_format: out.source_format,
            layouts: out
                .layouts
                .into_iter()
                .map(|l| ConvertedLayoutBundle {
                    name: l.name,
                    is_paper: l.is_paper,
                    primary_mode: XcfMode::Compact as u8,
                    primary_xcf_raw_bytes: l.xcf_raw_bytes,
                    prim_count: l.prim_count,
                    tiles: Vec::new(),
                    search_xcf_raw_bytes: None,
                })
                .collect(),
            expected_rasters: Vec::new(),
        })
    }

    /// Parses raw source bytes (used during startup crash recovery from `vol=1` pack slices).
    fn parse_source_bytes(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<ParsedDrawing, ConvertError> {
        if bytes.is_empty() {
            return Err(ConvertError::BadInput(
                "stored source slice is empty".to_string(),
            ));
        }
        let mut tmp = tempfile::NamedTempFile::new().map_err(|e| {
            ConvertError::Internal(format!("failed creating recovery temp file: {e}"))
        })?;
        std::io::Write::write_all(&mut tmp, bytes).map_err(|e| {
            ConvertError::Internal(format!("failed writing recovery temp file: {e}"))
        })?;
        self.parse_source(filename, tmp.path())
    }

    /// Vectorizes a single layout of a parsed `CadDocument` using M2c `VectorizeOptions`.
    fn vectorize_layout(
        &self,
        doc: &CadDocument,
        layout_idx: usize,
        opts: &VectorizeOptions,
    ) -> Result<ConvertedLayoutBundle, ConvertError> {
        let bundle = vectorize_single_layout_bundle_with_encoder_version(
            doc,
            layout_idx,
            opts,
            CURRENT_XCF_ENCODER_VERSION as u16,
        )
        .map_err(|err| match err {
            VectorizeError::BudgetExceeded(m) => ConvertError::BadInput(m),
            VectorizeError::Encode(m) => ConvertError::Internal(m),
        })?;
        Ok(ConvertedLayoutBundle {
            name: bundle.name,
            is_paper: bundle.is_paper,
            primary_mode: bundle.primary_mode as u8,
            primary_xcf_raw_bytes: bundle.primary_xcf_raw_bytes,
            prim_count: bundle.prim_count,
            tiles: bundle
                .tiles
                .into_iter()
                .map(|t| ConvertedTile {
                    tile_id: t.tile_id,
                    hilbert_code: t.hilbert_code,
                    bbox_rte: t.bbox_rte,
                    prim_count: t.prim_count,
                    etag_xxh3: t.etag_xxh3,
                    xcf_raw_bytes: t.xcf_raw_bytes,
                })
                .collect(),
            search_xcf_raw_bytes: Some(bundle.search_xcf_raw_bytes),
        })
    }
}

/// Real M1b/M2c converter combining `xcad-dwg-sandbox` (magic sniff + pure-Rust DXF + pure-Rust DWG)
/// with `xcad-vectorizer` (block expansion, linetypes, SHX/TTF XOR text, viewport baking,
/// progressive LOD0 + Hilbert tiles, `search.xcf`, and `IMG0` raster binding)
/// plus `XCF1` passthrough support.
#[derive(Clone, Debug, Default)]
pub struct SandboxVectorizerConverter {
    pub sandbox_config: DwgSandboxConfig,
}

impl SandboxVectorizerConverter {
    #[must_use]
    pub fn new(sandbox_config: DwgSandboxConfig) -> Self {
        Self { sandbox_config }
    }
}

impl DrawingConverter for SandboxVectorizerConverter {
    fn convert(
        &self,
        _filename: &str,
        source_path: &Path,
    ) -> Result<ConversionOutput, ConvertError> {
        let meta = fs::metadata(source_path)
            .map_err(|e| ConvertError::Internal(format!("failed to stat temp upload: {e}")))?;
        if meta.len() == 0 {
            return Err(ConvertError::BadInput(
                "uploaded drawing file is empty".to_string(),
            ));
        }

        let bytes = fs::read(source_path)
            .map_err(|e| ConvertError::Internal(format!("failed reading uploaded drawing: {e}")))?;

        // Preserve M1a XCF1 passthrough behavior (validates & normalizes to Raw(0) preserving forward chunks).
        if bytes.len() >= 4 && bytes[0..4] == XCF_MAGIC {
            return passthrough_xcf(&bytes);
        }

        // Magic-byte sniffing + pure-Rust DWG / DXF parsing (never relies on filename extension).
        let doc = parse_cad_bytes(&bytes, &self.sandbox_config).map_err(|err| match err {
            SandboxError::UnsupportedFormat(m) | SandboxError::MalformedInput(m) => {
                ConvertError::BadInput(m)
            }
            SandboxError::Timeout(m)
            | SandboxError::MemoryLimitExceeded(m)
            | SandboxError::WasmNotFound(m)
            | SandboxError::WasmRuntime(m)
            | SandboxError::Io(m) => ConvertError::Internal(m),
        })?;

        let source_format = doc.source_format.clone();
        let vectorized = vectorize_document(&doc).map_err(|err| match err {
            VectorizeError::BudgetExceeded(m) => ConvertError::BadInput(m),
            VectorizeError::Encode(m) => ConvertError::Internal(m),
        })?;
        let layouts = vectorized
            .into_iter()
            .map(|lay| ConvertedLayout {
                name: lay.name,
                is_paper: lay.is_paper,
                xcf_raw_bytes: lay.xcf_raw_bytes,
                prim_count: lay.prim_count,
            })
            .collect();

        Ok(ConversionOutput {
            source_format,
            layouts,
        })
    }

    fn parse_source(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ParsedDrawing, ConvertError> {
        let meta = fs::metadata(source_path)
            .map_err(|e| ConvertError::Internal(format!("failed to stat temp upload: {e}")))?;
        if meta.len() == 0 {
            return Err(ConvertError::BadInput(
                "uploaded drawing file is empty".to_string(),
            ));
        }
        let bytes = fs::read(source_path)
            .map_err(|e| ConvertError::Internal(format!("failed reading uploaded drawing: {e}")))?;
        self.parse_source_bytes(filename, &bytes)
    }

    fn parse_source_bytes(
        &self,
        _filename: &str,
        bytes: &[u8],
    ) -> Result<ParsedDrawing, ConvertError> {
        if bytes.is_empty() {
            return Err(ConvertError::BadInput(
                "uploaded drawing file is empty".to_string(),
            ));
        }
        if bytes.len() >= 4 && bytes[0..4] == XCF_MAGIC {
            let (mode, expected_rasters, out) = passthrough_xcf_with_meta(bytes)?;
            return Ok(ParsedDrawing::PreConverted {
                source_format: out.source_format,
                layouts: out
                    .layouts
                    .into_iter()
                    .map(|l| ConvertedLayoutBundle {
                        name: l.name,
                        is_paper: l.is_paper,
                        primary_mode: mode as u8,
                        primary_xcf_raw_bytes: l.xcf_raw_bytes,
                        prim_count: l.prim_count,
                        tiles: Vec::new(),
                        search_xcf_raw_bytes: None,
                    })
                    .collect(),
                expected_rasters,
            });
        }

        let doc = parse_cad_bytes(bytes, &self.sandbox_config).map_err(|err| match err {
            SandboxError::UnsupportedFormat(m) | SandboxError::MalformedInput(m) => {
                ConvertError::BadInput(m)
            }
            SandboxError::Timeout(m)
            | SandboxError::MemoryLimitExceeded(m)
            | SandboxError::WasmNotFound(m)
            | SandboxError::WasmRuntime(m)
            | SandboxError::Io(m) => ConvertError::Internal(m),
        })?;
        Ok(ParsedDrawing::Cad(Arc::new(doc)))
    }
}

fn passthrough_xcf(bytes: &[u8]) -> Result<ConversionOutput, ConvertError> {
    let (_, _, out) = passthrough_xcf_with_meta(bytes)?;
    Ok(out)
}

fn passthrough_xcf_with_meta(
    bytes: &[u8],
) -> Result<(XcfMode, Vec<String>, ConversionOutput), ConvertError> {
    let (hdr, scene) = XcfScene::decode(bytes)
        .map_err(|e| ConvertError::BadInput(format!("malformed XCF1 stream: {e}")))?;
    let (_, raw_chunks) = decode_header_and_raw_chunks(bytes)
        .map_err(|e| ConvertError::BadInput(format!("malformed XCF1 chunks: {e}")))?;
    let mode = hdr
        .mode()
        .map_err(|e| ConvertError::BadInput(format!("invalid XCF mode: {e}")))?;
    if mode != XcfMode::Compact {
        return Err(ConvertError::BadInput(format!(
            "single-file XCF1 upload requires Compact mode (got {mode:?})"
        )));
    }

    let mut raw_hdr = hdr;
    raw_hdr.mode_flags = XcfHeader::pack_mode_flags(mode, XcfCompression::Raw);
    raw_hdr.checksum_xxh3 = compute_xcf_checksum(&raw_hdr, &raw_chunks);

    let mut xcf_raw = Vec::with_capacity(core::mem::size_of::<XcfHeader>() + raw_chunks.len());
    xcf_raw.extend_from_slice(bytemuck::bytes_of(&raw_hdr));
    xcf_raw.extend_from_slice(&raw_chunks);

    let layout_name = scene
        .layouts
        .first()
        .and_then(|lay| read_str(&scene.strings, lay.name_off, lay.name_len).ok())
        .filter(|name| !name.is_empty())
        .unwrap_or("Model")
        .to_string();
    let prim_count = u32::try_from(
        scene.lines.len() + scene.tris.len() + scene.texts.len() + scene.images.len(),
    )
    .unwrap_or(u32::MAX);

    let mut expected_set = std::collections::BTreeSet::new();
    for img in &scene.images {
        if let Ok(raw_name) = read_str(&scene.strings, img.name_off, img.name_len) {
            let norm = xcad_vectorizer::normalize_raster_basename(raw_name);
            if !norm.is_empty() {
                expected_set.insert(norm);
            }
        }
    }
    let expected_rasters: Vec<String> = expected_set.into_iter().collect();

    Ok((
        mode,
        expected_rasters,
        ConversionOutput {
            source_format: "xcf".to_string(),
            layouts: vec![ConvertedLayout {
                name: layout_name,
                is_paper: scene.head.layout_kind != 0,
                xcf_raw_bytes: xcf_raw,
                prim_count,
            }],
        },
    ))
}

/// M1a synthetic & XCF-passthrough converter producing valid `XCF v1` `Raw(0)` streams.
#[derive(Clone, Debug, Default)]
pub struct SyntheticConverter;

impl DrawingConverter for SyntheticConverter {
    fn convert(
        &self,
        filename: &str,
        source_path: &Path,
    ) -> Result<ConversionOutput, ConvertError> {
        let meta = fs::metadata(source_path)
            .map_err(|e| ConvertError::Internal(format!("failed to stat temp upload: {e}")))?;
        if meta.len() == 0 {
            return Err(ConvertError::BadInput(
                "uploaded drawing file is empty".to_string(),
            ));
        }

        // Read only an 8-byte header probe first to avoid loading large non-XCF files into RAM.
        let mut probe_buf = [0u8; 8];
        let probe_len = {
            let mut file = File::open(source_path)
                .map_err(|e| ConvertError::Internal(format!("failed to open temp upload: {e}")))?;
            file.read(&mut probe_buf).map_err(|e| {
                ConvertError::Internal(format!("failed to sniff temp upload header: {e}"))
            })?
        };
        let header_probe = &probe_buf[..probe_len];

        // Passthrough mode: if the uploaded payload starts with XCF1 magic, validate and normalize to Raw(0)
        // while preserving any unrecognized forward-compatible chunks verbatim.
        if header_probe.len() >= 4 && header_probe[0..4] == XCF_MAGIC {
            let bytes = fs::read(source_path)
                .map_err(|e| ConvertError::Internal(format!("failed to read XCF upload: {e}")))?;
            let (hdr, scene) = XcfScene::decode(&bytes)
                .map_err(|e| ConvertError::BadInput(format!("malformed XCF1 stream: {e}")))?;
            let (_, raw_chunks) = decode_header_and_raw_chunks(&bytes)
                .map_err(|e| ConvertError::BadInput(format!("malformed XCF1 chunks: {e}")))?;
            let mode = hdr
                .mode()
                .map_err(|e| ConvertError::BadInput(format!("invalid XCF mode: {e}")))?;

            let mut raw_hdr = hdr;
            raw_hdr.mode_flags = XcfHeader::pack_mode_flags(mode, XcfCompression::Raw);
            raw_hdr.checksum_xxh3 = compute_xcf_checksum(&raw_hdr, &raw_chunks);

            let mut xcf_raw =
                Vec::with_capacity(core::mem::size_of::<XcfHeader>() + raw_chunks.len());
            xcf_raw.extend_from_slice(bytemuck::bytes_of(&raw_hdr));
            xcf_raw.extend_from_slice(&raw_chunks);

            let layout_name = scene
                .layouts
                .first()
                .and_then(|lay| read_str(&scene.strings, lay.name_off, lay.name_len).ok())
                .filter(|name| !name.is_empty())
                .unwrap_or("Model")
                .to_string();
            let prim_count =
                u32::try_from(scene.lines.len() + scene.tris.len() + scene.texts.len())
                    .unwrap_or(u32::MAX);
            return Ok(ConversionOutput {
                source_format: "xcf".to_string(),
                layouts: vec![ConvertedLayout {
                    name: layout_name,
                    is_paper: scene.head.layout_kind != 0,
                    xcf_raw_bytes: xcf_raw,
                    prim_count,
                }],
            });
        }

        let source_format = detect_format_label(filename, header_probe);
        let extents = [0.0, 0.0, 1000.0, 600.0];
        let origin = compute_rte_origin(extents);

        let mut pool = XcfStringPool::new();
        let (model_off, model_len) = pool
            .push("Model")
            .map_err(|e| ConvertError::Internal(e.to_string()))?;
        let (lyr0_off, lyr0_len) = pool
            .push("0")
            .map_err(|e| ConvertError::Internal(e.to_string()))?;
        let (lyr1_off, lyr1_len) = pool
            .push("A-WALL")
            .map_err(|e| ConvertError::Internal(e.to_string()))?;
        let (txt_off, txt_len) = pool
            .push(filename)
            .map_err(|e| ConvertError::Internal(e.to_string()))?;
        let (font_off, font_len) = pool
            .push("NotoSansCJK")
            .map_err(|e| ConvertError::Internal(e.to_string()))?;

        let p00 = wcs_to_rte([0.0, 0.0], origin);
        let p10 = wcs_to_rte([1000.0, 0.0], origin);
        let p11 = wcs_to_rte([1000.0, 600.0], origin);
        let p01 = wcs_to_rte([0.0, 600.0], origin);

        let wall_rgba = aci_to_rgba(1, 255);
        let lines = vec![
            XcfLineRecord {
                p0: p00,
                p1: p10,
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                viewport_id: 0,
                lwt_01mm: 25,
                order_and_flags: pack_order_and_flags(1, LINE_FLAG_ACI7),
                entity_idx: 0,
            },
            XcfLineRecord {
                p0: p10,
                p1: p11,
                rgba: wall_rgba,
                layer_id: 1,
                viewport_id: 0,
                lwt_01mm: 35,
                order_and_flags: pack_order_and_flags(2, 0),
                entity_idx: 1,
            },
            XcfLineRecord {
                p0: p11,
                p1: p01,
                rgba: wall_rgba,
                layer_id: 1,
                viewport_id: 0,
                lwt_01mm: 35,
                order_and_flags: pack_order_and_flags(3, 0),
                entity_idx: 2,
            },
            XcfLineRecord {
                p0: p01,
                p1: p00,
                rgba: [255, 255, 255, 255],
                layer_id: 0,
                viewport_id: 0,
                lwt_01mm: 25,
                order_and_flags: pack_order_and_flags(4, LINE_FLAG_ACI7),
                entity_idx: 3,
            },
        ];

        let t0 = wcs_to_rte([100.0, 100.0], origin);
        let t1 = wcs_to_rte([300.0, 100.0], origin);
        let t2 = wcs_to_rte([200.0, 260.0], origin);
        let tris = vec![XcfTriRecord {
            v0: t0,
            v1: t1,
            v2: t2,
            rgba: aci_to_rgba(4, 180),
            layer_id: 1,
            viewport_id: 0,
            reserved: 0,
            order_and_flags: pack_order_and_flags(5, TRI_FLAG_TRANSLUCENT),
            entity_idx: 4,
        }];

        let text_anchor = wcs_to_rte([120.0, 420.0], origin);
        let texts = vec![XcfTextRecord {
            anchor_rte: text_anchor,
            basis_u: [24.0, 0.0],
            basis_v: [0.0, 24.0],
            rgba: aci_to_rgba(2, 255),
            layer_id: 0,
            viewport_id: 0,
            decor_flags: 0,
            order_and_flags: pack_order_and_flags(6, 0),
            text_off: txt_off,
            text_len: txt_len,
            font_off,
            font_len,
            entity_idx: 5,
        }];

        let entities = vec![
            XcfEntityRecord {
                handle: 1,
                bbox_rte: [p00[0], p00[1], p10[0], p10[1]],
                geom_hash32: 0x0001_0001,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 2,
                bbox_rte: [p10[0], p10[1], p11[0], p11[1]],
                geom_hash32: 0x0001_0002,
                layer_id: 1,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 3,
                bbox_rte: [p01[0], p01[1], p11[0], p11[1]],
                geom_hash32: 0x0001_0003,
                layer_id: 1,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 4,
                bbox_rte: [p00[0], p00[1], p01[0], p01[1]],
                geom_hash32: 0x0001_0004,
                layer_id: 0,
                entity_kind: 1,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 5,
                bbox_rte: [t0[0], t0[1], t1[0], t2[1]],
                geom_hash32: 0x0002_0005,
                layer_id: 1,
                entity_kind: 2,
                viewport_id: 0,
            },
            XcfEntityRecord {
                handle: 6,
                bbox_rte: [
                    text_anchor[0],
                    text_anchor[1],
                    text_anchor[0] + 240.0,
                    text_anchor[1] + 24.0,
                ],
                geom_hash32: 0x0003_0006,
                layer_id: 0,
                entity_kind: 3,
                viewport_id: 0,
            },
        ];

        let prim_count = (lines.len() + tris.len() + texts.len()) as u32;
        let scene = XcfScene {
            head: XcfSceneHead {
                wcs_extents: extents,
                origin_f64: origin,
                ltscale: 1.0,
                ins_units: 4,
                measurement: 1,
                layout_kind: 0,
                psltscale: 1,
                bg_hint: 0,
                reserved: [0; 6],
            },
            strings: pool.into_bytes(),
            layouts: vec![XcfLayoutEntry {
                extents_f64: extents,
                name_off: model_off,
                name_len: model_len,
                prim_count,
                layout_id: 0,
                is_paper: 0,
                flags: 0,
            }],
            layers: vec![
                XcfLayerRecord {
                    name_off: lyr0_off,
                    name_len: lyr0_len,
                    prim_count: 3,
                    rgba: [255, 255, 255, 255],
                    layer_id: 0,
                    flags: LAYER_FLAG_VISIBLE | LAYER_FLAG_PLOTTABLE | LAYER_FLAG_ACI7,
                    default_lwt_01mm: 25,
                    aci_index: 7,
                    reserved: [0; 2],
                },
                XcfLayerRecord {
                    name_off: lyr1_off,
                    name_len: lyr1_len,
                    prim_count: 3,
                    rgba: wall_rgba,
                    layer_id: 1,
                    flags: LAYER_FLAG_VISIBLE | LAYER_FLAG_PLOTTABLE,
                    default_lwt_01mm: 35,
                    aci_index: 1,
                    reserved: [0; 2],
                },
            ],
            viewports: Vec::new(),
            clip_verts: Vec::new(),
            lines,
            tris,
            texts,
            entities,
            images: Vec::new(),
            tiles: Vec::new(),
            search_runs: Vec::new(),
            char_boxes: Vec::new(),
        };

        let xcf_raw = scene
            .encode(XcfMode::Compact, XcfCompression::Raw)
            .map_err(|e| ConvertError::Internal(format!("failed to encode synthetic XCF: {e}")))?;

        Ok(ConversionOutput {
            source_format,
            layouts: vec![ConvertedLayout {
                name: "Model".to_string(),
                is_paper: false,
                xcf_raw_bytes: xcf_raw,
                prim_count,
            }],
        })
    }
}

fn detect_format_label(filename: &str, bytes: &[u8]) -> String {
    if bytes.len() >= 6 && &bytes[0..4] == b"AC10" {
        return "dwg".to_string();
    }
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".dwg") {
        "dwg".to_string()
    } else if lower.ends_with(".dxf") {
        "dxf".to_string()
    } else {
        "cad".to_string()
    }
}
