pub mod detect;
pub mod disc_meta;
pub mod error;
pub mod gpda;
pub mod gzip;
pub mod iso;
pub mod multidisc;
pub mod seekmap;
pub mod sfo;
pub mod vfs;

pub use detect::{
    detect_disc_features, load_seekmap_from_first_dat, AudioMiddleware, DiscFeatures,
    EngineGeneration, PortraitBackend,
};
pub use disc_meta::{
    extract_umd_cover_art, inspect_disc_metadata, is_extracted_umd_dir, DiscCoverArt, DiscMetadata,
    UMD_ICON0_PATH, UMD_PIC1_PATH,
};
pub use error::{Result, VfsError};
pub use gpda::{build_synthetic_gpda, GpdaArchive, GpdaEntry};
pub use gzip::{is_gzip, maybe_gunzip};
pub use iso::{IsoReader, UmdFileEntry, UmdRangeReader, UmdSource};
pub use multidisc::{
    format_disc_id, normalize_disc_id, DiscSlot, EnvPspDiscHeader, MultiDiscMount,
};
pub use seekmap::{effective_extension, Seekmap, SeekmapEntry};
pub use sfo::{ParamSfo, SfoValue, UmdData};
pub use vfs::{crc32_mpeg2, AssetLocation, MountedVfs};
