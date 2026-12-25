mod inspect;
mod install;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

use ogw_vfs::{BinaryPatchFormat, BinaryPatchHeader};
use serde::{Deserialize, Serialize};

use crate::save::default_user_data_dir;

pub use inspect::{inspect_community_patch, is_supported_patch_drop_path, match_patch_to_library};
pub use install::{
    install_community_patch_for_game, install_community_patch_standalone, load_patch_credit_docs,
    remove_installed_patch_files,
};

/// Container format of a dropped/selected community patch file or folder.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchContainerKind {
    SingleFile,
    ZipArchive,
    TarArchive,
    TarGzArchive,
    SevenZipArchive,
    RarArchive,
    Directory,
}

/// Primary patching mechanism contained in a community language patch.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatchPayloadKind {
    /// Binary delta patch (`.xdelta` / `.vcdiff` / `.patch` / `.ppf` / `.bps` / `.ups` / `.ips`).
    BinaryDelta,
    /// Loose UMD/PS3 file replacement pack (e.g. Rinjinbu `data/first.dat` + `RES.DAT`, `PSP_GAME/...`, `PS3_GAME/...`).
    UmdFileOverlay,
    /// OpenGuyzware runtime JSON translation pack (`translations/*.json`).
    JsonTranslationPack,
    /// Loose asset / script / texture override pack (`.gim`, `.obj`, `.obj.gz`, etc.).
    LooseAssetOverlay,
    /// Archive or folder combining multiple patch layers (e.g. binary delta + JSON + loose textures).
    MixedCommunityBundle,
}

/// Preserved verbatim community documentation file (README, CREDITS, LICENSE, FILE_ID.DIZ, etc.).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchCreditDoc {
    pub filename: String,
    pub content: String,
}

/// Community attribution & rule metadata extracted strictly from the patch's own documentation
/// and headers (never fabricated).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PatchAttribution {
    /// Detected language label (e.g. `"English"`, `"Español"`, `"Français"`, or `"Translation"`).
    pub language: String,
    /// Compact badge code (e.g. `"EN"`, `"ES"`, `"FR"`, `"TL"`).
    pub language_code: String,
    /// Detected patch version string when present (e.g. `"v1.10"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Translator / team credit line extracted from README, `FILE_ID.DIZ`, or BPS metadata.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    /// Short attribution excerpt surfaced after install and in the inspector.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits_summary: Option<String>,
    /// Full preserved community documentation files (`README*`, `CREDITS*`, `LICENSE*`, `FILE_ID.DIZ`, etc.).
    #[serde(default)]
    pub credit_docs: Vec<PatchCreditDoc>,
}

/// Single binary patch file discovered inside a community patch download.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredBinaryPatch {
    /// Path relative to the dropped file/archive/folder.
    pub rel_path: String,
    pub format: BinaryPatchFormat,
    pub header: BinaryPatchHeader,
    pub size: u64,
    /// Optional target UMD filename hint when patching an individual file (e.g. `"first.dat"`, `"RES.DAT"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_umd_file_hint: Option<String>,
    /// Optional disc ID hint (`"NPJH-50568"`, `"NPJH-50569"`, etc.) inferred from path/header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_id_hint: Option<String>,
    /// Optional 1-based disc number hint (`1` or `2`) inferred from path (`disc1` / `disc2`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number_hint: Option<u8>,
}

/// Loose UMD replacement file discovered inside a community patch download.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredUmdFile {
    /// Source relative path inside the archive/folder.
    pub rel_path: String,
    /// Canonical UMD relative path if already rooted under `PSP_GAME/` or `PS3_GAME/`,
    /// or bare leaf name (e.g. `first.dat`, `RES.DAT`) to be resolved against the target disc.
    pub target_hint: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_id_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_number_hint: Option<u8>,
}

/// Complete non-destructive inspection result for any dropped community patch file or folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InspectedCommunityPatch {
    pub source_path: PathBuf,
    pub source_filename: String,
    pub container_kind: PatchContainerKind,
    pub payload_kind: PatchPayloadKind,
    pub format_label: String,
    pub attribution: PatchAttribution,
    /// Canonical hyphenated disc IDs discovered in filenames, manifests, headers, or READMEs.
    pub detected_disc_ids: Vec<String>,
    /// Canonical logical series IDs matched via disc IDs or known-game catalog keywords.
    pub detected_series_ids: Vec<String>,
    pub binary_patches: Vec<DiscoveredBinaryPatch>,
    pub umd_files: Vec<DiscoveredUmdFile>,
    pub translation_jsons: Vec<String>,
    pub loose_assets: Vec<String>,
    /// Bundled Windows/shell patcher helpers (`.exe`, `.bat`, `.sh`, `mkisofs`, etc.) safely ignored.
    pub skipped_helper_files: Vec<String>,
}

/// Confidence level when matching a dropped community patch to a game in the user's library.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MatchConfidence {
    /// Verified by binary checksum / blockcheck / Adler-32 window probe against the user's clean ISO.
    VerifiedBinary,
    /// Matched by explicit Disc ID (`ULJS-00186`, `NPJH-50568`, etc.) inside the patch.
    ExplicitDiscId,
    /// Matched by game title / filename / README keywords.
    TitleKeyword,
    /// Matched to the user's selected or sole library title.
    SelectedOrSingleGame,
}

/// Outcome of matching a dropped community patch against the user's [`crate::GameLibrary`].
#[derive(Debug, Clone)]
pub enum PatchMatchResult {
    /// Unambiguously matched a game card in the user's library.
    Matched {
        series_id: String,
        confidence: MatchConfidence,
        reason: String,
    },
    /// Multiple games in the library could accept this patch; prompt the user to pick one.
    Ambiguous { candidates: Vec<(String, String)> },
    /// No compatible game is currently in the user's library.
    NoMatchingGameInLibrary {
        detected_series_ids: Vec<String>,
        detected_titles: Vec<String>,
        message: String,
    },
}

/// Progress update emitted during background community patch installation.
#[derive(Debug, Clone)]
pub struct PatchInstallProgress {
    pub stage: String,
    pub fraction: f32,
}

/// Persisted record of an installed non-destructive community language patch on a [`crate::GameLibraryEntry`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledLanguagePatch {
    pub id: String,
    pub display_name: String,
    pub language: String,
    pub language_code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authors: Option<String>,
    pub source_filename: String,
    pub format_label: String,
    pub payload_kind: PatchPayloadKind,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub target_disc_ids: Vec<String>,
    /// Managed non-destructive overlay root (`<user-data>/OpenGuyzware/patches/<SERIES_ID>/<id>/overlay`).
    pub overlay_dir: PathBuf,
    /// Managed preserved credits/README directory (`<user-data>/OpenGuyzware/patches/<SERIES_ID>/<id>/credits`).
    pub credits_dir: PathBuf,
    #[serde(default)]
    pub credit_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution_summary: Option<String>,
    #[serde(default)]
    pub source_sha256: String,
    #[serde(default)]
    pub files_patched_count: usize,
    #[serde(default)]
    pub installed_at_unix: u64,
}

fn default_enabled() -> bool {
    true
}

impl InstalledLanguagePatch {
    /// Returns the managed parent directory (`<patches>/<SERIES_ID>/<id>`) for safe cleanup.
    pub fn managed_root_dir(&self) -> Option<&Path> {
        self.overlay_dir.parent()
    }
}

/// Summary returned upon successful non-destructive installation of a community patch.
#[derive(Debug, Clone)]
pub struct PatchInstallOutcome {
    pub series_id: String,
    pub patch: InstalledLanguagePatch,
    pub skipped_helpers: usize,
    pub warnings: Vec<String>,
}

/// Default managed directory where OpenGuyzware stores non-destructive language patch overlays
/// and preserved community credit/README files (outside the game ISO and outside the repo).
pub fn default_patches_root_dir() -> PathBuf {
    default_user_data_dir().join("OpenGuyzware").join("patches")
}
