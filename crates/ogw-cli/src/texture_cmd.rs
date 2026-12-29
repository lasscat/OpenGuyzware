//! `ogw-cli dump-textures`: export Legacy UI skin slots and game scene textures to
//! drop-in PNG files plus `_textures_manifest.json` for external HD texture packs.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use ogw_engine::assets::{decode_gim_bundle_with_layout, decode_gim_or_png, SceneAssetResolver};
use ogw_engine::ui_skin::UiSkinResolver;
use ogw_engine::{EngineError, SceneHost};
use ogw_gfx::{decode_psp_tex, DecodedGim, GfxError, GimPixelFormat, SbdStrip, SupSprite};
use ogw_motionportrait::{FuniArchive, FuniEntryKind};
use ogw_vfs::{
    strip_texture_extension, CpkArchive, EngineGeneration, GpdaArchive, MountedVfs, SeekmapEntry,
};
use serde::Serialize;

const FIRST_DAT_TEX_CONTAINERS: &[&str] = &["image_sharing", "logo"];
const ANO_FULLSCREEN_PREFIXES: &[&str] = &[
    "BG", "EVE", "SUB", "END", "LOG", "MEM", "OMA", "TITLE_0", "TODAY_BG", "HOME", "MAP_BG",
    "EMOTION",
];

#[derive(Serialize)]
struct TexturesManifest {
    schema_version: u32,
    disc_id: String,
    generation: String,
    ui_hd_count: usize,
    scene_textures_count: usize,
    exported_files: usize,
    skipped_unsupported: usize,
    errors: Vec<String>,
    ui_slots: Vec<UiSlotManifestEntry>,
    textures: Vec<TextureManifestEntry>,
}

#[derive(Serialize)]
struct UiSlotManifestEntry {
    slot_id: String,
    file: String,
    width: u32,
    height: u32,
    pixel_format: String,
}

#[derive(Serialize)]
struct TextureManifestEntry {
    source: String,
    files: Vec<String>,
    layer_count: usize,
    width: u32,
    height: u32,
}

struct DumpState {
    disc_root: PathBuf,
    filter_lower: Option<String>,
    limit: Option<usize>,
    scene_textures_count: usize,
    exported_files: usize,
    skipped_unsupported: usize,
    errors: Vec<String>,
    textures: Vec<TextureManifestEntry>,
}

impl DumpState {
    fn new(disc_root: PathBuf, filter: Option<String>, limit: Option<usize>) -> Self {
        let filter_lower = filter
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        Self {
            disc_root,
            filter_lower,
            limit,
            scene_textures_count: 0,
            exported_files: 0,
            skipped_unsupported: 0,
            errors: Vec::new(),
            textures: Vec::new(),
        }
    }

    fn matches_filter(&self, haystack: &str) -> bool {
        match &self.filter_lower {
            None => true,
            Some(needle) => haystack.to_ascii_lowercase().contains(needle),
        }
    }

    fn limit_reached(&self) -> bool {
        self.limit
            .is_some_and(|max| self.scene_textures_count >= max)
    }

    fn record_engine_error(&mut self, source: &str, err: EngineError) {
        if matches!(err, EngineError::Gfx(GfxError::UnsupportedFormat(_))) {
            self.skipped_unsupported += 1;
        } else {
            self.errors.push(format!("{source}: {err}"));
        }
    }

    fn record_gfx_error(&mut self, source: &str, err: GfxError) {
        if matches!(err, GfxError::UnsupportedFormat(_)) {
            self.skipped_unsupported += 1;
        } else {
            self.errors.push(format!("{source}: {err}"));
        }
    }

    fn write_single_gim(&mut self, source: &str, rel_stem: &str, gim: &DecodedGim) {
        let Some(clean_stem) = sanitize_rel_path_str(rel_stem) else {
            self.errors
                .push(format!("{source}: invalid output path stem {rel_stem:?}"));
            return;
        };
        let rel_file = format!("{clean_stem}.png");
        let out_path = self.disc_root.join(&rel_file);
        if let Err(err) = save_gim_png(&out_path, gim) {
            self.errors.push(format!("{source}: {err}"));
            return;
        }
        self.scene_textures_count += 1;
        self.exported_files += 1;
        self.textures.push(TextureManifestEntry {
            source: source.to_string(),
            files: vec![rel_file],
            layer_count: 1,
            width: gim.width,
            height: gim.height,
        });
    }

    fn write_layers(&mut self, source: &str, rel_stem: &str, layers: &[DecodedGim]) {
        let Some(clean_stem) = sanitize_rel_path_str(rel_stem) else {
            self.errors
                .push(format!("{source}: invalid output path stem {rel_stem:?}"));
            return;
        };
        if layers.is_empty() {
            self.errors
                .push(format!("{source}: decoded 0 texture layers"));
            return;
        }
        if layers.len() == 1 {
            self.write_single_gim(source, &clean_stem, &layers[0]);
            return;
        }
        let mut files = Vec::with_capacity(layers.len());
        for (idx, gim) in layers.iter().enumerate() {
            let rel_file = format!("{clean_stem}/layer_{idx:02}.png");
            let out_path = self.disc_root.join(&rel_file);
            if let Err(err) = save_gim_png(&out_path, gim) {
                self.errors.push(format!("{source} layer {idx:02}: {err}"));
                return;
            }
            files.push(rel_file);
        }
        self.scene_textures_count += 1;
        self.exported_files += files.len();
        self.textures.push(TextureManifestEntry {
            source: source.to_string(),
            files,
            layer_count: layers.len(),
            width: layers[0].width,
            height: layers[0].height,
        });
    }
}

pub(crate) fn cmd_dump_textures(
    path: PathBuf,
    out_dir: PathBuf,
    ui_only: bool,
    filter: Option<String>,
    limit: Option<usize>,
    skip_bundles: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut host = SceneHost::open(MountedVfs::open(&path)?)?;
    let host_disc_id = host.disc_id().to_string();
    let disc_id = ogw_vfs::format_disc_id(&host_disc_id);
    let generation = host.generation();
    let disc_root = out_dir.join(&disc_id);
    std::fs::create_dir_all(&disc_root)?;

    // Step 1 — Legacy UI skin slots (native 1× PassthroughUiUpscaler)
    let skin = UiSkinResolver::load_for_host(&mut host);
    let mut ui_entries: Vec<(String, Arc<DecodedGim>)> = skin.textures.into_iter().collect();
    ui_entries.sort_by(|a, b| a.0.cmp(&b.0));

    let prefix_host = format!("ui_skin/{host_disc_id}/");
    let prefix_fmt = format!("ui_skin/{disc_id}/");
    let mut ui_slots = Vec::with_capacity(ui_entries.len());
    let mut exported_files = 0usize;
    let mut errors = Vec::new();

    for (key, gim) in ui_entries {
        let raw_slot = key
            .strip_prefix(&prefix_host)
            .or_else(|| key.strip_prefix(&prefix_fmt))
            .unwrap_or(&key);
        let Some(slot_id) = sanitize_rel_path_str(raw_slot) else {
            errors.push(format!("ui_skin {key}: invalid slot id {raw_slot:?}"));
            continue;
        };
        let rel_file = format!("ui_hd/{slot_id}.png");
        let out_path = disc_root.join(&rel_file);
        if let Err(err) = save_gim_png(&out_path, &gim) {
            errors.push(format!("ui_skin {key}: {err}"));
            continue;
        }
        exported_files += 1;
        ui_slots.push(UiSlotManifestEntry {
            slot_id,
            file: rel_file,
            width: gim.width,
            height: gim.height,
            pixel_format: format!("{:?}", gim.pixel_format),
        });
    }

    drop(host);

    // Step 2 — Scene textures (unless --ui-only)
    let mut state = DumpState::new(disc_root.clone(), filter, limit);
    state.exported_files = exported_files;
    state.errors = errors;

    if !ui_only {
        let mut vfs = MountedVfs::open(&path)?;
        dump_first_dat_textures(&vfs, &mut state);
        dump_seekmap_textures(&mut vfs, &mut state);
        dump_loose_gim_files(&mut vfs, &mut state);
        if !skip_bundles && !state.limit_reached() {
            let mut resolver = SceneAssetResolver::index(&vfs);
            dump_gen3_phyre_bundles(&mut vfs, &mut resolver, &mut state);
            dump_funi_bundles(&mut vfs, &resolver, &mut state);
            if vfs.features().generation == EngineGeneration::CpkAno {
                dump_cpk_ano_textures(&mut vfs, &mut state);
            } else if vfs.features().generation == EngineGeneration::CpkSsb {
                dump_cpk_ssb_textures(&mut vfs, &mut state);
            }
        }
    }

    let manifest = TexturesManifest {
        schema_version: 1,
        disc_id: disc_id.clone(),
        generation: format!("{generation:?}"),
        ui_hd_count: ui_slots.len(),
        scene_textures_count: state.scene_textures_count,
        exported_files: state.exported_files,
        skipped_unsupported: state.skipped_unsupported,
        errors: state.errors,
        ui_slots,
        textures: state.textures,
    };

    let manifest_path = disc_root.join("_textures_manifest.json");
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    println!(
        "Exported {} UI HD slot(s) and {} scene texture(s) ({} PNG file(s), {} unsupported skipped, {} error(s)) for {disc_id} to {}",
        manifest.ui_hd_count,
        manifest.scene_textures_count,
        manifest.exported_files,
        manifest.skipped_unsupported,
        manifest.errors.len(),
        disc_root.display()
    );
    Ok(())
}

fn dump_first_dat_textures(vfs: &MountedVfs, state: &mut DumpState) {
    if state.limit_reached() {
        return;
    }
    let Ok(first) = vfs.first_dat() else {
        return;
    };
    for (idx, top) in first.entries().iter().enumerate() {
        if state.limit_reached() {
            break;
        }
        let container_raw = top.name.trim_end_matches(' ');
        let container_low = container_raw.to_ascii_lowercase();
        let container_base = container_low.strip_suffix(".dat").unwrap_or(&container_low);
        if !FIRST_DAT_TEX_CONTAINERS.contains(&container_base) {
            continue;
        }
        let Ok(raw) = first.entry_bytes(idx) else {
            continue;
        };
        let Ok(sub_gpda) = GpdaArchive::parse(raw) else {
            continue;
        };
        for (sub_idx, sub) in sub_gpda.entries().iter().enumerate() {
            if state.limit_reached() {
                break;
            }
            let sub_name = sub.name.trim_end_matches(' ');
            if !is_first_dat_texture_name(sub_name) {
                continue;
            }
            let Some(stem) = strip_texture_extension(sub_name) else {
                continue;
            };
            let rel_stem = format!("first.dat/{container_raw}/{stem}");
            let source = format!("first.dat/{container_raw}/{sub_name}");
            if !state.matches_filter(&format!("{source} {rel_stem}")) {
                continue;
            }
            let sub_bytes = match sub_gpda.entry_bytes(sub_idx) {
                Ok(b) => b,
                Err(err) => {
                    state.errors.push(format!("{source}: {err}"));
                    continue;
                }
            };
            match decode_gim_bundle_with_layout(&source, sub_bytes) {
                Ok((layers, _)) => state.write_layers(&source, &rel_stem, &layers),
                Err(err) => state.record_engine_error(&source, err),
            }
        }
    }
}

fn dump_seekmap_textures(vfs: &mut MountedVfs, state: &mut DumpState) {
    if state.limit_reached() {
        return;
    }
    let Some((root_name, entries)) = vfs.seekmap().map(|map| {
        let items: Vec<SeekmapEntry> = map
            .leaf_entries()
            .filter(|entry| strip_texture_extension(entry.name.trim_end_matches(' ')).is_some())
            .cloned()
            .collect();
        (map.root_name.clone(), items)
    }) else {
        return;
    };

    for entry in entries {
        if state.limit_reached() {
            break;
        }
        let Some(rel_stem) = seekmap_rel_stem(&entry.path, &root_name) else {
            continue;
        };
        if !state.matches_filter(&format!("{} {rel_stem}", entry.path)) {
            continue;
        }
        let raw = match vfs.read_seekmap_entry(&entry) {
            Ok(b) => b,
            Err(err) => {
                state.errors.push(format!("{}: {err}", entry.path));
                continue;
            }
        };
        match decode_gim_bundle_with_layout(&entry.path, &raw) {
            Ok((layers, _)) => state.write_layers(&entry.path, &rel_stem, &layers),
            Err(err) => state.record_engine_error(&entry.path, err),
        }
    }
}

fn dump_loose_gim_files(vfs: &mut MountedVfs, state: &mut DumpState) {
    if state.limit_reached() {
        return;
    }
    let files: Vec<String> = vfs
        .umd()
        .list_files()
        .into_iter()
        .map(|f| f.path)
        .filter(|p| p.to_ascii_lowercase().ends_with(".gim"))
        .collect();

    for umd_path in files {
        if state.limit_reached() {
            break;
        }
        let stripped = strip_ascii_prefix(&umd_path, "PSP_GAME/USRDIR/")
            .or_else(|| strip_ascii_prefix(&umd_path, "PS3_GAME/USRDIR/"))
            .unwrap_or(&umd_path);
        let Some(rel_stem) = strip_texture_extension(stripped) else {
            continue;
        };
        if !state.matches_filter(&format!("{umd_path} {rel_stem}")) {
            continue;
        }
        let raw = match vfs.umd_mut().read_file(&umd_path) {
            Ok(b) => b,
            Err(err) => {
                state.errors.push(format!("{umd_path}: {err}"));
                continue;
            }
        };
        match decode_gim_bundle_with_layout(&umd_path, &raw) {
            Ok((layers, _)) => state.write_layers(&umd_path, rel_stem, &layers),
            Err(err) => state.record_engine_error(&umd_path, err),
        }
    }
}

fn dump_gen3_phyre_bundles(
    vfs: &mut MountedVfs,
    resolver: &mut SceneAssetResolver,
    state: &mut DumpState,
) {
    for (folder, names, is_stage) in [
        ("model", resolver.gen3_model_bundle_names(), false),
        ("stage", resolver.gen3_stage_bundle_names(), true),
    ] {
        for bundle_name in names {
            if state.limit_reached() {
                return;
            }
            let result = if is_stage {
                resolver.resolve_gen3_stage_bundle(vfs, &bundle_name)
            } else {
                resolver.resolve_gen3_phyre_bundle(vfs, &bundle_name)
            };
            let bundle = match result {
                Ok(Some(b)) => b,
                Ok(None) => continue,
                Err(err) => {
                    state.record_engine_error(&format!("{folder}/{bundle_name}"), err);
                    continue;
                }
            };

            // Deduplicate textures sharing the same stem inside one bundle, keeping the largest.
            let mut best_by_stem: BTreeMap<String, (String, Arc<DecodedGim>)> = BTreeMap::new();
            for (key, gim) in &bundle.textures {
                let Some(entry_name) = key.splitn(4, ':').nth(3) else {
                    continue;
                };
                let Some(tex_stem) = strip_texture_extension(entry_name) else {
                    continue;
                };
                let stem_key = tex_stem.to_ascii_lowercase();
                let area = u64::from(gim.width) * u64::from(gim.height);
                let replace = best_by_stem.get(&stem_key).is_none_or(|(_, existing)| {
                    area > u64::from(existing.width) * u64::from(existing.height)
                });
                if replace {
                    best_by_stem.insert(stem_key, (tex_stem.to_string(), Arc::clone(gim)));
                }
            }

            for (_, (tex_stem, gim)) in best_by_stem {
                if state.limit_reached() {
                    return;
                }
                let rel_stem = format!("{folder}/{bundle_name}/{tex_stem}");
                if !state.matches_filter(&rel_stem) {
                    continue;
                }
                state.write_single_gim(&rel_stem, &rel_stem, &gim);
            }
        }
    }
}

fn dump_funi_bundles(vfs: &mut MountedVfs, resolver: &SceneAssetResolver, state: &mut DumpState) {
    let entries = resolver.funi_entries().to_vec();
    for entry in entries {
        if state.limit_reached() {
            return;
        }
        let clean_name = entry.name.trim_end_matches(' ');
        let bundle_stem = strip_ascii_suffix(clean_name, ".funi.gz")
            .or_else(|| strip_ascii_suffix(clean_name, ".funi"))
            .unwrap_or(clean_name);
        let rel_stem = format!("funi/{bundle_stem}");
        if !state.matches_filter(&format!("{} {rel_stem}", entry.path)) {
            continue;
        }
        let raw = match vfs.read_seekmap_entry(&entry) {
            Ok(b) => b,
            Err(err) => {
                state.errors.push(format!("{}: {err}", entry.path));
                continue;
            }
        };
        let funi = match FuniArchive::parse(&raw) {
            Ok(f) => f,
            Err(err) => {
                state.errors.push(format!("{}: {err}", entry.path));
                continue;
            }
        };
        let mut layers = Vec::new();
        for (idx, sub) in funi.entries.iter().enumerate() {
            if sub.size == 0 || !matches!(sub.kind, FuniEntryKind::Gim) {
                continue;
            }
            let Some(sub_bytes) = funi.entry_bytes(idx) else {
                continue;
            };
            match decode_gim_or_png(sub_bytes) {
                Ok(gim) => layers.push(gim),
                Err(err) => state.record_engine_error(&format!("{}:{}", entry.path, sub.name), err),
            }
        }
        if !layers.is_empty() {
            state.write_layers(&entry.path, &rel_stem, &layers);
        }
    }
}

fn dump_cpk_ano_textures(vfs: &mut MountedVfs, state: &mut DumpState) {
    const CPK_PATH: &str = "PSP_GAME/USRDIR/GRAPH.CPK";
    if state.limit_reached() || !vfs.umd().exists(CPK_PATH) {
        return;
    }
    let cpk_bytes = match vfs.umd_mut().read_file(CPK_PATH) {
        Ok(b) => b,
        Err(err) => {
            state.errors.push(format!("{CPK_PATH}: {err}"));
            return;
        }
    };
    let cpk = match CpkArchive::parse(&cpk_bytes) {
        Ok(c) => c,
        Err(err) => {
            state.errors.push(format!("{CPK_PATH}: {err}"));
            return;
        }
    };

    for entry in cpk.entries() {
        if state.limit_reached() {
            break;
        }
        let leaf = entry
            .file_name
            .trim()
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or(&entry.file_name)
            .to_string();
        let low = leaf.to_ascii_lowercase();
        let is_psp = low.ends_with(".psp");
        let is_gim = low.ends_with(".gim");
        if !is_psp && !is_gim {
            continue;
        }
        let Some(stem) = strip_texture_extension(&leaf) else {
            continue;
        };
        let rel_stem = format!("graph/{stem}");
        let source = format!("GRAPH.CPK/{}", entry.file_name);
        if !state.matches_filter(&format!("{source} {rel_stem}")) {
            continue;
        }
        let raw = match cpk.read_entry_decompressed(&cpk_bytes, entry) {
            Ok(b) => b,
            Err(err) => {
                state.errors.push(format!("{source}: {err}"));
                continue;
            }
        };
        if is_psp {
            match decode_ano_psp_gim(&leaf, &raw) {
                Ok(gim) => state.write_single_gim(&source, &rel_stem, &gim),
                Err(err) => state.record_gfx_error(&source, err),
            }
        } else {
            match decode_gim_or_png(&raw) {
                Ok(gim) => state.write_single_gim(&source, &rel_stem, &gim),
                Err(err) => state.record_engine_error(&source, err),
            }
        }
    }
}

fn dump_cpk_ssb_textures(vfs: &mut MountedVfs, state: &mut DumpState) {
    const CPK_PATH: &str = "PSP_GAME/USRDIR/DATA.cpk";
    if state.limit_reached() || !vfs.umd().exists(CPK_PATH) {
        return;
    }
    let cpk_bytes = match vfs.umd_mut().read_file(CPK_PATH) {
        Ok(b) => b,
        Err(err) => {
            state.errors.push(format!("{CPK_PATH}: {err}"));
            return;
        }
    };
    let cpk = match CpkArchive::parse(&cpk_bytes) {
        Ok(c) => c,
        Err(err) => {
            state.errors.push(format!("{CPK_PATH}: {err}"));
            return;
        }
    };

    for entry in cpk.entries() {
        if state.limit_reached() {
            break;
        }
        let leaf = entry
            .file_name
            .trim()
            .replace('\\', "/")
            .rsplit('/')
            .next()
            .unwrap_or(&entry.file_name)
            .to_string();
        let low = leaf.to_ascii_lowercase();
        let is_sup = low.ends_with(".sup");
        let is_sbd = low.ends_with(".sbd");
        let is_gim = low.ends_with(".gim");
        if !is_sup && !is_sbd && !is_gim {
            continue;
        }
        let stem = if is_sup || is_sbd {
            &leaf[..leaf.len() - 4]
        } else {
            match strip_texture_extension(&leaf) {
                Some(s) => s,
                None => continue,
            }
        };
        if stem.is_empty() {
            continue;
        }
        let rel_stem = format!("data_cpk/{stem}");
        let source = format!("DATA.cpk/{}", entry.file_name);
        if !state.matches_filter(&format!("{source} {rel_stem}")) {
            continue;
        }
        let raw = match cpk.read_entry_decompressed(&cpk_bytes, entry) {
            Ok(b) => b,
            Err(err) => {
                state.errors.push(format!("{source}: {err}"));
                continue;
            }
        };
        if is_sup {
            match SupSprite::parse(&raw).and_then(|sup| sup.decode_rgba()) {
                Ok(gim) => state.write_single_gim(&source, &rel_stem, &gim),
                Err(err) => state.record_gfx_error(&source, err),
            }
        } else if is_sbd {
            match SbdStrip::parse(&raw).and_then(|sbd| sbd.decode_rgba()) {
                Ok(gim) => state.write_single_gim(&source, &rel_stem, &gim),
                Err(err) => state.record_gfx_error(&source, err),
            }
        } else {
            match decode_gim_or_png(&raw) {
                Ok(gim) => state.write_single_gim(&source, &rel_stem, &gim),
                Err(err) => state.record_engine_error(&source, err),
            }
        }
    }
}

fn decode_ano_psp_gim(leaf: &str, raw: &[u8]) -> ogw_gfx::Result<DecodedGim> {
    let mut psp = decode_psp_tex(raw)?;
    let up = leaf.to_ascii_uppercase();
    if psp.width == 512
        && psp.height == 512
        && ANO_FULLSCREEN_PREFIXES
            .iter()
            .any(|prefix| up.starts_with(prefix))
    {
        psp = psp.crop(0, 0, 480, 272)?;
    }
    Ok(DecodedGim {
        width: psp.width,
        height: psp.height,
        rgba: psp.rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: true,
        file_info: Some(leaf.to_string()),
    })
}

fn is_first_dat_texture_name(name: &str) -> bool {
    let low = name.trim_end_matches(' ').to_ascii_lowercase();
    low.ends_with(".gim")
        || low.ends_with(".gim.gz")
        || low.ends_with(".dds.phyre")
        || low.ends_with(".tga.phyre")
}

fn seekmap_rel_stem(entry_path: &str, root_name: &str) -> Option<String> {
    let normalized = entry_path.replace('\\', "/");
    let mut trimmed = normalized.trim_end_matches(' ').trim_start_matches('/');
    for prefix in [root_name, "res.dat", "resource.dat"] {
        let with_slash = format!("{}/", prefix.trim_end_matches('/'));
        if let Some(rest) = strip_ascii_prefix(trimmed, &with_slash) {
            trimmed = rest;
            break;
        }
    }
    let stem = strip_texture_extension(trimmed)?;
    sanitize_rel_path_str(stem)
}

fn strip_ascii_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

fn strip_ascii_suffix<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    if s.len() >= suffix.len() && s[s.len() - suffix.len()..].eq_ignore_ascii_case(suffix) {
        Some(&s[..s.len() - suffix.len()])
    } else {
        None
    }
}

fn sanitize_rel_path_str(raw: &str) -> Option<String> {
    let normalized = raw.replace('\\', "/");
    let mut parts = Vec::new();
    for comp in Path::new(&normalized).components() {
        match comp {
            Component::Normal(p) => {
                let s = p.to_str()?.trim_end_matches(' ');
                if !s.is_empty() {
                    parts.push(s.to_string());
                }
            }
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn save_gim_png(path: &Path, gim: &DecodedGim) -> Result<(), Box<dyn std::error::Error>> {
    if gim.width == 0 || gim.height == 0 {
        return Err("image has zero width or height".into());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    gim.save_png(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

    fn build_synthetic_gim(width: u16, height: u16, rgba: [u8; 4]) -> Vec<u8> {
        let pixel_bytes = usize::from(width) * usize::from(height) * 4;
        let img_data_len = 0x40 + pixel_bytes;
        let img_chunk_size = 16 + img_data_len;
        let pic_chunk_size = 16 + img_chunk_size;
        let root_chunk_size = 16 + pic_chunk_size;

        let mut out = Vec::with_capacity(16 + root_chunk_size);
        out.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");

        let push_chunk = |buf: &mut Vec<u8>, ctype: u16, next: u32, child: u32, data: u32| {
            buf.extend_from_slice(&ctype.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&next.to_le_bytes());
            buf.extend_from_slice(&child.to_le_bytes());
            buf.extend_from_slice(&data.to_le_bytes());
        };

        push_chunk(&mut out, 0x0002, root_chunk_size as u32, 16, 16);
        push_chunk(&mut out, 0x0003, pic_chunk_size as u32, 16, 16);
        push_chunk(
            &mut out,
            0x0004,
            img_chunk_size as u32,
            img_chunk_size as u32,
            16,
        );

        let mut hdr = [0u8; 0x40];
        hdr[0x00..0x02].copy_from_slice(&48u16.to_le_bytes());
        hdr[0x04..0x06].copy_from_slice(&3u16.to_le_bytes()); // RGBA8888
        hdr[0x06..0x08].copy_from_slice(&0u16.to_le_bytes()); // Linear
        hdr[0x08..0x0A].copy_from_slice(&width.to_le_bytes());
        hdr[0x0A..0x0C].copy_from_slice(&height.to_le_bytes());
        hdr[0x0C..0x0E].copy_from_slice(&32u16.to_le_bytes());
        hdr[0x0E..0x10].copy_from_slice(&4u16.to_le_bytes());
        hdr[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x12..0x14].copy_from_slice(&2u16.to_le_bytes());
        hdr[0x18..0x1C].copy_from_slice(&0x30u32.to_le_bytes());
        hdr[0x1C..0x20].copy_from_slice(&0x40u32.to_le_bytes());
        hdr[0x20..0x24].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());
        hdr[0x2A..0x2C].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x2E..0x30].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x30..0x34].copy_from_slice(&0x40u32.to_le_bytes());
        out.extend_from_slice(&hdr);

        for _ in 0..(usize::from(width) * usize::from(height)) {
            out.extend_from_slice(&rgba);
        }
        out
    }

    fn build_sfo(disc_id: &str, title: &str) -> Vec<u8> {
        let mut keys = Vec::new();
        let mut data = Vec::new();
        let mut index = Vec::new();
        let add_str = |keys: &mut Vec<u8>,
                       data: &mut Vec<u8>,
                       index: &mut Vec<(u16, u16, u32, u32, u32)>,
                       k: &str,
                       v: &str| {
            let ko = keys.len() as u16;
            keys.extend_from_slice(k.as_bytes());
            keys.push(0);
            let doff = data.len() as u32;
            let raw = v.as_bytes();
            let dlen = (raw.len() + 1) as u32;
            let dmax = dlen.div_ceil(4) * 4;
            data.extend_from_slice(raw);
            data.resize(data.len() + (dmax as usize - raw.len()), 0);
            index.push((ko, 0x0204u16, dlen, dmax, doff));
        };
        add_str(&mut keys, &mut data, &mut index, "DISC_ID", disc_id);
        add_str(&mut keys, &mut data, &mut index, "TITLE", title);
        while keys.len() % 4 != 0 {
            keys.push(0);
        }
        let k_start = 20u32 + index.len() as u32 * 16;
        let d_start = k_start + keys.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"\x00PSF");
        out.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        out.extend_from_slice(&k_start.to_le_bytes());
        out.extend_from_slice(&d_start.to_le_bytes());
        out.extend_from_slice(&(index.len() as u32).to_le_bytes());
        for (ko, fmt, dlen, dmax, doff) in index {
            out.extend_from_slice(&ko.to_le_bytes());
            out.extend_from_slice(&fmt.to_le_bytes());
            out.extend_from_slice(&dlen.to_le_bytes());
            out.extend_from_slice(&dmax.to_le_bytes());
            out.extend_from_slice(&doff.to_le_bytes());
        }
        out.extend_from_slice(&keys);
        out.extend_from_slice(&data);
        out
    }

    fn build_synthetic_umd_with_textures(root: &Path) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();
        std::fs::write(
            root.join("PSP_GAME/PARAM.SFO"),
            build_sfo("NPJH50568", "Synthetic Test"),
        )
        .unwrap();

        let bg_gim = build_synthetic_gim(8, 6, [20, 80, 200, 255]);
        let ch_layer0 = build_synthetic_gim(4, 4, [200, 40, 40, 255]);
        let ch_layer1 = build_synthetic_gim(4, 4, [40, 200, 80, 255]);
        let ch_bundle = build_synthetic_gpda(&[("00.gim", &ch_layer0), ("01.gim", &ch_layer1)]);

        let mut res_dat = vec![0u8; 16384];
        res_dat[0..bg_gim.len()].copy_from_slice(&bg_gim);
        res_dat[8192..8192 + ch_bundle.len()].copy_from_slice(&ch_bundle);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &res_dat).unwrap();

        let sm_text = format!(
            "res.dat 0 16384 0 0 2 \r\n\
             \timage_bg 0 8192 0 0 1 \r\n\
             \t\tBG00A.gim 0 {} {} \r\n\
             \timage_charactor 8192 8192 0 0 1 \r\n\
             \t\tCH01.gim 8192 {} {} \r\n",
            bg_gim.len(),
            crc32_mpeg2(&bg_gim),
            ch_bundle.len(),
            crc32_mpeg2(&ch_bundle),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"")]);
        let script_gpda = build_synthetic_gpda(&[
            ("zz1.tmp", &0u32.to_le_bytes()),
            ("zz2.tmp", &0u32.to_le_bytes()),
            ("zz3.tmp", &0u32.to_le_bytes()),
        ]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    }

    #[test]
    fn parses_dump_textures_cli_flags() {
        let cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "dump-textures",
            "game.iso",
            "out_packs",
            "--ui-only",
            "--filter",
            "image_bg",
            "--limit",
            "10",
            "--skip-bundles",
        ])
        .unwrap();
        match cli.command {
            crate::Commands::DumpTextures {
                path,
                out_dir,
                ui_only,
                filter,
                limit,
                skip_bundles,
            } => {
                assert_eq!(path, PathBuf::from("game.iso"));
                assert_eq!(out_dir, PathBuf::from("out_packs"));
                assert!(ui_only);
                assert_eq!(filter.as_deref(), Some("image_bg"));
                assert_eq!(limit, Some(10));
                assert!(skip_bundles);
            }
            _ => panic!("expected DumpTextures subcommand"),
        }
    }

    #[test]
    fn dumps_single_and_multilayer_scene_textures_and_respects_flags() {
        let base = std::env::temp_dir().join(format!(
            "ogw_dump_tex_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let umd_dir = base.join("umd");
        build_synthetic_umd_with_textures(&umd_dir);

        // Full dump
        let out_full = base.join("out_full");
        cmd_dump_textures(umd_dir.clone(), out_full.clone(), false, None, None, false).unwrap();

        let disc_root = out_full.join("NPJH-50568");
        let bg_png = disc_root.join("image_bg/BG00A.png");
        let l0_png = disc_root.join("image_charactor/CH01/layer_00.png");
        let l1_png = disc_root.join("image_charactor/CH01/layer_01.png");
        assert!(bg_png.is_file());
        assert!(l0_png.is_file());
        assert!(l1_png.is_file());

        let bg_decoded = ogw_gfx::decode_png_rgba(&std::fs::read(&bg_png).unwrap()).unwrap();
        assert_eq!((bg_decoded.width, bg_decoded.height), (8, 6));
        let l0_decoded = ogw_gfx::decode_png_rgba(&std::fs::read(&l0_png).unwrap()).unwrap();
        assert_eq!((l0_decoded.width, l0_decoded.height), (4, 4));

        let manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(disc_root.join("_textures_manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest["schema_version"], 1);
        assert_eq!(manifest["disc_id"], "NPJH-50568");
        assert_eq!(manifest["scene_textures_count"], 2);
        assert_eq!(manifest["exported_files"], 3);
        assert_eq!(manifest["skipped_unsupported"], 0);
        assert_eq!(manifest["errors"].as_array().unwrap().len(), 0);
        assert_eq!(manifest["textures"].as_array().unwrap().len(), 2);

        // --filter
        let out_filter = base.join("out_filter");
        cmd_dump_textures(
            umd_dir.clone(),
            out_filter.clone(),
            false,
            Some("image_bg".to_string()),
            None,
            false,
        )
        .unwrap();
        assert!(out_filter.join("NPJH-50568/image_bg/BG00A.png").is_file());
        assert!(!out_filter
            .join("NPJH-50568/image_charactor/CH01/layer_00.png")
            .exists());

        // --limit
        let out_limit = base.join("out_limit");
        cmd_dump_textures(
            umd_dir.clone(),
            out_limit.clone(),
            false,
            None,
            Some(1),
            false,
        )
        .unwrap();
        let limit_manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(out_limit.join("NPJH-50568/_textures_manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(limit_manifest["scene_textures_count"], 1);

        // --ui-only
        let out_ui = base.join("out_ui");
        cmd_dump_textures(umd_dir, out_ui.clone(), true, None, None, false).unwrap();
        assert!(!out_ui.join("NPJH-50568/image_bg/BG00A.png").exists());
        let ui_manifest: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(out_ui.join("NPJH-50568/_textures_manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(ui_manifest["scene_textures_count"], 0);

        let _ = std::fs::remove_dir_all(&base);
    }
}
