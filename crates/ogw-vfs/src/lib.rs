pub mod cpk;
pub mod detect;
pub mod disc_meta;
pub mod error;
pub mod font_gf;
pub mod gpda;
pub mod gzip;
pub mod iso;
pub mod multidisc;
pub mod patch;
pub mod seekmap;
pub mod sfo;
pub mod tar;
pub mod tkm;
pub mod vfs;
pub mod zip_reader;
pub mod zip_writer;

pub use cpk::{
    build_synthetic_cpk, decompress_crilayla, encode_crilayla_literal, is_crilayla, CpkArchive,
    CpkEntry, UtfTable, UtfValue,
};
pub use detect::{
    detect_disc_features, load_seekmap_from_first_dat, AudioMiddleware, DiscFeatures,
    EngineGeneration, PortraitBackend,
};
pub use disc_meta::{
    extract_umd_cover_art, inspect_disc_metadata, is_extracted_umd_dir, DiscCoverArt, DiscMetadata,
    UMD_ICON0_PATH, UMD_PIC1_PATH,
};
pub use error::{Result, VfsError};
pub use font_gf::{build_synthetic_font_gf, FontGfArchive, FontGfGlyph};
pub use gpda::{build_synthetic_gpda, build_synthetic_gpda64, GpdaArchive, GpdaEntry};
pub use gzip::{is_gzip, maybe_gunzip};
pub use iso::{IsoExtent, IsoReader, UmdFileEntry, UmdRangeReader, UmdSource};
pub use multidisc::{
    format_disc_id, normalize_disc_id, DiscSlot, EnvPspDiscHeader, MultiDiscMount,
};
pub use patch::{
    adler32, apply_binary_patch_file, apply_binary_patch_streams, build_synthetic_bps,
    build_synthetic_ppf3, build_synthetic_vcdiff, detect_binary_patch_format,
    inspect_binary_patch_file, inspect_binary_patch_reader, probe_binary_patch_against_file,
    probe_binary_patch_readers, BinaryPatchFormat, BinaryPatchHeader, PatchProbeMatch,
};
pub use seekmap::{effective_extension, Seekmap, SeekmapEntry};
pub use sfo::{ParamSfo, SfoValue, UmdData};
pub use tar::{build_synthetic_tar, TarArchive, TarEntry};
pub use tkm::{build_synthetic_tkm, TkmArchive, TkmEntry};
pub use vfs::{crc32_mpeg2, strip_texture_extension, AssetLocation, MountedVfs};
pub use zip_reader::{build_synthetic_zip, is_zip, sanitize_zip_entry_path, ZipArchive, ZipEntry};
pub use zip_writer::{ZipCompression, ZipWriter};
