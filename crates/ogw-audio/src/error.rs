use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("invalid AFS container: {0}")]
    InvalidAfs(String),

    #[error("invalid AWB container: {0}")]
    InvalidAwb(String),

    #[error("invalid ACB cue table: {0}")]
    InvalidAcb(String),

    #[error("invalid ADX stream: {0}")]
    InvalidAdx(String),

    #[error("invalid AHX stream: {0}")]
    InvalidAhx(String),

    #[error("invalid HCA stream: {0}")]
    InvalidHca(String),

    #[error("invalid lip-sync .vol envelope: {0}")]
    InvalidVol(String),

    #[error("encrypted {codec} stream (scheme {scheme}) requires a key")]
    EncryptedStream { codec: &'static str, scheme: u16 },

    #[error("unsupported audio format or feature: {0}")]
    Unsupported(String),

    #[error("out of bounds: {0}")]
    OutOfBounds(String),
}

pub type Result<T> = std::result::Result<T, AudioError>;
