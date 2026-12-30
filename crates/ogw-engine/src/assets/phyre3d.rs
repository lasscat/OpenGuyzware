use std::collections::HashMap;
use std::sync::Arc;

use ogw_gfx::{
    decode_phyre_anim, decode_phyre_mesh, decode_phyre_texture_as_gim, is_phyre, is_phyre_anim,
    is_phyre_mesh, AlphaMode, DecodedGim, PhyreAnimationSet, PhyreMesh,
};
use ogw_vfs::{maybe_gunzip, GpdaArchive, MountedVfs};

use crate::fingerprint::Result;

use super::textures::decode_gim_or_png;
use super::SceneAssetResolver;

/// Attachment role inferred for one `.dae.phyre` mesh inside a Gen 3.0 model/stage bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gen3PhyrePartRole {
    Body,
    Hair,
    Face,
    /// Accessory mesh encoding its attachment bone after `+` (e.g. `+head_top`, `+head`, `+palm_r`).
    Accessory {
        attach_bone: String,
    },
    Stage,
    Other,
}

/// Decoded Gen 3.0 `.dae.phyre` part with per-segment texture bindings aligned with `mesh.submeshes`.
#[derive(Debug, Clone)]
pub struct Gen3PhyrePart {
    pub mesh_name: String,
    pub role: Gen3PhyrePartRole,
    pub mesh: Arc<PhyreMesh>,
    /// Resolved GPU texture key for each `PMeshSegment` (`segment_textures[i]` matches `mesh.submeshes[i]`).
    pub segment_textures: Vec<Option<String>>,
    /// Best fallback texture key for legacy single-texture callers.
    pub default_texture_key: Option<String>,
}

/// Decoded Gen 3.0 PS3 PhyreEngine 3D character or stage bundle (`model.dat` / `stage.dat`).
#[derive(Debug, Clone)]
pub struct Gen3PhyreModelBundle {
    pub bundle_name: String,
    /// Decoded `(mesh_entry_name, PhyreMesh, matched_texture_key)` triples in draw order (filtered).
    pub meshes: Vec<(String, Arc<PhyreMesh>, Option<String>)>,
    /// Filtered parts with exact per-segment texture bindings and attachment roles.
    pub parts: Vec<Gen3PhyrePart>,
    /// All decoded `.dds.phyre` textures from the bundle keyed by unique GPU texture ID.
    pub textures: HashMap<String, Arc<DecodedGim>>,
    /// Per-texture [`AlphaMode`] classification populated **only** for stage bundles
    /// (character DXT5 textures store lighting masks in alpha and must remain `AlphaMode::Opaque`).
    pub texture_alpha_modes: HashMap<String, AlphaMode>,
}

/// Default alpha-test cutoff for cutout foliage/grass/flower stage textures.
pub const GEN3_STAGE_ALPHA_TEST_THRESHOLD: f32 = 0.4;

/// Classifies a decoded stage texture's alpha channel into `Opaque`, `AlphaTest`, or `AlphaBlend`.
///
/// Must only be used for stage textures — character DXT5 textures store lighting masks in alpha.
pub fn classify_stage_texture_alpha_mode(img: &DecodedGim) -> AlphaMode {
    let total = (img.width as usize).saturating_mul(img.height as usize);
    if total == 0 || img.rgba.len() < total * 4 {
        return AlphaMode::Opaque;
    }
    let mut transparent = 0usize;
    let mut semi = 0usize;
    let mut opaque = 0usize;
    for px in img.rgba[..total * 4].as_chunks::<4>().0 {
        let a = px[3];
        if a < 16 {
            transparent += 1;
        } else if a < 240 {
            semi += 1;
        } else {
            opaque += 1;
        }
    }
    if transparent * 100 < total && semi * 100 < total {
        AlphaMode::Opaque
    } else if semi > opaque || (opaque * 20 < total && transparent * 20 > total) {
        AlphaMode::AlphaBlend
    } else {
        AlphaMode::AlphaTest {
            threshold: GEN3_STAGE_ALPHA_TEST_THRESHOLD,
        }
    }
}

/// Decoded Gen 3.0 `.ags.phyre` animation bundle (`RESOURCE.DAT/motion.dat/<bundle>.dat`).
#[derive(Debug, Clone)]
pub struct Gen3PhyreMotionBundle {
    pub bundle_name: String,
    pub body_anim: Option<Arc<PhyreAnimationSet>>,
    pub hair_anim: Option<Arc<PhyreAnimationSet>>,
    pub face_anim: Option<Arc<PhyreAnimationSet>>,
}

impl SceneAssetResolver {
    /// Lists available Gen 3.0 3D model bundle stems indexed from `RESOURCE.DAT/model.dat`.
    pub fn gen3_model_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_model_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists available Gen 3.0 3D stage bundle stems indexed from `RESOURCE.DAT/stage.dat`.
    pub fn gen3_stage_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_stage_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Lists available Gen 3.0 `.ags.phyre` motion bundle stems indexed from `RESOURCE.DAT/motion.dat`.
    pub fn gen3_motion_bundle_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.gen3_motion_bundles.keys().cloned().collect();
        names.sort();
        names
    }

    /// Loads and caches a Gen 3.0 3D PhyreEngine character bundle from `RESOURCE.DAT/model.dat/<bundle>.dat`.
    ///
    /// Filters `.dae.phyre` entries to the requested costume (`<bundle>_body`, `<bundle>_hair`,
    /// `<prefix>_base_face`, or accessory `+<bone>`) so embedded fallback costumes (e.g. `uni_b`
    /// inside `kirino_uni_a.dat` or `kanako_whi` inside `kanako_bla.dat`) are never stacked.
    /// Textures are bound per `PMeshSegment` using `sub.resolved_texture_ref` matched against
    /// each decompressed `.dds.phyre` header subpath (disambiguating duplicate `*_base_face` entries).
    pub fn resolve_gen3_phyre_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        bundle_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreModelBundle>>> {
        let norm = bundle_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_model_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let entry = self
            .gen3_model_bundles
            .get(&norm)
            .or_else(|| {
                // Fuzzy prefix fallback (e.g. "kirino_uni" -> "kirino_uni_a")
                self.gen3_model_bundles
                    .iter()
                    .find(|(k, _)| k.starts_with(&norm))
                    .map(|(_, v)| v)
            })
            .cloned();
        let Some(bundle_entry) = entry else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let bundle = decode_gen3_phyre_gpda_bundle(vfs, &norm, &dec_bundle, false)?;
        let Some(bundle) = bundle else {
            return Ok(None);
        };
        let bundle = Arc::new(bundle);
        self.gen3_model_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }

    /// Loads and caches a Gen 3.0 3D stage bundle from `RESOURCE.DAT/stage.dat/<stage>.dat`.
    pub fn resolve_gen3_stage_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        stage_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreModelBundle>>> {
        let norm = stage_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_stage_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let entry = self
            .gen3_stage_bundles
            .get(&norm)
            .or_else(|| {
                self.gen3_stage_bundles
                    .iter()
                    .find(|(k, _)| k.starts_with(&norm))
                    .map(|(_, v)| v)
            })
            .cloned();
        let Some(bundle_entry) = entry else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let bundle = decode_gen3_phyre_gpda_bundle(vfs, &norm, &dec_bundle, true)?;
        let Some(bundle) = bundle else {
            return Ok(None);
        };
        let bundle = Arc::new(bundle);
        self.gen3_stage_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }

    /// Loads and caches a Gen 3.0 `.ags.phyre` motion bundle from `RESOURCE.DAT/motion.dat/<bundle>.dat`.
    pub fn resolve_gen3_motion_bundle(
        &mut self,
        vfs: &mut MountedVfs,
        motion_bundle_name: &str,
    ) -> Result<Option<Arc<Gen3PhyreMotionBundle>>> {
        let norm = motion_bundle_name
            .trim()
            .trim_end_matches(".dat")
            .to_ascii_lowercase();
        if norm.is_empty() {
            return Ok(None);
        }
        if let Some(cached) = self.gen3_motion_cache.get(&norm) {
            return Ok(Some(Arc::clone(cached)));
        }
        let Some(bundle_entry) = self.gen3_motion_bundles.get(&norm).cloned() else {
            return Ok(None);
        };
        let raw_bundle = vfs.read_seekmap_entry(&bundle_entry)?;
        let dec_bundle = maybe_gunzip(&raw_bundle)?;
        if !GpdaArchive::is_gpda(&dec_bundle) {
            return Ok(None);
        }
        let gpda = GpdaArchive::parse(&dec_bundle)?;
        let mut body_anim = None;
        let mut hair_anim = None;
        let mut face_anim = None;
        for (idx, e) in gpda.entries().iter().enumerate() {
            let low = e.name.to_ascii_lowercase();
            if !low.ends_with(".ags.phyre") {
                continue;
            }
            let payload = gpda.entry_bytes(idx)?;
            if payload.is_empty() {
                continue;
            }
            let dec = maybe_gunzip(payload)?;
            if !is_phyre_anim(&dec) {
                continue;
            }
            if let Ok(set) = decode_phyre_anim(&dec) {
                let arc = Arc::new(set);
                if low.contains("_body") {
                    body_anim = Some(arc);
                } else if low.contains("_hair") {
                    hair_anim = Some(arc);
                } else if low.contains("_face") {
                    face_anim = Some(arc);
                }
            }
        }
        let bundle = Arc::new(Gen3PhyreMotionBundle {
            bundle_name: norm.clone(),
            body_anim,
            hair_anim,
            face_anim,
        });
        self.gen3_motion_cache.insert(norm, Arc::clone(&bundle));
        Ok(Some(bundle))
    }
}

pub(super) struct DecodedBundleTex {
    pub(super) key: String,
    pub(super) name_low: String,
    pub(super) header_low: String,
    pub(super) raw_len: usize,
    pub(super) img: Arc<DecodedGim>,
}

pub(super) fn infer_gen3_part_role(mesh_name: &str, is_stage: bool) -> Gen3PhyrePartRole {
    if is_stage {
        return Gen3PhyrePartRole::Stage;
    }
    let stem = mesh_name
        .trim()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dae");
    if let Some((_, bone)) = stem.split_once('+') {
        let bone = bone.trim();
        if !bone.is_empty() {
            return Gen3PhyrePartRole::Accessory {
                attach_bone: bone.to_string(),
            };
        }
    }
    let low = stem.to_ascii_lowercase();
    if low.ends_with("_body") || low.contains("_body_") {
        Gen3PhyrePartRole::Body
    } else if low.ends_with("_hair") || low.contains("_hair_") {
        Gen3PhyrePartRole::Hair
    } else if low.ends_with("_face") || low.contains("_base_face") {
        Gen3PhyrePartRole::Face
    } else {
        Gen3PhyrePartRole::Other
    }
}

pub(super) fn should_keep_gen3_mesh(bundle_norm: &str, mesh_name: &str, is_stage: bool) -> bool {
    if is_stage {
        return true;
    }
    let stem = mesh_name
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dae")
        .to_string();
    if stem.contains('+') {
        return true;
    }
    // Exact bundle prefix matches (e.g. `kirino_uni_a_body`, `kirino_uni_a_hair`).
    if stem == format!("{bundle_norm}_body") || stem == format!("{bundle_norm}_hair") {
        return true;
    }
    // Bare-foot `_h` suffix bundles (e.g. `kanako_clo_b_h` matching `kanako_clo_b_body`/`_hair`).
    if let Some(base) = bundle_norm.strip_suffix("_h") {
        if stem == format!("{base}_body") || stem == format!("{base}_hair") {
            return true;
        }
    }
    // Shared heroine face mesh (e.g. `kirino_base_face` for `kirino_*`).
    if let Some(heroine_prefix) = bundle_norm.split('_').next() {
        if stem == format!("{heroine_prefix}_base_face") || stem == format!("{heroine_prefix}_face")
        {
            return true;
        }
    }
    false
}

pub(super) fn match_gen3_texture_key(
    tex_ref: &str,
    tex_entries: &[DecodedBundleTex],
) -> Option<String> {
    let ref_norm = tex_ref.trim().replace('\\', "/").to_ascii_lowercase();
    let ref_clean = ref_norm.trim_start_matches("./").trim_start_matches("../");
    if ref_clean.is_empty() {
        return None;
    }
    // 1. Exact embedded subpath match (disambiguates duplicate `kirino_base_face.dds.phyre`).
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| t.header_low.contains(ref_clean))
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    // 2. Match trailing filename + parent dir hint (e.g. `kirino_face/sourceimages/kirino_base_face.dds`).
    let ref_tail = ref_clean
        .rsplit_once('/')
        .map(|(dir, file)| {
            let parent = dir.rsplit('/').next().unwrap_or(dir);
            format!("{parent}/{file}")
        })
        .unwrap_or_else(|| ref_clean.to_string());
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| t.header_low.contains(&ref_tail))
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    // 3. Stem match, preferring highest-resolution/mip count entry when duplicated.
    let ref_stem = ref_clean
        .rsplit('/')
        .next()
        .unwrap_or(ref_clean)
        .trim_end_matches(".phyre")
        .trim_end_matches(".dds")
        .trim_end_matches(".tga")
        .trim_end_matches(".png");
    if let Some(found) = tex_entries
        .iter()
        .filter(|t| {
            let t_stem = t
                .name_low
                .trim_end_matches(".phyre")
                .trim_end_matches(".dds")
                .trim_end_matches(".tga")
                .trim_end_matches(".png");
            t_stem == ref_stem
        })
        .max_by_key(|t| t.raw_len)
    {
        return Some(found.key.clone());
    }
    tex_entries
        .iter()
        .filter(|t| t.header_low.contains(ref_stem))
        .max_by_key(|t| t.raw_len)
        .map(|t| t.key.clone())
}

fn decode_phyre_tex_with_override(
    vfs: &MountedVfs,
    folder: &str,
    bundle_norm: &str,
    entry_name: &str,
    dec: &[u8],
) -> Option<DecodedGim> {
    if let Some(tex_stem) = ogw_vfs::strip_texture_extension(entry_name) {
        if let Some(ov_path) =
            vfs.resolve_override_png(&format!("{folder}/{bundle_norm}/{tex_stem}"))
        {
            if let Ok(bytes) = std::fs::read(&ov_path) {
                if let Ok(gim) = decode_gim_or_png(&bytes) {
                    return Some(gim);
                }
            }
        }
    }
    decode_phyre_texture_as_gim(dec).ok()
}

fn decode_gen3_phyre_gpda_bundle(
    vfs: &MountedVfs,
    norm: &str,
    dec_bundle: &[u8],
    is_stage: bool,
) -> Result<Option<Gen3PhyreModelBundle>> {
    let gpda = GpdaArchive::parse(dec_bundle)?;
    let folder = if is_stage { "stage" } else { "model" };
    let mut tex_entries: Vec<DecodedBundleTex> = Vec::new();
    let mut all_meshes: Vec<(String, Arc<PhyreMesh>)> = Vec::new();

    for (idx, e) in gpda.entries().iter().enumerate() {
        let payload = gpda.entry_bytes(idx)?;
        if payload.is_empty() {
            continue;
        }
        let dec = maybe_gunzip(payload)?;
        let name_low = e.name.to_ascii_lowercase();
        if name_low.ends_with(".dds.phyre") || name_low.ends_with(".tga.phyre") {
            if let Some(gim) = decode_phyre_tex_with_override(vfs, folder, norm, &e.name, &dec) {
                let meta_len = dec.len().min(8192);
                let header_low = String::from_utf8_lossy(&dec[..meta_len])
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let key = format!("phyre:{norm}:{idx}:{}", e.name);
                tex_entries.push(DecodedBundleTex {
                    key,
                    name_low,
                    header_low,
                    raw_len: dec.len(),
                    img: Arc::new(gim),
                });
            }
        } else if name_low.ends_with(".dae.phyre") || is_phyre_mesh(&dec) {
            if let Ok(mesh) = decode_phyre_mesh(&dec) {
                if !mesh.submeshes.is_empty() {
                    all_meshes.push((e.name.clone(), Arc::new(mesh)));
                }
            }
        } else if is_phyre(&dec) {
            if let Some(gim) = decode_phyre_tex_with_override(vfs, folder, norm, &e.name, &dec) {
                let meta_len = dec.len().min(8192);
                let header_low = String::from_utf8_lossy(&dec[..meta_len])
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                let key = format!("phyre:{norm}:{idx}:{}", e.name);
                tex_entries.push(DecodedBundleTex {
                    key,
                    name_low,
                    header_low,
                    raw_len: dec.len(),
                    img: Arc::new(gim),
                });
            } else if let Ok(mesh) = decode_phyre_mesh(&dec) {
                if !mesh.submeshes.is_empty() {
                    all_meshes.push((e.name.clone(), Arc::new(mesh)));
                }
            }
        }
    }

    if all_meshes.is_empty() {
        return Ok(None);
    }

    // Filter out embedded fallback costumes (e.g. `uni_b` in `kirino_uni_a.dat`, `whi` in `kanako_bla.dat`).
    let mut raw_meshes: Vec<(String, Arc<PhyreMesh>)> = all_meshes
        .iter()
        .filter(|(name, _)| should_keep_gen3_mesh(norm, name, is_stage))
        .cloned()
        .collect();
    if raw_meshes.is_empty() {
        raw_meshes = all_meshes;
    }

    // Ensure deterministic draw order: Body -> Hair -> Face -> Accessory -> Stage -> Other.
    raw_meshes.sort_by_key(|(name, _)| match infer_gen3_part_role(name, is_stage) {
        Gen3PhyrePartRole::Stage => 0u8,
        Gen3PhyrePartRole::Body => 1,
        Gen3PhyrePartRole::Hair => 2,
        Gen3PhyrePartRole::Face => 3,
        Gen3PhyrePartRole::Accessory { .. } => 4,
        Gen3PhyrePartRole::Other => 5,
    });

    let mut meshes = Vec::with_capacity(raw_meshes.len());
    let mut parts = Vec::with_capacity(raw_meshes.len());
    for (mesh_name, mesh) in raw_meshes {
        let role = infer_gen3_part_role(&mesh_name, is_stage);
        let mesh_low = mesh_name.to_ascii_lowercase();

        // Fallback default texture key for legacy callers or segments missing resolved refs.
        let mut default_texture_key: Option<String> = None;
        for tex_ref in &mesh.texture_refs {
            if let Some(k) = match_gen3_texture_key(tex_ref, &tex_entries) {
                default_texture_key = Some(k);
                break;
            }
        }
        if default_texture_key.is_none() {
            for kw in ["hair", "face", "eye", "body", "cloth", "uni", "clo"] {
                if mesh_low.contains(kw) {
                    if let Some(found) = tex_entries
                        .iter()
                        .filter(|t| t.name_low.contains(kw))
                        .max_by_key(|t| t.raw_len)
                    {
                        default_texture_key = Some(found.key.clone());
                        break;
                    }
                }
            }
        }
        if default_texture_key.is_none() {
            default_texture_key = tex_entries.first().map(|t| t.key.clone());
        }

        // Exact per-segment texture binding via `sub.resolved_texture_ref`.
        let mut segment_textures = Vec::with_capacity(mesh.submeshes.len());
        for sub in &mesh.submeshes {
            let seg_key = sub
                .resolved_texture_ref
                .as_deref()
                .and_then(|r| match_gen3_texture_key(r, &tex_entries))
                .or_else(|| {
                    mesh.materials
                        .iter()
                        .find(|m| m.material_index == sub.material_index)
                        .and_then(|m| m.texture_ref.as_deref())
                        .and_then(|r| match_gen3_texture_key(r, &tex_entries))
                })
                .or_else(|| default_texture_key.clone());
            segment_textures.push(seg_key);
        }

        meshes.push((
            mesh_name.clone(),
            Arc::clone(&mesh),
            default_texture_key.clone(),
        ));
        parts.push(Gen3PhyrePart {
            mesh_name,
            role,
            mesh,
            segment_textures,
            default_texture_key,
        });
    }

    let texture_alpha_modes: HashMap<String, AlphaMode> = if is_stage {
        tex_entries
            .iter()
            .map(|t| (t.key.clone(), classify_stage_texture_alpha_mode(&t.img)))
            .collect()
    } else {
        HashMap::new()
    };
    let textures: HashMap<String, Arc<DecodedGim>> =
        tex_entries.into_iter().map(|t| (t.key, t.img)).collect();

    Ok(Some(Gen3PhyreModelBundle {
        bundle_name: norm.to_string(),
        meshes,
        parts,
        textures,
        texture_alpha_modes,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_gfx::GimPixelFormat;

    fn solid_or_pattern_gim(
        w: u32,
        h: u32,
        mut alpha_at: impl FnMut(u32, u32) -> u8,
    ) -> DecodedGim {
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[120, 180, 90, alpha_at(x, y)]);
            }
        }
        DecodedGim {
            width: w,
            height: h,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        }
    }

    #[test]
    fn classifies_stage_texture_alpha_modes_accurately() {
        let opaque = solid_or_pattern_gim(10, 10, |_, _| 255);
        assert_eq!(
            classify_stage_texture_alpha_mode(&opaque),
            AlphaMode::Opaque
        );

        let cutout = solid_or_pattern_gim(10, 10, |x, _| if x < 6 { 0 } else { 255 });
        assert_eq!(
            classify_stage_texture_alpha_mode(&cutout),
            AlphaMode::AlphaTest {
                threshold: GEN3_STAGE_ALPHA_TEST_THRESHOLD,
            }
        );

        let cutout_with_aa = solid_or_pattern_gim(10, 10, |x, y| {
            if x < 6 {
                0
            } else if x == 6 && y < 5 {
                128
            } else {
                255
            }
        });
        assert_eq!(
            classify_stage_texture_alpha_mode(&cutout_with_aa),
            AlphaMode::AlphaTest {
                threshold: GEN3_STAGE_ALPHA_TEST_THRESHOLD,
            }
        );

        let cloud_soft = solid_or_pattern_gim(10, 10, |x, _| if x < 5 { 0 } else { 128 });
        assert_eq!(
            classify_stage_texture_alpha_mode(&cloud_soft),
            AlphaMode::AlphaBlend
        );

        let cloud_mostly_clear = solid_or_pattern_gim(10, 10, |x, y| {
            if x < 8 {
                0
            } else if x == 8 && y < 2 {
                255
            } else {
                160
            }
        });
        assert_eq!(
            classify_stage_texture_alpha_mode(&cloud_mostly_clear),
            AlphaMode::AlphaBlend
        );
    }

    #[test]
    fn stage_bundle_populates_alpha_modes_while_character_bundle_stays_empty() {
        use ogw_gfx::{
            build_synthetic_phyre_mesh, build_synthetic_phyre_texture,
            CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
        };
        use ogw_vfs::build_synthetic_gpda;

        // 2x2 linear RGBA8 cutout texture (2 transparent, 2 opaque pixels).
        let vram = [
            0, 0, 0, 0, 0, 0, 0, 0, // row 0: transparent
            255, 100, 180, 90, 255, 100, 180, 90, // row 1: opaque (ARGB8 -> 0x0000aae4)
        ];
        let tex = build_synthetic_phyre_texture(
            2,
            2,
            CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aae4,
            0,
            "ARGB8",
            &vram,
        );
        let mesh = build_synthetic_phyre_mesh(
            &[[-0.5, 0.0, 0.0], [0.5, 0.0, 0.0], [0.0, 1.0, 0.0]],
            &[[0.0, 0.0, 1.0]; 3],
            &[[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            &[0, 1, 2],
            &["leaf.dds"],
        );
        let gpda =
            build_synthetic_gpda(&[("leaf.dds.phyre", &tex), ("hero_body.dae.phyre", &mesh)]);
        let temp_dir = std::env::temp_dir().join(format!(
            "ogw_phyre3d_alpha_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let usrdir = temp_dir.join("PS3_GAME/USRDIR");
        std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
        std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();
        std::fs::write(temp_dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();
        let vfs = MountedVfs::open(&temp_dir).unwrap();

        let stage = decode_gen3_phyre_gpda_bundle(&vfs, "stage_test", &gpda, true)
            .unwrap()
            .expect("stage bundle should decode");
        assert_eq!(stage.texture_alpha_modes.len(), 1);
        assert_eq!(
            *stage.texture_alpha_modes.values().next().unwrap(),
            AlphaMode::AlphaTest {
                threshold: GEN3_STAGE_ALPHA_TEST_THRESHOLD,
            }
        );

        let character = decode_gen3_phyre_gpda_bundle(&vfs, "hero", &gpda, false)
            .unwrap()
            .expect("character bundle should decode");
        assert!(character.texture_alpha_modes.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
