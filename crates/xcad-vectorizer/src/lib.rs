use xcad_core::XCF_PROTOCOL_VERSION;

/// Threshold above which drawings switch from single-stream compact mode
/// to progressive LOD0 + Hilbert spatial tile streaming.
pub const COMPACT_PRIMITIVE_THRESHOLD: usize = 300_000;

/// Returns the `XCF v1` protocol version targeted by the vectorizer.
#[must_use]
pub const fn target_xcf_version() -> u16 {
    XCF_PROTOCOL_VERSION
}

/// Adaptive `XCF v1` stream packaging mode selected by primitive count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputMode {
    Compact,
    ProgressiveLod,
}

/// Selects the optimal `XCF v1` output mode for a layout given its primitive count.
#[must_use]
pub const fn select_output_mode(primitive_count: usize) -> OutputMode {
    if primitive_count <= COMPACT_PRIMITIVE_THRESHOLD {
        OutputMode::Compact
    } else {
        OutputMode::ProgressiveLod
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_switches_at_300k_primitives() {
        assert_eq!(select_output_mode(0), OutputMode::Compact);
        assert_eq!(select_output_mode(300_000), OutputMode::Compact);
        assert_eq!(select_output_mode(300_001), OutputMode::ProgressiveLod);
    }
}
