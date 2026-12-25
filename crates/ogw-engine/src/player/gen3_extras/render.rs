use std::sync::Arc;

use ogw_gfx::{
    compose_phyre_scene_commands, mat4_from_offset_yaw_scale, mat4_mul,
    push_gallery_header_overlay_ui_styled, push_gen3_free_photo_ui_styled,
    push_gen3_sns_browser_ui_styled, DrawCommand, Gen3FreePhotoHudView, Gen3SnsBrowserView,
    Gen3SnsPostCardView, Gen3SnsRouteTabView, PhyreRenderOptions, PhyreScenePart, PhyreSubmesh,
    QuadCommand, SceneCompositor, UiHitRect, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_script::SnsPostEntry;

use super::free_photo::allowed_stage_indices_for_costume;
use super::sns::{
    crop_tweeticon_cell, filtered_sns_posts, match_sns_avatar_name, sns_filter_counts,
    sns_kind_badge, sns_route_display_label, sns_speaker_style,
};
use super::FREE_PHOTO_EXPRESSIONS;
use crate::assets::{Gen3PhyrePartRole, ResolvedGimAsset};
use crate::gen3_catalog::decode_gen3_sns_avatar_gim;
use crate::player::{ui_render_style_for, VnPlayerCore};

impl VnPlayerCore {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::player) fn render_gen3_free_photo_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        tab_defs: &[(&str, bool)],
        status_right: &str,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        self.ensure_gen3_free_photo_loaded();

        // 1. Studio backdrop / stage `bg_texture` behind the 3D scene
        let stage_bg_name = self
            .gen3_free_photo_catalog
            .as_ref()
            .and_then(|c| c.stages.get(self.gallery_ui.free_photo.stage_index))
            .and_then(|s| s.bg_texture.clone());
        let mut drew_bg = false;
        if let Some(ref bg_name) = stage_bg_name {
            if let Some(Some(asset)) = self.gallery_ui.free_photo.stage_bg_cache.get(bg_name) {
                if let Some(img) = asset.layers.first() {
                    let key = format!("fp_bg#{}", asset.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                        key,
                        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                        [1.0, 1.0, 1.0, 1.0],
                    )));
                    drew_bg = true;
                }
            }
        }
        if !drew_bg {
            commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [0.07, 0.09, 0.16, 1.0],
            )));
        }

        // 2. Live animated Gen 3.0 3D stage + heroine via `compose_phyre_scene_commands`
        let (has_stage_3d, has_actor_3d) = {
            let fp = &self.gallery_ui.free_photo;
            type SegTexResolver<'a> = Box<dyn Fn(&PhyreSubmesh) -> Option<String> + 'a>;
            let mut resolver_fns: Vec<SegTexResolver<'_>> = Vec::new();
            let mut part_specs: Vec<(
                &ogw_gfx::PhyreMesh,
                Option<Vec<ogw_gfx::Mat4>>,
                PhyreRenderOptions,
                usize,
            )> = Vec::new();

            if let Some(ref stage_bundle) = fp.stage_bundle {
                for (key, img) in &stage_bundle.textures {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                }
                for part in &stage_bundle.parts {
                    let mesh_ptr = &*part.mesh;
                    let seg_textures = part.segment_textures.clone();
                    let default_tex = part.default_texture_key.clone();
                    let r_idx = resolver_fns.len();
                    resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                        mesh_ptr
                            .submeshes
                            .iter()
                            .position(|s| std::ptr::eq(s, sub))
                            .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                            .or_else(|| default_tex.clone())
                    }));
                    part_specs.push((
                        &*part.mesh,
                        None,
                        PhyreRenderOptions::stage_opaque().with_lighting_preset(fp.lighting_preset),
                        r_idx,
                    ));
                }
            }

            let mut actor_3d = false;
            if let Some(ref actor) = fp.actor {
                if let Some(ref bundle) = actor.bundle {
                    if !bundle.parts.is_empty() {
                        actor_3d = true;
                        for (key, img) in &bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        let eval_rig = actor.evaluate_rig_poses(0.0);
                        let actor_world = mat4_from_offset_yaw_scale(
                            [actor.x_offset, 0.0, 0.0],
                            actor.yaw_rad,
                            actor.scale,
                        );
                        let mut char_opts = PhyreRenderOptions::character()
                            .with_lighting_preset(fp.lighting_preset);
                        char_opts.model_matrix = actor_world;
                        for part in &bundle.parts {
                            let world_mats = match part.role {
                                Gen3PhyrePartRole::Body => eval_rig.body_world.clone(),
                                Gen3PhyrePartRole::Hair => eval_rig.hair_world.clone(),
                                Gen3PhyrePartRole::Face => eval_rig.face_world.clone(),
                                _ => None,
                            };
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let r_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            part_specs.push((&*part.mesh, world_mats, char_opts, r_idx));
                        }

                        for (acc_idx, acc) in actor.accessories.iter().enumerate() {
                            for (key, img) in &acc.textures {
                                compositor.ensure_texture(
                                    device, queue, key, img.width, img.height, &img.rgba,
                                );
                            }
                            let acc_root = eval_rig
                                .accessory_roots
                                .get(acc_idx)
                                .copied()
                                .unwrap_or_else(ogw_gfx::mat4_identity);
                            let mut acc_opts = PhyreRenderOptions::character()
                                .with_lighting_preset(fp.lighting_preset);
                            acc_opts.model_matrix = mat4_mul(&acc_root, &actor_world);
                            for part in &acc.parts {
                                let mesh_ptr = &*part.mesh;
                                let seg_textures = part.segment_textures.clone();
                                let default_tex = part.default_texture_key.clone();
                                let r_idx = resolver_fns.len();
                                resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                    mesh_ptr
                                        .submeshes
                                        .iter()
                                        .position(|s| std::ptr::eq(s, sub))
                                        .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                        .or_else(|| default_tex.clone())
                                }));
                                part_specs.push((&*part.mesh, None, acc_opts, r_idx));
                            }
                        }
                    }
                }
            }

            if !part_specs.is_empty() {
                let scene_parts: Vec<PhyreScenePart<'_>> = part_specs
                    .iter()
                    .map(|(mesh, wm, opts, r_idx)| PhyreScenePart {
                        mesh,
                        world_mats: wm.as_deref(),
                        options: *opts,
                        resolve_texture: resolver_fns[*r_idx].as_ref(),
                    })
                    .collect();
                let cam = fp.effective_camera();
                commands.extend(compose_phyre_scene_commands(&scene_parts, &cam));
            }
            (fp.stage_bundle.is_some(), actor_3d)
        };

        // 3. Emit transparent header (unless in Hide HUD or snap capture mode) + Studio HUD
        if self.free_photo_snap_requested {
            self.choice_hit_rects = Vec::new();
            return;
        }
        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        let mut hits: Vec<UiHitRect> = if self.gallery_ui.free_photo.hud_hidden {
            Vec::new()
        } else {
            push_gallery_header_overlay_ui_styled(
                ui_quads,
                &mut self.glyph_atlas,
                tab_defs,
                status_right,
                vp_scale,
                &ui_style,
            )
        };

        let fp = &self.gallery_ui.free_photo;
        let (costume_label, heroine_label, costume_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let entry = c.costumes.get(fp.costume_index);
                let cl = entry
                    .map(|e| {
                        if !e.costume_name.is_empty() {
                            e.costume_name.clone()
                        } else {
                            e.call_name.clone()
                        }
                    })
                    .unwrap_or_else(|| "(No costumes)".to_string());
                let hl = entry.map(|e| e.heroine_name.clone()).unwrap_or_default();
                (cl, hl, c.costumes.len())
            })
            .unwrap_or_else(|| ("(No catalog)".to_string(), String::new(), 0));

        let (stage_label, stage_pos, stage_allowed_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let allowed = allowed_stage_indices_for_costume(c, fp.costume_index);
                let pos = allowed
                    .iter()
                    .position(|&s| s == fp.stage_index)
                    .unwrap_or(0);
                let lbl = c
                    .stages
                    .get(fp.stage_index)
                    .map(|s| {
                        if !s.display_name.is_empty() {
                            s.display_name.clone()
                        } else {
                            s.call_name.clone()
                        }
                    })
                    .unwrap_or_else(|| "(No stages)".to_string());
                (lbl, pos, allowed.len())
            })
            .unwrap_or_else(|| ("(No catalog)".to_string(), 0, 0));

        let motion_label = fp
            .active_motions
            .get(fp.motion_index)
            .map(|m| m.motion_name.as_str())
            .unwrap_or("Bind Pose");
        let (expr_label, _) =
            FREE_PHOTO_EXPRESSIONS[fp.expression_index % FREE_PHOTO_EXPRESSIONS.len()];
        let (accessory_label, accessory_count) = self
            .gen3_free_photo_catalog
            .as_ref()
            .map(|c| {
                let total = c.accessories.len() + 1;
                let lbl = if fp.accessory_index == 0 {
                    "None".to_string()
                } else {
                    c.accessories
                        .get(fp.accessory_index - 1)
                        .map(|a| a.label.clone())
                        .unwrap_or_else(|| "None".to_string())
                };
                (lbl, total)
            })
            .unwrap_or_else(|| ("None".to_string(), 1));

        push_gen3_free_photo_ui_styled(
            ui_quads,
            &mut self.glyph_atlas,
            &Gen3FreePhotoHudView {
                costume_label: &costume_label,
                heroine_label: &heroine_label,
                costume_index: fp.costume_index,
                costume_count,
                stage_label: &stage_label,
                stage_index: stage_pos,
                stage_count: stage_allowed_count,
                motion_label,
                motion_index: fp.motion_index,
                motion_count: fp.active_motions.len(),
                expression_label: expr_label,
                expression_index: fp.expression_index,
                expression_count: FREE_PHOTO_EXPRESSIONS.len(),
                accessory_label: &accessory_label,
                accessory_index: fp.accessory_index.min(accessory_count.saturating_sub(1)),
                accessory_count,
                yaw_deg: fp.yaw_deg,
                pitch_deg: fp.pitch_deg,
                zoom_distance: fp.zoom_distance,
                auto_turntable: fp.auto_turntable,
                hud_hidden: fp.hud_hidden,
                focused_row: fp.focused_row,
                has_stage_3d,
                has_actor_3d,
            },
            vp_scale,
            &mut hits,
            &ui_style,
        );
        self.choice_hit_rects = hits;
    }

    pub(in crate::player) fn render_gen3_sns_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
        hits: &mut Vec<UiHitRect>,
    ) {
        let route_snapshot = self.gen3_sns_catalog.as_ref().map(|cat| {
            let route_tabs: Vec<(usize, String, usize, bool)> = cat
                .routes
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    (
                        i,
                        sns_route_display_label(&r.route_name),
                        r.posts.len(),
                        i == self.gallery_ui.sns.route_index,
                    )
                })
                .collect();
            let active_route = cat.routes.get(self.gallery_ui.sns.route_index).cloned();
            (route_tabs, active_route, cat.avatar_names.clone())
        });

        let Some((route_tabs_raw, active_route_opt, avatar_names)) = route_snapshot else {
            let view = Gen3SnsBrowserView {
                routes: &[],
                posts: &[],
                scroll_index: 0,
                total_posts_in_route: 0,
                filter_index: self.gallery_ui.sns.filter.index(),
                filter_counts: [0; 4],
                schedule_summary: "No SNS catalog loaded",
                event_badges: &[],
            };
            let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
            push_gen3_sns_browser_ui_styled(
                ui_quads,
                &mut self.glyph_atlas,
                &view,
                vp_scale,
                hits,
                &ui_style,
            );
            return;
        };

        let route_tabs: Vec<Gen3SnsRouteTabView<'_>> = route_tabs_raw
            .iter()
            .map(|(i, lbl, cnt, sel)| Gen3SnsRouteTabView {
                index: *i,
                label: lbl.as_str(),
                post_count: *cnt,
                selected: *sel,
            })
            .collect();

        let active_filter = self.gallery_ui.sns.filter;
        let (schedule_summary, event_badges, filter_counts, posts_raw) = match active_route_opt {
            Some(ref route) => {
                let sum = format!(
                    "Sch:{}  B:{}  SA:{}",
                    route.schedule.len(),
                    route.b_event_triggers.len(),
                    route.sa_event_triggers.len()
                );
                let mut badges = Vec::new();
                for ev in route.b_event_triggers.iter().take(2) {
                    badges.push(format!(
                        "B {}/{}-{}/{}",
                        ev.start_month, ev.start_day, ev.end_month, ev.end_day
                    ));
                }
                for ev in route.sa_event_triggers.iter().take(2) {
                    badges.push(format!(
                        "SA {}/{}-{}/{}",
                        ev.start_month, ev.start_day, ev.end_month, ev.end_day
                    ));
                }
                let counts = sns_filter_counts(route);
                let filtered: Vec<SnsPostEntry> = filtered_sns_posts(route, active_filter)
                    .into_iter()
                    .cloned()
                    .collect();
                (sum, badges, counts, filtered)
            }
            None => (
                "No route data".to_string(),
                Vec::new(),
                [0usize; 4],
                Vec::new(),
            ),
        };
        let total_posts = posts_raw.len();

        // Clamp scroll index to filtered post list
        let scroll_idx = if total_posts == 0 {
            0
        } else {
            self.gallery_ui.sns.scroll_index.min(total_posts - 1)
        };
        self.gallery_ui.sns.scroll_index = scroll_idx;

        // Lazily resolve & upload avatars only for the small visible slice starting at `scroll_idx`
        struct PreparedPost {
            index: usize,
            kind_badge: &'static str,
            speaker_name: String,
            speaker_monogram: &'static str,
            accent_rgb: [f32; 3],
            avatar_tex_key: Option<String>,
            body_text: String,
            thread_id: String,
            meta_tags: Vec<String>,
        }

        let visible_end = (scroll_idx + 10).min(posts_raw.len());
        let mut prepared: Vec<PreparedPost> = Vec::with_capacity(posts_raw.len());
        for (idx, post) in posts_raw.iter().enumerate() {
            let (speaker_name, speaker_monogram, accent_rgb) =
                sns_speaker_style(&post.speaker_code);
            let avatar_tex_key = if (scroll_idx..visible_end).contains(&idx) {
                if let Some(av_name) =
                    match_sns_avatar_name(&avatar_names, &post.speaker_code, post.icon_expr_id)
                {
                    if !self.gallery_ui.sns.avatar_cache.contains_key(&av_name) {
                        let asset = self
                            .runtime
                            .host_mut()
                            .decode_seekmap_gim_asset(&av_name)
                            .or_else(|| {
                                decode_gen3_sns_avatar_gim(
                                    self.runtime.host_mut().vfs_mut(),
                                    &av_name,
                                )
                                .map(|(path, gim)| {
                                    ResolvedGimAsset {
                                        path,
                                        layers: Arc::new(vec![gim]),
                                    }
                                })
                            });
                        self.gallery_ui
                            .sns
                            .avatar_cache
                            .insert(av_name.clone(), asset);
                    }
                    self.gallery_ui
                        .sns
                        .avatar_cache
                        .get(&av_name)
                        .and_then(|o| o.as_ref())
                        .and_then(|asset| {
                            asset.layers.first().map(|img| {
                                if img.width >= 560 && img.height >= 224 {
                                    let cell_req = post.icon_expr_id.saturating_sub(1) as usize;
                                    let cache_key = (asset.path.clone(), cell_req);
                                    if let Some(cached_cell) =
                                        self.gallery_ui.sns.avatar_cell_cache.get(&cache_key)
                                    {
                                        let key = format!("sns_av#{}#{}", asset.path, cell_req);
                                        compositor.ensure_texture(
                                            device,
                                            queue,
                                            &key,
                                            cached_cell.width,
                                            cached_cell.height,
                                            &cached_cell.rgba,
                                        );
                                        key
                                    } else if let Some((_, cell)) =
                                        crop_tweeticon_cell(img, post.icon_expr_id)
                                    {
                                        let key = format!("sns_av#{}#{}", asset.path, cell_req);
                                        compositor.ensure_texture(
                                            device,
                                            queue,
                                            &key,
                                            cell.width,
                                            cell.height,
                                            &cell.rgba,
                                        );
                                        self.gallery_ui
                                            .sns
                                            .avatar_cell_cache
                                            .insert(cache_key, cell);
                                        key
                                    } else {
                                        let key = format!("sns_av#{}", asset.path);
                                        compositor.ensure_texture(
                                            device, queue, &key, img.width, img.height, &img.rgba,
                                        );
                                        key
                                    }
                                } else {
                                    let key = format!("sns_av#{}", asset.path);
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    key
                                }
                            })
                        })
                } else {
                    None
                }
            } else {
                None
            };

            let mut meta_tags: Vec<String> = post
                .extra_tags
                .iter()
                .filter(|t| !t.trim().is_empty())
                .cloned()
                .collect();
            if let Some(ref route) = active_route_opt {
                if !post.thread_id.is_empty() {
                    if let Some(sched) = route
                        .schedule
                        .iter()
                        .find(|s| s.thread_id.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!("M{}", sched.month));
                    }
                    if let Some(ev) = route
                        .b_event_triggers
                        .iter()
                        .find(|e| e.event_script_stem.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!(
                            "B {}/{}-{}/{}",
                            ev.start_month, ev.start_day, ev.end_month, ev.end_day
                        ));
                    }
                    if let Some(ev) = route
                        .sa_event_triggers
                        .iter()
                        .find(|e| e.event_script_stem.eq_ignore_ascii_case(&post.thread_id))
                    {
                        meta_tags.push(format!(
                            "SA {}/{}-{}/{}",
                            ev.start_month, ev.start_day, ev.end_month, ev.end_day
                        ));
                    }
                }
            }

            prepared.push(PreparedPost {
                index: idx,
                kind_badge: sns_kind_badge(post.kind),
                speaker_name,
                speaker_monogram,
                accent_rgb,
                avatar_tex_key,
                body_text: post.body_text.clone(),
                thread_id: post.thread_id.clone(),
                meta_tags,
            });
        }

        let card_views: Vec<Gen3SnsPostCardView<'_>> = prepared
            .iter()
            .map(|p| Gen3SnsPostCardView {
                index: p.index,
                kind_badge: p.kind_badge,
                speaker_name: &p.speaker_name,
                speaker_monogram: p.speaker_monogram,
                accent_rgb: p.accent_rgb,
                avatar_tex_key: p.avatar_tex_key.as_deref(),
                body_text: &p.body_text,
                thread_id: &p.thread_id,
                meta_tags: &p.meta_tags,
            })
            .collect();

        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        push_gen3_sns_browser_ui_styled(
            ui_quads,
            &mut self.glyph_atlas,
            &Gen3SnsBrowserView {
                routes: &route_tabs,
                posts: &card_views,
                scroll_index: scroll_idx,
                total_posts_in_route: total_posts,
                filter_index: active_filter.index(),
                filter_counts,
                schedule_summary: &schedule_summary,
                event_badges: &event_badges,
            },
            vp_scale,
            hits,
            &ui_style,
        );
    }
}
