use thiserror::Error;

#[derive(Debug, Error)]
pub enum ScriptError {
    #[error("invalid table format ({table}): {reason}")]
    InvalidTable { table: &'static str, reason: String },

    #[error("invalid environment config ({file}): {reason}")]
    InvalidConfig { file: &'static str, reason: String },

    #[error("invalid .obj bytecode: {0}")]
    InvalidObj(String),

    #[error("unknown opcode 0x{opcode:04x} ({opcode}) at instruction {insn_index} (offset 0x{offset:x})")]
    UnknownOpcode {
        opcode: u16,
        insn_index: usize,
        offset: usize,
    },

    #[error("invalid companion voicepack: {0}")]
    InvalidVoicepack(String),

    #[error("script VM error: {0}")]
    VmError(String),

    #[error("VFS error: {0}")]
    Vfs(#[from] ogw_vfs::VfsError),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, ScriptError>;
