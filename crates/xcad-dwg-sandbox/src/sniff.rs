//! Magic-byte container sniffer for CAD files (never relies on filename extensions).

/// Detected byte-level text encoding for ASCII DXF containers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Gb18030,
}

/// Detected CAD container format from file magic bytes and structural probing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContainerFormat {
    /// Binary DWG (`AC10xx`, e.g. `AC1015`, `AC1021`, `AC1027`, `AC1032`).
    Dwg { version: String },
    /// Binary DXF (`AutoCAD Binary DXF\r\n\x1a\x00`).
    BinaryDxf,
    /// Plain-text DXF (UTF-8, UTF-16LE/BE, or GB18030/CP936).
    AsciiDxf { encoding: TextEncoding },
    /// Unrecognized container bytes.
    Unknown,
}

impl ContainerFormat {
    /// Canonical lowercase format label stored in metadata (`dwg`, `dxf`, or `unknown`).
    #[must_use]
    pub fn format_label(&self) -> &'static str {
        match self {
            Self::Dwg { .. } => "dwg",
            Self::BinaryDxf | Self::AsciiDxf { .. } => "dxf",
            Self::Unknown => "unknown",
        }
    }
}

/// Standard 22-byte binary DXF sentinel header.
pub const BINARY_DXF_MAGIC: &[u8; 22] = b"AutoCAD Binary DXF\r\n\x1a\x00";

/// Sniffs a CAD file strictly from its byte contents (ignoring filename extension).
/// Guaranteed total, bounded, and panic-free on arbitrary byte slices.
#[must_use]
pub fn sniff_container(bytes: &[u8]) -> ContainerFormat {
    if bytes.is_empty() {
        return ContainerFormat::Unknown;
    }

    // 1. Binary DWG: `AC10` followed by 2 ASCII digits (e.g. AC1009..AC1032).
    if bytes.len() >= 6
        && &bytes[0..4] == b"AC10"
        && bytes[4].is_ascii_digit()
        && bytes[5].is_ascii_digit()
    {
        let version = core::str::from_utf8(&bytes[0..6])
            .unwrap_or("AC1000")
            .to_string();
        return ContainerFormat::Dwg { version };
    }

    // 2. Binary DXF: exact 22-byte sentinel.
    if bytes.len() >= BINARY_DXF_MAGIC.len() && &bytes[..BINARY_DXF_MAGIC.len()] == BINARY_DXF_MAGIC
    {
        return ContainerFormat::BinaryDxf;
    }

    // 3. UTF-16 BOM or heuristic NUL-interleaved UTF-16 ASCII DXF.
    if let Some(enc) = detect_utf16_dxf(bytes) {
        return ContainerFormat::AsciiDxf { encoding: enc };
    }

    // 4. UTF-8 (with optional BOM) or GB18030 / ASCII-compatible DXF.
    let probe = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let has_utf8_bom = bytes.starts_with(&[0xEF, 0xBB, 0xBF]);
    let probe_window = &probe[..probe.len().min(4096)];

    if looks_like_ascii_dxf(probe_window) {
        let encoding = if has_utf8_bom || core::str::from_utf8(probe_window).is_ok() {
            // Check further sample to distinguish pure UTF-8 from GB18030 legacy files.
            let full_sample = &probe[..probe.len().min(65536)];
            if has_utf8_bom || core::str::from_utf8(full_sample).is_ok() {
                TextEncoding::Utf8
            } else {
                TextEncoding::Gb18030
            }
        } else {
            TextEncoding::Gb18030
        };
        return ContainerFormat::AsciiDxf { encoding };
    }

    ContainerFormat::Unknown
}

fn detect_utf16_dxf(bytes: &[u8]) -> Option<TextEncoding> {
    if bytes.len() < 8 {
        return None;
    }
    let (encoding, body) = if bytes.starts_with(&[0xFF, 0xFE]) {
        (TextEncoding::Utf16Le, &bytes[2..])
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (TextEncoding::Utf16Be, &bytes[2..])
    } else {
        // Heuristic check for BOM-less UTF-16LE/BE containing ASCII digits/whitespace.
        let sample = &bytes[..bytes.len().min(64)];
        let pairs = sample.len() / 2;
        if pairs < 4 {
            return None;
        }
        let even_zeros = sample
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|c| c[0] == 0)
            .count();
        let odd_zeros = sample
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|c| c[1] == 0)
            .count();
        if odd_zeros >= pairs * 3 / 4 && even_zeros == 0 {
            (TextEncoding::Utf16Le, bytes)
        } else if even_zeros >= pairs * 3 / 4 && odd_zeros == 0 {
            (TextEncoding::Utf16Be, bytes)
        } else {
            return None;
        }
    };

    let sample_len = body.len().min(2048) & !1;
    let mut ascii_probe = Vec::with_capacity(sample_len / 2);
    for pair in body[..sample_len].as_chunks::<2>().0 {
        let cu = match encoding {
            TextEncoding::Utf16Le => u16::from_le_bytes([pair[0], pair[1]]),
            TextEncoding::Utf16Be => u16::from_be_bytes([pair[0], pair[1]]),
            _ => unreachable!(),
        };
        if cu < 0x80 {
            ascii_probe.push(cu as u8);
        } else {
            ascii_probe.push(b'?');
        }
    }
    if looks_like_ascii_dxf(&ascii_probe) {
        Some(encoding)
    } else {
        None
    }
}

fn looks_like_ascii_dxf(window: &[u8]) -> bool {
    // Reject obvious binary blobs with embedded NULs in the header probe.
    if window.iter().take(256).any(|&b| b == 0) {
        return false;
    }
    let mut lines = window
        .split(|&b| b == b'\n')
        .map(|line| {
            let trimmed = line.strip_suffix(b"\r").unwrap_or(line);
            trim_ascii_ws(trimmed)
        })
        .peekable();

    // Skip leading blank lines if any (bounded).
    for _ in 0..8 {
        if lines.peek().is_some_and(|l| l.is_empty()) {
            lines.next();
        } else {
            break;
        }
    }

    // Walk up to 16 group pairs looking for leading 999 comments followed by 0 / SECTION or 0 / EOF.
    for _ in 0..16 {
        let Some(code_line) = lines.next() else {
            return false;
        };
        let Some(val_line) = lines.next() else {
            return false;
        };
        let Some(code) = parse_ascii_i32(code_line) else {
            return false;
        };
        if code == 999 {
            continue;
        }
        if code == 0 {
            return eq_ignore_ascii_case(val_line, b"SECTION")
                || eq_ignore_ascii_case(val_line, b"EOF");
        }
        return false;
    }
    false
}

fn trim_ascii_ws(mut s: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = s.split_first() {
        if first == b' ' || first == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = s.split_last() {
        if last == b' ' || last == b'\t' {
            s = rest;
        } else {
            break;
        }
    }
    s
}

fn parse_ascii_i32(bytes: &[u8]) -> Option<i32> {
    let s = core::str::from_utf8(bytes).ok()?;
    s.parse::<i32>().ok()
}

fn eq_ignore_ascii_case(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_dwg_binary_dxf_and_ascii_dxf_variants() {
        assert_eq!(
            sniff_container(b"AC1015\x00\x00\x00"),
            ContainerFormat::Dwg {
                version: "AC1015".to_string()
            }
        );
        assert_eq!(
            sniff_container(b"AC1032\x00\x00"),
            ContainerFormat::Dwg {
                version: "AC1032".to_string()
            }
        );

        let mut bin_dxf = BINARY_DXF_MAGIC.to_vec();
        bin_dxf.extend_from_slice(&[0, 0, b'E', b'O', b'F', 0]);
        assert_eq!(sniff_container(&bin_dxf), ContainerFormat::BinaryDxf);

        let utf8_dxf = b"  0\r\nSECTION\r\n  2\r\nENTITIES\r\n  0\r\nENDSEC\r\n  0\r\nEOF\r\n";
        assert_eq!(
            sniff_container(utf8_dxf),
            ContainerFormat::AsciiDxf {
                encoding: TextEncoding::Utf8
            }
        );

        // UTF-16LE with BOM
        let mut utf16 = vec![0xFF, 0xFE];
        for b in utf8_dxf {
            utf16.push(*b);
            utf16.push(0);
        }
        assert_eq!(
            sniff_container(&utf16),
            ContainerFormat::AsciiDxf {
                encoding: TextEncoding::Utf16Le
            }
        );

        // GB18030 comment header + ASCII DXF structure (invalid UTF-8 bytes \xD6\xD0\xCE\xC4 = "中文")
        let mut gb_dxf = b"999\r\n".to_vec();
        gb_dxf.extend_from_slice(&[0xD6, 0xD0, 0xCE, 0xC4]);
        gb_dxf
            .extend_from_slice(b"\r\n0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\nENDSEC\r\n0\r\nEOF\r\n");
        assert_eq!(
            sniff_container(&gb_dxf),
            ContainerFormat::AsciiDxf {
                encoding: TextEncoding::Gb18030
            }
        );

        assert_eq!(sniff_container(b"not a cad file"), ContainerFormat::Unknown);
        assert_eq!(sniff_container(b""), ContainerFormat::Unknown);
    }
}
