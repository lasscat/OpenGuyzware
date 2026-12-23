use thiserror::Error;

#[derive(Debug, Error)]
pub enum MotionPortraitError {
    #[error("VFS/decompression error: {0}")]
    Vfs(#[from] ogw_vfs::VfsError),

    #[error("invalid manifest/table: {0}")]
    InvalidManifest(String),

    #[error("invalid .fskl skeleton: {0}")]
    InvalidFskl(String),

    #[error("invalid .fmdl model: {0}")]
    InvalidFmdl(String),

    #[error("invalid .fgeo2 geometry: {0}")]
    InvalidFgeo2(String),

    #[error("invalid .fmot motion: {0}")]
    InvalidFmot(String),

    #[error("invalid .aim scene graph: {0}")]
    InvalidAim(String),

    #[error("invalid MotionPortrait ITOM/zmap bundle: {0}")]
    InvalidMpBundle(String),

    #[error("unexpected EOF in {context} at offset 0x{offset:x}")]
    UnexpectedEof {
        context: &'static str,
        offset: usize,
    },
}

pub type Result<T> = std::result::Result<T, MotionPortraitError>;
