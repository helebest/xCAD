use image::imageops::FilterType;
use image::{GenericImageView, ImageFormat, ImageReader, Limits};
use std::fmt;
use std::io::Cursor;
use unicode_normalization::UnicodeNormalization;
use xxhash_rust::xxh3::xxh3_64;

/// Maximum number of companion raster images accepted in a single multipart request.
pub const MAX_COMPANION_IMAGES: usize = 64;
/// Maximum raw upload size for a single companion raster image (32 MiB).
pub const MAX_COMPANION_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum allowed decoded pixel width or height before rejecting as an image bomb.
pub const MAX_RASTER_DECODE_DIM: u32 = 16_384;
/// Maximum decoder heap allocation limit (256 MiB).
pub const MAX_RASTER_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum stored raster dimension; larger valid images are downscaled proportionally to PNG.
pub const MAX_RASTER_STORED_DIM: u32 = 4_096;

/// Validated, normalized companion raster image ready for `vol=4` (`VolumeKind::RASTER`) persistence.
#[derive(Clone, Debug)]
pub struct NormalizedRaster {
    pub normalized_basename: String,
    pub asset_hash64: u64,
    pub mime_type: &'static str,
    pub width: u32,
    pub height: u32,
    pub stored_bytes: Vec<u8>,
}

/// Errors produced when validating or normalizing an uploaded companion raster image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RasterError {
    BadRequest(String),
    PayloadTooLarge(String),
}

impl fmt::Display for RasterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest(msg) | Self::PayloadTooLarge(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for RasterError {}

/// Canonical basename normalizer shared across `IMAGEDEF` matching and HTTP raster uploads:
/// splits on `/` and `\`, takes the final non-empty segment, applies Unicode NFC, and lowercases.
#[must_use]
pub fn normalize_basename(raw_path: &str) -> String {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let last_seg = trimmed
        .split(['/', '\\'])
        .rfind(|seg| !seg.trim().is_empty())
        .unwrap_or("")
        .trim();
    if last_seg.is_empty() {
        return String::new();
    }
    last_seg.nfc().collect::<String>().to_lowercase()
}

/// Returns `true` if the filename extension matches a supported Phase-1 companion raster format.
#[must_use]
pub fn is_supported_raster_extension(filename: &str) -> bool {
    let lower = normalize_basename(filename);
    [".png", ".jpg", ".jpeg", ".bmp", ".gif"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

/// Returns `true` if `bytes` starts with a supported raster magic header (PNG, JPEG, GIF, or BMP).
#[must_use]
pub fn has_supported_raster_magic(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || bytes.starts_with(b"BM")
}

/// Decodes an uploaded companion raster image under strict `image::Limits`, proportionally
/// downscaling images exceeding `4096 px` to PNG while preserving valid `<= 4096 px`
/// PNG/JPEG/GIF/BMP payloads.
pub fn normalize_raster_upload(
    filename: &str,
    raw_bytes: &[u8],
) -> Result<NormalizedRaster, RasterError> {
    let normalized_basename = normalize_basename(filename);
    if normalized_basename.is_empty() {
        return Err(RasterError::BadRequest(
            "companion image must have a non-empty filename".to_string(),
        ));
    }
    if raw_bytes.is_empty() {
        return Err(RasterError::BadRequest(format!(
            "companion image '{normalized_basename}' is empty"
        )));
    }
    if raw_bytes.len() as u64 > MAX_COMPANION_IMAGE_BYTES {
        return Err(RasterError::PayloadTooLarge(format!(
            "companion image '{normalized_basename}' exceeds 32 MiB limit"
        )));
    }

    let mut reader = ImageReader::new(Cursor::new(raw_bytes))
        .with_guessed_format()
        .map_err(|e| {
            RasterError::BadRequest(format!(
                "failed sniffing image format for '{normalized_basename}': {e}"
            ))
        })?;

    let fmt = reader.format().ok_or_else(|| {
        RasterError::BadRequest(format!(
            "unsupported or unrecognized raster format for '{normalized_basename}'"
        ))
    })?;

    let orig_mime = match fmt {
        ImageFormat::Png => "image/png",
        ImageFormat::Jpeg => "image/jpeg",
        ImageFormat::Gif => "image/gif",
        ImageFormat::Bmp => "image/bmp",
        _ => {
            return Err(RasterError::BadRequest(format!(
                "unsupported raster format '{fmt:?}' for '{normalized_basename}'; expected PNG/JPEG/GIF/BMP"
            )));
        }
    };

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_RASTER_DECODE_DIM);
    limits.max_image_height = Some(MAX_RASTER_DECODE_DIM);
    limits.max_alloc = Some(MAX_RASTER_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let decoded = reader.decode().map_err(|e| {
        RasterError::BadRequest(format!(
            "failed decoding companion image '{normalized_basename}' within safety limits: {e}"
        ))
    })?;
    let (w, h) = decoded.dimensions();
    if w == 0 || h == 0 {
        return Err(RasterError::BadRequest(format!(
            "companion image '{normalized_basename}' has zero dimension"
        )));
    }

    let (stored_bytes, mime_type, final_w, final_h) =
        if w > MAX_RASTER_STORED_DIM || h > MAX_RASTER_STORED_DIM {
            let resized = decoded.resize(
                MAX_RASTER_STORED_DIM,
                MAX_RASTER_STORED_DIM,
                FilterType::Triangle,
            );
            let (rw, rh) = resized.dimensions();
            let mut png_out = Cursor::new(Vec::new());
            resized
                .write_to(&mut png_out, ImageFormat::Png)
                .map_err(|e| {
                    RasterError::BadRequest(format!(
                        "failed encoding downscaled PNG for '{normalized_basename}': {e}"
                    ))
                })?;
            (png_out.into_inner(), "image/png", rw, rh)
        } else {
            (raw_bytes.to_vec(), orig_mime, w, h)
        };

    // Never emit 0 because IMG0 uses asset_hash64 == 0 as the sentinel for unbound images.
    let asset_hash64 = match xxh3_64(&stored_bytes) {
        0 => 1,
        h => h,
    };

    Ok(NormalizedRaster {
        normalized_basename,
        asset_hash64,
        mime_type,
        width: final_w,
        height: final_h,
        stored_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn normalize_basename_matches_vectorizer_for_paths_and_unicode_nfc() {
        let cases = [
            r"C:\Projects\Site\Cafe\u{0301}_Plan.PNG",
            "C:\\Projects\\Site\\Cafe\u{0301}_Plan.PNG",
            "/mnt/data/Caf\u{00e9}_Plan.png",
            "  SubDir\\平面图_A1.JPG  ",
            "",
        ];
        for raw in cases {
            assert_eq!(
                normalize_basename(raw),
                xcad_vectorizer::normalize_raster_basename(raw)
            );
        }
        assert_eq!(
            normalize_basename("C:\\Site\\Cafe\u{0301}_Plan.PNG"),
            normalize_basename("/other/Caf\u{00e9}_Plan.png")
        );
    }

    #[test]
    fn downscales_images_over_4096_px_and_rejects_image_dimension_bombs() {
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(4500, 90, Rgba([10, 20, 30, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        let norm = normalize_raster_upload("Wide_Map.PNG", &buf.into_inner()).unwrap();
        assert_eq!(norm.normalized_basename, "wide_map.png");
        assert_eq!(norm.mime_type, "image/png");
        assert_eq!(norm.width, 4096);
        assert!(norm.height <= 90 && norm.height > 0);
        assert_ne!(norm.asset_hash64, 0);

        // Valid 16385x1 PNG (> MAX_RASTER_DECODE_DIM = 16384) must be rejected by image::Limits.
        let wide_bomb: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_pixel(16_385, 1, Rgba([1, 2, 3, 255]));
        let mut bomb_buf = Cursor::new(Vec::new());
        wide_bomb.write_to(&mut bomb_buf, ImageFormat::Png).unwrap();
        let err = normalize_raster_upload("bomb.png", &bomb_buf.into_inner()).unwrap_err();
        assert!(
            matches!(err, RasterError::BadRequest(ref m) if m.contains("safety limits")),
            "expected image::Limits rejection, got {err:?}"
        );
    }
}
