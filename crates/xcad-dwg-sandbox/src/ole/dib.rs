//! Pure-Rust `#![forbid(unsafe_code)]` DIB-to-BMP synthesizer and embedded raster sniffer.
//!
//! Converts headerless Windows Device-Independent Bitmaps (`BITMAPCOREHEADER` /
//! `BITMAPINFOHEADER` / `V4` / `V5`) into complete `"BM"` BMP files with exact `bfOffBits`,
//! and passes through valid PNG, JPEG, GIF, and BMP payloads unchanged.

/// Maximum allowed raster width or height for extracted embedded OLE images.
pub const MAX_OLE_RASTER_DIM: u32 = 16_384;
/// Maximum allowed byte length for a single extracted embedded raster (`32 MiB`).
pub const MAX_OLE_RASTER_BYTES: usize = 32 * 1024 * 1024;

/// Decoded embedded raster payload ready for `CadEmbeddedRaster` registration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractedRaster {
    pub ext: &'static str,
    pub width: u32,
    pub height: u32,
    pub raw_bytes: Vec<u8>,
}

#[inline]
fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

#[inline]
fn read_u16_be(buf: &[u8], off: usize) -> Option<u16> {
    let s = buf.get(off..off + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}

#[inline]
fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn read_i32_le(buf: &[u8], off: usize) -> Option<i32> {
    let s = buf.get(off..off + 4)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[inline]
fn read_u32_be(buf: &[u8], off: usize) -> Option<u32> {
    let s = buf.get(off..off + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// Fast check whether `bytes` starts with PNG, JPEG, GIF, BMP, or a valid headerless DIB.
#[must_use]
pub fn looks_like_raster_or_dib(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_OLE_RASTER_BYTES {
        return false;
    }
    bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
        || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"BM") && bytes.len() >= 26)
        || parse_dib_header(bytes).is_some()
}

/// Extracts and validates an embedded raster image (PNG, JPEG, GIF, BMP, or raw DIB -> BMP).
#[must_use]
pub fn extract_raster_from_bytes(bytes: &[u8]) -> Option<ExtractedRaster> {
    if bytes.is_empty() || bytes.len() > MAX_OLE_RASTER_BYTES {
        return None;
    }
    // 1. PNG
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) && bytes.len() >= 24 {
        let w = read_u32_be(bytes, 16)?;
        let h = read_u32_be(bytes, 20)?;
        if (1..=MAX_OLE_RASTER_DIM).contains(&w) && (1..=MAX_OLE_RASTER_DIM).contains(&h) {
            return Some(ExtractedRaster {
                ext: "png",
                width: w,
                height: h,
                raw_bytes: bytes.to_vec(),
            });
        }
        return None;
    }
    // 2. JPEG
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) && bytes.len() >= 16 {
        let (w, h) = sniff_jpeg_dims(bytes)?;
        if (1..=MAX_OLE_RASTER_DIM).contains(&w) && (1..=MAX_OLE_RASTER_DIM).contains(&h) {
            return Some(ExtractedRaster {
                ext: "jpg",
                width: w,
                height: h,
                raw_bytes: bytes.to_vec(),
            });
        }
        return None;
    }
    // 3. GIF
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.len() >= 14 {
        let w = u32::from(read_u16_le(bytes, 6)?);
        let h = u32::from(read_u16_le(bytes, 8)?);
        if (1..=MAX_OLE_RASTER_DIM).contains(&w) && (1..=MAX_OLE_RASTER_DIM).contains(&h) {
            return Some(ExtractedRaster {
                ext: "gif",
                width: w,
                height: h,
                raw_bytes: bytes.to_vec(),
            });
        }
        return None;
    }
    // 4. BMP (with 14-byte BITMAPFILEHEADER)
    if bytes.starts_with(b"BM") && bytes.len() >= 26 {
        let info = parse_dib_header(&bytes[14..])?;
        return Some(ExtractedRaster {
            ext: "bmp",
            width: info.width,
            height: info.height,
            raw_bytes: bytes.to_vec(),
        });
    }
    // 5. Headerless DIB (`BITMAPINFOHEADER` / `BITMAPCOREHEADER`) -> wrap in 14-byte `"BM"` header.
    dib_to_bmp(bytes)
}

#[derive(Clone, Copy, Debug)]
struct DibHeaderInfo {
    width: u32,
    height: u32,
    pixel_offset_in_dib: usize,
}

fn parse_dib_header(dib: &[u8]) -> Option<DibHeaderInfo> {
    if dib.len() < 12 {
        return None;
    }
    let bi_size = read_u32_le(dib, 0)?;
    if bi_size == 12 {
        // OS/2 BITMAPCOREHEADER
        let w = u32::from(read_u16_le(dib, 4)?);
        let h = u32::from(read_u16_le(dib, 6)?);
        let planes = read_u16_le(dib, 8)?;
        let bpp = read_u16_le(dib, 10)?;
        if planes != 1
            || !(1..=MAX_OLE_RASTER_DIM).contains(&w)
            || !(1..=MAX_OLE_RASTER_DIM).contains(&h)
            || !matches!(bpp, 1 | 4 | 8 | 24)
        {
            return None;
        }
        let palette_bytes = if bpp <= 8 {
            (1usize << bpp).saturating_mul(3)
        } else {
            0
        };
        let pixel_offset = 12usize.checked_add(palette_bytes)?;
        if dib.len() <= pixel_offset {
            return None;
        }
        return Some(DibHeaderInfo {
            width: w,
            height: h,
            pixel_offset_in_dib: pixel_offset,
        });
    }

    // Windows BITMAPINFOHEADER (40) / V2 (52) / V3 (56) / V4 (108) / V5 (124)
    if !(40..=124).contains(&bi_size) || dib.len() < bi_size as usize {
        return None;
    }
    let raw_w = read_i32_le(dib, 4)?;
    let raw_h = read_i32_le(dib, 8)?;
    let planes = read_u16_le(dib, 12)?;
    let bpp = read_u16_le(dib, 14)?;
    let compression = read_u32_le(dib, 16)?;
    let clr_used = read_u32_le(dib, 32)?;

    if planes != 1 || raw_w <= 0 || raw_h == 0 || raw_h == i32::MIN {
        return None;
    }
    let w = raw_w as u32;
    let h = raw_h.unsigned_abs();
    if !(1..=MAX_OLE_RASTER_DIM).contains(&w) || !(1..=MAX_OLE_RASTER_DIM).contains(&h) {
        return None;
    }
    if !matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    // BI_RGB=0, BI_RLE8=1, BI_RLE4=2, BI_BITFIELDS=3
    if compression > 3 {
        return None;
    }

    let palette_entries: usize = if clr_used > 0 {
        (clr_used as usize).min(256)
    } else if bpp <= 8 {
        1usize << bpp
    } else {
        0
    };
    let bitfield_mask_bytes: usize =
        if bi_size == 40 && compression == 3 && (bpp == 16 || bpp == 32) {
            12
        } else {
            0
        };
    let pixel_offset = (bi_size as usize)
        .checked_add(palette_entries.saturating_mul(4))?
        .checked_add(bitfield_mask_bytes)?;
    if dib.len() <= pixel_offset {
        return None;
    }
    Some(DibHeaderInfo {
        width: w,
        height: h,
        pixel_offset_in_dib: pixel_offset,
    })
}

/// Wraps a headerless DIB (`BITMAPINFOHEADER` / `BITMAPCOREHEADER`) in a 14-byte `"BM"` BMP header.
#[must_use]
pub fn dib_to_bmp(dib: &[u8]) -> Option<ExtractedRaster> {
    if dib.len().saturating_add(14) > MAX_OLE_RASTER_BYTES {
        return None;
    }
    let info = parse_dib_header(dib)?;
    let file_size = u32::try_from(14usize.checked_add(dib.len())?).ok()?;
    let bf_off_bits = u32::try_from(14usize.checked_add(info.pixel_offset_in_dib)?).ok()?;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&bf_off_bits.to_le_bytes());
    out.extend_from_slice(dib);
    Some(ExtractedRaster {
        ext: "bmp",
        width: info.width,
        height: info.height,
        raw_bytes: out,
    })
}

/// Combines separate `BITMAPINFO` (`bmi`) and pixel (`bits`) slices (as stored in EMF
/// `EMR_STRETCHDIBITS` / `EMR_BITBLT`) into a valid `"BM"` BMP image.
#[must_use]
pub fn dib_parts_to_bmp(bmi: &[u8], bits: &[u8]) -> Option<ExtractedRaster> {
    if bmi.len() < 12 || bits.is_empty() {
        return None;
    }
    let total = bmi.len().checked_add(bits.len())?;
    if total.saturating_add(14) > MAX_OLE_RASTER_BYTES {
        return None;
    }
    let mut combined = Vec::with_capacity(total);
    combined.extend_from_slice(bmi);
    combined.extend_from_slice(bits);
    dib_to_bmp(&combined)
}

fn sniff_jpeg_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        while i < bytes.len() && bytes[i] == 0xFF {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let marker = bytes[i];
        i += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        let seg_len = usize::from(read_u16_be(bytes, i)?);
        if seg_len < 2 || i + seg_len > bytes.len() {
            return None;
        }
        if matches!(
            marker,
            0xC0 | 0xC1
                | 0xC2
                | 0xC3
                | 0xC5
                | 0xC6
                | 0xC7
                | 0xC9
                | 0xCA
                | 0xCB
                | 0xCD
                | 0xCE
                | 0xCF
        ) && seg_len >= 7
        {
            let h = u32::from(read_u16_be(bytes, i + 3)?);
            let w = u32::from(read_u16_be(bytes, i + 5)?);
            return Some((w, h));
        }
        i += seg_len;
    }
    None
}

#[cfg(test)]
pub(crate) fn build_test_dib_24bpp(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let stride = (width as usize * 3).div_ceil(4) * 4;
    let img_bytes = stride * height as usize;
    let mut dib = Vec::with_capacity(40 + img_bytes);
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(width as i32).to_le_bytes());
    dib.extend_from_slice(&(height as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes()); // planes
    dib.extend_from_slice(&24u16.to_le_bytes()); // bpp
    dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    dib.extend_from_slice(&(img_bytes as u32).to_le_bytes());
    dib.extend_from_slice(&2835i32.to_le_bytes());
    dib.extend_from_slice(&2835i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..height {
        let mut row = vec![0u8; stride];
        for x in 0..width as usize {
            row[x * 3] = rgb[2]; // B
            row[x * 3 + 1] = rgb[1]; // G
            row[x * 3 + 2] = rgb[0]; // R
        }
        dib.extend_from_slice(&row);
    }
    dib
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dib_24bpp_synthesizes_valid_bm_header_with_exact_bfoffbits() {
        let dib = build_test_dib_24bpp(8, 6, [255, 128, 0]);
        let bmp = extract_raster_from_bytes(&dib).expect("24bpp DIB must convert to BMP");
        assert_eq!(bmp.ext, "bmp");
        assert_eq!((bmp.width, bmp.height), (8, 6));
        assert_eq!(&bmp.raw_bytes[0..2], b"BM");
        assert_eq!(
            u32::from_le_bytes(bmp.raw_bytes[2..6].try_into().unwrap()) as usize,
            14 + dib.len()
        );
        assert_eq!(
            u32::from_le_bytes(bmp.raw_bytes[10..14].try_into().unwrap()),
            54
        );
    }

    #[test]
    fn dib_8bpp_palette_and_16bpp_bitfields_compute_exact_bfoffbits() {
        // 8-bpp with 16-entry explicit palette: bfOffBits = 14 + 40 + 16*4 = 118
        let mut dib8 = vec![0u8; 40 + 16 * 4 + 16];
        dib8[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib8[4..8].copy_from_slice(&4i32.to_le_bytes());
        dib8[8..12].copy_from_slice(&4i32.to_le_bytes());
        dib8[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib8[14..16].copy_from_slice(&8u16.to_le_bytes());
        dib8[32..36].copy_from_slice(&16u32.to_le_bytes()); // biClrUsed = 16
        let bmp8 = dib_to_bmp(&dib8).expect("8bpp DIB");
        assert_eq!(
            u32::from_le_bytes(bmp8.raw_bytes[10..14].try_into().unwrap()),
            118
        );

        // 16-bpp BI_BITFIELDS (compression=3): bfOffBits = 14 + 40 + 12 = 66
        let mut dib16 = vec![0u8; 40 + 12 + 32];
        dib16[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib16[4..8].copy_from_slice(&4i32.to_le_bytes());
        dib16[8..12].copy_from_slice(&4i32.to_le_bytes());
        dib16[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib16[14..16].copy_from_slice(&16u16.to_le_bytes());
        dib16[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
        let bmp16 = dib_to_bmp(&dib16).expect("16bpp BI_BITFIELDS DIB");
        assert_eq!(
            u32::from_le_bytes(bmp16.raw_bytes[10..14].try_into().unwrap()),
            66
        );
    }

    #[test]
    fn direct_bmp_and_png_passthrough_preserve_dimensions() {
        let dib = build_test_dib_24bpp(16, 12, [10, 20, 30]);
        let bmp = dib_to_bmp(&dib).unwrap();
        let pass = extract_raster_from_bytes(&bmp.raw_bytes).expect("direct BMP passthrough");
        assert_eq!((pass.width, pass.height), (16, 12));
        assert_eq!(pass.raw_bytes, bmp.raw_bytes);

        // Minimal PNG signature + IHDR dimensions (32 x 24)
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&32u32.to_be_bytes());
        png.extend_from_slice(&24u32.to_be_bytes());
        png.extend_from_slice(&[8, 2, 0, 0, 0]);
        let png_out = extract_raster_from_bytes(&png).expect("PNG sniff");
        assert_eq!(png_out.ext, "png");
        assert_eq!((png_out.width, png_out.height), (32, 24));
    }
}
