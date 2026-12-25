//! Gen 3.0 PS3 (*Oreimo Happy End*, `BLJS-10238`) catalog loaders for the
//! Free Photo / 3D Heroine & Stage Viewer, SNS Timeline Explorer, and Ending
//! Movie overlay scripts.

use std::collections::BTreeMap;

use ogw_script::{
    EnvFreePhotoSession, EnvSnsData, FreePhotoCostumeCsv, FreePhotoHeroineDefault,
    FreePhotoStageCsv, FreeViewAccCsv, FreeViewCharaCsv, ModelCsv, MotionChangeListCsv,
    MotionListCsv, MovieOverlayScriptCsv, SnsEventTriggerEntry, SnsPostEntry, SnsScheduleEntry,
    SnsTweetCsv,
};
use ogw_vfs::{EngineGeneration, GpdaArchive, MountedVfs};
use serde::{Deserialize, Serialize};

use crate::fingerprint::Result;
use crate::scene::gen3_stage_bundle_for_name;

/// Linked costume entry in the Gen 3.0 Free Photo / 3D Heroine Viewer catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gen3CostumeCatalogEntry {
    pub heroine_name: String,
    pub costume_name: String,
    pub call_name: String,
    pub model_bundle_stem: Option<String>,
    pub motion_bundle_stem: Option<String>,
    pub thumbnail_name: Option<String>,
    pub stage_allowed: Vec<bool>,
}

/// Linked stage entry in the Gen 3.0 Free Photo / 3D Stage Viewer catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gen3StageCatalogEntry {
    pub index: usize,
    pub display_name: String,
    pub call_name: String,
    pub bg_texture: Option<String>,
    pub stage_bundle_stem: Option<String>,
}

/// Linked accessory entry in the Gen 3.0 Free View catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gen3AccessoryCatalogEntry {
    pub label: String,
    pub thumbnail_name: String,
    /// Matched `RESOURCE.DAT/model.dat/acc_*.dat` bundle stem (without `.dat`), if resolved.
    #[serde(default)]
    pub bundle_stem: Option<String>,
}

/// Complete Free Photo / 3D Heroine & Stage Viewer catalog loaded from a Gen 3.0 disc.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Gen3FreePhotoCatalog {
    pub costumes: Vec<Gen3CostumeCatalogEntry>,
    pub stages: Vec<Gen3StageCatalogEntry>,
    pub accessories: Vec<Gen3AccessoryCatalogEntry>,
    pub heroine_defaults: Vec<FreePhotoHeroineDefault>,
    /// Available motion clip lists keyed by lowercase `ADV_*` motion bundle stem.
    pub motion_lists: BTreeMap<String, MotionListCsv>,
}

/// Parsed SNS timeline data for a single heroine route (`csv01_kirino`..`csv05_manami`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gen3SnsRouteCatalog {
    pub route_index: usize,
    pub route_name: String,
    pub posts: Vec<SnsPostEntry>,
    pub schedule: Vec<SnsScheduleEntry>,
    pub b_event_triggers: Vec<SnsEventTriggerEntry>,
    pub sa_event_triggers: Vec<SnsEventTriggerEntry>,
}

/// Complete Gen 3.0 SNS Extras catalog loaded from `ENV_SNS.DAT` + `RESOURCE.DAT/sns.dat`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Gen3SnsCatalog {
    pub env: Option<EnvSnsData>,
    pub routes: Vec<Gen3SnsRouteCatalog>,
    pub avatar_names: Vec<String>,
}

fn read_umd_bytes(vfs: &mut MountedVfs, candidates: &[&str]) -> Option<Vec<u8>> {
    for &path in candidates {
        if vfs.umd().exists(path) {
            if let Ok(bytes) = vfs.umd_mut().read_file(path) {
                return Some(bytes);
            }
        }
    }
    None
}

fn lookup_costume_model<'a>(csv: &'a ModelCsv, costume_name: &str) -> Option<&'a str> {
    if let Some(found) = csv.find_bundle(costume_name) {
        return Some(found);
    }
    let q_norm = costume_name.trim().replace('＿', "_");
    csv.entries
        .iter()
        .find(|e| e.costume_name.trim().replace('＿', "_") == q_norm)
        .map(|e| e.model_bundle_stem.as_str())
}

fn lookup_costume_motion<'a>(csv: &'a MotionChangeListCsv, costume_name: &str) -> Option<&'a str> {
    if let Some(found) = csv.find_bundle(costume_name) {
        return Some(found);
    }
    let q_norm = costume_name.trim().replace('＿', "_");
    csv.entries
        .iter()
        .find(|e| e.costume_name.trim().replace('＿', "_") == q_norm)
        .map(|e| e.motion_bundle_stem.as_str())
}

/// Reads the raw bytes of a named nested container directly under `RESOURCE.DAT` using the seekmap.
fn read_resource_top_container(vfs: &mut MountedVfs, container_name: &str) -> Option<Vec<u8>> {
    let target = container_name.trim().to_ascii_lowercase();
    let entry = vfs
        .seekmap()?
        .entries
        .iter()
        .find(|e| {
            if e.depth != 1 {
                return false;
            }
            let norm = e.name.trim_end_matches(' ').to_ascii_lowercase();
            let stem = norm.strip_suffix(".dat").unwrap_or(&norm);
            stem == target
        })?
        .clone();
    vfs.read_seekmap_entry(&entry).ok()
}

/// Normalizes a `free_view_acc.csv` accessory entry's heroine hint from thumbnail/label.
fn accessory_heroine_hint(thumb_low: &str, label: &str) -> Option<&'static str> {
    if thumb_low.starts_with("kiri_") || label.contains("桐乃") {
        Some("kirino")
    } else if thumb_low.starts_with("kuro_") || label.contains("黒猫") || label.contains("瑠璃")
    {
        Some("kuroneko")
    } else if thumb_low.starts_with("ayas_") || label.contains("あやせ") {
        Some("ayase")
    } else if thumb_low.starts_with("kana_") || label.contains("加奈子") {
        Some("kanako")
    } else if thumb_low.starts_with("mana_") || label.contains("麻奈実") {
        Some("manami")
    } else {
        None
    }
}

/// Maps a `free_view_acc.csv` thumbnail/label to matching `model.dat/acc_*` bundle keywords.
fn accessory_bundle_keywords(thumb_low: &str, label: &str) -> &'static [&'static str] {
    if thumb_low.contains("headphone") || label.contains("ヘッドフォン") {
        &["headphone"]
    } else if thumb_low.contains("incom") || label.contains("インカム") {
        &["incom"]
    } else if thumb_low.contains("sungrass") || label.contains("サングラス") {
        &["swi_glasses", "glasses"]
    } else if thumb_low.contains("megane") || label.contains("メガネ") {
        &["acce_glasses", "glasses"]
    } else if thumb_low.contains("hanakazari") || label.contains("花飾り") {
        &["garland", "hanakazari"]
    } else if thumb_low.contains("headband") || label.contains("カチューシャ") {
        &["headband"]
    } else if thumb_low.contains("stick") || thumb_low.contains("wand") {
        &["stick", "wand"]
    } else {
        &[]
    }
}

/// Resolves a `free_view_acc.csv` accessory entry to a `model.dat/acc_*.dat` stem present on disc,
/// preferring `preferred_heroine` when provided for shared (`ALL_*`) accessories.
pub fn match_gen3_accessory_bundle_stem(
    thumbnail_name: &str,
    label: &str,
    preferred_heroine: Option<&str>,
    available_acc_bundles: &[String],
) -> Option<String> {
    if available_acc_bundles.is_empty() {
        return None;
    }
    let thumb_low = thumbnail_name
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dds")
        .to_string();
    let hero_hint = accessory_heroine_hint(&thumb_low, label).or(preferred_heroine);
    let keywords = accessory_bundle_keywords(&thumb_low, label);
    let is_shared = thumb_low.starts_with("all_") || label.starts_with("ALL");

    // 1. Prefer exact heroine + keyword match.
    if let Some(hero) = hero_hint {
        let hero_prefix = format!("acc_{hero}_");
        for kw in keywords {
            if let Some(found) = available_acc_bundles.iter().find(|b| {
                let bl = b.to_ascii_lowercase();
                bl.starts_with(&hero_prefix) && bl.contains(kw)
            }) {
                return Some(found.clone());
            }
        }
    }
    // 2. For shared accessories (or when the active heroine lacks a dedicated bundle), match any
    // bundle containing the accessory keyword.
    if is_shared || preferred_heroine.is_some() || hero_hint.is_none() {
        for kw in keywords {
            if let Some(found) = available_acc_bundles
                .iter()
                .find(|b| b.to_ascii_lowercase().contains(kw))
            {
                return Some(found.clone());
            }
        }
    }
    // 3. Direct stem match fallback (for synthetic catalogs where thumbnail/label equals stem).
    if let Some(found) = available_acc_bundles.iter().find(|b| {
        let bl = b.to_ascii_lowercase();
        bl == thumb_low || bl == format!("acc_{thumb_low}")
    }) {
        return Some(found.clone());
    }
    None
}

fn collect_gen3_acc_bundle_stems(vfs: &MountedVfs) -> Vec<String> {
    let mut stems = Vec::new();
    if let Some(map) = vfs.seekmap() {
        for e in &map.entries {
            if e.depth != 2 {
                continue;
            }
            let p = e.path.to_ascii_lowercase();
            if p.contains("model.dat/acc_") {
                let norm = e.name.trim_end_matches(' ').to_ascii_lowercase();
                let stem = norm.strip_suffix(".dat").unwrap_or(&norm).to_string();
                if !stem.is_empty() && !stems.contains(&stem) {
                    stems.push(stem);
                }
            }
        }
    }
    stems.sort();
    stems
}

fn collect_gpda_texture_names(raw: &[u8], filter_icons_only: bool) -> Vec<String> {
    let Ok(gpda) = GpdaArchive::parse(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in gpda.entries() {
        let name = entry.name.trim();
        let low = name.to_ascii_lowercase();
        let is_tex = low.ends_with(".dds.phyre")
            || low.ends_with(".tga.phyre")
            || low.ends_with(".gim")
            || low.ends_with(".gim.gz");
        if is_tex && (!filter_icons_only || low.contains("icon") || low.contains("avatar")) {
            out.push(name.to_string());
        }
    }
    out
}

/// Decodes a Gen 3.0 SNS avatar texture by filename or seekmap path, falling back to reading
/// directly from `RESOURCE.DAT/character_icon.dat` or `RESOURCE.DAT/sns.dat` GPDA containers.
pub fn decode_gen3_sns_avatar_gim(
    vfs: &mut MountedVfs,
    avatar_name: &str,
) -> Option<(String, ogw_gfx::DecodedGim)> {
    let target = avatar_name.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    if let Some(entry) = vfs
        .seekmap()
        .and_then(|m| m.find_flexible(avatar_name))
        .cloned()
    {
        if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
            if let Ok(dec) = ogw_vfs::maybe_gunzip(&raw) {
                if let Ok(gim) = ogw_gfx::decode_phyre_texture_as_gim(&dec) {
                    return Some((entry.path, gim));
                }
                if let Ok(gim) = ogw_gfx::decode_gim(&dec) {
                    return Some((entry.path, gim));
                }
            }
        }
    }
    for container in ["character_icon", "sns"] {
        let Some(raw) = read_resource_top_container(vfs, container) else {
            continue;
        };
        let Ok(gpda) = GpdaArchive::parse(&raw) else {
            continue;
        };
        for (idx, entry) in gpda.entries().iter().enumerate() {
            let e_low = entry.name.trim().to_ascii_lowercase();
            let e_leaf = e_low.rsplit('/').next().unwrap_or(&e_low);
            let t_leaf = target.rsplit('/').next().unwrap_or(&target);
            if e_low == target || e_leaf == t_leaf {
                let Ok(bytes) = gpda.entry_bytes(idx) else {
                    continue;
                };
                if let Ok(dec) = ogw_vfs::maybe_gunzip(bytes) {
                    if let Ok(gim) = ogw_gfx::decode_phyre_texture_as_gim(&dec) {
                        return Some((
                            format!("resource.dat/{container}.dat/{}", entry.name.trim()),
                            gim,
                        ));
                    }
                    if let Ok(gim) = ogw_gfx::decode_gim(&dec) {
                        return Some((
                            format!("resource.dat/{container}.dat/{}", entry.name.trim()),
                            gim,
                        ));
                    }
                }
            }
        }
    }
    None
}

/// Loads the Gen 3.0 Free Photo / 3D Heroine & Stage Viewer catalog linking all 46 costumes,
/// 27 stages (with `stage.dat` alias resolution), 14 accessories, thumbnails, and motion lists.
pub fn load_gen3_free_photo_catalog(vfs: &mut MountedVfs) -> Result<Option<Gen3FreePhotoCatalog>> {
    if vfs.features().generation != EngineGeneration::Gen3_0 {
        return Ok(None);
    }

    let env_photo = read_umd_bytes(
        vfs,
        &[
            "PS3_GAME/USRDIR/ENV/ENV_FREE_PHOTO_SESSION.DAT",
            "PS3_GAME/USRDIR/env/env_free_photo_session.dat",
        ],
    )
    .and_then(|b| EnvFreePhotoSession::parse(&b).ok());

    let (model_csv, motion_change, view_chara, view_acc, motion_lists) = {
        let first = vfs.first_dat()?;
        let text = first.open_nested("text").ok();
        let model_csv = text
            .as_ref()
            .and_then(|t| t.read_decompressed("model.csv").ok())
            .and_then(|b| ModelCsv::parse(&b).ok());
        let motion_change = text
            .as_ref()
            .and_then(|t| t.read_decompressed("motion_change_list.csv").ok())
            .and_then(|b| MotionChangeListCsv::parse(&b).ok());
        let view_chara = text
            .as_ref()
            .and_then(|t| t.read_decompressed("free_view_chara.csv").ok())
            .and_then(|b| FreeViewCharaCsv::parse(&b).ok());
        let view_acc = text
            .as_ref()
            .and_then(|t| t.read_decompressed("free_view_acc.csv").ok())
            .and_then(|b| FreeViewAccCsv::parse(&b).ok());
        let mut motion_lists = BTreeMap::new();
        if let Ok(ml_gpda) = first.open_nested("motion_list") {
            for (idx, e) in ml_gpda.entries().iter().enumerate() {
                if let Ok(raw) = ml_gpda.entry_bytes(idx) {
                    if let Ok(parsed) = MotionListCsv::parse(raw) {
                        let stem = e
                            .name
                            .trim()
                            .to_ascii_lowercase()
                            .trim_end_matches(".gz")
                            .trim_end_matches(".csv")
                            .to_string();
                        if !stem.is_empty() {
                            motion_lists.insert(stem, parsed);
                        }
                    }
                }
            }
        }
        (model_csv, motion_change, view_chara, view_acc, motion_lists)
    };

    let (costume_csv, stage_csv) =
        if let Some(extra_raw) = read_resource_top_container(vfs, "extra") {
            if let Ok(extra_gpda) = GpdaArchive::parse(&extra_raw) {
                if let Ok(fp_gpda) = extra_gpda.open_nested("free_photo_csv") {
                    let c = fp_gpda
                        .read_decompressed("free_photo_costume.csv")
                        .ok()
                        .and_then(|b| FreePhotoCostumeCsv::parse(&b).ok());
                    let s = fp_gpda
                        .read_decompressed("free_photo_stage.csv")
                        .ok()
                        .and_then(|b| FreePhotoStageCsv::parse(&b).ok());
                    (c, s)
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

    let mut thumb_by_costume: BTreeMap<String, String> = BTreeMap::new();
    if let Some(ref vc) = view_chara {
        for e in &vc.entries {
            thumb_by_costume.insert(e.label.trim().replace('＿', "_"), e.thumbnail.clone());
        }
    }

    let mut costumes = Vec::new();
    if let Some(c_csv) = costume_csv {
        for e in c_csv.entries {
            let combo = if !e.heroine_name.is_empty() && !e.costume_name.is_empty() {
                Some(format!("{}_{}", e.heroine_name, e.costume_name))
            } else {
                None
            };
            let model_bundle_stem = model_csv
                .as_ref()
                .and_then(|m| {
                    lookup_costume_model(m, &e.call_name)
                        .or_else(|| lookup_costume_model(m, &e.costume_name))
                        .or_else(|| combo.as_deref().and_then(|c| lookup_costume_model(m, c)))
                })
                .map(|s| s.to_ascii_lowercase());
            let motion_bundle_stem = motion_change
                .as_ref()
                .and_then(|m| {
                    lookup_costume_motion(m, &e.call_name)
                        .or_else(|| lookup_costume_motion(m, &e.costume_name))
                        .or_else(|| combo.as_deref().and_then(|c| lookup_costume_motion(m, c)))
                })
                .map(|s| s.to_ascii_lowercase());
            let thumbnail_name = thumb_by_costume
                .get(&e.call_name.trim().replace('＿', "_"))
                .or_else(|| thumb_by_costume.get(&e.costume_name.trim().replace('＿', "_")))
                .or_else(|| {
                    combo
                        .as_deref()
                        .and_then(|c| thumb_by_costume.get(&c.trim().replace('＿', "_")))
                })
                .cloned();
            costumes.push(Gen3CostumeCatalogEntry {
                heroine_name: e.heroine_name,
                costume_name: e.costume_name,
                call_name: e.call_name,
                model_bundle_stem,
                motion_bundle_stem,
                thumbnail_name,
                stage_allowed: e.stage_allowed,
            });
        }
    } else if let Some(ref env) = env_photo {
        for group in &env.costume_label_groups {
            for label in group {
                let model_bundle_stem = model_csv
                    .as_ref()
                    .and_then(|m| lookup_costume_model(m, label))
                    .map(|s| s.to_ascii_lowercase());
                let motion_bundle_stem = motion_change
                    .as_ref()
                    .and_then(|m| lookup_costume_motion(m, label))
                    .map(|s| s.to_ascii_lowercase());
                let thumbnail_name = thumb_by_costume
                    .get(&label.trim().replace('＿', "_"))
                    .cloned();
                costumes.push(Gen3CostumeCatalogEntry {
                    heroine_name: String::new(),
                    costume_name: label.clone(),
                    call_name: String::new(),
                    model_bundle_stem,
                    motion_bundle_stem,
                    thumbnail_name,
                    stage_allowed: Vec::new(),
                });
            }
        }
    }

    let mut stages = Vec::new();
    let stage_count = stage_csv
        .as_ref()
        .map(|s| s.entries.len())
        .or_else(|| env_photo.as_ref().map(|e| e.stages.len()))
        .unwrap_or(0);
    for idx in 0..stage_count {
        let csv_e = stage_csv.as_ref().and_then(|s| s.entries.get(idx));
        let bin_e = env_photo.as_ref().and_then(|e| e.stages.get(idx));
        let display_name = csv_e
            .map(|c| c.display_name.clone())
            .or_else(|| bin_e.map(|b| b.display_label.clone()))
            .unwrap_or_default();
        let call_name = csv_e.map(|c| c.call_name.clone()).unwrap_or_default();
        let bg_texture = bin_e.map(|b| b.bg_texture.clone());
        let stage_bundle_stem = bg_texture
            .as_deref()
            .and_then(gen3_stage_bundle_for_name)
            .or_else(|| gen3_stage_bundle_for_name(&display_name))
            .map(str::to_string);
        stages.push(Gen3StageCatalogEntry {
            index: idx,
            display_name,
            call_name,
            bg_texture,
            stage_bundle_stem,
        });
    }

    let acc_bundles = collect_gen3_acc_bundle_stems(vfs);
    let accessories = view_acc
        .map(|va| {
            va.entries
                .into_iter()
                .map(|e| {
                    let bundle_stem = match_gen3_accessory_bundle_stem(
                        &e.thumbnail,
                        &e.label,
                        None,
                        &acc_bundles,
                    );
                    Gen3AccessoryCatalogEntry {
                        label: e.label,
                        thumbnail_name: e.thumbnail,
                        bundle_stem,
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    let heroine_defaults = env_photo.map(|e| e.defaults).unwrap_or_default();

    Ok(Some(Gen3FreePhotoCatalog {
        costumes,
        stages,
        accessories,
        heroine_defaults,
        motion_lists,
    }))
}

/// Loads the Gen 3.0 SNS timeline catalog from `ENV_SNS.DAT` and `RESOURCE.DAT/sns.dat`.
pub fn load_gen3_sns_catalog(vfs: &mut MountedVfs) -> Result<Option<Gen3SnsCatalog>> {
    if vfs.features().generation != EngineGeneration::Gen3_0 {
        return Ok(None);
    }

    let env = read_umd_bytes(
        vfs,
        &[
            "PS3_GAME/USRDIR/ENV/ENV_SNS.DAT",
            "PS3_GAME/USRDIR/env/env_sns.dat",
        ],
    )
    .and_then(|b| EnvSnsData::parse(&b).ok());

    let mut routes = Vec::new();
    if let Some(sns_raw) = read_resource_top_container(vfs, "sns") {
        if let Ok(sns_gpda) = GpdaArchive::parse(&sns_raw) {
            let route_containers = [
                (0usize, "csv01_kirino"),
                (1, "csv02_kuroneko"),
                (2, "csv03_ayase"),
                (3, "csv04_kanako"),
                (4, "csv05_manami"),
            ];
            for (route_index, name) in route_containers {
                let Ok(route_gpda) = sns_gpda.open_nested(name) else {
                    continue;
                };
                let mut posts = Vec::new();
                let mut schedule = Vec::new();
                let mut b_event_triggers = Vec::new();
                let mut sa_event_triggers = Vec::new();
                for (eidx, entry) in route_gpda.entries().iter().enumerate() {
                    let Ok(raw) = route_gpda.entry_bytes(eidx) else {
                        continue;
                    };
                    if let Ok(parsed) = SnsTweetCsv::parse(raw) {
                        let low = entry.name.to_ascii_lowercase();
                        posts.extend(parsed.posts);
                        schedule.extend(parsed.schedules);
                        if low.contains("j_bevent_table") {
                            b_event_triggers.extend(parsed.event_triggers);
                        } else {
                            sa_event_triggers.extend(parsed.event_triggers);
                        }
                    }
                }
                routes.push(Gen3SnsRouteCatalog {
                    route_index,
                    route_name: name.to_string(),
                    posts,
                    schedule,
                    b_event_triggers,
                    sa_event_triggers,
                });
            }
        }
    }

    let mut avatar_names = vfs
        .seekmap()
        .map(|map| {
            map.entries
                .iter()
                .filter(|e| {
                    e.child_count.is_none()
                        && e.path.to_ascii_lowercase().contains("character_icon")
                })
                .map(|e| e.name.trim().to_string())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if avatar_names.is_empty() {
        if let Some(icon_raw) = read_resource_top_container(vfs, "character_icon") {
            avatar_names.extend(collect_gpda_texture_names(&icon_raw, false));
        }
    }
    if avatar_names.is_empty() {
        if let Some(sns_raw) = read_resource_top_container(vfs, "sns") {
            avatar_names.extend(collect_gpda_texture_names(&sns_raw, true));
        }
    }
    avatar_names.sort();
    avatar_names.dedup();

    Ok(Some(Gen3SnsCatalog {
        env,
        routes,
        avatar_names,
    }))
}

/// Loads an ending movie overlay keyframe script (`ending_movie_script.dat/ending<1..=5>.csv`)
/// for compositing Event CG slideshows behind `@ALP`-masked ending `.USM` playback.
pub fn load_gen3_ending_script(
    vfs: &mut MountedVfs,
    ending_index: usize,
) -> Result<Option<MovieOverlayScriptCsv>> {
    if vfs.features().generation != EngineGeneration::Gen3_0 {
        return Ok(None);
    }
    let csv_name = format!("ending{}.csv", ending_index.clamp(1, 5));
    let Some(raw) = read_resource_top_container(vfs, "ending_movie_script") else {
        return Ok(None);
    };
    let Ok(gpda) = GpdaArchive::parse(&raw) else {
        return Ok(None);
    };
    let Ok(bytes) = gpda.read_decompressed(&csv_name) else {
        return Ok(None);
    };
    Ok(MovieOverlayScriptCsv::parse(&bytes).ok())
}
