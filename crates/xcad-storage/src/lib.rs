/// Maximum size of a single Pack Volume slice (64 MiB).
pub const PACK_MAX_BYTES: u64 = 64 * 1024 * 1024;

/// Six standard logical Pack storage volumes in xCAD.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VolumeKind {
    Source = 1,
    Xcf2d = 2,
    ReviewMedia = 3,
    FontsXref = 4,
    Xcf3d = 5,
    Exports = 6,
}

impl VolumeKind {
    /// Returns all six logical volumes in numeric order.
    #[must_use]
    pub const fn all() -> [Self; 6] {
        [
            Self::Source,
            Self::Xcf2d,
            Self::ReviewMedia,
            Self::FontsXref,
            Self::Xcf3d,
            Self::Exports,
        ]
    }

    /// Returns the numeric volume identifier (1..=6).
    #[must_use]
    pub const fn volume_id(self) -> u8 {
        self as u8
    }

    /// Returns the canonical directory/prefix label for this volume.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Xcf2d => "xcf2d",
            Self::ReviewMedia => "review_media",
            Self::FontsXref => "fonts_xref",
            Self::Xcf3d => "xcf3d",
            Self::Exports => "exports",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_limit_and_volumes_match_spec() {
        assert_eq!(PACK_MAX_BYTES, 64 * 1024 * 1024);
        let all = VolumeKind::all();
        assert_eq!(all.len(), 6);
        assert_eq!(all[0].volume_id(), 1);
        assert_eq!(all[0].label(), "source");
        assert_eq!(all[5].volume_id(), 6);
        assert_eq!(all[5].label(), "exports");
    }
}
