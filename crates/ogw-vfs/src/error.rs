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

    #[error("invalid CRI CPK archive: {0}")]
    InvalidCpk(String),

    #[error("invalid CRILAYLA compressed stream: {0}")]
    InvalidCrilayla(String),

    #[error("invalid TAR archive: {0}")]
    InvalidTar(String),

    #[error("invalid TKM archive: {0}")]
    InvalidTkm(String),

    #[error("invalid Font.gf archive: {0}")]
    InvalidFontGf(String),

    #[error("gzip decompression failed: {0}")]
    InvalidGzip(String),

    #[error("invalid ZIP archive: {0}")]
    InvalidZip(String),

    #[error("invalid binary patch: {0}")]
    InvalidPatch(String),

    #[error("patch source mismatch: {0}")]
    PatchSourceMismatch(String),

    #[error("entry not found: {0}")]
    NotFound(String),

    #[error("out of bounds read: {0}")]
    OutOfBounds(String),

    #[error("CRC32 mismatch for {path}: expected 0x{expected:08x}, got 0x{actual:08x}")]
    CrcMismatch {
        path: String,
        expected: u32,
        actual: u32,
    },
}

pub type Result<T> = std::result::Result<T, VfsError>;
