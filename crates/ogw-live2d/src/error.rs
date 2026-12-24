use thiserror::Error;

/// Errors produced by `ogw-live2d` parsers and runtime evaluation.
#[derive(Debug, Error)]
pub enum Live2dError {
    #[error("invalid .moc binary: {0}")]
    InvalidMoc(String),
    #[error("unsupported .moc version {0} (supported: 6..=11)")]
    UnsupportedMocVersion(u8),
    #[error("invalid .mtn motion file: {0}")]
    InvalidMotion(String),
    #[error("invalid hit mask / metadata file: {0}")]
    InvalidHitFile(String),
    #[error("invalid .lbd Live2D bundle: {0}")]
    InvalidLbd(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Live2dError>;
