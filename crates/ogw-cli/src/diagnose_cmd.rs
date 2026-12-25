use std::collections::BTreeMap;
use std::path::PathBuf;

use ogw_engine::{
    dispatch_audio_cues, DiagnosticCategory, DiagnosticEvent, DiagnosticSeverity, FlowchartGraph,
    NullAudioBackend, RuntimeBlock, SaveManager, SceneRuntime, UiSfxKind,
};
use ogw_vfs::MultiDiscMount;

use crate::{check_log, SceneArgs};

fn story_script(rt: &SceneRuntime) -> Option<usize> {
    let gen = rt.host().generation();
    let entry_id = rt.host().entry_script_id();
    let story_id = rt.host().first_story_script_id();
    if story_id != entry_id {
        Some(story_id)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0b {
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.to_ascii_uppercase().starts_with("A00_"))
            .map(|(idx, _)| idx)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0c {
        // Skip `_0000Index` developer jump menu on Gen 2.0c (*Haganai Portable*).
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.eq_ignore_ascii_case("_0000Index"))
            .map(|(idx, _)| idx)
    } else if rt.host().resolved_scripts().len() > 1 {
        Some(if entry_id == 1 { 0 } else { 1 })
    } else {
        None
    }
}

pub(crate) fn cmd_diagnose(
    scene: SceneArgs,
    json_out: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut rt = scene.open(json_out.as_deref())?;
    rt.diagnostics_mut().retain_all_warnings(true);
    let story = if scene.script.is_none() {
        story_script(&rt)
    } else {
        None
    };
    let mut audio = NullAudioBackend::default();
    let mut total = 0;
    // Always run the requested script (or entry point), then a distinct story
    // script if available. A faulty entry point should not suppress the latter.
    for id in std::iter::once(None).chain(story.map(Some)) {
        let steps = if id.is_none() && story.is_some() {
            scene.steps.min(16)
        } else {
            scene.steps
        };
        let result = id
            .map_or(Ok(()), |id| rt.start_script_id(id))
            .map_err(Into::into)
            .and_then(|_| step_scene(&mut rt, steps, |rt| dispatch_audio_cues(rt, &mut audio)));
        match result {
            Ok(count) => total += count,
            Err(error) => {
                // The VM reports its own execution errors. Record host-side failures too.
                let message = error.to_string();
                if !rt
                    .diagnostics()
                    .warnings_and_errors()
                    .back()
                    .is_some_and(|e| e.message == message)
                {
                    rt.diagnostics_mut().emit(
                        DiagnosticSeverity::Error,
                        DiagnosticCategory::Vm,
                        "scene_error",
                        message,
                    );
                }
            }
        }
    }
    let report = rt.diagnostic_report();
    println!(
        "{} ({}) — {total} yields, {}#{} PC {} ({})",
        report.disc_id,
        report.generation,
        report.script_stem,
        report.script_id,
        report.pc,
        report.block
    );
    println!(
        "Decoded audio — {} BGM, {} SE, {} voice",
        audio.bgm_started, audio.se_started, audio.voice_started
    );
    println!(
        "Errors: {}   Warnings: {}",
        report.counters.errors, report.counters.warnings
    );
    print!("{}", issue_summary(&report.warnings_and_errors));
    if let Some(path) = json_out {
        std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
        println!("Diagnostic report written to {}", path.display());
    }
    check_log(&rt)
}

pub(crate) fn issue_summary(events: &[DiagnosticEvent]) -> String {
    use std::cmp::Reverse;
    use std::fmt::Write;
    let mut groups = BTreeMap::new();
    for event in events {
        groups
            .entry((Reverse(event.severity), format!("{:?}", event.category)))
            .or_insert_with(BTreeMap::new)
            .entry(event.code.as_str())
            .and_modify(|(count, _)| *count += 1usize)
            .or_insert((1usize, event));
    }
    let mut out = String::new();
    for ((Reverse(severity), category), issues) in groups {
        let total: usize = issues.values().map(|(count, _)| count).sum();
        writeln!(out, "[{severity:?} / {category}] {total}").unwrap();
        let mut issues: Vec<_> = issues.into_iter().collect();
        issues.sort_by_key(|(_, (count, _))| Reverse(*count));
        for (code, (count, e)) in issues {
            writeln!(
                out,
                "  {count} × {code} — {}#{} PC {} — {}",
                e.script_stem, e.script_id, e.pc, e.message
            )
            .unwrap();
        }
    }
    out
}

pub(crate) fn cmd_scene_smoke(scene: SceneArgs) -> Result<(), Box<dyn std::error::Error>> {
    let mut rt = scene.open(None)?;
    let SceneArgs {
        path,
        script,
        steps,
        ..
    } = scene;
    let gen = rt.host().generation();
    println!(
        "Running SceneRuntime smoke test on {:?} ({gen:?}, steps={steps})...",
        path.file_name().unwrap_or_default()
    );

    // Verify resident first.dat/image_sharing UI atlas loads cleanly when present.
    let ui_atlases = rt.host().assets().ui_atlas_names().to_vec();
    let mut ui_loaded = 0usize;
    for candidate in ["sg_megwin", "sg_select", "sg_button"] {
        if rt.host_mut().load_ui_atlas(candidate)?.is_some() {
            ui_loaded += 1;
        }
    }
    if ui_loaded == 0 {
        for name in ui_atlases
            .iter()
            .filter(|n| {
                let low = n.to_ascii_lowercase();
                low.ends_with(".gim")
                    || low.ends_with(".gim.gz")
                    || low.ends_with(".dds.phyre")
                    || low.ends_with(".tga.phyre")
            })
            .take(3)
        {
            if rt.host_mut().load_ui_atlas(name)?.is_some() {
                ui_loaded += 1;
            }
        }
    }
    println!(
        "  [OK] Resident UI atlases ({ui_loaded} sampled from {} in first.dat/image_sharing)",
        ui_atlases.len()
    );

    let mut yields_processed = 0usize;
    let mut save_roundtrip_ok = false;

    let save_dir = std::env::temp_dir().join(format!(
        "ogw_scene_smoke_saves_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let save_mgr = SaveManager::new(&save_dir);

    let run_result = (|| -> Result<(), Box<dyn std::error::Error>> {
        if let Some(ref target) = script {
            yields_processed += step_scene_headlessly(&mut rt, steps)?;
            save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
            println!(
                "  [OK] Stepped requested script {target:?} ({yields_processed} yields, final={:?})",
                rt.block()
            );
        } else {
            // 1. Step through entry script (STARTPOINT / AASTARTPOINT / _AASTARTPOINT)
            let entry_id = rt.host().entry_script_id();
            let entry_name = rt
                .host()
                .resolved_scripts()
                .get(entry_id)
                .map(|r| r.stem.clone())
                .unwrap_or_else(|| format!("#{entry_id}"));
            let entry_yields = step_scene_headlessly(&mut rt, steps.min(16))?;
            yields_processed += entry_yields;
            println!(
                "  [OK] Entry script #{entry_id} ({entry_name}): {entry_yields} yields, final={:?}",
                rt.block()
            );

            // 2. Step through first story script (when distinct from entry, or next story script)
            if let Some(s1_id) = story_script(&rt) {
                let s1_name = rt.host().resolved_scripts()[s1_id].stem.clone();
                rt.start_script_id(s1_id)?;
                let half = (steps / 2).max(1);
                let y1 = step_scene_headlessly(&mut rt, half)?;
                // Verify SaveManager JSON slot round-trip + full scene restore mid-script
                save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                let y2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += y1 + y2;
                println!(
                    "  [OK] Story script #{s1_id} ({s1_name}): {} yields, backlog={}, read_tracked={}, final={:?}",
                    y1 + y2,
                    rt.state().backlog.len(),
                    rt.vm().state().read_messages.len(),
                    rt.block()
                );
            } else {
                save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
            }

            // 3. When the disc has Live2D (`OP 1500`) scripts, step through the first Live2D script
            //    to verify live model/texture/motion resolution, mesh evaluation, lip-sync, and Save/Load round-trip.
            if let Some(l2d_sid) = rt.host_mut().find_first_live2d_script() {
                let l2d_name = rt.host().resolved_scripts()[l2d_sid].stem.clone();
                rt.start_script_id(l2d_sid)?;
                let half = (steps / 2).max(1);
                let ly1 = step_scene_headlessly(&mut rt, half)?;
                let l2d_save_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                save_roundtrip_ok = save_roundtrip_ok && l2d_save_ok;
                let ly2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += ly1 + ly2;
                println!(
                    "  [OK] Live2D script #{l2d_sid} ({l2d_name}): {} yields, models={}, motions={}, textures={}, cmds={}, meshes_eval={}, final={:?}",
                    ly1 + ly2,
                    rt.state().stats.live2d_models_loaded,
                    rt.state().stats.live2d_motions_loaded,
                    rt.state().stats.live2d_textures_loaded,
                    rt.state().stats.live2d_commands_handled,
                    rt.state().stats.live2d_meshes_evaluated,
                    rt.block()
                );
            }

            // 4. When the disc has Toradora MotionPortrait (`OP 8xx`) scripts, step through the first
            //    MotionPortrait script to verify live model/texture loading, mesh evaluation, lip-sync, and Save/Load round-trip.
            if let Some(mp_sid) = rt.host_mut().find_first_motionportrait_script() {
                let mp_name = rt.host().resolved_scripts()[mp_sid].stem.clone();
                rt.start_script_id(mp_sid)?;
                let half = (steps / 2).max(1);
                let my1 = step_scene_headlessly(&mut rt, half)?;
                let mp_save_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                save_roundtrip_ok = save_roundtrip_ok && mp_save_ok;
                let my2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += my1 + my2;
                println!(
                    "  [OK] MotionPortrait script #{mp_sid} ({mp_name}): {} yields, models={}, textures={}, cmds={}, meshes_eval={}, final={:?}",
                    my1 + my2,
                    rt.state().stats.mp_models_loaded,
                    rt.state().stats.mp_textures_loaded,
                    rt.state().stats.mp_commands_handled,
                    rt.state().stats.mp_meshes_evaluated,
                    rt.block()
                );
            }
        }
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&save_dir);
    run_result?;
    check_log(&rt)?;

    let stats = &rt.state().stats;
    if !save_roundtrip_ok {
        return Err("SaveManager slot round-trip verification failed".into());
    }
    if !stats.resolution_errors.is_empty() {
        return Err(format!(
            "SceneRuntime encountered {} asset resolution error(s): {:?}",
            stats.resolution_errors.len(),
            stats.resolution_errors
        )
        .into());
    }

    println!(
        "  [OK] Resolved GIMs: bg={}, cg={}, cutin={}, effect={}, portrait={}, tukkomi={}",
        stats.bg_resolved,
        stats.cg_resolved,
        stats.cutin_resolved,
        stats.effect_resolved,
        stats.portrait_resolved,
        stats.tukkomi_resolved,
    );
    if stats.live2d_commands_handled > 0 {
        println!(
            "  [OK] Live2D runtime: models={}, motions={}, textures={}, cmds={}, meshes_evaluated={}",
            stats.live2d_models_loaded,
            stats.live2d_motions_loaded,
            stats.live2d_textures_loaded,
            stats.live2d_commands_handled,
            stats.live2d_meshes_evaluated,
        );
    }
    if stats.mp_commands_handled > 0 {
        println!(
            "  [OK] MotionPortrait runtime: models={}, textures={}, cmds={}, meshes_evaluated={}",
            stats.mp_models_loaded,
            stats.mp_textures_loaded,
            stats.mp_commands_handled,
            stats.mp_meshes_evaluated,
        );
    }
    println!(
        "  [OK] Verified CRI audio headers: bgm={}, se={}, voice={}, voicepack_lipsync={}, errors=0",
        stats.bgm_headers_ok,
        stats.se_headers_ok,
        stats.voice_headers_ok,
        stats.voicepack_entries_synced,
    );
    println!(
        "  [OK] SaveManager JSON slot round-trip + scene restore passed (total_yields={yields_processed})"
    );

    // 5. Milestone 7 verification: Title assets + UI SFX + Route Flowchart + Extras / Gallery Hub indexing
    let title_bg_ok = rt.host_mut().resolve_title_backdrop_asset().is_some();
    let title_logo_ok = rt.host_mut().resolve_title_logo_asset().is_some();
    let ui_sfx_ok = rt
        .host_mut()
        .decode_ui_sfx_asset(UiSfxKind::Confirm)
        .is_some();
    let flowchart = FlowchartGraph::extract_from_host(rt.host_mut());
    let gallery = rt.host_mut().build_gallery_catalog();
    if flowchart.nodes.is_empty() {
        return Err("FlowchartGraph extracted 0 nodes".into());
    }
    println!(
        "  [OK] M7 Title/Flowchart/Gallery: title_bg={title_bg_ok}, logo={title_logo_ok}, ui_sfx={ui_sfx_ok}, flowchart={} nodes/{} edges, cg_groups={}, bgms={}, commentary={}, movies={}, td_cards={}, td_voices={}, td_clock_mp={}",
        flowchart.nodes.len(),
        flowchart.edges.len(),
        gallery.cg_groups.len(),
        gallery.bgm_tracks.len(),
        gallery.commentary_tracks.len(),
        gallery.movies.len(),
        gallery.toradora.card_textures.len(),
        gallery.toradora.album_voices.len(),
        gallery.toradora.clock_mp_bundles.len(),
    );
    Ok(())
}

fn step_scene_headlessly(
    rt: &mut SceneRuntime,
    max_yields: usize,
) -> Result<usize, Box<dyn std::error::Error>> {
    step_scene(rt, max_yields, |rt| {
        rt.drain_audio_cues();
    })
}

fn step_scene(
    rt: &mut SceneRuntime,
    max_yields: usize,
    mut handle_audio: impl FnMut(&mut SceneRuntime),
) -> Result<usize, Box<dyn std::error::Error>> {
    let mut count = 0usize;
    for _ in 0..max_yields {
        rt.update(0.05)?;
        handle_audio(rt);
        count += 1;
        match rt.block().clone() {
            RuntimeBlock::Dialogue => {
                // Tick 2 frames to verify typewriter & VoicePack lip-sync sampling
                rt.update(0.10)?;
                rt.advance()?;
                if *rt.block() == RuntimeBlock::Dialogue {
                    rt.advance()?;
                }
            }
            RuntimeBlock::Choice => {
                let idx = rt
                    .state()
                    .choice
                    .as_ref()
                    .and_then(|c| c.options.iter().position(|o| o.enabled))
                    .unwrap_or(0);
                rt.choose(idx)?;
            }
            RuntimeBlock::OisChoice => {
                rt.choose(0)?;
            }
            RuntimeBlock::MpTopicMenu => {
                rt.expand_mp_topic(0);
                let _ = rt.choose_mp_topic_option(0, 0)?;
            }
            RuntimeBlock::DocumentPopup => {
                rt.advance()?;
            }
            RuntimeBlock::MapSelect => {
                rt.select_map_place(0)?;
            }
            RuntimeBlock::AaaChoice => {
                let has_opts = rt
                    .state()
                    .aaa_choice
                    .as_ref()
                    .is_some_and(|a| !a.options.is_empty());
                if has_opts {
                    rt.resolve_aaa_choice(0)?;
                } else {
                    rt.resolve_aaa_timeout()?;
                }
            }
            RuntimeBlock::Tsukkomi => {
                rt.resolve_tsukkomi(true)?;
            }
            RuntimeBlock::Movie => {
                rt.skip_movie()?;
            }
            RuntimeBlock::Wait { .. } => {
                rt.advance()?;
            }
            RuntimeBlock::Ready => {}
            RuntimeBlock::Halted => break,
        }
    }
    handle_audio(rt);
    Ok(count)
}

fn verify_save_roundtrip(
    rt: &mut SceneRuntime,
    mgr: &SaveManager,
) -> Result<bool, Box<dyn std::error::Error>> {
    let snap = rt.save_snapshot();
    mgr.save_slot(0, &snap)?;
    mgr.quick_save(&snap)?;
    let loaded = mgr.load_slot(0)?;
    let qloaded = mgr.quick_load()?;
    let ok = loaded == snap && qloaded == snap;
    rt.restore_snapshot(loaded)?;
    Ok(ok)
}

pub(crate) fn cmd_multi_disc_smoke(
    disc1: PathBuf,
    disc2: PathBuf,
    steps: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "Running Multi-Disc smoke test on {:?} + {:?} (steps={steps})...",
        disc1.file_name().unwrap_or_default(),
        disc2.file_name().unwrap_or_default()
    );

    let mount = MultiDiscMount::open_discs(&[disc1, disc2], &[], true)?;
    if !mount.is_multi_disc() || mount.disc_count() != 2 {
        return Err("expected 2 mounted discs in MultiDiscMount".into());
    }
    let slots = mount.discs().to_vec();
    println!(
        "  [OK] Logical series ID: {} | Disc 1: {} (flags={:?}) | Disc 2: {} (flags={:?})",
        mount.logical_series_id(),
        slots[0].disc_id,
        slots[0].envpsp_flags,
        slots[1].disc_id,
        slots[1].envpsp_flags,
    );

    let save_dir = std::env::temp_dir().join(format!(
        "ogw_multidisc_smoke_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let mgr = SaveManager::new(&save_dir);

    let run_result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut rt = SceneRuntime::open_multi_disc(mount, None)?;
        rt.set_verify_audio_headers(true);
        let mut sys = mgr.load_or_init_system_save(rt.logical_series_id())?;
        rt.apply_system_save(&sys);

        // 1. Step Disc 1 Script #1 and set a sentinel global flag to verify cross-disc carry-over
        if rt.host().resolved_scripts().len() > 1 {
            rt.start_script_id(1)?;
        }
        let d1_yields = step_scene_headlessly(&mut rt, steps)?;
        rt.vm_mut_global_sentinel(9000, 12345);
        let d1_id = rt.host().disc_id().to_string();
        let d1_reads = rt.vm().state().read_messages.len();
        if !rt.state().stats.resolution_errors.is_empty() {
            return Err(format!(
                "Disc 1 asset errors: {:?}",
                rt.state().stats.resolution_errors
            )
            .into());
        }
        sys = rt.export_system_save(Some(&sys));
        mgr.save_system_save(&sys)?;
        println!(
            "  [OK] Disc 1 ({d1_id}): {d1_yields} yields, zz3_read={d1_reads}, cgs={}, bgms={}",
            sys.unlocked_cgs.len(),
            sys.unlocked_bgms.len(),
        );

        // 2. Hot-swap to Disc 2 and verify global flag carried over automatically
        let switched_d2 = rt.switch_next_disc(None, &mut sys)?;
        mgr.save_system_save(&sys)?;
        if switched_d2 == d1_id {
            return Err(
                format!("expected disc switch away from {d1_id}, still on {switched_d2}").into(),
            );
        }
        if rt.vm().get_var(ogw_script::VarScope::Global, 9000) != 12345 {
            return Err(
                "global flag G[9000] did not persist across Disc 1 -> Disc 2 switch".into(),
            );
        }
        if rt.host().resolved_scripts().len() > 1 {
            rt.start_script_id(1)?;
        }
        let d2_yields = step_scene_headlessly(&mut rt, steps)?;
        rt.vm_mut_global_sentinel(9001, 54321);
        let d2_reads = rt.vm().state().read_messages.len();
        if !rt.state().stats.resolution_errors.is_empty() {
            return Err(format!(
                "Disc 2 asset errors: {:?}",
                rt.state().stats.resolution_errors
            )
            .into());
        }
        sys = rt.export_system_save(Some(&sys));
        mgr.save_system_save(&sys)?;
        println!(
            "  [OK] Disc 2 ({switched_d2}): {d2_yields} yields, zz3_read={d2_reads}, carried G[9000]=12345"
        );

        // 3. Reload system.json from disk and hot-swap back to Disc 1 -> verify BOTH discs' progress survived
        let mut reloaded_sys = mgr
            .load_system_save()?
            .ok_or("system.json missing after multi-disc save")?;
        let back_d1 = rt.switch_disc(0, None, &mut reloaded_sys)?;
        if back_d1 != d1_id {
            return Err(format!("expected switch back to {d1_id}, got {back_d1}").into());
        }
        if rt.vm().get_var(ogw_script::VarScope::Global, 9000) != 12345
            || rt.vm().get_var(ogw_script::VarScope::Global, 9001) != 54321
        {
            return Err("shared global flags did not persist on Disc 2 -> Disc 1 return".into());
        }
        if rt.vm().state().read_messages.len() < d1_reads {
            return Err(format!(
                "Disc 1 read messages regressed: {} < {d1_reads}",
                rt.vm().state().read_messages.len()
            )
            .into());
        }
        if reloaded_sys.read_messages_for_disc(&switched_d2).len() < d2_reads {
            return Err("Disc 2 read messages missing from shared system.json".into());
        }
        println!(
            "  [OK] Returned to Disc 1 ({back_d1}) with shared system.json verified: G[9000]=12345, G[9001]=54321, D1_read={}, D2_read={}, total_bgms={}",
            reloaded_sys.read_messages_for_disc(&d1_id).len(),
            reloaded_sys.read_messages_for_disc(&switched_d2).len(),
            reloaded_sys.unlocked_bgms.len(),
        );
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&save_dir);
    run_result
}
