use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use egui::{Color32, RichText, TextureId, Vec2};
use ogw_engine::{format_saved_timestamp, GameLibrary, GameLibraryEntry, SeriesSaveSummary};
use ogw_gfx::decode_png_rgba;
use ogw_vfs::{EngineGeneration, PortraitBackend};

/// Decoded cover-art texture cache (`ICON0.PNG` and `PIC1.PNG`) registered with `egui-wgpu`.
#[derive(Default)]
pub struct LibraryCoverTextures {
    entries: HashMap<PathBuf, (TextureId, wgpu::Texture, [u32; 2])>,
    failed: HashMap<PathBuf, ()>,
    pending_free_ids: Vec<TextureId>,
}

impl LibraryCoverTextures {
    pub fn get_or_load<F>(&mut self, path: &PathBuf, mut upload: F) -> Option<(TextureId, [u32; 2])>
    where
        F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
    {
        if let Some((id, _, dims)) = self.entries.get(path) {
            return Some((*id, *dims));
        }
        if self.failed.contains_key(path) {
            return None;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.failed.insert(path.clone(), ());
            return None;
        };
        let Ok(img) = decode_png_rgba(&bytes) else {
            self.failed.insert(path.clone(), ());
            return None;
        };
        let (tex, id) = upload(img.width, img.height, &img.rgba);
        let dims = [img.width, img.height];
        self.entries.insert(path.clone(), (id, tex, dims));
        Some((id, dims))
    }

    pub fn invalidate_path(&mut self, path: &PathBuf) {
        self.failed.remove(path);
        if let Some((id, _, _)) = self.entries.remove(path) {
            self.pending_free_ids.push(id);
        }
    }

    pub fn drain_pending_free(&mut self) -> Vec<TextureId> {
        std::mem::take(&mut self.pending_free_ids)
    }
}

/// Cached filesystem checks and precomputed lowercase search/sort keys for one library entry.
#[derive(Debug, Clone, Default)]
pub struct CachedGameStatus {
    pub has_available_disc: bool,
    pub disc_exists: Vec<bool>,
    pub active_language_badge: Option<String>,
    search_title_lower: String,
    search_series_lower: String,
    search_gen_lower: String,
    search_disc_ids_lower: Vec<String>,
    sort_title_lower: String,
}

/// Cached per-game status metadata and filtered/sorted visible indices for the Library UI.
#[derive(Default)]
pub struct LibraryViewCache {
    revision: u64,
    cached_revision: u64,
    cached_query: String,
    cached_platform: Option<LibraryPlatformFilter>,
    cached_sort: Option<LibrarySortOrder>,
    pub game_statuses: HashMap<String, CachedGameStatus>,
    pub visible_indices: Vec<usize>,
    pub visible_ids: Vec<String>,
}

impl LibraryViewCache {
    /// Re-stats disc paths, active patch badges, and lowercase search/sort keys for all games.
    pub fn refresh_statuses(&mut self, library: &GameLibrary) {
        self.game_statuses.clear();
        self.game_statuses.reserve(library.games.len());
        for g in &library.games {
            let disc_exists: Vec<bool> = g.discs.iter().map(|d| d.path.exists()).collect();
            let has_available_disc = disc_exists.iter().any(|&e| e);
            let title_lower = g.title.to_ascii_lowercase();
            let status = CachedGameStatus {
                has_available_disc,
                disc_exists,
                active_language_badge: g.active_language_badge(),
                search_title_lower: title_lower,
                search_series_lower: g.logical_series_id.to_ascii_lowercase(),
                search_gen_lower: format_platform_generation_badge(g.generation)
                    .to_ascii_lowercase(),
                search_disc_ids_lower: g
                    .discs
                    .iter()
                    .map(|d| d.disc_id.to_ascii_lowercase())
                    .collect(),
                sort_title_lower: g.title.to_lowercase(),
            };
            self.game_statuses
                .insert(g.logical_series_id.clone(), status);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Recomputes `visible_indices` and `visible_ids` only when filters, sort, or revision change.
    pub fn ensure_visible(
        &mut self,
        library: &GameLibrary,
        search_query: &str,
        platform: LibraryPlatformFilter,
        sort: LibrarySortOrder,
    ) {
        if self.cached_revision == self.revision
            && self.cached_query == search_query
            && self.cached_platform == Some(platform)
            && self.cached_sort == Some(sort)
        {
            return;
        }
        let q = search_query.trim().to_ascii_lowercase();
        let mut indices: Vec<usize> = library
            .games
            .iter()
            .enumerate()
            .filter(|(_, g)| {
                let platform_ok = match platform {
                    LibraryPlatformFilter::All => true,
                    LibraryPlatformFilter::Psp => !is_ps3_entry(g),
                    LibraryPlatformFilter::Ps3 => is_ps3_entry(g),
                };
                if !platform_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                if let Some(st) = self.game_statuses.get(&g.logical_series_id) {
                    st.search_title_lower.contains(&q)
                        || st.search_series_lower.contains(&q)
                        || st.search_gen_lower.contains(&q)
                        || st.search_disc_ids_lower.iter().any(|d| d.contains(&q))
                } else {
                    g.title.to_ascii_lowercase().contains(&q)
                        || g.logical_series_id.to_ascii_lowercase().contains(&q)
                        || format_platform_generation_badge(g.generation)
                            .to_ascii_lowercase()
                            .contains(&q)
                        || g.discs
                            .iter()
                            .any(|d| d.disc_id.to_ascii_lowercase().contains(&q))
                }
            })
            .map(|(idx, _)| idx)
            .collect();

        let statuses = &self.game_statuses;
        let sort_key = |g: &GameLibraryEntry| -> String {
            statuses
                .get(&g.logical_series_id)
                .map(|s| s.sort_title_lower.clone())
                .unwrap_or_else(|| g.title.to_lowercase())
        };
        match sort {
            LibrarySortOrder::Recent => {
                indices.sort_by(|&ai, &bi| {
                    let a = &library.games[ai];
                    let b = &library.games[bi];
                    b.last_played_unix
                        .unwrap_or(0)
                        .cmp(&a.last_played_unix.unwrap_or(0))
                        .then_with(|| {
                            let ka = statuses
                                .get(&a.logical_series_id)
                                .map(|s| s.sort_title_lower.as_str());
                            let kb = statuses
                                .get(&b.logical_series_id)
                                .map(|s| s.sort_title_lower.as_str());
                            match (ka, kb) {
                                (Some(la), Some(lb)) => la.cmp(lb),
                                _ => sort_key(a).cmp(&sort_key(b)),
                            }
                        })
                });
            }
            LibrarySortOrder::Title => {
                indices.sort_by(|&ai, &bi| {
                    let a = &library.games[ai];
                    let b = &library.games[bi];
                    let ka = statuses
                        .get(&a.logical_series_id)
                        .map(|s| s.sort_title_lower.as_str());
                    let kb = statuses
                        .get(&b.logical_series_id)
                        .map(|s| s.sort_title_lower.as_str());
                    let ord = match (ka, kb) {
                        (Some(la), Some(lb)) => la.cmp(lb),
                        _ => sort_key(a).cmp(&sort_key(b)),
                    };
                    ord.then_with(|| a.logical_series_id.cmp(&b.logical_series_id))
                });
            }
            LibrarySortOrder::DiscId => {
                indices.sort_by(|&ai, &bi| {
                    let a = &library.games[ai];
                    let b = &library.games[bi];
                    a.logical_series_id.cmp(&b.logical_series_id).then_with(|| {
                        let ka = statuses
                            .get(&a.logical_series_id)
                            .map(|s| s.sort_title_lower.as_str());
                        let kb = statuses
                            .get(&b.logical_series_id)
                            .map(|s| s.sort_title_lower.as_str());
                        match (ka, kb) {
                            (Some(la), Some(lb)) => la.cmp(lb),
                            _ => sort_key(a).cmp(&sort_key(b)),
                        }
                    })
                });
            }
        }

        self.visible_ids = indices
            .iter()
            .map(|&i| library.games[i].logical_series_id.clone())
            .collect();
        self.visible_indices = indices;
        self.cached_revision = self.revision;
        self.cached_query.clear();
        self.cached_query.push_str(search_query);
        self.cached_platform = Some(platform);
        self.cached_sort = Some(sort);
    }

    pub fn status_for(&self, series_id: &str) -> Option<&CachedGameStatus> {
        self.game_statuses.get(series_id)
    }
}

/// Platform filter chips for the Game Library toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibraryPlatformFilter {
    #[default]
    All,
    Psp,
    Ps3,
}

/// Sort selector for the Game Library grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LibrarySortOrder {
    #[default]
    Recent,
    Title,
    DiscId,
}

impl LibrarySortOrder {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Title => "Title",
            Self::DiscId => "Disc ID",
        }
    }
}

/// Returns `true` if `entry` represents a PlayStation 3 title rather than PSP.
pub fn is_ps3_entry(entry: &GameLibraryEntry) -> bool {
    if entry.generation == EngineGeneration::Gen3_0 {
        return true;
    }
    let id = entry.logical_series_id.to_ascii_uppercase();
    id.starts_with("BL")
        || id.starts_with("BC")
        || id.starts_with("NPJB")
        || id.starts_with("NPEB")
        || id.starts_with("NPUB")
}

/// Formats an [`EngineGeneration`] as a clean human-readable platform + generation badge
/// (never exposing raw Rust `Debug` enum names like `Gen3_0`).
pub fn format_platform_generation_badge(generation: EngineGeneration) -> &'static str {
    match generation {
        EngineGeneration::Gen1_0 => "PSP · Gen 1.0",
        EngineGeneration::Gen1_1 => "PSP · Gen 1.1",
        EngineGeneration::Gen1_1b => "PSP · Gen 1.1b",
        EngineGeneration::Gen2_0 => "PSP · Gen 2.0",
        EngineGeneration::Gen2_0b => "PSP · Gen 2.0b",
        EngineGeneration::Gen2_0c => "PSP · Gen 2.0c",
        EngineGeneration::Gen2_1 => "PSP · Gen 2.1",
        EngineGeneration::Gen2_2 => "PSP · Gen 2.2",
        EngineGeneration::Gen3_0 => "PS3 · Gen 3.0",
        EngineGeneration::CpkAno => "PSP · 5pb CPK",
        EngineGeneration::CpkSsb => "PSP · SSB CPK",
        EngineGeneration::Unknown => "PSP · Unknown",
    }
}

/// Formats a [`PortraitBackend`] as a concise human-readable label.
pub fn format_portrait_backend_label(backend: PortraitBackend) -> &'static str {
    match backend {
        PortraitBackend::MotionPortraitV1 => "MotionPortrait v1",
        PortraitBackend::MotionPortrait => "MotionPortrait v2",
        PortraitBackend::MotionPortraitUnion => "MotionPortrait Union",
        PortraitBackend::LayeredSprite2d => "2D Layered Sprites",
        PortraitBackend::Live2dAndLayeredSprite2d => "Live2D + 2D Sprites",
        PortraitBackend::Sprite2dAndGmo3d => "2D Sprites + GMO 3D",
        PortraitBackend::Live2dAndSup2d => "Live2D + SUP Sprites",
        PortraitBackend::Phyre3dAndSprite2d => "PhyreEngine 3D + 2D",
        PortraitBackend::Live2dV1 => "Live2D",
        PortraitBackend::Unknown => "Unknown Backend",
    }
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `…` when truncated.
pub fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let prefix: String = text.chars().take(max_chars - 1).collect();
    let trimmed = prefix.trim_end();
    format!("{trimmed}…")
}

/// Formats a `last_played_unix` timestamp using the shared human-readable engine formatter.
pub fn format_last_played_label(unix_secs: u64) -> String {
    format_saved_timestamp(unix_secs)
}

/// Filters and sorts library games consistently for both rendering and keyboard navigation.
#[cfg(test)]
pub fn filter_and_sort_games<'a>(
    games: &'a [GameLibraryEntry],
    search_query: &str,
    platform: LibraryPlatformFilter,
    sort: LibrarySortOrder,
) -> Vec<&'a GameLibraryEntry> {
    let q = search_query.trim().to_ascii_lowercase();
    let mut visible: Vec<&GameLibraryEntry> = games
        .iter()
        .filter(|g| {
            let platform_ok = match platform {
                LibraryPlatformFilter::All => true,
                LibraryPlatformFilter::Psp => !is_ps3_entry(g),
                LibraryPlatformFilter::Ps3 => is_ps3_entry(g),
            };
            if !platform_ok {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            g.title.to_ascii_lowercase().contains(&q)
                || g.logical_series_id.to_ascii_lowercase().contains(&q)
                || format_platform_generation_badge(g.generation)
                    .to_ascii_lowercase()
                    .contains(&q)
                || g.discs
                    .iter()
                    .any(|d| d.disc_id.to_ascii_lowercase().contains(&q))
        })
        .collect();

    match sort {
        LibrarySortOrder::Recent => {
            visible.sort_by(|a, b| {
                b.last_played_unix
                    .unwrap_or(0)
                    .cmp(&a.last_played_unix.unwrap_or(0))
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            });
        }
        LibrarySortOrder::Title => {
            visible.sort_by(|a, b| {
                a.title
                    .to_lowercase()
                    .cmp(&b.title.to_lowercase())
                    .then_with(|| a.logical_series_id.cmp(&b.logical_series_id))
            });
        }
        LibrarySortOrder::DiscId => {
            visible.sort_by(|a, b| {
                a.logical_series_id
                    .cmp(&b.logical_series_id)
                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
            });
        }
    }

    visible
}

/// Computes the next selected `logical_series_id` after moving `delta` entries in `visible_ids`.
pub fn move_library_selection(
    visible_ids: &[String],
    current: Option<&str>,
    delta: isize,
) -> Option<String> {
    if visible_ids.is_empty() {
        return None;
    }
    let cur_idx = current
        .and_then(|cid| visible_ids.iter().position(|id| id == cid))
        .unwrap_or(0) as isize;
    let max_idx = (visible_ids.len() - 1) as isize;
    let next_idx = (cur_idx + delta).clamp(0, max_idx) as usize;
    visible_ids.get(next_idx).cloned()
}

/// User actions emitted by the native Game Library Launcher UI.
#[derive(Debug, Clone)]
pub enum LibraryAction {
    LaunchPlay(String),
    LaunchContinue(String),
    LaunchExplorer(String),
    AddIso,
    AddUmdFolder,
    ScanFolder,
    RefreshLibrary,
    OpenReports,
    AttachDisc2Iso(String),
    AttachDisc2Folder(String),
    InstallLanguagePatch(String),
    ToggleLanguagePatch(String, String, bool),
    ViewLanguagePatchCredits(String, String),
    RemoveLanguagePatch(String, String),
    AddOverrideDir(String),
    RemoveOverrideDir(String, usize),
    PickCustomFont(String),
    ClearCustomFont(String),
    ExportSaveBundle(String),
    ImportSaveBundle(String),
    ImportNativeSaveFolder(String),
    OpenSaveManager(String),
    RemoveGame(String),
}

/// Formats a concise one-line save summary for the Game Library inspector pane.
pub fn format_save_summary_label(summary: Option<&SeriesSaveSummary>) -> String {
    let Some(s) = summary else {
        return "No saves yet".to_string();
    };
    let mut parts = Vec::new();
    if s.slot_count > 0 {
        let noun = if s.slot_count == 1 { "slot" } else { "slots" };
        parts.push(format!("{} {noun}", s.slot_count));
    }
    if s.has_quicksave {
        parts.push("Q.Save".to_string());
    }
    if s.unlocked_cg_count > 0 {
        let noun = if s.unlocked_cg_count == 1 {
            "CG"
        } else {
            "CGs"
        };
        parts.push(format!("{} {noun}", s.unlocked_cg_count));
    }
    if s.cleared_ending_count > 0 {
        let noun = if s.cleared_ending_count == 1 {
            "ending"
        } else {
            "endings"
        };
        parts.push(format!("{} {noun}", s.cleared_ending_count));
    }
    if s.native_vault_count > 0 {
        parts.push(format!("{} native vault", s.native_vault_count));
    }
    if parts.is_empty() {
        if s.has_system_save {
            if s.read_message_count > 0 {
                return format!("{} read line(s)", s.read_message_count);
            }
            return "System save".to_string();
        }
        return "No saves yet".to_string();
    }
    parts.join(" • ")
}

/// Renders the native Game Library Launcher (`egui` + `wgpu` cover art textures) and returns
/// any triggered [`LibraryAction`].
#[allow(clippy::too_many_arguments)]
pub fn render_library_ui<F>(
    ctx: &egui::Context,
    library: &GameLibrary,
    selected_series_id: &mut Option<String>,
    search_filter: &mut String,
    platform_filter: &mut LibraryPlatformFilter,
    sort_order: &mut LibrarySortOrder,
    grid_cols_out: &mut usize,
    saved_series_ids: &HashSet<String>,
    save_summaries: &HashMap<String, SeriesSaveSummary>,
    status_message: &str,
    covers: &mut LibraryCoverTextures,
    view_cache: &mut LibraryViewCache,
    mut upload_rgba: F,
) -> Option<LibraryAction>
where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    let mut action: Option<LibraryAction> = None;

    view_cache.ensure_visible(library, search_filter, *platform_filter, *sort_order);
    let visible_indices = &view_cache.visible_indices;

    // Keep selection pointed at a visible game when possible
    if !visible_indices.is_empty()
        && selected_series_id.as_deref().is_none_or(|id| {
            !visible_indices
                .iter()
                .any(|&i| library.games[i].logical_series_id.as_str() == id)
        })
    {
        *selected_series_id = Some(library.games[visible_indices[0]].logical_series_id.clone());
    } else if visible_indices.is_empty()
        && selected_series_id
            .as_deref()
            .is_none_or(|id| library.find_game(id).is_none())
    {
        *selected_series_id = library.games.first().map(|g| g.logical_series_id.clone());
    }

    // Top launcher toolbar
    egui::TopBottomPanel::top("library_top_bar").show(ctx, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("OpenGuyzware — Game Library")
                    .strong()
                    .size(16.0)
                    .color(Color32::from_rgb(160, 220, 255)),
            );
            ui.separator();
            if ui
                .button("+ Add ISO")
                .on_hover_text("Add a PSP or PS3 .iso image to your library")
                .clicked()
            {
                action = Some(LibraryAction::AddIso);
            }
            if ui
                .button("+ Add Disc Folder")
                .on_hover_text("Add an extracted PSP UMD or PS3 disc directory to your library")
                .clicked()
            {
                action = Some(LibraryAction::AddUmdFolder);
            }
            if ui
                .button("Scan Folder...")
                .on_hover_text(
                    "Scan a folder for PSP/PS3 .iso or extracted disc dumps and auto-pair multi-disc titles",
                )
                .clicked()
            {
                action = Some(LibraryAction::ScanFolder);
            }
            if ui
                .button("↻ Refresh")
                .on_hover_text("Re-check disc availability, language patches, and save summaries")
                .clicked()
            {
                action = Some(LibraryAction::RefreshLibrary);
            }
            if ui
                .button("Reports")
                .on_hover_text("View, edit, and raise GitHub issues for saved bug reports")
                .clicked()
            {
                action = Some(LibraryAction::OpenReports);
            }
            ui.separator();

            // Search box with quick clear
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(search_filter)
                    .desired_width(155.0)
                    .hint_text("Title or Disc ID..."),
            );
            if !search_filter.is_empty() && ui.small_button("×").on_hover_text("Clear search").clicked()
            {
                search_filter.clear();
            }

            ui.separator();
            // Platform filter chips
            ui.selectable_value(platform_filter, LibraryPlatformFilter::All, "All");
            ui.selectable_value(platform_filter, LibraryPlatformFilter::Psp, "PSP");
            ui.selectable_value(platform_filter, LibraryPlatformFilter::Ps3, "PS3");

            ui.separator();
            // Sort selector
            egui::ComboBox::from_id_salt("library_sort_combo")
                .selected_text(format!("Sort: {}", sort_order.label()))
                .width(105.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(sort_order, LibrarySortOrder::Recent, "Recent");
                    ui.selectable_value(sort_order, LibrarySortOrder::Title, "Title");
                    ui.selectable_value(sort_order, LibrarySortOrder::DiscId, "Disc ID");
                });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count_txt = if visible_indices.len() == library.games.len() {
                    format!("{} title(s)", library.games.len())
                } else {
                    format!("{} / {} title(s)", visible_indices.len(), library.games.len())
                };
                ui.label(RichText::new(count_txt).weak().size(12.0));
            });
        });
        ui.add_space(3.0);
    });

    // Bottom status bar
    egui::TopBottomPanel::bottom("library_status_bar").show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(status_message).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    RichText::new("Drag & drop .iso, .ogwsave.zip, SAVEDATA folder, or community patch (.zip/.xdelta/.ppf/.bps) anywhere • Enter: launch")
                        .weak()
                        .size(11.0),
                );
            });
        });
    });

    // Right inspector & per-game configuration panel
    if let Some(sel_id) = selected_series_id.clone() {
        if let Some(game) = library.find_game(&sel_id) {
            let has_save = saved_series_ids.contains(&game.logical_series_id);
            let save_summary = save_summaries.get(&game.logical_series_id);
            egui::SidePanel::right("library_inspector")
                .default_width(340.0)
                .min_width(290.0)
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        render_selected_game_inspector(
                            ui,
                            game,
                            view_cache.status_for(&game.logical_series_id),
                            has_save,
                            save_summary,
                            covers,
                            &mut upload_rgba,
                            &mut action,
                        );
                    });
                });
        }
    }

    // Center responsive game card grid
    egui::CentralPanel::default().show(ctx, |ui| {
        if library.games.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(
                        RichText::new("Your OpenGuyzware Library is Empty")
                            .strong()
                            .size(20.0)
                            .color(Color32::from_rgb(175, 225, 255)),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        "Drag & drop legally dumped PSP/PS3 .iso files (or extracted disc folders) directly onto this window.",
                    );
                    ui.label(
                        RichText::new(
                            "Real ICON0.PNG / PIC1.PNG cover art loads from disc, multi-disc titles pair automatically, and community language patches (.zip / .xdelta / .ppf / .bps) install with one drag-and-drop.",
                        )
                        .weak(),
                    );
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui.button("  + Add .iso Image  ").clicked() {
                            action = Some(LibraryAction::AddIso);
                        }
                        if ui.button("  + Add Disc Folder  ").clicked() {
                            action = Some(LibraryAction::AddUmdFolder);
                        }
                        if ui.button("  Scan ROM Folder...  ").clicked() {
                            action = Some(LibraryAction::ScanFolder);
                        }
                    });
                });
            });
            *grid_cols_out = 1;
            return;
        }

        if visible_indices.is_empty() {
            ui.centered_and_justified(|ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(40.0);
                    ui.label(
                        RichText::new("No titles match the current search or platform filter.")
                            .strong()
                            .size(16.0),
                    );
                    ui.add_space(10.0);
                    if ui.button("Clear Filters").clicked() {
                        search_filter.clear();
                        *platform_filter = LibraryPlatformFilter::All;
                    }
                });
            });
            *grid_cols_out = 1;
            return;
        }

        egui::ScrollArea::vertical().show(ui, |ui| {
            let avail_w = ui.available_width().max(260.0);
            let card_w = 248.0f32;
            let gap = 12.0f32;
            let cols = ((avail_w + gap) / (card_w + gap)).floor().max(1.0) as usize;
            *grid_cols_out = cols;

            for chunk in visible_indices.chunks(cols) {
                ui.horizontal(|ui| {
                    for &game_idx in chunk {
                        let game = &library.games[game_idx];
                        let cached_status = view_cache.status_for(&game.logical_series_id);
                        let is_selected =
                            selected_series_id.as_deref() == Some(game.logical_series_id.as_str());
                        let has_save = saved_series_ids.contains(&game.logical_series_id);
                        let can_launch = cached_status.is_some_and(|s| s.has_available_disc);
                        let icon_tex = game
                            .icon0_cache_path
                            .as_ref()
                            .and_then(|p| covers.get_or_load(p, &mut upload_rgba));

                        let border_col = if is_selected {
                            Color32::from_rgb(120, 215, 255)
                        } else {
                            Color32::from_rgb(58, 74, 102)
                        };
                        let bg_col = if is_selected {
                            Color32::from_rgb(26, 44, 72)
                        } else {
                            Color32::from_rgb(18, 24, 38)
                        };

                        let resp = egui::Frame::NONE
                            .fill(bg_col)
                            .stroke(egui::Stroke::new(
                                if is_selected { 2.0_f32 } else { 1.0_f32 },
                                border_col,
                            ))
                            .corner_radius(8.0)
                            .inner_margin(8.0)
                            .show(ui, |ui| {
                                let inner_w = card_w - 16.0;
                                ui.set_width(inner_w);
                                ui.set_min_height(198.0);

                                // Framed ICON0.PNG well preserving native PSP (144×80) and PS3 (320×176) aspect ratio.
                                let well_h = 114.0;
                                let (well_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(inner_w, well_h),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    well_rect,
                                    5.0,
                                    Color32::from_rgb(10, 14, 24),
                                );
                                ui.painter().rect_stroke(
                                    well_rect,
                                    5.0,
                                    egui::Stroke::new(1.0_f32, Color32::from_rgb(42, 54, 78)),
                                    egui::StrokeKind::Inside,
                                );

                                if let Some((tex_id, dims)) = icon_tex {
                                    let fit = fit_aspect_size(dims, inner_w - 6.0, well_h - 6.0);
                                    let img_rect = egui::Rect::from_center_size(
                                        well_rect.center(),
                                        fit,
                                    );
                                    ui.painter().image(
                                        tex_id,
                                        img_rect,
                                        egui::Rect::from_min_max(
                                            egui::pos2(0.0, 0.0),
                                            egui::pos2(1.0, 1.0),
                                        ),
                                        Color32::WHITE,
                                    );
                                } else {
                                    ui.painter().text(
                                        well_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        &game.logical_series_id,
                                        egui::FontId::proportional(14.0),
                                        Color32::from_rgb(130, 165, 215),
                                    );
                                }

                                // Top-left platform badge pill over cover well
                                let is_ps3 = is_ps3_entry(game);
                                let plat_badge = format_platform_generation_badge(game.generation);
                                let badge_bg = if is_ps3 {
                                    Color32::from_rgba_unmultiplied(45, 78, 155, 230)
                                } else {
                                    Color32::from_rgba_unmultiplied(24, 92, 118, 230)
                                };
                                let badge_pos = egui::pos2(well_rect.left() + 6.0, well_rect.top() + 6.0);
                                let galley = ui.painter().layout_no_wrap(
                                    plat_badge.to_string(),
                                    egui::FontId::proportional(10.0),
                                    Color32::from_rgb(230, 245, 255),
                                );
                                let pill_rect = egui::Rect::from_min_size(
                                    badge_pos,
                                    galley.size() + Vec2::new(8.0, 4.0),
                                );
                                ui.painter().rect_filled(pill_rect, 3.0, badge_bg);
                                ui.painter().galley(
                                    pill_rect.min + Vec2::new(4.0, 2.0),
                                    galley,
                                    Color32::WHITE,
                                );

                                ui.add_space(6.0);
                                let title_trunc = truncate_with_ellipsis(&game.title, 28);
                                ui.label(RichText::new(title_trunc).strong().size(13.0))
                                    .on_hover_text(&game.title);

                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(&game.logical_series_id)
                                            .size(11.0)
                                            .color(Color32::from_rgb(145, 195, 245)),
                                    );
                                    if game.is_multi_disc() {
                                        draw_badge_pill(
                                            ui,
                                            &format!("{} Discs", game.discs.len()),
                                            Color32::from_rgb(26, 78, 62),
                                            Color32::from_rgb(130, 245, 198),
                                        );
                                    } else if game.disc_total > 1 {
                                        draw_badge_pill(
                                            ui,
                                            &format!("1/{} Discs", game.disc_total),
                                            Color32::from_rgb(88, 62, 22),
                                            Color32::from_rgb(250, 204, 118),
                                        );
                                    }
                                    if let Some(lang_badge) = cached_status
                                        .and_then(|s| s.active_language_badge.as_deref())
                                    {
                                        draw_badge_pill(
                                            ui,
                                            &format!("🌐 {lang_badge}"),
                                            Color32::from_rgb(22, 86, 56),
                                            Color32::from_rgb(152, 248, 192),
                                        );
                                    }
                                    if !game.override_dirs.is_empty() {
                                        draw_badge_pill(
                                            ui,
                                            &format!("{} Mod", game.override_dirs.len()),
                                            Color32::from_rgb(48, 76, 30),
                                            Color32::from_rgb(188, 238, 138),
                                        );
                                    }
                                    if game.custom_font_path.is_some() {
                                        draw_badge_pill(
                                            ui,
                                            "Font",
                                            Color32::from_rgb(68, 46, 98),
                                            Color32::from_rgb(220, 184, 255),
                                        );
                                    }
                                    if has_save {
                                        draw_badge_pill(
                                            ui,
                                            "Save",
                                            Color32::from_rgb(30, 62, 92),
                                            Color32::from_rgb(150, 215, 255),
                                        );
                                    }
                                });

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    if ui
                                        .add_enabled(can_launch, egui::Button::new("▶ Launch"))
                                        .clicked()
                                    {
                                        *selected_series_id = Some(game.logical_series_id.clone());
                                        action = Some(LibraryAction::LaunchPlay(
                                            game.logical_series_id.clone(),
                                        ));
                                    }
                                    if has_save
                                        && ui
                                            .add_enabled(
                                                can_launch,
                                                egui::Button::new(
                                                    RichText::new("Continue")
                                                        .color(Color32::from_rgb(145, 238, 195)),
                                                ),
                                            )
                                            .on_hover_text("Resume from the most recent save")
                                            .clicked()
                                    {
                                        *selected_series_id = Some(game.logical_series_id.clone());
                                        action = Some(LibraryAction::LaunchContinue(
                                            game.logical_series_id.clone(),
                                        ));
                                    }
                                });
                            })
                            .response
                            .interact(egui::Sense::click());

                        if resp.clicked() {
                            *selected_series_id = Some(game.logical_series_id.clone());
                        }
                        if resp.double_clicked() && can_launch {
                            *selected_series_id = Some(game.logical_series_id.clone());
                            action = Some(LibraryAction::LaunchPlay(
                                game.logical_series_id.clone(),
                            ));
                        }
                    }
                });
                ui.add_space(gap);
            }
        });
    });

    action
}

fn draw_badge_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).color(fg));
        });
}

#[allow(clippy::too_many_arguments)]
fn render_selected_game_inspector<F>(
    ui: &mut egui::Ui,
    game: &GameLibraryEntry,
    cached_status: Option<&CachedGameStatus>,
    has_save: bool,
    save_summary: Option<&SeriesSaveSummary>,
    covers: &mut LibraryCoverTextures,
    upload_rgba: &mut F,
    action: &mut Option<LibraryAction>,
) where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    let sid = game.logical_series_id.clone();

    // Hero PIC1.PNG backdrop (PSP 480×272 or PS3 1920×1080) or ICON0.PNG fallback
    let hero_path = game
        .pic1_cache_path
        .as_ref()
        .or(game.icon0_cache_path.as_ref());
    if let Some(p) = hero_path {
        if let Some((tex_id, dims)) = covers.get_or_load(p, upload_rgba) {
            let max_w = ui.available_width().max(240.0);
            let fit = fit_aspect_size(dims, max_w, max_w * 0.75);
            ui.add(egui::Image::new((tex_id, fit)).corner_radius(5.0));
            ui.add_space(6.0);
        }
    }

    ui.label(RichText::new(&game.title).strong().size(16.0));
    ui.horizontal_wrapped(|ui| {
        let is_ps3 = is_ps3_entry(game);
        draw_badge_pill(
            ui,
            format_platform_generation_badge(game.generation),
            if is_ps3 {
                Color32::from_rgb(45, 78, 155)
            } else {
                Color32::from_rgb(24, 92, 118)
            },
            Color32::from_rgb(230, 245, 255),
        );
        ui.label(
            RichText::new(format!(
                "{} • {}",
                game.logical_series_id,
                format_portrait_backend_label(game.portrait_backend)
            ))
            .weak()
            .size(12.0),
        );
    });
    if let Some(ts) = game.last_played_unix {
        ui.label(
            RichText::new(format!("Last played: {}", format_last_played_label(ts)))
                .weak()
                .size(11.5),
        );
    }

    ui.add_space(8.0);
    let can_launch = cached_status.is_some_and(|s| s.has_available_disc);
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                can_launch,
                egui::Button::new(RichText::new("▶ Launch").strong().size(14.0)),
            )
            .clicked()
        {
            *action = Some(LibraryAction::LaunchPlay(sid.clone()));
        }
        if has_save
            && ui
                .add_enabled(
                    can_launch,
                    egui::Button::new(
                        RichText::new("↻ Continue")
                            .strong()
                            .size(14.0)
                            .color(Color32::from_rgb(145, 238, 195)),
                    ),
                )
                .on_hover_text("Load the most recent save directly")
                .clicked()
        {
            *action = Some(LibraryAction::LaunchContinue(sid.clone()));
        }
        if ui
            .add_enabled(can_launch, egui::Button::new("Asset Explorer"))
            .clicked()
        {
            *action = Some(LibraryAction::LaunchExplorer(sid.clone()));
        }
    });
    if !can_launch {
        ui.colored_label(
            Color32::from_rgb(255, 120, 120),
            "Disc path not found on disk — re-add ISO or folder.",
        );
    }

    ui.separator();
    ui.label(RichText::new("Paired Discs").strong());
    for (disc_idx, disc) in game.discs.iter().enumerate() {
        let exists = cached_status
            .and_then(|s| s.disc_exists.get(disc_idx).copied())
            .unwrap_or(false);
        ui.horizontal_wrapped(|ui| {
            let status_col = if exists {
                Color32::from_rgb(130, 225, 165)
            } else {
                Color32::from_rgb(255, 120, 120)
            };
            ui.colored_label(
                status_col,
                format!("Disc {} [{}]", disc.disc_number, disc.disc_id),
            );
            let fname = disc
                .path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| disc.path.display().to_string());
            ui.label(RichText::new(fname).weak().size(11.0));
        });
    }
    ui.horizontal(|ui| {
        if ui.button("+ Attach Disc 2 (.iso)").clicked() {
            *action = Some(LibraryAction::AttachDisc2Iso(sid.clone()));
        }
        if ui.button("+ Disc 2 Folder").clicked() {
            *action = Some(LibraryAction::AttachDisc2Folder(sid.clone()));
        }
    });

    ui.separator();
    ui.label(RichText::new("Language Patches (Community Translations)").strong());
    if game.language_patches.is_empty() {
        ui.label(
            RichText::new(
                "Drop any downloaded community patch (.zip, .xdelta, .patch, .ppf, .bps, .ups, .ips, or JSON pack) onto this window.",
            )
            .weak()
            .size(11.5),
        );
    } else {
        for patch in &game.language_patches {
            egui::Frame::NONE
                .fill(if patch.enabled {
                    Color32::from_rgb(20, 42, 34)
                } else {
                    Color32::from_rgb(22, 26, 36)
                })
                .stroke(egui::Stroke::new(
                    1.0_f32,
                    if patch.enabled {
                        Color32::from_rgb(76, 178, 126)
                    } else {
                        Color32::from_rgb(56, 66, 86)
                    },
                ))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::symmetric(6, 5))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let mut enabled = patch.enabled;
                        let lbl = format!("[{}] {}", patch.language_code, patch.display_name);
                        if ui
                            .checkbox(&mut enabled, RichText::new(lbl).strong().size(12.0))
                            .on_hover_text("Toggle between patched language and original Japanese")
                            .clicked()
                        {
                            *action = Some(LibraryAction::ToggleLanguagePatch(
                                sid.clone(),
                                patch.id.clone(),
                                enabled,
                            ));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .small_button("×")
                                .on_hover_text("Uninstall patch (never touches original ISO)")
                                .clicked()
                            {
                                *action = Some(LibraryAction::RemoveLanguagePatch(
                                    sid.clone(),
                                    patch.id.clone(),
                                ));
                            }
                            if ui
                                .small_button("Credits")
                                .on_hover_text("View preserved community README, credits & rules")
                                .clicked()
                            {
                                *action = Some(LibraryAction::ViewLanguagePatchCredits(
                                    sid.clone(),
                                    patch.id.clone(),
                                ));
                            }
                        });
                    });
                    let mut meta_parts = vec![patch.format_label.clone()];
                    if let Some(ref authors) = patch.authors {
                        meta_parts.push(format!("by {authors}"));
                    }
                    if !patch.target_disc_ids.is_empty() {
                        meta_parts.push(patch.target_disc_ids.join(", "));
                    }
                    ui.label(RichText::new(meta_parts.join(" · ")).weak().size(10.5));
                });
            ui.add_space(4.0);
        }
    }
    if ui
        .button("+ Install Community Language Patch...")
        .on_hover_text(
            "Select a downloaded .zip, .xdelta, .patch, .ppf, .bps, .ups, .ips, .tar.gz, or JSON translation pack",
        )
        .clicked()
    {
        *action = Some(LibraryAction::InstallLanguagePatch(sid.clone()));
    }
    ui.label(
        RichText::new("Non-destructive: original disc dumps are never modified; community credits & rules are preserved.")
            .weak()
            .size(10.5),
    );

    ui.separator();
    ui.label(RichText::new("Advanced Mod / Loose-File Overrides").strong());
    if game.override_dirs.is_empty() {
        ui.label(RichText::new("None configured").weak().size(11.5));
    } else {
        for (i, dir) in game.override_dirs.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui
                    .small_button("×")
                    .on_hover_text("Remove override")
                    .clicked()
                {
                    *action = Some(LibraryAction::RemoveOverrideDir(sid.clone(), i));
                }
                ui.label(RichText::new(dir.display().to_string()).size(11.5));
            });
        }
    }
    if ui.button("+ Add Mod / Translation Folder").clicked() {
        *action = Some(LibraryAction::AddOverrideDir(sid.clone()));
    }

    ui.separator();
    ui.label(RichText::new("Custom Font (.ttf / .otf)").strong());
    if let Some(ref fpath) = game.custom_font_path {
        let fname = fpath
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| fpath.display().to_string());
        ui.label(RichText::new(fname).color(Color32::from_rgb(215, 185, 255)));
    } else {
        ui.label(
            RichText::new("System default CJK/Latin font")
                .weak()
                .size(11.5),
        );
    }
    ui.horizontal(|ui| {
        if ui.button("Choose Font...").clicked() {
            *action = Some(LibraryAction::PickCustomFont(sid.clone()));
        }
        if game.custom_font_path.is_some() && ui.button("Reset Font").clicked() {
            *action = Some(LibraryAction::ClearCustomFont(sid.clone()));
        }
    });

    ui.separator();
    ui.label(RichText::new("Saves & Backups").strong());
    let summary_label = format_save_summary_label(save_summary);
    let has_exportable = save_summary.is_some_and(|s| {
        s.slot_count > 0 || s.has_quicksave || s.has_system_save || s.native_vault_count > 0
    });
    if has_exportable {
        ui.label(
            RichText::new(summary_label)
                .size(11.5)
                .color(Color32::from_rgb(168, 224, 255)),
        );
    } else {
        ui.label(RichText::new(summary_label).weak().size(11.5));
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(has_exportable, egui::Button::new("Export .ogwsave.zip…"))
            .on_hover_text("Export saves, thumbnails, system progress, and native vault to a portable bundle")
            .on_disabled_hover_text("No saves or vaulted native folders exist for this title yet")
            .clicked()
        {
            *action = Some(LibraryAction::ExportSaveBundle(sid.clone()));
        }
        if ui
            .button("Import Save…")
            .on_hover_text("Import a .ogwsave.zip bundle (merges safely after backing up existing saves)")
            .clicked()
        {
            *action = Some(LibraryAction::ImportSaveBundle(sid.clone()));
        }
        if ui
            .button("Import Folder…")
            .on_hover_text("Import a native PPSSPP, RPCS3, or Vita3K SAVEDATA folder")
            .clicked()
        {
            *action = Some(LibraryAction::ImportNativeSaveFolder(sid.clone()));
        }
        if ui
            .button("Emulator Saves…")
            .on_hover_text("Scan PPSSPP/RPCS3/Vita3K saves, inspect encryption/fidelity, import, or push vaulted saves back")
            .clicked()
        {
            *action = Some(LibraryAction::OpenSaveManager(sid.clone()));
        }
    });
    ui.label(
        RichText::new(
            "Tip: Drag & drop .ogwsave.zip bundles or SAVEDATA folders onto this window.",
        )
        .weak()
        .size(10.5),
    );

    ui.separator();
    if ui
        .button(RichText::new("Remove from Library").color(Color32::from_rgb(255, 145, 145)))
        .clicked()
    {
        *action = Some(LibraryAction::RemoveGame(sid));
    }
}

/// Computes a display size that fits `dims` within `max_w × max_h` without distorting aspect ratio
/// (defaulting to 16:9 if dimensions are zero).
fn fit_aspect_size(dims: [u32; 2], max_w: f32, max_h: f32) -> Vec2 {
    let (nat_w, nat_h) = if dims[0] > 0 && dims[1] > 0 {
        (dims[0] as f32, dims[1] as f32)
    } else {
        (16.0, 9.0)
    };
    let scale = (max_w / nat_w).min(max_h / nat_h).max(0.0);
    Vec2::new(nat_w * scale, nat_h * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_engine::LibraryDiscEntry;
    use ogw_vfs::AudioMiddleware;

    fn sample_entry(
        id: &str,
        title: &str,
        generation: EngineGeneration,
        last_played_unix: Option<u64>,
    ) -> GameLibraryEntry {
        GameLibraryEntry {
            logical_series_id: id.to_string(),
            title: title.to_string(),
            generation,
            audio_middleware: AudioMiddleware::CriAwbHca,
            portrait_backend: PortraitBackend::Live2dV1,
            disc_total: 1,
            discs: vec![LibraryDiscEntry {
                disc_number: 1,
                disc_id: id.to_string(),
                path: PathBuf::from(format!("{id}.iso")),
                title: None,
            }],
            icon0_cache_path: None,
            pic1_cache_path: None,
            override_dirs: Vec::new(),
            language_patches: Vec::new(),
            custom_font_path: None,
            last_played_unix,
            added_at_unix: 0,
        }
    }

    #[test]
    fn fits_psp_and_ps3_cover_aspect_ratios_without_distortion() {
        let ps3 = fit_aspect_size([1920, 1080], 320.0, 240.0);
        assert!((ps3.x - 320.0).abs() < 1e-3);
        assert!((ps3.y - 180.0).abs() < 1e-3);

        let psp = fit_aspect_size([480, 272], 320.0, 240.0);
        assert!((psp.x - 320.0).abs() < 1e-3);
        assert!((psp.y - (320.0 * 272.0 / 480.0)).abs() < 1e-3);

        let icon = fit_aspect_size([320, 176], 220.0, 92.0);
        assert!((icon.y - 92.0).abs() < 1e-3);
        assert!((icon.x / icon.y - 320.0 / 176.0).abs() < 1e-3);
    }

    #[test]
    fn formats_badges_without_raw_debug_names() {
        assert_eq!(
            format_platform_generation_badge(EngineGeneration::Gen3_0),
            "PS3 · Gen 3.0"
        );
        assert_eq!(
            format_platform_generation_badge(EngineGeneration::Gen2_1),
            "PSP · Gen 2.1"
        );
        assert_eq!(
            format_platform_generation_badge(EngineGeneration::Gen1_1),
            "PSP · Gen 1.1"
        );
        assert!(!format_platform_generation_badge(EngineGeneration::Gen3_0).contains('_'));
        assert_eq!(
            format_portrait_backend_label(PortraitBackend::Phyre3dAndSprite2d),
            "PhyreEngine 3D + 2D"
        );
    }

    #[test]
    fn truncates_titles_with_clean_ellipsis() {
        assert_eq!(truncate_with_ellipsis("Short Title", 28), "Short Title");
        assert_eq!(
            truncate_with_ellipsis("A Very Long Visual Novel Subtitle Here", 16),
            "A Very Long Vis…"
        );
        assert_eq!(truncate_with_ellipsis("ABCDEF", 1), "…");
        assert_eq!(truncate_with_ellipsis("ABCDEF", 0), "");
    }

    #[test]
    fn formats_last_played_timestamp_as_human_readable_date() {
        let formatted = format_last_played_label(1_700_000_000);
        assert_ne!(formatted, "1700000000");
        assert!(formatted.contains("2023-11-14"));
    }

    #[test]
    fn filters_by_platform_and_search_and_sorts_accurately() {
        let games = vec![
            sample_entry(
                "ULJS-00186",
                "Beta Novel",
                EngineGeneration::Gen1_1,
                Some(100),
            ),
            sample_entry("BLJS-10247", "Alpha HD", EngineGeneration::Gen3_0, Some(50)),
            sample_entry(
                "NPJH-50568",
                "Gamma Portable",
                EngineGeneration::Gen2_1,
                Some(200),
            ),
        ];

        let psp_only = filter_and_sort_games(
            &games,
            "",
            LibraryPlatformFilter::Psp,
            LibrarySortOrder::Title,
        );
        assert_eq!(psp_only.len(), 2);
        assert_eq!(psp_only[0].logical_series_id, "ULJS-00186");

        let ps3_only = filter_and_sort_games(
            &games,
            "",
            LibraryPlatformFilter::Ps3,
            LibrarySortOrder::Title,
        );
        assert_eq!(ps3_only.len(), 1);
        assert_eq!(ps3_only[0].logical_series_id, "BLJS-10247");

        let recent = filter_and_sort_games(
            &games,
            "",
            LibraryPlatformFilter::All,
            LibrarySortOrder::Recent,
        );
        assert_eq!(recent[0].logical_series_id, "NPJH-50568");
        assert_eq!(recent[2].logical_series_id, "BLJS-10247");

        let by_id = filter_and_sort_games(
            &games,
            "",
            LibraryPlatformFilter::All,
            LibrarySortOrder::DiscId,
        );
        assert_eq!(by_id[0].logical_series_id, "BLJS-10247");
        assert_eq!(by_id[2].logical_series_id, "ULJS-00186");

        let searched = filter_and_sort_games(
            &games,
            "gen 3.0",
            LibraryPlatformFilter::All,
            LibrarySortOrder::Title,
        );
        assert_eq!(searched.len(), 1);
        assert_eq!(searched[0].logical_series_id, "BLJS-10247");
    }

    #[test]
    fn moves_library_selection_within_bounds() {
        let ids = vec!["A".to_string(), "B".to_string(), "C".to_string()];
        assert_eq!(
            move_library_selection(&ids, Some("A"), 1).as_deref(),
            Some("B")
        );
        assert_eq!(
            move_library_selection(&ids, Some("A"), -2).as_deref(),
            Some("A")
        );
        assert_eq!(
            move_library_selection(&ids, Some("B"), 5).as_deref(),
            Some("C")
        );
        assert_eq!(move_library_selection(&ids, None, 1).as_deref(), Some("B"));
        assert_eq!(move_library_selection(&[], Some("A"), 1), None);
    }

    #[test]
    fn formats_save_summary_label_concisely() {
        assert_eq!(format_save_summary_label(None), "No saves yet");
        assert_eq!(
            format_save_summary_label(Some(&SeriesSaveSummary::default())),
            "No saves yet"
        );

        let full = SeriesSaveSummary {
            slot_count: 3,
            has_quicksave: true,
            has_system_save: true,
            unlocked_cg_count: 14,
            cleared_ending_count: 2,
            native_vault_count: 1,
            ..Default::default()
        };
        assert_eq!(
            format_save_summary_label(Some(&full)),
            "3 slots • Q.Save • 14 CGs • 2 endings • 1 native vault"
        );

        let single = SeriesSaveSummary {
            slot_count: 1,
            has_system_save: true,
            unlocked_cg_count: 1,
            cleared_ending_count: 1,
            ..Default::default()
        };
        assert_eq!(
            format_save_summary_label(Some(&single)),
            "1 slot • 1 CG • 1 ending"
        );

        let sys_only = SeriesSaveSummary {
            has_system_save: true,
            read_message_count: 42,
            ..Default::default()
        };
        assert_eq!(
            format_save_summary_label(Some(&sys_only)),
            "42 read line(s)"
        );
    }
}
