use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use ogw_engine::{
    infer_live2d_textures_for_model, mp_bundle_name_for_model_id, SceneAssetResolver, VfsScriptHost,
};
use ogw_gfx::decode_gim;
use ogw_live2d::{HitMask, LbdBundle, Live2dModelInstance, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, FuniArchive, FuniEntryKind,
    GmoFile, ItomFaceData, MotionPortraitInstance, MpEmotionTable, MpLayerList, RigManifest,
    UnionBindingTable,
};
use ogw_script::{Ano3dScript, ObjOperands};
use ogw_vfs::{CpkArchive, EngineGeneration, MountedVfs};

pub(crate) fn cmd_verify_live2d(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying Live2D assets for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_live2d_on_vfs(&mut vfs)?;
    Ok(())
}

pub(crate) fn cmd_verify_motionportrait(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying MotionPortrait & 3D rig assets for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_motionportrait_on_vfs(&mut vfs)?;
    Ok(())
}

pub(crate) fn verify_motionportrait_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().generation == EngineGeneration::CpkAno {
        return verify_anohana_gmo_on_vfs(vfs);
    }
    if vfs.features().has_mpb_v1 {
        return verify_motionportrait_v1_on_vfs(vfs);
    }
    if vfs.features().has_funi_union {
        return verify_motionportrait_funi_on_vfs(vfs);
    }
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();

    // 1. Parse manifests & emotion table from first.dat/text
    let mut manifests: Vec<(String, Arc<RigManifest>)> = Vec::new();
    let mut mptable_chars = 0usize;
    let mut mptable_rows = 0usize;
    {
        let first = vfs.first_dat()?;
        let text_gpda = first
            .open_nested("text")
            .map_err(|e| format!("first.dat/text missing: {e}"))?;
        for fname in ["aim.res.gz", "amm.res.gz", "act.res.gz", "card.res.gz"] {
            if let Ok(raw) = text_gpda.read_raw(fname) {
                let m = RigManifest::parse(raw)
                    .map_err(|e| format!("failed to parse first.dat/text/{fname}: {e}"))?;
                manifests.push((fname.to_string(), Arc::new(m)));
            }
        }
        if let Ok(raw) = text_gpda.read_raw("mptable.dat.gz") {
            let tbl = MpEmotionTable::parse(raw)
                .map_err(|e| format!("failed to parse first.dat/text/mptable.dat.gz: {e}"))?;
            mptable_chars = tbl.characters.len();
            mptable_rows = tbl.characters.iter().map(|c| c.entries.len()).sum();
        }
    }
    if manifests.is_empty() {
        return Err(
            "no MotionPortrait / 3D rig manifests (aim.res / amm.res / act.res) found".into(),
        );
    }
    println!(
        "  [OK] Manifests & mptable: {} manifests ({}), mptable={} chars / {} rows (100% pass)",
        manifests.len(),
        manifests
            .iter()
            .map(|(n, m)| format!(
                "{n}[skl={},tex={},mdl={},chr={},mot={}]",
                m.skeletons.len(),
                m.textures.len(),
                m.models.len(),
                m.characters.len(),
                m.motions.len()
            ))
            .collect::<Vec<_>>()
            .join(", "),
        mptable_chars,
        mptable_rows
    );

    // 2. Parse 100% of .fskl, .fmdl, .fgeo2, .fmot, .aim files across seekmap
    let mut fskl_entries = Vec::new();
    let mut fmdl_entries = Vec::new();
    let mut fgeo2_entries = Vec::new();
    let mut fmot_entries = Vec::new();
    let mut aim_entries = Vec::new();
    let mut mp_list_entries = Vec::new();

    for entry in map.leaf_entries() {
        let low = entry.name.to_ascii_lowercase();
        if low.ends_with(".fskl") {
            fskl_entries.push(entry.clone());
        } else if low.ends_with(".fmdl") {
            fmdl_entries.push(entry.clone());
        } else if low.ends_with(".fgeo2") {
            fgeo2_entries.push(entry.clone());
        } else if low.ends_with(".fmot") {
            fmot_entries.push(entry.clone());
        } else if low.ends_with(".aim") {
            aim_entries.push(entry.clone());
        } else if low == "_list.txt.gz" || low == "_list.txt" {
            mp_list_entries.push(entry.clone());
        }
    }

    let mut total_bones = 0usize;
    for entry in &fskl_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let skl = FsklSkeleton::parse(&raw)
            .map_err(|e| format!("failed to parse .fskl {}: {e}", entry.path))?;
        if skl.bones.is_empty() {
            return Err(format!("empty .fskl skeleton: {}", entry.path).into());
        }
        let topo = skl.topological_order();
        if topo.len() != skl.bones.len() {
            return Err(format!("incomplete topological order in {}", entry.path).into());
        }
        total_bones += skl.bones.len();
    }

    let mut total_verts = 0usize;
    let mut total_tris = 0usize;
    for entry in &fmdl_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let mdl = FmdlModel::parse(&raw)
            .map_err(|e| format!("failed to parse .fmdl {}: {e}", entry.path))?;
        if mdl.vertices.is_empty() || mdl.batches.is_empty() {
            return Err(format!("empty .fmdl geometry: {}", entry.path).into());
        }
        for v in &mdl.vertices {
            if !v.position[0].is_finite()
                || !v.position[1].is_finite()
                || !v.position[2].is_finite()
                || !v.uv[0].is_finite()
                || !v.uv[1].is_finite()
            {
                return Err(format!("non-finite vertex in {}", entry.path).into());
            }
        }
        for b in &mdl.batches {
            if b.triangles.len() % 3 != 0 {
                return Err(format!("non-triangle index buffer in {}", entry.path).into());
            }
            for &tri_i in &b.triangles {
                if (tri_i as usize) >= b.batch_vertices.len() {
                    return Err(format!("OOB batch triangle index in {}", entry.path).into());
                }
            }
            total_tris += b.triangles.len() / 3;
        }
        total_verts += mdl.vertices.len();
    }

    let mut total_geo_segs = 0usize;
    for entry in &fgeo2_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let geo = Fgeo2Geometry::parse(&raw)
            .map_err(|e| format!("failed to parse .fgeo2 {}: {e}", entry.path))?;
        total_geo_segs += geo.segments.len();
    }

    let mut total_fmot_tracks = 0usize;
    for entry in &fmot_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let clip = FmotClip::parse(&raw)
            .map_err(|e| format!("failed to parse .fmot {}: {e}", entry.path))?;
        total_fmot_tracks += clip.total_tracks;
        let dur = clip.duration_seconds();
        for t in [0.0f32, dur * 0.5, dur] {
            for sample in clip.sample_pose(t, false).values() {
                for v in [
                    sample.pos[0],
                    sample.pos[1],
                    sample.pos[2],
                    sample.rot_deg[0],
                    sample.rot_deg[1],
                    sample.rot_deg[2],
                    sample.scale[0],
                    sample.scale[1],
                    sample.scale[2],
                ]
                .into_iter()
                .flatten()
                {
                    if !v.is_finite() {
                        return Err(format!("non-finite .fmot sample in {}", entry.path).into());
                    }
                }
            }
        }
    }

    let mut total_aim_nodes = 0usize;
    let mut total_aim_links = 0usize;
    for entry in &aim_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let scene = AimScene::parse(&raw)
            .map_err(|e| format!("failed to parse .aim {}: {e}", entry.path))?;
        total_aim_nodes += scene.nodes.len();
        total_aim_links += scene.links.len();
    }

    for entry in &mp_list_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let list = MpLayerList::parse(&raw)
            .map_err(|e| format!("failed to parse MP layer list {}: {e}", entry.path))?;
        if list.entries.is_empty() {
            return Err(format!("empty _list.txt in {}", entry.path).into());
        }
    }

    println!(
        "  [OK] 3D rig binaries: .fskl={}/{} ({total_bones} bones), .fmdl={}/{} ({total_verts} verts, {total_tris} tris), .fgeo2={}/{} ({total_geo_segs} segs), .fmot={}/{} ({total_fmot_tracks} tracks), .aim={}/{} ({total_aim_nodes} nodes, {total_aim_links} links) — 100% pass",
        fskl_entries.len(),
        fskl_entries.len(),
        fmdl_entries.len(),
        fmdl_entries.len(),
        fgeo2_entries.len(),
        fgeo2_entries.len(),
        fmot_entries.len(),
        fmot_entries.len(),
        aim_entries.len(),
        aim_entries.len(),
    );

    // 3. Parse, decode all .gim textures, and evaluate 100% of 2.5D MP_*.dat bundles
    let mut resolver = SceneAssetResolver::index(vfs);
    let mp_bundles = resolver.mp_bundles().to_vec();
    let mut mp_gims_ok = 0usize;
    let mut mp_meshes_eval = 0usize;
    for bundle_idx in &mp_bundles {
        let (bundle, decoded_textures) = resolver
            .load_mp_bundle_index(vfs, bundle_idx)
            .map_err(|e| format!("failed to load MP bundle {}: {e}", bundle_idx.bundle_prefix))?;
        mp_gims_ok += decoded_textures.len();
        let preset_count = bundle.change_list.presets.len().max(1);
        let mut inst = MotionPortraitInstance::from_mp_bundle(bundle);
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        for pass in 0..3 {
            match pass {
                0 => {
                    inst.set_preset(0);
                    inst.set_mouth_open(0.0);
                }
                1 => {
                    inst.set_preset(preset_count / 2);
                    inst.set_head_pose(-1.5, 2.0, -2.5, 0);
                    inst.set_gaze_target(0.03, -0.02, 0.03, -0.02, 0);
                    inst.set_mouth_open(0.85);
                    inst.set_manual_blink(Some(0.7));
                }
                _ => {
                    inst.set_preset(preset_count - 1);
                    inst.set_head_pose(1.5, -2.0, 2.5, 0);
                    inst.set_manual_blink(None);
                    inst.set_mouth_open(0.4);
                }
            }
            inst.update(0.08);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!(
                    "MP bundle {} evaluated 0 meshes on pass {pass}",
                    bundle_idx.bundle_prefix
                )
                .into());
            }
            validate_evaluated_render_meshes(&bundle_idx.bundle_prefix, &meshes)?;
            for m in &meshes {
                if !decoded_textures.contains_key(&m.texture_key) {
                    return Err(format!(
                        "MP bundle {} mesh {} references missing texture key {}",
                        bundle_idx.bundle_prefix, m.name, m.texture_key
                    )
                    .into());
                }
            }
            mp_meshes_eval += meshes.len();
        }
    }
    println!(
        "  [OK] 2.5D MP_*.dat bundles: {}/{} parsed & evaluated ({mp_gims_ok} .gim layers decoded, {} _list.txt verified, {mp_meshes_eval} evaluated meshes, 100% pass)",
        mp_bundles.len(),
        mp_bundles.len(),
        mp_list_entries.len(),
    );

    // 4. Assemble and evaluate 100% of manifest 3D character rigs + decode all manifest TEX .gim textures
    let mut rig_chars_ok = 0usize;
    let mut rig_meshes_eval = 0usize;
    let mut unique_manifest_tex_stems = BTreeSet::new();
    for (mname, manifest) in &manifests {
        for (_, stem) in &manifest.texture_order {
            unique_manifest_tex_stems.insert(stem.clone());
        }
        let sample_fmot = manifest
            .motions
            .first()
            .and_then(|ms| resolver.resolve_fmot(vfs, ms).ok().flatten());
        for chr in &manifest.characters {
            let (mut inst, _textures) = resolver
                .assemble_3d_character_rig(vfs, manifest, &chr.id, 0, 0)
                .map_err(|e| format!("failed to assemble 3D rig {} ({mname}): {e}", chr.id))?
                .ok_or_else(|| format!("3D rig {} ({mname}) resolved to None", chr.id))?;
            if let Some(ref clip) = sample_fmot {
                inst.play_fmot(Arc::clone(clip), true);
            }
            inst.set_head_pose(1.0, -1.5, 0.5, 0);
            inst.set_mouth_open(0.6);
            inst.update(0.15);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("3D rig {} ({mname}) evaluated 0 meshes", chr.id).into());
            }
            validate_evaluated_render_meshes(&format!("{mname}/{}", chr.id), &meshes)?;
            rig_meshes_eval += meshes.len();
            rig_chars_ok += 1;
        }
    }
    let mut manifest_gims_decoded = 0usize;
    for stem in &unique_manifest_tex_stems {
        if let Some(img) = resolver
            .resolve_rig_gim(vfs, stem)
            .map_err(|e| format!("failed to decode 3D rig GIM {stem}: {e}"))?
        {
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 3D rig GIM: {stem}").into());
            }
            manifest_gims_decoded += 1;
        }
    }
    println!(
        "  [OK] Assembled 3D character rigs: {rig_chars_ok} characters evaluated ({rig_meshes_eval} skinned meshes, {manifest_gims_decoded}/{} manifest .gim textures decoded incl. PSP DXT1, 100% pass)",
        unique_manifest_tex_stems.len(),
    );

    // 5. Cross-verify 100% of OP 800..823 instructions across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op8xx_total = 0usize;
    let mut op800_inits = 0usize;
    let mut op803_menus = 0usize;
    let mut op803_targets = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            if (800..=823).contains(&insn.opcode) {
                op8xx_total += 1;
                match (insn.opcode, &insn.operands) {
                    (800, ObjOperands::FixedI16(vals)) => {
                        let model_id = vals.first().copied().unwrap_or(0);
                        let resolved_bundle = mp_bundles.iter().any(|b| {
                            b.script_stem
                                .as_deref()
                                .is_some_and(|s| s.eq_ignore_ascii_case(&stem))
                                || mp_bundle_name_for_model_id(model_id)
                                    .is_some_and(|bn| b.bundle_name.eq_ignore_ascii_case(bn))
                        });
                        if !resolved_bundle {
                            return Err(format!(
                                "OP 800 model_id={model_id} in #{sid} ({stem})[{}] has no matching MP_*.dat bundle",
                                insn.index
                            )
                            .into());
                        }
                        op800_inits += 1;
                    }
                    (803, ObjOperands::ToradoraTopicMenu { options, .. }) => {
                        if options.is_empty() {
                            return Err(format!(
                                "OP 803 in #{sid} ({stem})[{}] parsed 0 topic options",
                                insn.index
                            )
                            .into());
                        }
                        for opt in options {
                            for &tgt in &opt.emotion_targets {
                                if (tgt as usize) >= n {
                                    return Err(format!(
                                        "OOB OP 803 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                                        insn.index
                                    )
                                    .into());
                                }
                                op803_targets += 1;
                            }
                        }
                        op803_menus += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    println!(
        "  [OK] OP 800..823 script bindings verified: {op8xx_total} instructions ({op800_inits} OP 800 inits, {op803_menus} OP 803 topic menus / {op803_targets} jump targets, errors=0)"
    );

    Ok(())
}

fn verify_motionportrait_v1_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let mut resolver = SceneAssetResolver::index(vfs);
    let rigs = resolver.mp_v1_rigs().to_vec();
    if rigs.is_empty() {
        return Err("no Gen 1.0 .mpb MotionPortrait v1 rigs indexed".into());
    }

    let mut total_gims = 0usize;
    let mut total_meshes = 0usize;
    for rig in &rigs {
        let mpb_raw = vfs.read_virtual(&rig.mpb_path)?;
        let _face = ItomFaceData::parse(&mpb_raw)
            .map_err(|e| format!("failed to parse {}: {e}", rig.mpb_path))?;
        let (bundle, decoded_textures) = resolver
            .load_mp_v1_rig_index(vfs, rig)
            .map_err(|e| format!("failed to load MP v1 rig {}: {e}", rig.variant))?;
        total_gims += decoded_textures.len();

        let mut inst = MotionPortraitInstance::from_mp_bundle(bundle);
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        for pass in 0..3 {
            match pass {
                0 => inst.set_mouth_open(0.0),
                1 => {
                    inst.set_head_pose(-1.5, 2.0, -2.0, 0);
                    inst.set_gaze_target(0.02, -0.02, 0.02, -0.02, 0);
                    inst.set_mouth_open(0.8);
                    inst.set_manual_blink(Some(0.65));
                }
                _ => {
                    inst.set_head_pose(1.5, -2.0, 2.0, 0);
                    inst.set_manual_blink(None);
                    inst.set_mouth_open(0.35);
                }
            }
            inst.update(0.08);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("MP v1 rig {} evaluated 0 meshes", rig.variant).into());
            }
            validate_evaluated_render_meshes(&rig.variant, &meshes)?;
            for m in &meshes {
                if !decoded_textures.contains_key(&m.texture_key) {
                    return Err(format!(
                        "MP v1 rig {} mesh {} references missing texture {}",
                        rig.variant, m.name, m.texture_key
                    )
                    .into());
                }
            }
            total_meshes += meshes.len();
        }
    }

    // Cross-verify 0x20 (SOS_TALK -> data/mp/<stem>.btd) and 0x66..0x6b MP instructions across all scripts
    let mut btd_refs: Vec<(String, String, bool)> = Vec::new();
    let mut mp_ops = 0usize;
    {
        let mut host = VfsScriptHost::open(vfs)?;
        let n_scripts = host.resolved_scripts().len();
        for sid in 0..n_scripts {
            let stem = host.resolved_scripts()[sid].stem.clone();
            let obj = host.parse_obj_v1(sid)?;
            for insn in &obj.instructions {
                match insn.opcode {
                    0x20 => {
                        if let Some(ref btd_name) = insn.text {
                            let clean = btd_name.trim();
                            if !clean.is_empty() {
                                btd_refs.push((stem.clone(), clean.to_string(), true));
                            }
                        } else {
                            let mode = if insn.raw_args.len() >= 2 {
                                u16::from_le_bytes([insn.raw_args[0], insn.raw_args[1]])
                            } else {
                                0
                            };
                            if mode != 0 {
                                let derived = stem
                                    .strip_prefix("s_")
                                    .or_else(|| stem.strip_prefix("S_"))
                                    .unwrap_or(&stem)
                                    .to_string();
                                btd_refs.push((stem.clone(), derived, false));
                            }
                        }
                    }
                    0x66 | 0x67 | 0x6a | 0x6b => {
                        mp_ops += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    let mut sos_calls = 0usize;
    for (stem, clean, explicit) in &btd_refs {
        let found = resolver
            .load_btd_table(vfs, clean)
            .map_err(|e| format!("0x20 {clean} in {stem}: {e}"))?;
        if found.is_some() {
            sos_calls += 1;
        } else if *explicit {
            return Err(format!("0x20 SOS_TALK in {stem} references missing BTD {clean:?}").into());
        }
    }

    println!(
        "  [OK] Gen 1.0 MotionPortrait v1 (.mpb + .tga): {}/{} rigs parsed & evaluated ({total_gims} .gim layers, {total_meshes} meshes, 100% pass)",
        rigs.len(),
        rigs.len()
    );
    println!(
        "  [OK] Gen 1.0 S.O.S. / MP bindings verified: {sos_calls} 0x20 SOS_TALK -> .btd refs, {mp_ops} 0x66/67/6a/6b MP ops (errors=0)"
    );
    Ok(())
}

fn verify_motionportrait_funi_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();
    let mut resolver = SceneAssetResolver::index(vfs);
    let funi_entries = resolver.funi_entries().to_vec();
    if funi_entries.is_empty() {
        return Err("no Gen 2.0b .funi 3D Union archives found in seekmap".into());
    }

    // 1. Parse Actor.csv / Scene.csv union binding tables
    let csv_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            (n == "actor.csv" || n == "scene.csv") && p.contains("union")
        })
        .cloned()
        .collect();
    let mut csv_rows = 0usize;
    for entry in &csv_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let tbl = UnionBindingTable::parse(&raw)
            .map_err(|e| format!("failed to parse {}: {e}", entry.path))?;
        csv_rows += tbl.rows.len();
    }
    println!(
        "  [OK] Union CSV manifests: {}/{} parsed ({csv_rows} ON,ACTOR/SCENE/UNIT directives)",
        csv_entries.len(),
        csv_entries.len()
    );

    // 2. Parse 100% of .funi archives and every embedded FSKL, FMDL v2, FMOT, and GIM!
    let mut total_fskl = 0usize;
    let mut total_fmdl = 0usize;
    let mut total_fmot = 0usize;
    let mut total_gim = 0usize;
    let mut external_refs = 0usize;
    let mut total_verts = 0usize;
    let mut total_tris = 0usize;
    let mut rigs_evaluated = 0usize;
    let mut eval_meshes = 0usize;

    for entry in &funi_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let funi = FuniArchive::parse(&raw)
            .map_err(|e| format!("failed to parse .funi {}: {e}", entry.path))?;
        let mut has_skl = false;
        let mut has_mdl = false;
        let mut sampled_fmot_in_funi = 0usize;

        for (idx, sub) in funi.entries.iter().enumerate() {
            // Skip 0-byte external/shared asset placeholders (e.g. shared body GIM references)
            if sub.size == 0 {
                external_refs += 1;
                continue;
            }
            let bytes = funi
                .entry_bytes(idx)
                .ok_or_else(|| format!("missing sub-entry #{idx} in {}", entry.path))?;
            match sub.kind {
                FuniEntryKind::Fskl => {
                    let skl = FsklSkeleton::parse(bytes).map_err(|e| {
                        format!("failed to parse FSKL {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if skl.bones.is_empty() || skl.topological_order().len() != skl.bones.len() {
                        return Err(format!("invalid FSKL {} in {}", sub.name, entry.path).into());
                    }
                    total_fskl += 1;
                    has_skl = true;
                }
                FuniEntryKind::Fmdl => {
                    let mdl = FmdlModel::parse(bytes).map_err(|e| {
                        format!("failed to parse FMDL {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if mdl.vertices.is_empty() || mdl.batches.is_empty() {
                        return Err(format!("empty FMDL {} in {}", sub.name, entry.path).into());
                    }
                    for v in &mdl.vertices {
                        if !v.position[0].is_finite()
                            || !v.position[1].is_finite()
                            || !v.position[2].is_finite()
                            || !v.uv[0].is_finite()
                            || !v.uv[1].is_finite()
                        {
                            return Err(format!(
                                "non-finite vertex in FMDL {} ({})",
                                sub.name, entry.path
                            )
                            .into());
                        }
                    }
                    for b in &mdl.batches {
                        if b.triangles.len() % 3 != 0 {
                            return Err(format!(
                                "non-triangle batch in FMDL {} ({})",
                                sub.name, entry.path
                            )
                            .into());
                        }
                        for &ti in &b.triangles {
                            if (ti as usize) >= b.batch_vertices.len() {
                                return Err(format!(
                                    "OOB triangle index in FMDL {} ({})",
                                    sub.name, entry.path
                                )
                                .into());
                            }
                        }
                        total_tris += b.triangles.len() / 3;
                    }
                    total_verts += mdl.vertices.len();
                    total_fmdl += 1;
                    has_mdl = true;
                }
                FuniEntryKind::Fmot => {
                    let clip = FmotClip::parse(bytes).map_err(|e| {
                        format!("failed to parse FMOT {} in {}: {e}", sub.name, entry.path)
                    })?;
                    // Sample start/mid/end on first 8 clips per .funi to keep verification brisk yet thorough
                    if sampled_fmot_in_funi < 8 {
                        let dur = clip.duration_seconds();
                        for t in [0.0f32, dur * 0.5, dur] {
                            for sample in clip.sample_pose(t, false).values() {
                                for v in [
                                    sample.pos[0],
                                    sample.pos[1],
                                    sample.pos[2],
                                    sample.rot_deg[0],
                                    sample.rot_deg[1],
                                    sample.rot_deg[2],
                                    sample.scale[0],
                                    sample.scale[1],
                                    sample.scale[2],
                                ]
                                .into_iter()
                                .flatten()
                                {
                                    if !v.is_finite() {
                                        return Err(format!(
                                            "non-finite FMOT sample in {} ({})",
                                            sub.name, entry.path
                                        )
                                        .into());
                                    }
                                }
                            }
                        }
                        sampled_fmot_in_funi += 1;
                    }
                    total_fmot += 1;
                }
                FuniEntryKind::Gim => {
                    let img = decode_gim(bytes).map_err(|e| {
                        format!("failed to decode GIM {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("0x0 GIM {} in {}", sub.name, entry.path).into());
                    }
                    total_gim += 1;
                }
                _ => {}
            }
        }

        // Assemble and evaluate every complete 3D rig (FSKL + FMDL) in this .funi archive
        if has_skl && has_mdl {
            if let Some((_name, mut inst, _textures, _mot)) = resolver
                .load_funi_entry_rig(vfs, entry, None)
                .map_err(|e| format!("failed to assemble .funi rig {}: {e}", entry.path))?
            {
                inst.set_viewport(40.0, -24.0, 400.0, 320.0);
                inst.set_head_pose(1.0, -1.5, 0.5, 0);
                inst.set_mouth_open(0.6);
                inst.update(0.15);
                let meshes = inst.evaluate_meshes();
                if meshes.is_empty() {
                    return Err(format!(".funi rig {} evaluated 0 meshes", entry.path).into());
                }
                validate_evaluated_render_meshes(&entry.name, &meshes)?;
                eval_meshes += meshes.len();
                rigs_evaluated += 1;
            }
        }
    }

    println!(
        "  [OK] Gen 2.0b .funi 3D Union archives: {}/{} parsed (FSKL={total_fskl}, FMDL v2={total_fmdl} [{total_verts} verts, {total_tris} tris], FMOT={total_fmot}, GIM={total_gim}, external_refs={external_refs}, 100% pass)",
        funi_entries.len(),
        funi_entries.len()
    );
    println!(
        "  [OK] Assembled & evaluated {rigs_evaluated} .funi 3D rigs ({eval_meshes} skinned meshes, 0 NaNs, 100% pass)"
    );

    // 3. Cross-verify OP 1700..1706 S.O.S. II bindings across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op1700_menus = 0usize;
    let mut op1700_targets = 0usize;
    let mut op170x_ops = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            match (insn.opcode, &insn.operands) {
                (1700, ObjOperands::Sos2TopicMenu { groups }) => {
                    for g in groups {
                        for o in &g.options {
                            if (o.target_insn as usize) >= n {
                                return Err(format!(
                                    "OOB OP 1700 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                    o.target_insn, insn.index
                                )
                                .into());
                            }
                            op1700_targets += 1;
                        }
                    }
                    op1700_menus += 1;
                }
                (1701..=1706, _) => {
                    op170x_ops += 1;
                }
                _ => {}
            }
        }
    }
    println!(
        "  [OK] Gen 2.0b S.O.S. II script bindings verified: {op1700_menus} OP 1700 topic menus ({op1700_targets} jump targets), {op170x_ops} OP 1701..1706 actor/camera ops (errors=0)"
    );
    Ok(())
}

fn validate_evaluated_render_meshes(
    context: &str,
    meshes: &[ogw_motionportrait::RenderMesh],
) -> Result<(), Box<dyn std::error::Error>> {
    for m in meshes {
        if m.positions.len() != m.depths.len() || m.positions.len() != m.uvs.len() {
            return Err(format!(
                "{context} mesh {} attribute length mismatch (pos={}, depth={}, uv={})",
                m.name,
                m.positions.len(),
                m.depths.len(),
                m.uvs.len()
            )
            .into());
        }
        if m.indices.len() % 3 != 0 {
            return Err(format!("{context} mesh {} indices not a multiple of 3", m.name).into());
        }
        if !m.opacity.is_finite()
            || m.positions
                .iter()
                .any(|p| !p[0].is_finite() || !p[1].is_finite())
            || m.depths.iter().any(|d| !d.is_finite())
            || m.uvs.iter().any(|u| !u[0].is_finite() || !u[1].is_finite())
        {
            return Err(format!("{context} mesh {} produced non-finite attributes", m.name).into());
        }
        for &idx in &m.indices {
            if (idx as usize) >= m.positions.len() {
                return Err(format!(
                    "{context} mesh {} index {idx} out of range ({})",
                    m.name,
                    m.positions.len()
                )
                .into());
            }
        }
    }
    Ok(())
}

fn verify_anohana_gmo_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let graph_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
    let graph_cpk = CpkArchive::parse(&graph_bytes)?;
    let mut gmo_ok = 0usize;
    let mut gmo_embedded_gims = 0usize;
    for entry in graph_cpk.entries() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".gmo") {
            continue;
        }
        let raw = graph_cpk.read_entry_decompressed(&graph_bytes, entry)?;
        let gmo =
            GmoFile::parse(&raw).map_err(|e| format!("GRAPH.CPK/{}: {e}", entry.file_name))?;
        for (gname, gbytes) in gmo.embedded_gim_images() {
            let img = decode_gim(gbytes)
                .map_err(|e| format!("GRAPH.CPK/{}/{gname}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 embedded GIM in {}: {gname}", entry.file_name).into());
            }
            gmo_embedded_gims += 1;
        }
        gmo_ok += 1;
    }

    let script_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
    let script_cpk = CpkArchive::parse(&script_bytes)?;
    let mut choreo_ok = 0usize;
    let mut choreo_lines = 0usize;
    for entry in script_cpk.entries() {
        let low = entry.file_name.to_ascii_lowercase();
        if low.starts_with("3d_start_") || low.starts_with("ano3d_") {
            let raw = script_cpk.read_entry_decompressed(&script_bytes, entry)?;
            let parsed = Ano3dScript::parse(&raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", entry.file_name))?;
            choreo_lines += parsed.voice_cues.len();
            choreo_ok += 1;
        }
    }

    println!(
        "  [OK] CpkAno 3D .gmo models/motions: {gmo_ok} parsed ({gmo_embedded_gims} embedded GIMs decoded), {choreo_ok} 3d_start_*/ano3d_* choreography scripts ({choreo_lines} voice cues, 100% pass)"
    );
    Ok(())
}

fn verify_toaru_lbd_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let data_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
    let data_cpk = CpkArchive::parse(&data_bytes)?;
    let mut lbd_ok = 0usize;
    let mut mtn_ok = 0usize;
    let mut gim_ok = 0usize;
    let mut total_drawables = 0usize;
    let mut total_meshes_eval = 0usize;
    let mut versions = BTreeSet::new();
    for entry in data_cpk.entries() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".lbd") {
            continue;
        }
        let raw = data_cpk.read_entry_decompressed(&data_bytes, entry)?;
        let lbd =
            LbdBundle::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
        let moc = Arc::new(
            lbd.parse_moc()
                .map_err(|e| format!("DATA.cpk/{} moc: {e}", entry.file_name))?,
        );
        versions.insert(moc.version);
        total_drawables += moc.drawables.len();
        let mut inst = Live2dModelInstance::new(Arc::clone(&moc));
        let meshes = inst.evaluate_meshes();
        if meshes.is_empty() {
            return Err(format!("LBD {} evaluated 0 visible meshes", entry.file_name).into());
        }
        total_meshes_eval += meshes.len();
        let motions = lbd
            .parse_motions()
            .map_err(|e| format!("DATA.cpk/{} motions: {e}", entry.file_name))?;
        for clip in motions {
            inst.play_motion(Arc::new(clip), false);
            inst.update(0.1);
            let _ = inst.evaluate_meshes();
            mtn_ok += 1;
        }
        for (gi, gbytes) in lbd.gim_atlases().iter().enumerate() {
            let img = decode_gim(gbytes)
                .map_err(|e| format!("DATA.cpk/{} gim#{gi}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 LBD GIM {}#{gi}", entry.file_name).into());
            }
            gim_ok += 1;
        }
        lbd_ok += 1;
    }
    println!(
        "  [OK] CpkSsb Live2D .lbd bundles: {lbd_ok} bundles ({lbd_ok} .moc [versions={versions:?}, drawables={total_drawables}, eval_meshes={total_meshes_eval}], {mtn_ok} .mtn, {gim_ok} .gim, 100% pass)"
    );
    Ok(())
}

pub(crate) fn verify_live2d_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().generation == EngineGeneration::CpkSsb {
        return verify_toaru_lbd_on_vfs(vfs);
    }
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();

    let moc_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".moc") || low.ends_with(".moc.gz")
        })
        .cloned()
        .collect();
    let mtn_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".mtn") || low.ends_with(".mtn.gz")
        })
        .cloned()
        .collect();
    let hit_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.starts_with("hit") && low.ends_with(".txt")
        })
        .cloned()
        .collect();
    let tex_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            p.contains("live2d_texture") && (n.ends_with(".gim") || n.ends_with(".gim.gz"))
        })
        .cloned()
        .collect();
    let global_mtn_count = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            p.contains("live2d_motion") && (n.ends_with(".mtn") || n.ends_with(".mtn.gz"))
        })
        .count();

    if moc_entries.is_empty() && mtn_entries.is_empty() {
        return Err("no Live2D .moc or .mtn assets found on this disc".into());
    }

    // 1. Parse and evaluate 100% of .moc models (default pose + parameter sweeps)
    let mut parsed_models: Vec<Arc<MocModel>> = Vec::with_capacity(moc_entries.len());
    let mut total_deformers = 0usize;
    let mut total_drawables = 0usize;
    let mut total_meshes_eval = 0usize;
    let mut versions = BTreeSet::new();

    for entry in &moc_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let model = Arc::new(
            MocModel::parse(&raw)
                .map_err(|err| format!("failed to parse .moc {}: {err}", entry.path))?,
        );
        versions.insert(model.version);
        total_deformers += model.deformers.len();
        total_drawables += model.drawables.len();

        // Check Explorer texture inference finds enough sheets for standalone previewing
        let inferred =
            infer_live2d_textures_for_model(&entry.name, &tex_entries, model.texture_count);
        if inferred.len() < model.texture_count {
            return Err(format!(
                "inferred only {} textures for {} (needs {})",
                inferred.len(),
                entry.name,
                model.texture_count
            )
            .into());
        }

        // Evaluate default pose + extreme parameter sweeps
        let mut inst = Live2dModelInstance::new(Arc::clone(&model));
        for pass in 0..3 {
            match pass {
                0 => inst.reset_params_to_default(),
                1 => {
                    for pid in [
                        "PARAM_ANGLE_X",
                        "PARAM_ANGLE_Y",
                        "PARAM_ANGLE_Z",
                        "PARAM_EYE_L_OPEN",
                        "PARAM_EYE_R_OPEN",
                        "PARAM_MOUTH_OPEN_Y",
                    ] {
                        if let Some(pidx) = model.find_param_index(pid) {
                            inst.set_param_by_index(pidx, model.params[pidx].min);
                        }
                    }
                }
                _ => {
                    for pid in [
                        "PARAM_ANGLE_X",
                        "PARAM_ANGLE_Y",
                        "PARAM_ANGLE_Z",
                        "PARAM_EYE_L_OPEN",
                        "PARAM_EYE_R_OPEN",
                        "PARAM_MOUTH_OPEN_Y",
                    ] {
                        if let Some(pidx) = model.find_param_index(pid) {
                            inst.set_param_by_index(pidx, model.params[pidx].max);
                        }
                    }
                }
            }
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("model {} evaluated 0 visible meshes", entry.path).into());
            }
            let mut prev_order = i32::MIN;
            for m in &meshes {
                if m.draw_order < prev_order {
                    return Err(format!(
                        "model {} DrawMesh list not sorted by draw_order",
                        entry.path
                    )
                    .into());
                }
                prev_order = m.draw_order;
                if !m.opacity.is_finite()
                    || m.positions
                        .iter()
                        .any(|p| !p[0].is_finite() || !p[1].is_finite())
                    || m.uvs.iter().any(|u| !u[0].is_finite() || !u[1].is_finite())
                {
                    return Err(format!(
                        "model {} mesh {} produced non-finite coordinates",
                        entry.path, m.id
                    )
                    .into());
                }
            }
            total_meshes_eval += meshes.len();
        }
        parsed_models.push(model);
    }

    // 2. Parse and evaluate 100% of .mtn motions (both live2d_motion and script-local .mtn)
    let mut total_curves = 0usize;
    let mut sample_inst = parsed_models
        .first()
        .map(|m| Live2dModelInstance::new(Arc::clone(m)));
    for entry in &mtn_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let clip = Arc::new(
            MotionClip::parse(&raw)
                .map_err(|err| format!("failed to parse .mtn {}: {err}", entry.path))?,
        );
        total_curves += clip.curves.len();
        let dur = clip.duration_secs();
        for t in [0.0f32, dur * 0.5, dur] {
            for (_, val) in clip.sample_all(t, false) {
                if !val.is_finite() {
                    return Err(format!("non-finite sampled value in {}", entry.path).into());
                }
            }
        }
        if let Some(ref mut inst) = sample_inst {
            inst.play_motion(clip, false);
            inst.update(0.1);
            let _ = inst.evaluate_meshes();
        }
    }

    // 3. Parse 100% of hit*.txt interaction masks
    let mut hit_active_cells = 0usize;
    for entry in &hit_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let mask = HitMask::parse(&raw)
            .map_err(|err| format!("failed to parse hit file {}: {err}", entry.path))?;
        if mask.width == 0 || mask.height == 0 {
            return Err(format!("empty hit mask: {}", entry.path).into());
        }
        let _ = mask.hit_test_normalized(0.5, 0.5);
        hit_active_cells += mask.active_count();
    }

    // 4. Decode 100% of live2d_texture .gim atlases
    for entry in &tex_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let dec = ogw_vfs::maybe_gunzip(&raw)?;
        let img = decode_gim(&dec)
            .map_err(|err| format!("failed to decode Live2D texture {}: {err}", entry.path))?;
        if img.width == 0 || img.height == 0 {
            return Err(format!("0x0 Live2D texture: {}", entry.path).into());
        }
    }

    // 5. Cross-verify 100% of OP 1500 / OP 1080 subcmd 2/4/16 script asset bindings across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op1500_loads = 0usize;
    let mut op1500_motions = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        for insn in &obj.instructions {
            if let (
                1500 | 1080,
                ObjOperands::Live2dCommand {
                    subcmd,
                    slot,
                    args_u32,
                    ..
                },
            ) = (insn.opcode, &insn.operands)
            {
                match *subcmd {
                    2 => {
                        let mc = *slot as usize;
                        if mc == 0 || args_u32.len() <= mc {
                            return Err(format!(
                                "invalid OP 1500 subcmd 2 in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                        let mut p = mc + 1;
                        for m in 0..mc {
                            let mid = args_u32[m] as usize;
                            let model = parsed_models.get(mid).ok_or_else(|| {
                                format!(
                                    "OP 1500 subcmd 2 model_id {mid} out of range ({}) in #{sid} ({stem})[{}]",
                                    parsed_models.len(),
                                    insn.index
                                )
                            })?;
                            let tc =
                                *args_u32.get(p).ok_or("truncated subcmd 2 tex_count")? as usize;
                            p += 1;
                            if tc < model.texture_count {
                                return Err(format!(
                                    "OP 1500 subcmd 2 binds {tc} textures for model #{mid} (needs {}) in #{sid} ({stem})[{}]",
                                    model.texture_count, insn.index
                                )
                                .into());
                            }
                            for t in 0..tc {
                                let tid = *args_u32.get(p + t).ok_or("truncated subcmd 2 tex_id")?
                                    as usize;
                                if tid >= tex_entries.len() {
                                    return Err(format!(
                                        "OP 1500 subcmd 2 tex_id {tid} out of range ({}) in #{sid} ({stem})[{}]",
                                        tex_entries.len(),
                                        insn.index
                                    )
                                    .into());
                                }
                            }
                            p += tc;
                        }
                        op1500_loads += 1;
                    }
                    4 | 16 => {
                        let mid = args_u32.first().copied().unwrap_or(0) as usize;
                        if mid >= global_mtn_count {
                            return Err(format!(
                                "OP 1500 subcmd {subcmd} motion_id {mid} out of range ({global_mtn_count}) in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                        op1500_motions += 1;
                    }
                    _ => {}
                }
            }
        }
    }

    println!(
        "  [OK] Live2D .moc models: {}/{} parsed & evaluated (versions={versions:?}, deformers={total_deformers}, drawables={total_drawables}, eval_meshes={total_meshes_eval}, 100% pass)",
        moc_entries.len(),
        moc_entries.len(),
    );
    println!(
        "  [OK] Live2D .mtn motions: {}/{} parsed & evaluated (global={global_mtn_count}, script_local={}, curves={total_curves}, 100% pass)",
        mtn_entries.len(),
        mtn_entries.len(),
        mtn_entries.len().saturating_sub(global_mtn_count),
    );
    println!(
        "  [OK] Live2D textures & hit masks: {}/{} .gim atlases decoded, {}/{} hit*.txt parsed (active_cells={hit_active_cells}), OP 1500/1080 script bindings verified (loads={op1500_loads}, motions={op1500_motions}, errors=0)",
        tex_entries.len(),
        tex_entries.len(),
        hit_entries.len(),
        hit_entries.len(),
    );

    Ok(())
}
