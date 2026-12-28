/// Errors returned across the lithophane generation pipeline.
#[derive(Debug, thiserror::Error)]
pub enum LithoError {
    /// Parameter validation failure with field context.
    #[error("invalid parameter `{field}`: {reason}")]
    InvalidParam { field: &'static str, reason: String },

    /// Image decoding or unsupported format error.
    #[error("image decode error: {0}")]
    ImageDecode(String),

    /// Pre-flight mesh manifold verification failure.
    #[error("manifold verification failed: {0}")]
    ManifoldViolation(String),

    /// Underlying filesystem or stream I/O error.
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
}
