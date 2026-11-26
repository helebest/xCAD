use core::fmt;

/// Lightweight summary produced by a CAD format parser adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCadSummary {
    pub format: &'static str,
    pub byte_len: usize,
}

/// Errors emitted by sandboxed or native CAD parsing adapters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SandboxError {
    EmptyInput,
    UnsupportedFormat(&'static str),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyInput => write!(f, "input drawing payload is empty"),
            Self::UnsupportedFormat(fmt_name) => write!(f, "unsupported CAD format: {fmt_name}"),
        }
    }
}

impl std::error::Error for SandboxError {}

/// Clean-boundary adapter contract for sandboxed and native CAD decoders.
pub trait CadParseAdapter {
    /// Returns the short format identifier handled by this adapter (e.g., `"dwg"`, `"dxf"`).
    fn format_name(&self) -> &'static str;

    /// Parses raw CAD bytes into a normalized summary or returns a structured error.
    fn parse_bytes(&self, bytes: &[u8]) -> Result<ParsedCadSummary, SandboxError>;
}

/// Minimal DXF adapter stub used by workspace scaffolding tests.
#[derive(Default, Debug)]
pub struct DxfStubAdapter;

impl CadParseAdapter for DxfStubAdapter {
    fn format_name(&self) -> &'static str {
        "dxf"
    }

    fn parse_bytes(&self, bytes: &[u8]) -> Result<ParsedCadSummary, SandboxError> {
        if bytes.is_empty() {
            return Err(SandboxError::EmptyInput);
        }
        Ok(ParsedCadSummary {
            format: self.format_name(),
            byte_len: bytes.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dxf_stub_handles_valid_and_empty_inputs() {
        let adapter = DxfStubAdapter;
        assert_eq!(adapter.format_name(), "dxf");
        assert_eq!(adapter.parse_bytes(&[]), Err(SandboxError::EmptyInput));
        let ok = adapter.parse_bytes(b"0\nSECTION\n").unwrap();
        assert_eq!(ok.format, "dxf");
        assert_eq!(ok.byte_len, 10);
    }
}
