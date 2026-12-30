use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::profile::canonical_series_save_id;
use crate::save::{SaveManager, SaveSnapshot, SystemSave};

use super::native::NativeSaveEntry;

/// Describes how deeply a native PSP/PS3/Vita save folder can be converted into
/// OpenGuyzware's native JSON save format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConversionFidelity {
    /// Full semantic conversion (global system flags + story slots + thumbnails).
    Full,
    /// Converts persistent system/gallery progress while archiving story slots verbatim.
    SystemOnly,
    /// Inspects `PARAM.SFO` / icon metadata and archives the native folder verbatim in the vault.
    MetadataAndRawArchive,
}

impl ConversionFidelity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Full Conversion",
            Self::SystemOnly => "System Save Only",
            Self::MetadataAndRawArchive => "Metadata & Raw Archive",
        }
    }
}

/// Output produced by a title-specific [`NativeSaveAdapter`] during import.
#[derive(Debug, Clone, Default)]
pub struct NativeAdapterImport {
    pub system_save: Option<SystemSave>,
    /// Story save slots as `(slot_index, snapshot, optional_png_thumbnail_bytes)`.
    pub slots: Vec<(usize, SaveSnapshot, Option<Vec<u8>>)>,
    pub notes: Vec<String>,
}

/// Pluggable title-specific converter between native PSP/PS3/Vita save payloads and
/// OpenGuyzware's JSON [`SystemSave`] / [`SaveSnapshot`] representation.
pub trait NativeSaveAdapter: Send + Sync {
    /// Canonical logical series save ID handled by this adapter (e.g. `"ULJS-00358"`).
    fn series_id(&self) -> &str;

    /// Conversion fidelity supported by this adapter.
    fn fidelity(&self) -> ConversionFidelity;

    /// Human-readable summary of what this adapter converts.
    fn description(&self) -> &str;

    /// Attempts to decode a decrypted native save folder into OpenGuyzware save data.
    fn import_native(&self, entry: &NativeSaveEntry) -> Result<NativeAdapterImport, String>;

    /// Optionally writes OpenGuyzware saves back into native binary format inside `dest_dir`.
    fn export_native(
        &self,
        _save_manager: &SaveManager,
        _dest_dir: &Path,
    ) -> Result<usize, String> {
        Err("native binary export not yet implemented for this title".into())
    }
}

/// Registry of pluggable [`NativeSaveAdapter`] implementations keyed by canonical series ID.
#[derive(Default)]
pub struct NativeSaveAdapterRegistry {
    adapters: Vec<Box<dyn NativeSaveAdapter>>,
}

impl NativeSaveAdapterRegistry {
    /// Creates an empty adapter registry.
    pub fn new() -> Self {
        Self {
            adapters: Vec::new(),
        }
    }

    /// Returns the default built-in adapter registry.
    pub fn default_registry() -> Self {
        Self::new()
    }

    /// Registers a new adapter, replacing any previous adapter for the same canonical series ID.
    pub fn register(&mut self, adapter: Box<dyn NativeSaveAdapter>) {
        let key = canonical_series_save_id(adapter.series_id());
        self.adapters
            .retain(|existing| canonical_series_save_id(existing.series_id()) != key);
        self.adapters.push(adapter);
    }

    /// Looks up an adapter by disc ID or canonical series ID.
    pub fn lookup(&self, series_id: &str) -> Option<&dyn NativeSaveAdapter> {
        let key = canonical_series_save_id(series_id);
        self.adapters
            .iter()
            .find(|a| canonical_series_save_id(a.series_id()) == key)
            .map(Box::as_ref)
    }

    /// Returns the effective [`ConversionFidelity`] for `series_id`.
    pub fn fidelity_for_series(&self, series_id: &str) -> ConversionFidelity {
        self.lookup(series_id)
            .map(NativeSaveAdapter::fidelity)
            .unwrap_or(ConversionFidelity::MetadataAndRawArchive)
    }
}
