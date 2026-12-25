use thiserror::Error;

#[derive(Debug, Error)]
pub enum VideoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid PSMF container: {0}")]
    InvalidPsmf(String),

    #[error("corrupt MPEG-PS stream: {0}")]
    InvalidMpegPs(String),

    #[error("invalid USM container: {0}")]
    InvalidUsm(String),
}

pub type Result<T> = std::result::Result<T, VideoError>;
