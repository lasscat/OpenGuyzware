pub mod aim;
pub mod error;
pub mod fgeo2;
pub mod fmdl;
pub mod fmot;
pub mod fskl;
pub mod funi;
pub mod itom;
pub mod manifest;
pub mod runtime;

pub use aim::{build_synthetic_aim, AimDirective, AimLink, AimNode, AimScene};
pub use error::{MotionPortraitError, Result};
pub use fgeo2::{
    build_synthetic_fgeo2, Fgeo2Geometry, Fgeo2Segment, FGEO2_MAGIC, FGEO2_SOLID_TEXTURE_KEY,
};
pub use fmdl::{
    build_synthetic_fmdl, FmdlMaterial, FmdlModel, FmdlNode, FmdlSkinBatch, FmdlVertex, FMDL_MAGIC,
    FMDL_SENTINEL, FMDL_V2_VERSION,
};
pub use fmot::{
    build_synthetic_fmot, BonePoseSample, FmotChannel, FmotClip, FmotKeyframe, FmotNodeTrack,
    FmotPlayer, FmotTrack, FMOT_FPS, FMOT_MAGIC,
};
pub use fskl::{build_synthetic_fskl, FsklBone, FsklIkChain, FsklSkeleton, FSKL_MAGIC};
pub use funi::{
    build_synthetic_funi, FuniArchive, FuniEntry, FuniEntryKind, UnionActorBinding,
    UnionBindingTable, FUNI_MAGIC, FUNI_VERSION,
};
pub use itom::{
    build_synthetic_itom, build_synthetic_zmap, ItomContour, ItomFaceData, ItomLayerTransform,
    MpChangeList, MpExpressionPreset, MpLayerList, ZmapDepthGrid, ITOM_FILE_SIZE, ITOM_MAGIC,
    ITOM_V1_FILE_SIZE, ZMAP_GRID_COLS, ZMAP_GRID_ROWS,
};
pub use manifest::{
    CharacterEmotionTable, CharacterRigDef, FaceSetDef, HandSetDef, IconDef, ModelPartDef,
    MpEmotionLevel, MpEmotionTable, RigManifest,
};
pub use runtime::{
    compute_fmdl_inverse_bind_matrices, Mat4, MotionPortraitInstance, MotionPortraitSource,
    MpBundleAssets, MpCameraParams, RenderMesh, RigPart,
};
