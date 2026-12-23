use thiserror::Error;

#[derive(Debug, Error)]
pub enum VfsError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid ISO9660 image: {0}")]
    InvalidIso(String),

    #[error("invalid GPDA archive: {0}")]
    InvalidGpda(String),

    #[error("invalid PARAM.SFO file: {0}")]
    InvalidSfo(String),

    #[error("invalid seekmap: {0}")]
    InvalidSeekmap(String),

    #[error("gzip decompression failed: {0}")]
    InvalidGzip(String),

    #[error("entry not found: {0}")]
    NotFound(String),

    #[error("out of bounds read: {0}")]
    OutOfBounds(String),
}

pub type Result<T> = std::result::Result<T, VfsError>;
