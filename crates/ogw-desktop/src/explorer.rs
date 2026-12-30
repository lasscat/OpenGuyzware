use std::sync::Arc;
use std::time::Instant;

use egui::TextureId;
use ogw_gfx::{
    compose_phyre_scene_commands, BlendMode, CameraTransform, DrawCommand, MeshCommand,
    MeshTransform, PhyreAnimationSet, PhyreMesh, PhyreRenderOptions, PhyreScenePart, TextureRef,
    ViewportRect,
};
use ogw_live2d::{BlendMode as Live2dBlendMode, Live2dModelInstance};
use ogw_motionportrait::{AimScene, Fgeo2Geometry, MotionPortraitInstance};

use crate::app::{AppMode, DesktopApp};
use crate::audio_player::AudioPlayer;
use crate::explorer_ui::render_explorer_ui;
use crate::model::{
    self, auto_frame_phyre_camera, resolve_phyre_submesh_texture_key, AssetCatalog, DecodedLayer,
};
use crate::patch_ui::{render_patch_overlays, PatchModalAction};
use crate::renderer::{ActivePreview, GpuState, PHYRE_WHITE_TEXTURE_KEY};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SidebarTab {
    Seekmap,
    Live2d,
    MotionPortrait,
    Audio,
    FirstDat,
    Pmf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MpSidebarSubtab {
    Mp25d,
    Rig3d,
    Fmot,
    Aim,
    Fgeo2,
    Fmdl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MpPreviewKind {
    Mp25d {
        bundle_idx: usize,
        preset_count: usize,
    },
    Rig3d {
        char_idx: usize,
        face_idx: usize,
        face_count: usize,
        hand_idx: usize,
        hand_count: usize,
    },
    StandaloneFmdl {
        fmdl_idx: usize,
    },
}

pub(crate) struct MotionPortraitPreviewState {
    pub(crate) label: String,
    pub(crate) kind: MpPreviewKind,
    pub(crate) instance: MotionPortraitInstance,
    pub(crate) playing_fmot: Option<String>,
    pub(crate) fmot_looping: bool,
    pub(crate) active_aim: Option<(String, Arc<AimScene>)>,
    pub(crate) inspected_fgeo2: Option<(String, Arc<Fgeo2Geometry>)>,
    pub(crate) head_pitch: f32,
    pub(crate) head_yaw: f32,
    pub(crate) head_roll: f32,
    pub(crate) gaze_x: f32,
    pub(crate) gaze_y: f32,
    pub(crate) auto_blink: bool,
    pub(crate) manual_blink: bool,
    pub(crate) blink_slider: f32,
    pub(crate) mouth_slider: f32,
    pub(crate) sync_mouth_to_audio: bool,
    pub(crate) preset_id: usize,
    pub(crate) orbit_yaw: f32,
    pub(crate) orbit_pitch: f32,
    pub(crate) cam_distance: f32,
    pub(crate) zoom: f32,
    pub(crate) emotion_row: usize,
    pub(crate) last_tick: Instant,
    pub(crate) last_mesh_count: usize,
    pub(crate) last_tri_count: usize,
    pub(crate) desired_px: (u32, u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum MpTargetOwner {
    #[default]
    None,
    MotionPortrait,
    PhyreMesh,
}

#[derive(Default)]
pub(crate) struct SeekmapFilterCache {
    pub(crate) disc_id: String,
    pub(crate) query: String,
    pub(crate) gim_only: bool,
    pub(crate) groups: Vec<Vec<usize>>,
    pub(crate) initialized: bool,
}

#[derive(Default)]
pub(crate) struct AudioFilterCache {
    pub(crate) disc_id: String,
    pub(crate) bank_idx: usize,
    pub(crate) query: String,
    pub(crate) indices: Vec<usize>,
    pub(crate) initialized: bool,
}

pub(crate) struct Live2dPreviewState {
    pub(crate) model_idx: usize,
    pub(crate) model_name: String,
    pub(crate) instance: Live2dModelInstance,
    pub(crate) param_meta: Vec<(String, String, f32, f32)>,
    pub(crate) texture_keys: Vec<String>,
    pub(crate) playing_motion_name: Option<String>,
    pub(crate) motion_looping: bool,
    pub(crate) zoom: f32,
    pub(crate) mouth_slider: f32,
    pub(crate) blush: bool,
    pub(crate) param_filter: String,
    pub(crate) motion_filter: String,
    pub(crate) last_tick: Instant,
    pub(crate) last_mesh_count: usize,
    pub(crate) desired_px: (u32, u32),
}

pub(crate) struct PhyreMeshPreviewState {
    pub(crate) source_path: String,
    pub(crate) from_override: bool,
    pub(crate) mesh: Arc<PhyreMesh>,
    pub(crate) texture_keys: Vec<String>,
    pub(crate) orbit_yaw_deg: f32,
    pub(crate) orbit_pitch_deg: f32,
    pub(crate) zoom: f32,
    pub(crate) desired_px: (u32, u32),
    pub(crate) last_cmd_count: usize,
    pub(crate) last_rendered_key: Option<(u32, u32, u32, (u32, u32))>,
}

pub(crate) struct PhyreAnimPreviewState {
    pub(crate) source_path: String,
    pub(crate) from_override: bool,
    pub(crate) anim: PhyreAnimationSet,
    pub(crate) bone_ranges: Vec<String>,
    pub(crate) clip_filter: String,
}

pub(crate) struct ExplorerState {
    pub(crate) tab: SidebarTab,
    pub(crate) search_query: String,
    pub(crate) gim_only: bool,
    pub(crate) selected_bank: usize,
    pub(crate) audio_search: String,
    pub(crate) zoom_scale: f32,
    pub(crate) fit_to_window: bool,
    pub(crate) nearest_filter: bool,
    pub(crate) preview: Option<ActivePreview>,
    pub(crate) phyre_mesh_preview: Option<PhyreMeshPreviewState>,
    pub(crate) phyre_anim_preview: Option<PhyreAnimPreviewState>,
    pub(crate) live2d_preview: Option<Live2dPreviewState>,
    pub(crate) mp_preview: Option<MotionPortraitPreviewState>,
    pub(crate) mp_subtab: MpSidebarSubtab,
    pub(crate) mp_filter: String,
    pub(crate) seekmap_cache: SeekmapFilterCache,
    pub(crate) audio_cache: AudioFilterCache,
    pub(crate) mp_target_owner: MpTargetOwner,
    pub(crate) pending_free_ids: Vec<TextureId>,
}

impl ExplorerState {
    pub(crate) fn new() -> Self {
        Self {
            tab: SidebarTab::Seekmap,
            search_query: String::new(),
            gim_only: true,
            selected_bank: 0,
            audio_search: String::new(),
            zoom_scale: 2.0,
            fit_to_window: true,
            nearest_filter: false,
            preview: None,
            phyre_mesh_preview: None,
            phyre_anim_preview: None,
            live2d_preview: None,
            mp_preview: None,
            mp_subtab: MpSidebarSubtab::Mp25d,
            mp_filter: String::new(),
            seekmap_cache: SeekmapFilterCache::default(),
            audio_cache: AudioFilterCache::default(),
            mp_target_owner: MpTargetOwner::None,
            pending_free_ids: Vec::new(),
        }
    }

    pub(crate) fn drop_preview(&mut self) {
        if let Some(prev) = self.preview.take() {
            if let Some(id) = prev.texture_id {
                self.pending_free_ids.push(id);
            }
        }
    }

    pub(crate) fn drain_pending_free(&mut self) -> Vec<TextureId> {
        std::mem::take(&mut self.pending_free_ids)
    }

    pub(crate) fn clear_previews(&mut self) {
        self.drop_preview();
        self.phyre_mesh_preview = None;
        self.phyre_anim_preview = None;
        self.live2d_preview = None;
        self.mp_preview = None;
        self.mp_target_owner = MpTargetOwner::None;
        self.seekmap_cache.initialized = false;
        self.audio_cache.initialized = false;
    }

    pub(crate) fn set_preview(
        &mut self,
        gpu: Option<&mut GpuState>,
        source_path: String,
        from_override: bool,
        layers: Vec<DecodedLayer>,
    ) {
        let old_id = self.preview.as_ref().and_then(|p| p.texture_id);
        let filter = if self.nearest_filter {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        let (gpu_tex, tex_id) = if let (Some(gpu), Some(first)) = (gpu, layers.first()) {
            let (t, id) = gpu.upload_rgba_texture(
                first.image.width,
                first.image.height,
                &first.image.rgba,
                filter,
                old_id,
            );
            (Some(t), Some(id))
        } else {
            (None, None)
        };
        self.preview = Some(ActivePreview {
            source_path,
            from_override,
            layers,
            active_layer: 0,
            texture_id: tex_id,
            _gpu_texture: gpu_tex,
        });
    }

    pub(crate) fn refresh_active_layer_texture(&mut self, gpu: Option<&mut GpuState>) {
        let filter = if self.nearest_filter {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        if let (Some(gpu), Some(prev)) = (gpu, self.preview.as_mut()) {
            if let Some(layer) = prev.layers.get(prev.active_layer) {
                let (t, id) = gpu.upload_rgba_texture(
                    layer.image.width,
                    layer.image.height,
                    &layer.image.rgba,
                    filter,
                    prev.texture_id,
                );
                prev._gpu_texture = Some(t);
                prev.texture_id = Some(id);
            }
        }
    }

    fn tick_previews(
        &mut self,
        gpu: &mut GpuState,
        audio: &AudioPlayer,
    ) -> (Option<TextureId>, Option<TextureId>, Option<TextureId>) {
        let live2d_tex_id = if self.tab == SidebarTab::Live2d {
            if let Some(ref mut l2d) = self.live2d_preview {
                let now = Instant::now();
                let dt = now.duration_since(l2d.last_tick).as_secs_f32().min(0.1);
                l2d.last_tick = now;
                l2d.instance.set_mouth_open(l2d.mouth_slider);
                l2d.instance.set_blush(l2d.blush);
                l2d.instance.update(dt);
                let (rw, rh) = l2d.desired_px;
                Some(gpu.ensure_live2d_target(rw, rh))
            } else {
                None
            }
        } else {
            None
        };

        let phyre_tex_id = if self.tab == SidebarTab::Seekmap {
            if let Some(ref pmesh) = self.phyre_mesh_preview {
                let (rw, rh) = pmesh.desired_px;
                Some(gpu.ensure_mp_target(rw, rh))
            } else {
                None
            }
        } else {
            None
        };

        let audio_rms = audio.current_rms();
        let mp_tex_id = if self.tab == SidebarTab::MotionPortrait {
            if let Some(ref mut mp) = self.mp_preview {
                let now = Instant::now();
                let dt = now.duration_since(mp.last_tick).as_secs_f32().min(0.1);
                mp.last_tick = now;

                mp.instance
                    .set_head_pose(mp.head_pitch, mp.head_yaw, mp.head_roll, 0);
                mp.instance
                    .set_gaze_target(mp.gaze_x, mp.gaze_y, mp.gaze_x, mp.gaze_y, 0);
                mp.instance.auto_blink = mp.auto_blink;
                mp.instance.set_manual_blink(if mp.manual_blink {
                    Some(mp.blink_slider)
                } else {
                    None
                });
                let mouth = if mp.sync_mouth_to_audio && audio.is_playing() {
                    (audio_rms * 3.0).clamp(0.0, 1.0)
                } else {
                    mp.mouth_slider
                };
                mp.instance.set_mouth_open(mouth);
                mp.instance.set_preset(mp.preset_id);
                mp.instance.camera.orbit_yaw_deg = mp.orbit_yaw;
                mp.instance.camera.orbit_pitch_deg = mp.orbit_pitch;
                mp.instance.camera.distance = mp.cam_distance;

                let z = mp.zoom.clamp(0.4, 3.0);
                match mp.kind {
                    MpPreviewKind::Mp25d { .. } => {
                        let s = 264.0 * z;
                        mp.instance
                            .set_viewport(240.0 - s * 0.5, 136.0 - s * 0.5, s, s);
                    }
                    MpPreviewKind::Rig3d { .. } | MpPreviewKind::StandaloneFmdl { .. } => {
                        let w = 440.0 * z;
                        let h = 268.0 * z;
                        mp.instance
                            .set_viewport(240.0 - w * 0.5, 136.0 - h * 0.5, w, h);
                    }
                }
                mp.instance.update(dt);

                let (rw, rh) = mp.desired_px;
                Some(gpu.ensure_mp_target(rw, rh))
            } else {
                None
            }
        } else {
            None
        };

        (live2d_tex_id, phyre_tex_id, mp_tex_id)
    }

    fn render_offscreen_passes(&mut self, gpu: &mut GpuState, encoder: &mut wgpu::CommandEncoder) {
        // Pass 0 (when Live2D tab has an active model): render HiDPI indexed Live2D meshes into offscreen target
        if self.tab == SidebarTab::Live2d {
            if let (Some(ref mut l2d), Some(ref rt)) =
                (&mut self.live2d_preview, &gpu.live2d_target)
            {
                let cw = l2d.instance.model().canvas_width as f32;
                let ch = l2d.instance.model().canvas_height as f32;
                let vp = ViewportRect::fit_logical(rt.width, rt.height, cw, ch);
                let meshes = l2d.instance.evaluate_meshes();
                l2d.last_mesh_count = meshes.len();

                let mut cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                let z = l2d.zoom;
                let transform = MeshTransform {
                    pivot: [cw * 0.5, ch * 0.45],
                    scale: [z, z],
                    translate: [cw * 0.5, ch * 0.45],
                };
                for mesh in meshes {
                    let Some(tex_key) = l2d.texture_keys.get(mesh.texture_index as usize) else {
                        continue;
                    };
                    let blend = match mesh.blend_mode {
                        Live2dBlendMode::Alpha => BlendMode::Alpha,
                        Live2dBlendMode::Additive => BlendMode::Additive,
                        Live2dBlendMode::Multiply => BlendMode::Multiply,
                    };
                    cmds.push(DrawCommand::Mesh(MeshCommand {
                        texture: TextureRef::Cached(tex_key.clone()),
                        positions: mesh.positions,
                        depths: None,
                        uvs: mesh.uvs,
                        indices: mesh.indices,
                        color: [1.0, 1.0, 1.0, mesh.opacity],
                        blend_mode: blend,
                        transform,
                        apply_camera: false,
                        depth_test: false,
                        depth_write: false,
                        cull_backface: false,
                    }));
                }

                gpu.live2d_compositor.render_commands(
                    &gpu.device,
                    &gpu.queue,
                    encoder,
                    &rt.view,
                    vp,
                    CameraTransform::default(),
                    &cmds,
                    wgpu::Color {
                        r: 0.11,
                        g: 0.12,
                        b: 0.15,
                        a: 1.0,
                    },
                );
            }
        }

        // Pass 0b (when MotionPortrait / 3D Rig tab has an active rig): render HiDPI projected 3D/2.5D meshes
        if self.tab == SidebarTab::MotionPortrait {
            if let (Some(ref mut mp), Some(ref rt)) = (&mut self.mp_preview, &gpu.mp_target) {
                let vp = ViewportRect::fit_aspect(rt.width, rt.height);
                let mut meshes = mp.instance.evaluate_meshes();
                meshes.sort_by_key(|m| m.draw_order);
                mp.last_mesh_count = meshes.len();
                mp.last_tri_count = meshes.iter().map(|m| m.indices.len() / 3).sum();

                let mut cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                for mesh in meshes {
                    cmds.push(DrawCommand::Mesh(MeshCommand::projected_3d(
                        mesh.texture_key,
                        mesh.positions,
                        mesh.depths,
                        mesh.uvs,
                        mesh.indices,
                        [1.0, 1.0, 1.0, mesh.opacity.clamp(0.0, 1.0)],
                        mesh.depth_test,
                        mesh.depth_write,
                        mesh.cull_backface,
                        false,
                    )));
                }

                gpu.mp_compositor.render_commands(
                    &gpu.device,
                    &gpu.queue,
                    encoder,
                    &rt.view,
                    vp,
                    CameraTransform::default(),
                    &cmds,
                    wgpu::Color {
                        r: 0.10,
                        g: 0.11,
                        b: 0.15,
                        a: 1.0,
                    },
                );
                self.mp_target_owner = MpTargetOwner::MotionPortrait;
            }
        }

        // Pass 0c (when Seekmap tab previews a `.dae.phyre` 3D mesh): render via PhyreRenderOptions::character()
        if self.tab == SidebarTab::Seekmap {
            if let (Some(ref mut pmesh), Some(ref rt)) =
                (&mut self.phyre_mesh_preview, &gpu.mp_target)
            {
                let render_key = (
                    pmesh.orbit_yaw_deg.to_bits(),
                    pmesh.orbit_pitch_deg.to_bits(),
                    pmesh.zoom.to_bits(),
                    (rt.width, rt.height),
                );
                if self.mp_target_owner == MpTargetOwner::PhyreMesh
                    && pmesh.last_rendered_key == Some(render_key)
                {
                    return;
                }
                let vp = ViewportRect::fit_aspect(rt.width, rt.height);
                let cam = auto_frame_phyre_camera(
                    &pmesh.mesh,
                    pmesh.orbit_yaw_deg.to_radians(),
                    pmesh.orbit_pitch_deg.to_radians(),
                    pmesh.zoom,
                );
                let opts = PhyreRenderOptions::character();
                let mesh_ref = &*pmesh.mesh;
                let tex_keys = &pmesh.texture_keys;
                let resolve_tex = |sub: &ogw_gfx::PhyreSubmesh| {
                    let key = resolve_phyre_submesh_texture_key(sub, mesh_ref, tex_keys)
                        .unwrap_or(PHYRE_WHITE_TEXTURE_KEY);
                    Some(key.to_string())
                };
                let part = PhyreScenePart {
                    mesh: mesh_ref,
                    world_mats: None,
                    options: opts,
                    resolve_texture: &resolve_tex,
                    resolve_alpha_mode: None,
                };
                let cmds = compose_phyre_scene_commands(&[part], &cam);
                pmesh.last_cmd_count = cmds.len();
                gpu.mp_compositor.render_commands(
                    &gpu.device,
                    &gpu.queue,
                    encoder,
                    &rt.view,
                    vp,
                    CameraTransform::default(),
                    &cmds,
                    wgpu::Color {
                        r: 0.11,
                        g: 0.12,
                        b: 0.16,
                        a: 1.0,
                    },
                );
                pmesh.last_rendered_key = Some(render_key);
                self.mp_target_owner = MpTargetOwner::PhyreMesh;
            }
        }
    }

    fn apply_actions(
        &mut self,
        actions: ExplorerActions,
        catalog: &mut AssetCatalog,
        gpu: Option<&mut GpuState>,
        audio: &mut AudioPlayer,
        status_message: &mut String,
    ) {
        let mut gpu = gpu;
        if let Some(entry) = actions.pending_seekmap_gim {
            let low = entry.name.to_ascii_lowercase();
            if low.ends_with(".dae.phyre") {
                match catalog.load_phyre_mesh_with_textures(&entry) {
                    Ok(loaded) => {
                        let mesh = loaded.mesh;
                        let textures = loaded.textures;
                        let from_ov = loaded.from_override;
                        let mut texture_keys = Vec::with_capacity(textures.len());
                        if let Some(ref mut gpu) = gpu {
                            let white = [235u8, 235u8, 240u8, 255u8];
                            gpu.mp_compositor.upsert_texture(
                                &gpu.device,
                                &gpu.queue,
                                PHYRE_WHITE_TEXTURE_KEY,
                                1,
                                1,
                                &white,
                            );
                            for (key, img) in textures {
                                gpu.mp_compositor.upsert_texture(
                                    &gpu.device,
                                    &gpu.queue,
                                    &key,
                                    img.width,
                                    img.height,
                                    &img.rgba,
                                );
                                texture_keys.push(key);
                            }
                        }
                        *status_message = format!(
                            "Loaded 3D mesh {} ({} submesh(es), {} sibling tex)",
                            entry.path,
                            mesh.submeshes.len(),
                            texture_keys.len()
                        );
                        self.drop_preview();
                        self.phyre_anim_preview = None;
                        self.mp_target_owner = MpTargetOwner::None;
                        self.phyre_mesh_preview = Some(PhyreMeshPreviewState {
                            source_path: entry.path,
                            from_override: from_ov,
                            mesh: Arc::new(mesh),
                            texture_keys,
                            orbit_yaw_deg: 0.0,
                            orbit_pitch_deg: 8.0,
                            zoom: 1.0,
                            desired_px: (960, 544),
                            last_cmd_count: 0,
                            last_rendered_key: None,
                        });
                    }
                    Err(err) => *status_message = format!("Phyre mesh error: {err}"),
                }
            } else if low.ends_with(".ags.phyre") {
                match catalog.load_phyre_anim(&entry) {
                    Ok((anim, from_ov)) => {
                        *status_message = format!(
                            "Loaded animation {} ({} clip(s), {} target bone(s))",
                            entry.path,
                            anim.clips.len(),
                            anim.targets.len()
                        );
                        let bone_ranges = anim
                            .clips
                            .iter()
                            .map(|clip| {
                                let mut min_b = u32::MAX;
                                let mut max_b = 0u32;
                                for ch in &clip.channels {
                                    min_b = min_b.min(ch.target_bone_index);
                                    max_b = max_b.max(ch.target_bone_index);
                                }
                                for cc in &clip.constant_channels {
                                    min_b = min_b.min(cc.target_bone_index);
                                    max_b = max_b.max(cc.target_bone_index);
                                }
                                if min_b <= max_b {
                                    format!("{min_b}..={max_b}")
                                } else {
                                    "-".to_string()
                                }
                            })
                            .collect();
                        self.drop_preview();
                        self.phyre_mesh_preview = None;
                        self.phyre_anim_preview = Some(PhyreAnimPreviewState {
                            source_path: entry.path,
                            from_override: from_ov,
                            anim,
                            bone_ranges,
                            clip_filter: String::new(),
                        });
                    }
                    Err(err) => *status_message = format!("Phyre anim error: {err}"),
                }
            } else {
                match catalog.load_seekmap_gim(&entry) {
                    Ok((layers, from_ov)) => {
                        *status_message =
                            format!("Decoded {} ({} layer(s))", entry.path, layers.len());
                        self.phyre_mesh_preview = None;
                        self.phyre_anim_preview = None;
                        self.set_preview(gpu.as_deref_mut(), entry.path, from_ov, layers);
                    }
                    Err(err) => *status_message = format!("GIM error: {err}"),
                }
            }
        }
        if let Some(asset) = actions.pending_resident_gim {
            match catalog.load_resident_gim(&asset) {
                Ok(layers) => {
                    let path = format!("first.dat/{}/{}", asset.container, asset.name);
                    *status_message = format!("Decoded {path}");
                    self.phyre_mesh_preview = None;
                    self.phyre_anim_preview = None;
                    self.set_preview(gpu.as_deref_mut(), path, false, layers);
                }
                Err(err) => *status_message = format!("GIM error: {err}"),
            }
        }
        if let Some(asset) = actions.pending_resident_audio {
            match catalog.load_resident_audio(&asset) {
                Ok(decoded) => {
                    let label = format!("first.dat/{}/{}", asset.container, asset.name);
                    match audio.play(label.clone(), decoded) {
                        Ok(()) => *status_message = format!("Playing {label}"),
                        Err(err) => *status_message = format!("Audio error: {err}"),
                    }
                }
                Err(err) => *status_message = format!("Decode error: {err}"),
            }
        }
        if let Some((bank_idx, track_idx)) = actions.pending_bank_track {
            if let Some(bank) = catalog.audio_banks.get(bank_idx).cloned() {
                let name = bank
                    .track_names
                    .get(track_idx)
                    .cloned()
                    .unwrap_or_else(|| format!("track_{track_idx}"));
                match catalog.load_bank_track(&bank, track_idx) {
                    Ok(decoded) => {
                        let label = format!("{}/{}", bank.display_name, name);
                        match audio.play(label.clone(), decoded) {
                            Ok(()) => *status_message = format!("Playing {label}"),
                            Err(err) => *status_message = format!("Audio error: {err}"),
                        }
                    }
                    Err(err) => *status_message = format!("Audio decode error: {err}"),
                }
            }
        }
        if actions.layer_changed || actions.filter_changed {
            self.refresh_active_layer_texture(gpu.as_deref_mut());
        }
        if let Some(model_idx) = actions.pending_live2d_model {
            match catalog.load_live2d_model(model_idx) {
                Ok(loaded) => {
                    let mut tex_keys = Vec::with_capacity(loaded.textures.len());
                    if let Some(ref mut gpu) = gpu {
                        for (path, gim) in &loaded.textures {
                            gpu.live2d_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                path,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                            tex_keys.push(path.clone());
                        }
                    }
                    *status_message = format!(
                        "Loaded Live2D {} ({}x{}, {} textures)",
                        loaded.name,
                        loaded.model.canvas_width,
                        loaded.model.canvas_height,
                        loaded.textures.len()
                    );
                    let param_meta = loaded
                        .model
                        .params
                        .iter()
                        .map(|def| {
                            (
                                def.id.clone(),
                                def.id.to_ascii_lowercase(),
                                def.min,
                                def.max,
                            )
                        })
                        .collect();
                    self.live2d_preview = Some(Live2dPreviewState {
                        model_idx,
                        model_name: loaded.name,
                        instance: Live2dModelInstance::new(loaded.model),
                        param_meta,
                        texture_keys: tex_keys,
                        playing_motion_name: None,
                        motion_looping: true,
                        zoom: 1.0,
                        mouth_slider: 0.0,
                        blush: false,
                        param_filter: String::new(),
                        motion_filter: String::new(),
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        desired_px: (768, 768),
                    });
                }
                Err(err) => *status_message = format!("Live2D load error: {err}"),
            }
        }
        if let Some(motion_idx) = actions.pending_live2d_motion {
            match catalog.load_live2d_motion(motion_idx) {
                Ok((mname, clip)) => {
                    if let Some(ref mut l2d) = self.live2d_preview {
                        let looping = l2d.motion_looping;
                        l2d.instance.play_motion(clip, looping);
                        l2d.playing_motion_name = Some(mname.clone());
                        *status_message = format!("Playing Live2D motion {mname}");
                    }
                }
                Err(err) => *status_message = format!("Live2D motion error: {err}"),
            }
        }
        if let Some(bundle_idx) = actions.pending_mp_bundle {
            match catalog.load_mp_bundle(bundle_idx) {
                Ok((bundle, textures)) => {
                    if let Some(ref mut gpu) = gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    let label = bundle.bundle_name.clone();
                    let preset_count = bundle.change_list.presets.len();
                    let instance = MotionPortraitInstance::from_mp_bundle(bundle);
                    *status_message = format!(
                        "Loaded 2.5D MotionPortrait {label} ({} textures, {preset_count} presets)",
                        textures.len()
                    );
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::Mp25d {
                            bundle_idx,
                            preset_count,
                        },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: 0.0,
                        head_yaw: 0.0,
                        head_roll: 0.0,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: 0.0,
                        orbit_pitch: 0.0,
                        cam_distance: 2.0,
                        zoom: 1.0,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => *status_message = format!("MP bundle load error: {err}"),
            }
        }
        if let Some((char_idx, face_idx, hand_idx)) = actions.pending_rig_char {
            match catalog.load_3d_character_rig(char_idx, face_idx, hand_idx) {
                Ok((label, instance, textures)) => {
                    if let Some(ref mut gpu) = gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    let (face_count, hand_count) = catalog
                        .rig_characters
                        .get(char_idx)
                        .map_or((0, 0), |c| (c.face_count, c.hand_count));
                    let prev_cam = self.mp_preview.as_ref().map(|p| {
                        (
                            p.orbit_yaw,
                            p.orbit_pitch,
                            p.cam_distance,
                            p.zoom,
                            p.head_pitch,
                            p.head_yaw,
                            p.head_roll,
                        )
                    });
                    *status_message =
                        format!("Loaded 3D rig {label} ({} textures)", textures.len());
                    let (oy, op, dist, zoom, hp, hy, hr) =
                        prev_cam.unwrap_or((0.0, 2.0, 3.1, 1.0, 0.0, 0.0, 0.0));
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::Rig3d {
                            char_idx,
                            face_idx,
                            face_count,
                            hand_idx,
                            hand_count,
                        },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: hp,
                        head_yaw: hy,
                        head_roll: hr,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: oy,
                        orbit_pitch: op,
                        cam_distance: dist,
                        zoom,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => *status_message = format!("3D rig load error: {err}"),
            }
        }
        if let Some(fmdl_idx) = actions.pending_standalone_fmdl {
            match catalog.load_standalone_fmdl(fmdl_idx) {
                Ok((label, instance, textures)) => {
                    if let Some(ref mut gpu) = gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    *status_message = format!(
                        "Loaded standalone .fmdl {label} ({} textures)",
                        textures.len()
                    );
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::StandaloneFmdl { fmdl_idx },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: 0.0,
                        head_yaw: 0.0,
                        head_roll: 0.0,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: 0.0,
                        orbit_pitch: 2.0,
                        cam_distance: 2.8,
                        zoom: 1.0,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => *status_message = format!(".fmdl load error: {err}"),
            }
        }
        if let Some(fmot_idx) = actions.pending_fmot {
            match catalog.load_fmot(fmot_idx) {
                Ok((mname, clip)) => {
                    if let Some(ref mut mp) = self.mp_preview {
                        let looping = mp.fmot_looping;
                        mp.instance.play_fmot(clip, looping);
                        mp.playing_fmot = Some(mname.clone());
                        *status_message = format!("Playing .fmot motion {mname}");
                    } else {
                        *status_message = format!("Parsed {mname} — select a 3D rig first to play");
                    }
                }
                Err(err) => *status_message = format!(".fmot load error: {err}"),
            }
        }
        if let Some(aim_idx) = actions.pending_aim {
            match catalog.load_aim(aim_idx) {
                Ok((aname, scene)) => {
                    if let Some(ref mut mp) = self.mp_preview {
                        mp.instance.apply_aim_scene(Arc::clone(&scene));
                        mp.orbit_pitch = mp.instance.camera.orbit_pitch_deg;
                        mp.cam_distance = mp.instance.camera.distance;
                        mp.active_aim = Some((aname.clone(), scene));
                        *status_message = format!("Applied .aim scene {aname}");
                    } else {
                        *status_message = format!(
                            "Parsed .aim {aname} ({} nodes, {} links)",
                            scene.nodes.len(),
                            scene.links.len()
                        );
                    }
                }
                Err(err) => *status_message = format!(".aim load error: {err}"),
            }
        }
        if let Some(fgeo2_idx) = actions.pending_fgeo2 {
            match catalog.load_fgeo2(fgeo2_idx) {
                Ok((gname, geo)) => {
                    let segs = geo.segments.len();
                    if let Some(ref mut mp) = self.mp_preview {
                        mp.inspected_fgeo2 = Some((gname.clone(), geo));
                    }
                    *status_message = format!("Parsed .fgeo2 {gname} ({segs} segments)");
                }
                Err(err) => *status_message = format!(".fgeo2 load error: {err}"),
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct ExplorerActions {
    pub(crate) switch_to_library: bool,
    pub(crate) switch_to_playable: bool,
    pub(crate) pending_seekmap_gim: Option<ogw_vfs::SeekmapEntry>,
    pub(crate) pending_resident_gim: Option<model::ResidentAsset>,
    pub(crate) pending_resident_audio: Option<model::ResidentAsset>,
    pub(crate) pending_bank_track: Option<(usize, usize)>,
    pub(crate) pending_live2d_model: Option<usize>,
    pub(crate) pending_live2d_motion: Option<usize>,
    pub(crate) pending_mp_bundle: Option<usize>,
    pub(crate) pending_rig_char: Option<(usize, usize, usize)>,
    pub(crate) pending_standalone_fmdl: Option<usize>,
    pub(crate) pending_fmot: Option<usize>,
    pub(crate) pending_aim: Option<usize>,
    pub(crate) pending_fgeo2: Option<usize>,
    pub(crate) layer_changed: bool,
    pub(crate) filter_changed: bool,
}

impl ExplorerActions {
    pub(crate) fn has_any(&self) -> bool {
        self.switch_to_library
            || self.switch_to_playable
            || self.pending_seekmap_gim.is_some()
            || self.pending_resident_gim.is_some()
            || self.pending_resident_audio.is_some()
            || self.pending_bank_track.is_some()
            || self.pending_live2d_model.is_some()
            || self.pending_live2d_motion.is_some()
            || self.pending_mp_bundle.is_some()
            || self.pending_rig_char.is_some()
            || self.pending_standalone_fmdl.is_some()
            || self.pending_fmot.is_some()
            || self.pending_aim.is_some()
            || self.pending_fgeo2.is_some()
            || self.layer_changed
            || self.filter_changed
    }
}

impl DesktopApp {
    pub(crate) fn render_explorer_frame(&mut self) -> std::time::Duration {
        if !self.ensure_catalog() {
            self.mode = AppMode::Library;
            self.update_window_title();
            return std::time::Duration::ZERO;
        }
        let Some(mut catalog) = self.catalog.take() else {
            return std::time::Duration::MAX;
        };
        let Some(gpu) = self.gpu.as_mut() else {
            self.catalog = Some(catalog);
            return std::time::Duration::MAX;
        };
        gpu.free_textures(self.explorer.drain_pending_free());

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let ppp = gpu.window.scale_factor() as f32;

        // Tick active Live2D / MotionPortrait previewers and prepare offscreen HiDPI texture IDs before egui layout.
        let (live2d_tex_id, phyre_tex_id, mp_tex_id) =
            self.explorer.tick_previews(gpu, &self.audio);

        let mut actions = ExplorerActions::default();
        let mut patch_modal_action: Option<PatchModalAction> = None;
        let full_output = ctx.run(raw_input, |ctx| {
            actions = render_explorer_ui(
                ctx,
                &mut self.explorer,
                &mut catalog,
                &mut self.audio,
                &self.status_message,
                ppp,
                live2d_tex_id,
                phyre_tex_id,
                mp_tex_id,
            );
            patch_modal_action = render_patch_overlays(ctx, &mut self.patch_ui, &self.library);
        });

        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);
        let tris = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        for (id, delta) in &full_output.textures_delta.set {
            gpu.egui_renderer
                .update_texture(&gpu.device, &gpu.queue, *id, delta);
        }

        let egui_repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(std::time::Duration::MAX);

        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width, gpu.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let output_frame = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                self.catalog = Some(catalog);
                return std::time::Duration::from_millis(16);
            }
            Err(_) => {
                self.catalog = Some(catalog);
                return std::time::Duration::from_millis(16);
            }
        };

        let view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-desktop-encoder"),
            });

        self.explorer.render_offscreen_passes(gpu, &mut encoder);

        gpu.egui_renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &tris,
            &screen_desc,
        );

        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-desktop-render-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.09,
                            b: 0.11,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            let mut rpass = rpass.forget_lifetime();
            gpu.egui_renderer.render(&mut rpass, &tris, &screen_desc);
        }

        gpu.queue.submit(Some(encoder.finish()));
        output_frame.present();

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        if actions.switch_to_library {
            self.catalog = Some(catalog);
            self.switch_mode(AppMode::Library);
            return std::time::Duration::ZERO;
        }
        if actions.switch_to_playable {
            self.catalog = Some(catalog);
            self.switch_mode(AppMode::Playable);
            return std::time::Duration::ZERO;
        }

        let had_action = actions.has_any() || patch_modal_action.is_some();
        self.explorer.apply_actions(
            actions,
            &mut catalog,
            self.gpu.as_mut(),
            &mut self.audio,
            &mut self.status_message,
        );
        self.catalog = Some(catalog);
        if let Some(pact) = patch_modal_action {
            self.handle_patch_modal_action(pact);
        }
        if had_action {
            std::time::Duration::ZERO
        } else {
            egui_repaint_delay
        }
    }
}
