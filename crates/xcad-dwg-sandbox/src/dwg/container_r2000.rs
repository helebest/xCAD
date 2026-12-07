//! `AC1015` (R2000) linear DWG container unpacker.

use super::bits::DwgRelease;
use super::{check_deadline, DwgContainer};
use crate::ir::SandboxError;
use std::time::Instant;

const R2000_MIN_HEADER_LEN: usize = 0x19;
const R2000_MAX_SECTION_RECORDS: usize = 64;

/// Unpacks an `AC1015` (R2000) linear DWG file into normalized logical sections while enforcing
/// memory and deadline budgets.
pub fn unpack_r2000(
    bytes: &[u8],
    max_memory_bytes: usize,
    deadline: Option<Instant>,
) -> Result<DwgContainer, SandboxError> {
    check_deadline(deadline, "AC1015 container unpack")?;
    if bytes.len() < R2000_MIN_HEADER_LEN {
        return Err(SandboxError::MalformedInput(
            "AC1015 DWG file is truncated before section locator table".into(),
        ));
    }
    if &bytes[0..6] != b"AC1015" {
        return Err(SandboxError::MalformedInput(
            "expected AC1015 magic for R2000 unpacker".into(),
        ));
    }
    if bytes.len() > max_memory_bytes {
        return Err(SandboxError::MemoryLimitExceeded(format!(
            "AC1015 DWG size {} exceeds memory budget {max_memory_bytes}",
            bytes.len()
        )));
    }

    let maint_version = bytes[0x12];
    let codepage = u16::from_le_bytes([bytes[0x13], bytes[0x14]]);
    let num_sections =
        u32::from_le_bytes([bytes[0x15], bytes[0x16], bytes[0x17], bytes[0x18]]) as usize;
    if num_sections == 0 || num_sections > R2000_MAX_SECTION_RECORDS {
        return Err(SandboxError::MalformedInput(format!(
            "invalid AC1015 section locator count {num_sections}"
        )));
    }

    let table_end = R2000_MIN_HEADER_LEN
        .checked_add(num_sections.saturating_mul(9))
        .ok_or_else(|| SandboxError::MalformedInput("AC1015 section table overflow".into()))?;
    if table_end > bytes.len() {
        return Err(SandboxError::MalformedInput(
            "AC1015 section locator table extends past EOF".into(),
        ));
    }

    let mut header_section = Vec::new();
    let mut classes_section = Vec::new();
    let mut handles_section = Vec::new();
    let mut template_section = Vec::new();
    let mut retained_bytes = bytes.len();

    for i in 0..num_sections {
        check_deadline(deadline, "AC1015 section scan")?;
        let rec_off = R2000_MIN_HEADER_LEN + i * 9;
        let rec_num = bytes[rec_off];
        let seeker = u32::from_le_bytes([
            bytes[rec_off + 1],
            bytes[rec_off + 2],
            bytes[rec_off + 3],
            bytes[rec_off + 4],
        ]) as usize;
        let size = u32::from_le_bytes([
            bytes[rec_off + 5],
            bytes[rec_off + 6],
            bytes[rec_off + 7],
            bytes[rec_off + 8],
        ]) as usize;

        if size == 0 {
            continue;
        }
        let end = seeker
            .checked_add(size)
            .ok_or_else(|| SandboxError::MalformedInput("AC1015 section range overflow".into()))?;
        let slice = bytes.get(seeker..end).ok_or_else(|| {
            SandboxError::MalformedInput(format!(
                "AC1015 section {rec_num} range 0x{seeker:x}..0x{end:x} exceeds file size 0x{:x}",
                bytes.len()
            ))
        })?;

        let prev_len = match rec_num {
            0 => Some(header_section.len()),
            1 => Some(classes_section.len()),
            2 => Some(handles_section.len()),
            4 => Some(template_section.len()),
            _ => None,
        };
        if let Some(old_len) = prev_len {
            let next_retained = retained_bytes
                .saturating_sub(old_len)
                .saturating_add(slice.len());
            if next_retained > max_memory_bytes {
                return Err(SandboxError::MemoryLimitExceeded(format!(
                    "AC1015 retained section bytes {next_retained} exceed memory budget {max_memory_bytes}"
                )));
            }
            retained_bytes = next_retained;
            match rec_num {
                0 => header_section = slice.to_vec(),
                1 => classes_section = slice.to_vec(),
                2 => handles_section = slice.to_vec(),
                4 => template_section = slice.to_vec(),
                _ => {}
            }
        }
    }

    if header_section.is_empty() || handles_section.is_empty() {
        return Err(SandboxError::MalformedInput(
            "AC1015 container missing required Header or Handles section".into(),
        ));
    }

    Ok(DwgContainer {
        release: DwgRelease::R2000,
        maint_version,
        codepage,
        header_section,
        classes_section,
        handles_section,
        objects_section: bytes.to_vec(),
        template_section,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn unpack_r2000_extracts_header_classes_handles_from_fixtures() {
        let fixtures_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures");
        for name in ["sample_r2000_cp936.dwg", "sample_r2000_paper_vp.dwg"] {
            let bytes = std::fs::read(fixtures_dir.join(name)).expect("fixture must exist");
            let c =
                unpack_r2000(&bytes, 16 * 1024 * 1024, None).expect("R2000 unpack must succeed");
            assert_eq!(c.release, DwgRelease::R2000);
            assert!(!c.header_section.is_empty(), "{name}: empty header section");
            assert!(
                !c.handles_section.is_empty(),
                "{name}: empty handles section"
            );
            assert_eq!(c.objects_section.len(), bytes.len());
        }
    }

    #[test]
    fn unpack_r2000_rejects_truncated_and_oob_section_records() {
        assert!(unpack_r2000(b"AC1015", 1024, None).is_err());
        let mut bad = vec![0u8; 0x30];
        bad[0..6].copy_from_slice(b"AC1015");
        bad[0x15..0x19].copy_from_slice(&1u32.to_le_bytes()); // 1 section
        bad[0x19] = 0; // header
        bad[0x1A..0x1E].copy_from_slice(&0xFFFFu32.to_le_bytes()); // OOB seeker
        bad[0x1E..0x22].copy_from_slice(&64u32.to_le_bytes());
        assert!(unpack_r2000(&bad, 1024, None).is_err());

        // Enforce memory cap on valid fixture
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join("sample_r2000_cp936.dwg");
        let bytes = std::fs::read(&fixture).expect("fixture must exist");
        assert!(matches!(
            unpack_r2000(&bytes, 128, None),
            Err(SandboxError::MemoryLimitExceeded(_))
        ));
    }
}
