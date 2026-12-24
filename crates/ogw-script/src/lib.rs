pub mod dialogue;
pub mod error;
pub mod ir;
pub mod obj;
pub mod obj_v1;
pub mod opcode;
pub mod text;
pub mod vm;
pub mod voicepack;
pub mod zz;

pub use dialogue::{DialogueLine, TextSegment};
pub use error::{Result, ScriptError};
pub use ir::{IrInstruction, IrOp, IrScript, LayerSlot, PortraitOp};
pub use obj::{
    build_synthetic_obj, AssignOp, ChoiceOption, CompareOp, CondClause, ObjHeader, ObjInstruction,
    ObjOperands, ObjScript, OisChoiceOption, Sos2TopicGroup, Sos2TopicOption, TopicMenuOption,
    VarScope,
};
pub use obj_v1::{
    yakusoku_speaker_name, BtdTopicChoice, BtdTopicGroup, BtdTopicTable, ObjV1Instruction,
    ObjV1Script, YakusokuMapEvent, YakusokuMapTable, BTD_MAGIC, OBJ_V1_MAGIC,
};
pub use opcode::{OpcodeCategory, OpcodeSpec, OpcodeTable, OperandFormat, ALL_OPCODES};
pub use text::{
    decode_shift_jis, decode_utf16le, decode_utf8, CharaNameEntry, CharaNameTable, EnvPspConfig,
    FlistDir, HaganaiAlbumEntry, HaganaiAlbumList, HaganaiMapCsv, HaganaiMapDef, HaganaiMapPlace,
    HaganaiMapSettings, ItemListEntry, ItemListTable, LoadScriptImageEntry, LoadScriptImageTable,
    MultiDiscSaveMetadata, PlaceNameEntry, PlaceNameTable, SaveMetadata, ScriptList,
    ScriptListEntry, SeList, Utf16Table, Utf8Table, VlFlagEntry, VlFlagTable,
};
pub use vm::{
    AaaChoiceEntry, CallFrame, LayerImageCmd, PendingBranch, ScriptVm, VmHost, VmState, VmYield,
};
pub use voicepack::{VoicePack, VoicePackEntry};
pub use zz::{Zz1Table, Zz2Table, Zz3Table, ZzSummary};
