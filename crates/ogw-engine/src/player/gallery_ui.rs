use ogw_gfx::{
    push_cg_fullscreen_ui_styled, push_cg_gallery_grid_ui_styled, push_gallery_header_ui_styled,
    push_movie_theater_ui_styled, push_music_gallery_ui_styled, push_toradora_clock_hud_ui_styled,
    push_toradora_extras_list_ui_styled, CgCardView, CgFullscreenView, DrawCommand,
    GalleryListItemView, MeshCommand, MusicDeckView, QuadCommand, SceneCompositor, TextureRef,
    ToradoraClockView, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E,
    HIT_ACTION_F, HIT_BACK, HIT_SUBTAB_BASE, HIT_TAB_BASE, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};

use super::render::current_wall_clock_strings;
use super::{
    ui_render_style_for, AudioOutputBackend, GalleryTab, PlayerAction, PlayerOverlayMode,
    ToradoraExtraTab, VnPlayerCore,
};
use crate::assets::UiSfxKind;
use crate::portrait::MotionPortraitActor;

impl VnPlayerCore {
    pub(super) fn handle_gallery_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        self.ensure_gallery_loaded();
        // Fullscreen CG viewer takes priority
        if let Some((group_idx, var_idx)) = self.gallery_ui.cg_fullscreen {
            let group_opt = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.cg_groups.get(group_idx))
                .cloned();
            match action {
                PlayerAction::NavigateLeft => {
                    if let Some(g) = group_opt {
                        let n = g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1);
                        let next = (var_idx + n - 1) % n;
                        self.open_cg_fullscreen(group_idx, next);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                }
                PlayerAction::NavigateRight => {
                    if let Some(g) = group_opt {
                        let n = g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1);
                        let next = (var_idx + 1) % n;
                        self.open_cg_fullscreen(group_idx, next);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                }
                PlayerAction::Advance => {
                    if let Some(g) = group_opt {
                        self.play_cg_linked_audio(&g, audio);
                    }
                }
                PlayerAction::CancelOrHideUi => {
                    self.gallery_ui.cg_fullscreen = None;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
                _ => {}
            }
            return;
        }

        // Toradora live MotionPortrait Clock mode controls
        if self.gallery_ui.tab == GalleryTab::ToradoraExtras
            && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
        {
            match action {
                PlayerAction::NavigateLeft => {
                    self.cycle_toradora_clock_character(-1);
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                PlayerAction::NavigateRight => {
                    self.cycle_toradora_clock_character(1);
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                PlayerAction::Advance => {
                    self.play_toradora_clock_voice(audio);
                }
                PlayerAction::CancelOrHideUi => {
                    audio.stop_voice();
                    self.gallery_ui.toradora_tab = ToradoraExtraTab::CardAlbum;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
                _ => {}
            }
            return;
        }

        // Gen 3.0 interactive Free Photo 3D Studio & SNS Timeline controls
        if self.gallery_ui.tab == GalleryTab::FreePhoto {
            self.handle_gen3_free_photo_action(action, audio);
            return;
        }
        if self.gallery_ui.tab == GalleryTab::Sns {
            self.handle_gen3_sns_action(action, audio);
            return;
        }

        match action {
            PlayerAction::CancelOrHideUi => {
                self.exit_gallery(audio);
            }
            PlayerAction::NavigateUp => {
                let step = if self.gallery_ui.tab == GalleryTab::Cg {
                    -3
                } else {
                    -1
                };
                self.step_gallery_selection(step);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                let step = if self.gallery_ui.tab == GalleryTab::Cg {
                    3
                } else {
                    1
                };
                self.step_gallery_selection(step);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                if self.gallery_ui.tab == GalleryTab::Cg {
                    self.step_gallery_selection(-1);
                } else if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some()
                {
                    self.gallery_ui.card_auto_spin = false;
                    self.gallery_ui.card_yaw_deg =
                        (self.gallery_ui.card_yaw_deg - 18.0).rem_euclid(360.0);
                } else {
                    self.cycle_gallery_tab(-1);
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                if self.gallery_ui.tab == GalleryTab::Cg {
                    self.step_gallery_selection(1);
                } else if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some()
                {
                    self.gallery_ui.card_auto_spin = false;
                    self.gallery_ui.card_yaw_deg =
                        (self.gallery_ui.card_yaw_deg + 18.0).rem_euclid(360.0);
                } else {
                    self.cycle_gallery_tab(1);
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_gallery_selection(audio);
            }
            _ => {}
        }
    }

    pub(super) fn available_gallery_tabs(&self) -> Vec<GalleryTab> {
        let mut tabs = vec![GalleryTab::Cg, GalleryTab::Music, GalleryTab::Movies];
        if self
            .gallery_catalog
            .as_ref()
            .is_some_and(|c| c.toradora.has_any())
        {
            tabs.push(GalleryTab::ToradoraExtras);
        }
        if self.has_gen3_free_photo_tab() {
            tabs.push(GalleryTab::FreePhoto);
        }
        if self.has_gen3_sns_tab() {
            tabs.push(GalleryTab::Sns);
        }
        tabs
    }

    fn cycle_gallery_tab(&mut self, delta: isize) {
        let tabs = self.available_gallery_tabs();
        let cur = tabs
            .iter()
            .position(|&t| t == self.gallery_ui.tab)
            .unwrap_or(0);
        let next = (cur as isize + delta).rem_euclid(tabs.len() as isize) as usize;
        self.gallery_ui.tab = tabs[next];
    }

    pub(super) fn step_gallery_selection(&mut self, delta: isize) {
        let Some(ref cat) = self.gallery_catalog else {
            return;
        };
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let len = cat.cg_groups.len();
                if len > 0 {
                    self.gallery_ui.cg_selected = (self.gallery_ui.cg_selected as isize + delta)
                        .rem_euclid(len as isize)
                        as usize;
                }
            }
            GalleryTab::Music => {
                let len = if self.gallery_ui.music_commentary_mode {
                    cat.commentary_tracks.len()
                } else {
                    cat.bgm_tracks.len()
                };
                if len > 0 {
                    self.gallery_ui.music_selected =
                        (self.gallery_ui.music_selected as isize + delta).rem_euclid(len as isize)
                            as usize;
                }
            }
            GalleryTab::Movies => {
                let len = cat.movies.len();
                if len > 0 {
                    self.gallery_ui.movie_selected =
                        (self.gallery_ui.movie_selected as isize + delta).rem_euclid(len as isize)
                            as usize;
                }
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    let len = cat.toradora.card_characters.len() + cat.toradora.card_textures.len();
                    if len > 0 {
                        self.gallery_ui.card_selected =
                            (self.gallery_ui.card_selected as isize + delta)
                                .rem_euclid(len as isize) as usize;
                        self.load_selected_toradora_card();
                    }
                }
                ToradoraExtraTab::VoiceGallery => {
                    let len = cat.toradora.album_voices.len();
                    if len > 0 {
                        self.gallery_ui.voice_selected =
                            (self.gallery_ui.voice_selected as isize + delta)
                                .rem_euclid(len as isize) as usize;
                    }
                }
                ToradoraExtraTab::MpClock => {}
            },
            GalleryTab::FreePhoto => {
                self.step_gen3_free_photo_costume(delta);
            }
            GalleryTab::Sns => {
                self.step_gen3_sns_scroll(delta);
            }
        }
    }

    fn activate_gallery_selection(&mut self, audio: &mut impl AudioOutputBackend) {
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let idx = self.gallery_ui.cg_selected;
                let unlocked = self.gallery_catalog.as_ref().is_some_and(|c| {
                    c.cg_groups.get(idx).is_some_and(|g| {
                        c.is_cg_unlocked(
                            g,
                            &self.current_unlocked_cgs(),
                            self.settings.unlock_all_gallery,
                        )
                    })
                });
                if unlocked {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.open_cg_fullscreen(idx, 0);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("CG locked — view in story or enable Unlock All in Settings");
                }
            }
            GalleryTab::Music => {
                self.play_selected_gallery_music(audio);
            }
            GalleryTab::Movies => {
                let movie_opt = self
                    .gallery_catalog
                    .as_ref()
                    .and_then(|c| c.movies.get(self.gallery_ui.movie_selected))
                    .cloned();
                if let Some(movie) = movie_opt {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    audio.stop_vn_all();
                    self.gallery_bgm_override_active = true;
                    self.gallery_ui.return_to_movie_theater = true;
                    self.runtime.launch_standalone_movie(movie.filename);
                    self.overlay_mode = PlayerOverlayMode::InGame;
                }
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.load_selected_toradora_card();
                }
                ToradoraExtraTab::VoiceGallery => {
                    let voice_opt = self
                        .gallery_catalog
                        .as_ref()
                        .and_then(|c| c.toradora.album_voices.get(self.gallery_ui.voice_selected))
                        .cloned();
                    if let Some(v) = voice_opt {
                        if let Some(dec) = self
                            .runtime
                            .host_mut()
                            .decode_seekmap_audio_asset(&v.seekmap_path)
                        {
                            let _ = audio.play_voice(dec);
                            self.gallery_ui.voice_playing_idx = Some(v.index);
                            self.notify(format!("Playing {}", v.name));
                        }
                    }
                }
                ToradoraExtraTab::MpClock => {
                    self.play_toradora_clock_voice(audio);
                }
            },
            GalleryTab::FreePhoto => {
                self.step_gen3_free_photo_motion(1);
            }
            GalleryTab::Sns => {}
        }
    }

    fn open_cg_fullscreen(&mut self, group_idx: usize, var_idx: usize) {
        let Some(group) = self
            .gallery_catalog
            .as_ref()
            .and_then(|c| c.cg_groups.get(group_idx))
            .cloned()
        else {
            return;
        };
        if let Some(loose_path) = group.loose_gim_paths.get(var_idx) {
            if let Some(asset) = self.runtime.host_mut().resolve_loose_gim_asset(loose_path) {
                self.gallery_ui.cg_loaded_full = Some((group_idx, var_idx, asset));
                self.gallery_ui.cg_fullscreen = Some((group_idx, var_idx));
            } else {
                self.notify(format!("Loose CG {loose_path} unavailable"));
            }
            return;
        }
        let Some(&img_id) = group.event_image_ids.get(var_idx) else {
            return;
        };
        if let Some(asset) = self
            .runtime
            .host_mut()
            .resolve_event_cg_asset(img_id as i32)
        {
            self.gallery_ui.cg_loaded_full = Some((group_idx, var_idx, asset));
            self.gallery_ui.cg_fullscreen = Some((group_idx, var_idx));
        } else {
            self.notify(format!("CG image #{img_id} unavailable"));
        }
    }

    fn play_cg_linked_audio(
        &mut self,
        group: &crate::gallery::CgGalleryGroup,
        audio: &mut impl AudioOutputBackend,
    ) {
        if let Some(ref voice_path) = group.album_voice_path {
            if let Some(dec) = self
                .runtime
                .host_mut()
                .decode_seekmap_audio_asset(voice_path)
            {
                let _ = audio.play_voice(dec);
                self.notify(format!("Playing album voice for {}", group.title));
                return;
            }
        }
        if let Some(&cid) = group.commentary_ids.first() {
            if let Some(bank) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.commentary_tracks.first())
                .map(|t| (t.bank_path.clone(), t.is_afs))
            {
                if let Ok(Some(track)) = self.runtime.host().assets().decode_bank_track(
                    self.runtime.host().vfs(),
                    &bank.0,
                    bank.1,
                    cid,
                    Some(&group.title),
                ) {
                    let _ = audio.play_voice(track.decoded);
                    self.notify(format!("Cast Commentary: {}", group.title));
                }
            }
        }
    }

    fn play_selected_gallery_music(&mut self, audio: &mut impl AudioOutputBackend) {
        let is_comm = self.gallery_ui.music_commentary_mode;
        let idx = self.gallery_ui.music_selected;
        let track_opt = self.gallery_catalog.as_ref().and_then(|c| {
            if is_comm {
                c.commentary_tracks.get(idx).cloned()
            } else {
                c.bgm_tracks.get(idx).cloned()
            }
        });
        let Some(track) = track_opt else {
            return;
        };
        let unlocked = is_comm
            || self.gallery_catalog.as_ref().is_some_and(|c| {
                c.is_bgm_unlocked(
                    &track,
                    &self.current_unlocked_bgms(),
                    self.settings.unlock_all_gallery,
                )
            });
        if !unlocked {
            self.play_ui_sfx(UiSfxKind::Cancel, audio);
            self.notify("Track locked — hear in story or enable Unlock All in Settings");
            return;
        }
        let decoded_res = if track.is_loose_file {
            self.runtime.host_mut().decode_named_bgm(&track.bank_path)
        } else {
            self.runtime.host().assets().decode_bank_track(
                self.runtime.host().vfs(),
                &track.bank_path,
                track.is_afs,
                track.track_id,
                Some(&track.title),
            )
        };
        match decoded_res {
            Ok(Some(res)) => {
                self.gallery_bgm_override_active = true;
                let _ = audio.play_bgm_faded(0, res.decoded, 1.0, 120);
                self.gallery_ui.music_now_playing =
                    Some((is_comm, idx, track.title.clone(), track.bank_label.clone()));
            }
            Ok(None) => self.notify("Track not found in bank"),
            Err(err) => self.notify(format!("Audio decode error: {err}")),
        }
    }

    pub(super) fn load_selected_toradora_card(&mut self) {
        let Some((char_count, char_id_opt, tex_entry_opt, motions, geo2_props)) =
            self.gallery_catalog.as_ref().map(|cat| {
                let cc = cat.toradora.card_characters.len();
                let idx = self.gallery_ui.card_selected;
                let cid = cat.toradora.card_characters.get(idx).cloned();
                let tex = if idx >= cc {
                    cat.toradora.card_textures.get(idx - cc).cloned()
                } else {
                    None
                };
                (
                    cc,
                    cid,
                    tex,
                    cat.toradora.card_motions.clone(),
                    cat.toradora.card_geo2_props.clone(),
                )
            })
        else {
            return;
        };
        let idx = self.gallery_ui.card_selected;
        if idx < char_count {
            if let Some(char_id) = char_id_opt {
                if let Some((mut inst, textures)) =
                    self.runtime.host_mut().assemble_toradora_card_rig(&char_id)
                {
                    inst.set_viewport(244.0, 72.0, 224.0, 140.0);
                    inst.camera.distance = self.gallery_ui.card_zoom_distance;
                    inst.camera.orbit_yaw_deg = self.gallery_ui.card_yaw_deg;

                    // Play the selected `.fmot` animation clip in a smooth loop
                    self.gallery_ui.card_active_motion = None;
                    if !motions.is_empty() {
                        let m_idx = self.gallery_ui.card_motion_index % motions.len();
                        let m_stem = &motions[m_idx];
                        if let Some(clip) = self.runtime.host_mut().resolve_fmot_asset(m_stem) {
                            inst.play_fmot(clip, true);
                            self.gallery_ui.card_active_motion = Some(m_stem.clone());
                        }
                    }

                    // Load active `.fgeo2` stage prop if available
                    if self.gallery_ui.card_stage_geo2.is_none() && !geo2_props.is_empty() {
                        let g_idx = self.gallery_ui.card_geo2_index % geo2_props.len();
                        let g_stem = &geo2_props[g_idx];
                        if let Some(geo) = self.runtime.host_mut().resolve_fgeo2_asset(g_stem) {
                            self.gallery_ui.card_stage_geo2 = Some((g_stem.clone(), geo));
                        }
                    }

                    self.gallery_ui.card_rig_preview = Some((idx, inst, textures));
                    self.gallery_ui.card_tex_preview = None;
                }
            }
        } else if let Some(tex_entry) = tex_entry_opt {
            if let Some(asset) = self
                .runtime
                .host_mut()
                .decode_seekmap_gim_asset(&tex_entry.seekmap_path)
            {
                self.gallery_ui.card_tex_preview = Some((idx, asset));
                self.gallery_ui.card_rig_preview = None;
            }
        }
    }

    fn cycle_toradora_card_motion(&mut self) {
        let motions = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.card_motions.clone())
            .unwrap_or_default();
        if motions.is_empty() {
            return;
        }
        self.gallery_ui.card_motion_index = (self.gallery_ui.card_motion_index + 1) % motions.len();
        let m_stem = &motions[self.gallery_ui.card_motion_index];
        if let Some(clip) = self.runtime.host_mut().resolve_fmot_asset(m_stem) {
            if let Some((_, ref mut inst, _)) = self.gallery_ui.card_rig_preview {
                inst.play_fmot(clip, true);
            }
            self.gallery_ui.card_active_motion = Some(m_stem.clone());
        }
    }

    fn cycle_toradora_card_geo2_prop(&mut self) {
        let props = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.card_geo2_props.clone())
            .unwrap_or_default();
        if props.is_empty() {
            return;
        }
        self.gallery_ui.card_geo2_index = (self.gallery_ui.card_geo2_index + 1) % props.len();
        let g_stem = &props[self.gallery_ui.card_geo2_index];
        if let Some(geo) = self.runtime.host_mut().resolve_fgeo2_asset(g_stem) {
            self.gallery_ui.card_stage_geo2 = Some((g_stem.clone(), geo));
        }
    }

    fn ensure_toradora_clock_ready(&mut self) {
        if self.gallery_ui.clock_bg.is_none() {
            if let Some(bg_path) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.toradora.clock_bg_path.clone())
            {
                self.gallery_ui.clock_bg =
                    self.runtime.host_mut().decode_seekmap_gim_asset(&bg_path);
            }
        }
        if self.gallery_ui.clock_actor.is_none() {
            self.load_toradora_clock_character();
        }
    }

    fn cycle_toradora_clock_character(&mut self, delta: isize) {
        let len = self
            .gallery_catalog
            .as_ref()
            .map_or(0, |c| c.toradora.clock_mp_bundles.len());
        if len == 0 {
            return;
        }
        self.gallery_ui.clock_char_index =
            (self.gallery_ui.clock_char_index as isize + delta).rem_euclid(len as isize) as usize;
        self.load_toradora_clock_character();
    }

    fn load_toradora_clock_character(&mut self) {
        let Some(bundle_name) = self
            .gallery_catalog
            .as_ref()
            .and_then(|c| {
                c.toradora
                    .clock_mp_bundles
                    .get(self.gallery_ui.clock_char_index)
            })
            .cloned()
        else {
            return;
        };
        if let Some((bundle, textures)) = self
            .runtime
            .host_mut()
            .load_mp_bundle_by_name_asset(&bundle_name)
        {
            let mut actor = MotionPortraitActor::from_mp_bundle(
                self.gallery_ui.clock_char_index as i16,
                None,
                bundle,
                textures,
            );
            actor.instance.set_viewport(210.0, -24.0, 268.0, 268.0);
            actor.instance.set_sway_scale(1.0, 1.0);
            actor.instance.set_blink_params(1800, 3800, 40);
            self.gallery_ui.clock_actor = Some(actor);
        }
    }

    fn play_toradora_clock_voice(&mut self, audio: &mut impl AudioOutputBackend) {
        let voices = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.clock_voices.clone())
            .unwrap_or_default();
        if voices.is_empty() {
            return;
        }
        let idx = self.gallery_ui.clock_voice_index % voices.len();
        let v = &voices[idx];
        self.gallery_ui.clock_voice_index = (idx + 1) % voices.len();
        if let Some(dec) = self
            .runtime
            .host_mut()
            .decode_seekmap_audio_asset(&v.seekmap_path)
        {
            let _ = audio.play_voice(dec);
            self.gallery_ui.clock_last_voice_label = Some(v.name.clone());
        }
    }

    pub(super) fn exit_gallery(&mut self, audio: &mut impl AudioOutputBackend) {
        if self.gallery_bgm_override_active {
            audio.stop_vn_all();
            self.gallery_bgm_override_active = false;
            if self.return_mode == PlayerOverlayMode::InGame {
                let active_bgm = self.runtime.vm().state().active_bgm;
                for (ch, tid_opt) in active_bgm.iter().enumerate() {
                    if let Some(tid) = tid_opt {
                        if let Ok(Some(track)) = self.runtime.host().decode_bgm(ch as u8, *tid) {
                            audio.set_bgm_looping(ch as u8, true);
                            let _ = audio.play_bgm_faded(ch as u8, track.decoded, 0.8, 250);
                        }
                    }
                }
            }
        } else if self.return_mode != PlayerOverlayMode::InGame {
            audio.stop_vn_all();
        }
        self.gallery_ui.music_now_playing = None;
        self.play_ui_sfx(UiSfxKind::Cancel, audio);
        self.overlay_mode = self.return_mode;
    }

    pub(super) fn handle_gallery_tap(
        &mut self,
        vx: f32,
        vy: f32,
        audio: &mut impl AudioOutputBackend,
    ) {
        if self.gallery_ui.cg_fullscreen.is_some() {
            if vx < VIRTUAL_WIDTH * 0.3 {
                self.handle_gallery_action(PlayerAction::NavigateLeft, audio);
            } else if vx > VIRTUAL_WIDTH * 0.7 {
                self.handle_gallery_action(PlayerAction::NavigateRight, audio);
            } else {
                self.gallery_ui.cg_fullscreen = None;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            return;
        }

        let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) else {
            return;
        };
        let idx = hit.index;
        if idx == HIT_BACK {
            if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
            {
                audio.stop_voice();
                self.gallery_ui.toradora_tab = ToradoraExtraTab::CardAlbum;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            } else {
                self.exit_gallery(audio);
            }
            return;
        }
        if (HIT_TAB_BASE..HIT_SUBTAB_BASE).contains(&idx) {
            let tab_idx = idx - HIT_TAB_BASE;
            let tabs = self.available_gallery_tabs();
            if let Some(&tab) = tabs.get(tab_idx) {
                self.gallery_ui.tab = tab;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                if tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_none()
                    && self.gallery_ui.card_tex_preview.is_none()
                {
                    self.load_selected_toradora_card();
                } else if tab == GalleryTab::FreePhoto {
                    self.ensure_gen3_free_photo_loaded();
                } else if tab == GalleryTab::Sns {
                    self.gallery_ui.sns.scroll_index = 0;
                }
            }
            return;
        }
        if (HIT_SUBTAB_BASE..HIT_ACTION_A).contains(&idx) {
            let sub = idx - HIT_SUBTAB_BASE;
            match self.gallery_ui.tab {
                GalleryTab::Music => {
                    self.gallery_ui.music_commentary_mode = sub == 1;
                    self.gallery_ui.music_selected = 0;
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                GalleryTab::ToradoraExtras => {
                    self.gallery_ui.toradora_tab = match sub {
                        0 => ToradoraExtraTab::CardAlbum,
                        1 => ToradoraExtraTab::VoiceGallery,
                        _ => ToradoraExtraTab::MpClock,
                    };
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    match self.gallery_ui.toradora_tab {
                        ToradoraExtraTab::CardAlbum => self.load_selected_toradora_card(),
                        ToradoraExtraTab::MpClock => self.ensure_toradora_clock_ready(),
                        ToradoraExtraTab::VoiceGallery => {}
                    }
                }
                GalleryTab::Sns => {
                    let route_count = self.gen3_sns_catalog.as_ref().map_or(0, |c| c.routes.len());
                    if sub < route_count {
                        self.gallery_ui.sns.route_index = sub;
                        self.gallery_ui.sns.scroll_index = 0;
                        self.gallery_ui.sns.drag_accum_px = 0.0;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                }
                _ => {}
            }
            return;
        }
        if idx >= HIT_ACTION_A {
            match self.gallery_ui.tab {
                GalleryTab::Music => match idx {
                    HIT_ACTION_A => {
                        if audio.is_bgm_playing(0) || audio.is_bgm_paused(0) {
                            audio.toggle_bgm_pause(0);
                        } else {
                            self.play_selected_gallery_music(audio);
                        }
                    }
                    HIT_ACTION_B => {
                        audio.stop_bgm(0);
                        self.gallery_ui.music_now_playing = None;
                    }
                    HIT_ACTION_C => {
                        let next = !audio.is_bgm_looping(0);
                        audio.set_bgm_looping(0, next);
                    }
                    _ => {}
                },
                GalleryTab::ToradoraExtras
                    if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum =>
                {
                    match idx {
                        HIT_ACTION_A => {
                            self.gallery_ui.card_auto_spin = false;
                            self.gallery_ui.card_yaw_deg =
                                (self.gallery_ui.card_yaw_deg - 24.0).rem_euclid(360.0);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_B => {
                            self.gallery_ui.card_auto_spin = false;
                            self.gallery_ui.card_yaw_deg =
                                (self.gallery_ui.card_yaw_deg + 24.0).rem_euclid(360.0);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_C => {
                            self.gallery_ui.card_zoom_distance =
                                (self.gallery_ui.card_zoom_distance - 0.35).clamp(1.4, 5.5);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_D => {
                            self.gallery_ui.card_zoom_distance =
                                (self.gallery_ui.card_zoom_distance + 0.35).clamp(1.4, 5.5);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_E => {
                            self.cycle_toradora_card_motion();
                            self.play_ui_sfx(UiSfxKind::Confirm, audio);
                        }
                        HIT_ACTION_F => {
                            self.cycle_toradora_card_geo2_prop();
                            self.play_ui_sfx(UiSfxKind::Confirm, audio);
                        }
                        _ => {}
                    }
                }
                GalleryTab::ToradoraExtras
                    if self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock =>
                {
                    match idx {
                        HIT_ACTION_A => {
                            self.cycle_toradora_clock_character(-1);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_B => {
                            self.cycle_toradora_clock_character(1);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_C => self.play_toradora_clock_voice(audio),
                        _ => {}
                    }
                }
                GalleryTab::FreePhoto => {
                    self.handle_gen3_free_photo_action_button(idx, audio);
                }
                GalleryTab::Sns => match idx {
                    HIT_ACTION_A => {
                        self.step_gen3_sns_scroll(-1);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    HIT_ACTION_B => {
                        self.step_gen3_sns_scroll(1);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    HIT_ACTION_C => {
                        self.set_gen3_sns_filter(super::gen3_extras::Gen3SnsPostFilter::All);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    HIT_ACTION_D => {
                        self.set_gen3_sns_filter(super::gen3_extras::Gen3SnsPostFilter::Choices);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    HIT_ACTION_E => {
                        self.set_gen3_sns_filter(super::gen3_extras::Gen3SnsPostFilter::Events);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    HIT_ACTION_F => {
                        self.set_gen3_sns_filter(super::gen3_extras::Gen3SnsPostFilter::Photos);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                    _ => {}
                },
                _ => {}
            }
            return;
        }

        // Normal content item click
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                self.gallery_ui.cg_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::Music => {
                self.gallery_ui.music_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::Movies => {
                self.gallery_ui.movie_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    self.gallery_ui.card_selected = idx;
                    self.load_selected_toradora_card();
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                ToradoraExtraTab::VoiceGallery => {
                    self.gallery_ui.voice_selected = idx;
                    self.activate_gallery_selection(audio);
                }
                ToradoraExtraTab::MpClock => {}
            },
            GalleryTab::FreePhoto | GalleryTab::Sns => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_gallery_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
        audio: Option<&dyn AudioOutputBackend>,
    ) {
        self.ensure_gallery_loaded();

        // 1. Fullscreen CG viewer mode
        if let Some((gidx, vidx)) = self.gallery_ui.cg_fullscreen {
            let (title, vcount, has_audio) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.cg_groups.get(gidx))
                .map(|g| {
                    (
                        g.title.clone(),
                        g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1),
                        !g.commentary_ids.is_empty() || g.album_voice_path.is_some(),
                    )
                })
                .unwrap_or_else(|| ("Event CG".into(), 1, false));
            let tex_key = if let Some((_, _, ref asset)) = self.gallery_ui.cg_loaded_full {
                if let Some(img) = asset.layers.first() {
                    let key = format!("gal_cg#{}", asset.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    Some(key)
                } else {
                    None
                }
            } else {
                None
            };
            let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
            push_cg_fullscreen_ui_styled(
                ui_quads,
                &mut self.glyph_atlas,
                &CgFullscreenView {
                    title: &title,
                    tex_key: tex_key.as_deref(),
                    variant_index: vidx,
                    variant_count: vcount,
                    has_linked_audio: has_audio,
                },
                vp_scale,
                &ui_style,
            );
            return;
        }

        // 2. Toradora Live MotionPortrait Clock Mode (full-screen backdrop + live 2.5D MP bust + clock HUD)
        if self.gallery_ui.tab == GalleryTab::ToradoraExtras
            && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
        {
            self.ensure_toradora_clock_ready();
            let bg_key = if let Some(ref bg) = self.gallery_ui.clock_bg {
                if let Some(img) = bg.layers.first() {
                    let key = format!("clock_bg#{}", bg.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                        key.clone(),
                        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                        [1.0, 1.0, 1.0, 1.0],
                    )));
                    Some(key)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(ref actor) = self.gallery_ui.clock_actor {
                for (key, img) in &actor.textures {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                }
                let mut meshes = actor.evaluate_meshes_virtual();
                meshes.sort_by_key(|m| m.draw_order);
                for mesh in meshes {
                    commands.push(DrawCommand::Mesh(MeshCommand::projected_3d(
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
            }

            let (time_hms, date_ymd) = current_wall_clock_strings();
            let (char_name, char_count) = self
                .gallery_catalog
                .as_ref()
                .map(|c| {
                    let name = c
                        .toradora
                        .clock_mp_bundles
                        .get(self.gallery_ui.clock_char_index)
                        .cloned()
                        .unwrap_or_else(|| "MP_YASUKO".into());
                    (name, c.toradora.clock_mp_bundles.len())
                })
                .unwrap_or_else(|| ("MP_YASUKO".into(), 1));
            let voice_rms = audio.map_or(0.0, AudioOutputBackend::current_voice_rms);

            let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
            self.choice_hit_rects = push_toradora_clock_hud_ui_styled(
                ui_quads,
                &mut self.glyph_atlas,
                &ToradoraClockView {
                    bg_tex_key: bg_key.as_deref(),
                    time_hms: &time_hms,
                    date_ymd: &date_ymd,
                    character_name: &char_name,
                    character_index: self.gallery_ui.clock_char_index,
                    character_count: char_count,
                    voice_label: self.gallery_ui.clock_last_voice_label.as_deref(),
                    voice_rms,
                },
                vp_scale,
                &ui_style,
            );
            return;
        }

        // 3. Standard tabbed Gallery Hub header
        let has_td = self
            .gallery_catalog
            .as_ref()
            .is_some_and(|c| c.toradora.has_any());
        let mut tab_defs = vec![
            ("CG Gallery", self.gallery_ui.tab == GalleryTab::Cg),
            ("Music & Cast", self.gallery_ui.tab == GalleryTab::Music),
            ("Movie Theater", self.gallery_ui.tab == GalleryTab::Movies),
        ];
        if has_td {
            tab_defs.push((
                "Toradora Extras",
                self.gallery_ui.tab == GalleryTab::ToradoraExtras,
            ));
        }
        if self.has_gen3_free_photo_tab() {
            tab_defs.push(("Free Photo", self.gallery_ui.tab == GalleryTab::FreePhoto));
        }
        if self.has_gen3_sns_tab() {
            tab_defs.push(("SNS Timeline", self.gallery_ui.tab == GalleryTab::Sns));
        }

        let unlock_all = self.settings.unlock_all_gallery;
        let status_right = self
            .gallery_catalog
            .as_ref()
            .map(|c| {
                let sys_cgs = &self.system_save.unlocked_cgs;
                let rt_cgs = &self.runtime.state().unlocked_cgs;
                let u = c
                    .cg_groups
                    .iter()
                    .filter(|g| is_cg_unlocked_sets(&c.disc_id, g, sys_cgs, rt_cgs, unlock_all))
                    .count();
                format!(
                    "CG: {u}/{}  |  Movies: {}",
                    c.cg_groups.len(),
                    c.movies.len()
                )
            })
            .unwrap_or_default();

        // Free Photo 3D Studio draws its live 3D stage + heroine behind a transparent header/HUD
        // (and hides the header completely in Photo Mode).
        if self.gallery_ui.tab == GalleryTab::FreePhoto {
            self.render_gen3_free_photo_overlay(
                device,
                queue,
                compositor,
                &tab_defs,
                &status_right,
                commands,
                ui_quads,
                vp_scale,
            );
            return;
        }

        let mut hits = {
            let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
            push_gallery_header_ui_styled(
                ui_quads,
                &mut self.glyph_atlas,
                &tab_defs,
                &status_right,
                vp_scale,
                &ui_style,
            )
        };

        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let page = self.gallery_ui.cg_selected / 9;
                let page_start = page * 9;

                // Collect only missing thumbnail paths for the visible page before mutating `host_mut()`.
                let pending_thumbs: Vec<(String, bool)> = self
                    .gallery_catalog
                    .as_ref()
                    .map(|c| {
                        let sys_cgs = &self.system_save.unlocked_cgs;
                        let rt_cgs = &self.runtime.state().unlocked_cgs;
                        let end = (page_start + 9).min(c.cg_groups.len());
                        c.cg_groups[page_start..end]
                            .iter()
                            .filter_map(|g| {
                                if !is_cg_unlocked_sets(&c.disc_id, g, sys_cgs, rt_cgs, unlock_all)
                                {
                                    return None;
                                }
                                let tp = g.thumbnail_path.as_ref()?;
                                if self.gallery_ui.cg_thumbs.contains_key(tp) {
                                    return None;
                                }
                                Some((tp.clone(), !g.loose_gim_paths.is_empty()))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                for (tp, is_loose) in pending_thumbs {
                    let asset_opt = if is_loose {
                        self.runtime.host_mut().resolve_loose_gim_asset(&tp)
                    } else {
                        self.runtime.host_mut().decode_seekmap_gim_asset(&tp)
                    };
                    self.gallery_ui.cg_thumbs.insert(tp, asset_opt);
                }

                let mut total_groups = 0usize;
                let mut thumb_keys: Vec<Option<String>> = Vec::new();
                let mut cards: Vec<CgCardView<'_>> = Vec::new();
                if let Some(ref cat) = self.gallery_catalog {
                    let sys_cgs = &self.system_save.unlocked_cgs;
                    let rt_cgs = &self.runtime.state().unlocked_cgs;
                    total_groups = cat.cg_groups.len();
                    let end = (page_start + 9).min(total_groups);
                    let page_slice = &cat.cg_groups[page_start..end];
                    thumb_keys.reserve(page_slice.len());
                    for g in page_slice {
                        let is_unlocked =
                            is_cg_unlocked_sets(&cat.disc_id, g, sys_cgs, rt_cgs, unlock_all);
                        if !is_unlocked {
                            thumb_keys.push(None);
                            continue;
                        }
                        if let Some(ref tp) = g.thumbnail_path {
                            if let Some(Some(asset)) = self.gallery_ui.cg_thumbs.get(tp) {
                                if let Some(img) = asset.layers.first() {
                                    let key = format!("gal_thumb#{tp}");
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    thumb_keys.push(Some(key));
                                    continue;
                                }
                            }
                        }
                        thumb_keys.push(None);
                    }
                    cards = page_slice
                        .iter()
                        .enumerate()
                        .map(|(i, g)| CgCardView {
                            index: g.index,
                            title: &g.title,
                            variant_count: g.event_image_ids.len().max(g.loose_gim_paths.len()),
                            thumb_tex_key: thumb_keys[i].as_deref(),
                            unlocked: is_cg_unlocked_sets(
                                &cat.disc_id,
                                g,
                                sys_cgs,
                                rt_cgs,
                                unlock_all,
                            ),
                            selected: self.gallery_ui.cg_selected == g.index,
                        })
                        .collect();
                }

                let total_pages = total_groups.div_ceil(9).max(1);
                let page_label = format!(
                    "Page {}/{} ({} CG groups)  —  Arrows/Click: Browse  |  Enter: View Fullscreen",
                    page + 1,
                    total_pages,
                    total_groups
                );
                let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
                push_cg_gallery_grid_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &cards,
                    &page_label,
                    vp_scale,
                    &mut hits,
                    &ui_style,
                );
            }
            GalleryTab::Music => {
                let is_comm = self.gallery_ui.music_commentary_mode;
                let (items, has_comm) = if let Some(ref cat) = self.gallery_catalog {
                    let tracks = if is_comm {
                        &cat.commentary_tracks
                    } else {
                        &cat.bgm_tracks
                    };
                    let page_start = (self.gallery_ui.music_selected / 7) * 7;
                    let page_end = (page_start + 7).min(tracks.len());
                    let sys_bgms = &self.system_save.unlocked_bgms;
                    let rt_bgms = &self.runtime.state().unlocked_bgms;
                    let list: Vec<GalleryListItemView<'_>> = tracks[page_start..page_end]
                        .iter()
                        .map(|t| {
                            let unlocked = is_comm
                                || is_bgm_unlocked_sets(
                                    &cat.disc_id,
                                    t,
                                    sys_bgms,
                                    rt_bgms,
                                    unlock_all,
                                );
                            let active = self
                                .gallery_ui
                                .music_now_playing
                                .as_ref()
                                .is_some_and(|(mc, mi, _, _)| *mc == is_comm && *mi == t.index);
                            GalleryListItemView {
                                index: t.index,
                                primary: &t.title,
                                secondary: &t.bank_label,
                                unlocked,
                                selected: self.gallery_ui.music_selected == t.index,
                                active,
                            }
                        })
                        .collect();
                    (list, !cat.commentary_tracks.is_empty())
                } else {
                    (Vec::new(), false)
                };

                let (elapsed, dur) = audio
                    .and_then(|a| a.bgm_playback_progress(0))
                    .unwrap_or((0.0, 0.0));
                let deck = MusicDeckView {
                    showing_commentary: is_comm,
                    has_commentary: has_comm,
                    now_playing_title: self
                        .gallery_ui
                        .music_now_playing
                        .as_ref()
                        .map(|(_, _, t, _)| t.as_str()),
                    now_playing_bank: self
                        .gallery_ui
                        .music_now_playing
                        .as_ref()
                        .map(|(_, _, _, b)| b.as_str()),
                    is_playing: audio.is_some_and(|a| a.is_bgm_playing(0)),
                    is_paused: audio.is_some_and(|a| a.is_bgm_paused(0)),
                    loop_enabled: audio.is_none_or(|a| a.is_bgm_looping(0)),
                    elapsed_secs: elapsed,
                    duration_secs: dur,
                };
                let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
                push_music_gallery_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &items,
                    &deck,
                    vp_scale,
                    &mut hits,
                    &ui_style,
                );
            }
            GalleryTab::Movies => {
                let slice = self
                    .gallery_catalog
                    .as_ref()
                    .map(|c| {
                        let page_start = (self.gallery_ui.movie_selected / 7) * 7;
                        let page_end = (page_start + 7).min(c.movies.len());
                        &c.movies[page_start..page_end]
                    })
                    .unwrap_or(&[]);
                let metas: Vec<String> = slice
                    .iter()
                    .map(|m| {
                        format!(
                            "{}x{} • {:.1}s • {} Hz",
                            m.width, m.height, m.duration_secs, m.audio_sample_rate
                        )
                    })
                    .collect();
                let items: Vec<GalleryListItemView<'_>> = slice
                    .iter()
                    .enumerate()
                    .map(|(i, m)| GalleryListItemView {
                        index: m.index,
                        primary: &m.filename,
                        secondary: &metas[i],
                        unlocked: true,
                        selected: self.gallery_ui.movie_selected == m.index,
                        active: false,
                    })
                    .collect();
                let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
                push_movie_theater_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &items,
                    vp_scale,
                    &mut hits,
                    &ui_style,
                );
            }
            GalleryTab::ToradoraExtras => {
                let sub_idx = match self.gallery_ui.toradora_tab {
                    ToradoraExtraTab::CardAlbum => 0,
                    ToradoraExtraTab::VoiceGallery => 1,
                    ToradoraExtraTab::MpClock => 2,
                };
                if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum {
                    if self.gallery_ui.card_rig_preview.is_none()
                        && self.gallery_ui.card_tex_preview.is_none()
                    {
                        self.load_selected_toradora_card();
                    }
                    let (page_start, page_labels, selected_lbl) =
                        if let Some(ref cat) = self.gallery_catalog {
                            let chars = &cat.toradora.card_characters;
                            let texs = &cat.toradora.card_textures;
                            let total = chars.len() + texs.len();
                            let page_start = (self.gallery_ui.card_selected / 8) * 8;
                            let page_end = (page_start + 8).min(total);
                            let label_for = |idx: usize| -> String {
                                if let Some(c) = chars.get(idx) {
                                    format!("[3D Rig] {c} (card.res)")
                                } else if let Some(t) = texs.get(idx - chars.len()) {
                                    format!("[GIM] {}", t.name)
                                } else {
                                    "Toradora Card Album".into()
                                }
                            };
                            let page_labels: Vec<String> =
                                (page_start..page_end).map(label_for).collect();
                            let sel_lbl = if self.gallery_ui.card_selected < total {
                                label_for(self.gallery_ui.card_selected)
                            } else {
                                "Toradora Card Album".into()
                            };
                            (page_start, page_labels, sel_lbl)
                        } else {
                            (0, Vec::new(), "Toradora Card Album".into())
                        };
                    let items: Vec<GalleryListItemView<'_>> = page_labels
                        .iter()
                        .enumerate()
                        .map(|(offset, lbl)| {
                            let idx = page_start + offset;
                            GalleryListItemView {
                                index: idx,
                                primary: lbl.as_str(),
                                secondary: "card.dat",
                                unlocked: true,
                                selected: self.gallery_ui.card_selected == idx,
                                active: false,
                            }
                        })
                        .collect();

                    let preview_tex = if let Some((_, ref asset)) = self.gallery_ui.card_tex_preview
                    {
                        asset.layers.first().map(|img| {
                            let key = format!("td_card#{}", asset.path);
                            compositor.ensure_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
                            key
                        })
                    } else {
                        None
                    };
                    let caption = if self.gallery_ui.card_rig_preview.is_some() {
                        let mot = self
                            .gallery_ui
                            .card_active_motion
                            .as_deref()
                            .unwrap_or("bind");
                        let prop = self
                            .gallery_ui
                            .card_stage_geo2
                            .as_ref()
                            .map(|(n, _)| n.as_str())
                            .unwrap_or("-");
                        format!(
                            "Yaw:{:.0}° Z:{:.1} • {mot} • {prop}",
                            self.gallery_ui.card_yaw_deg, self.gallery_ui.card_zoom_distance
                        )
                    } else {
                        selected_lbl
                    };

                    let ui_style =
                        ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
                    push_toradora_extras_list_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        sub_idx,
                        &items,
                        preview_tex.as_deref(),
                        &caption,
                        0.0,
                        vp_scale,
                        &mut hits,
                        &ui_style,
                    );

                    // If previewing a 3D `card.res.gz` rig, append `.fgeo2` stage prop + animated 3D `.fmdl`+`.fskl`+`.fmot` meshes!
                    if let Some((_, ref inst, ref textures)) = self.gallery_ui.card_rig_preview {
                        if let Some((ref prop_name, ref geo)) = self.gallery_ui.card_stage_geo2 {
                            let prop_mesh = geo.build_stage_prop_mesh(
                                prop_name,
                                inst.viewport,
                                inst.camera.orbit_yaw_deg,
                                inst.camera.distance,
                            );
                            if !prop_mesh.indices.is_empty() {
                                let mut mc = MeshCommand::projected_3d(
                                    prop_mesh.texture_key,
                                    prop_mesh.positions,
                                    prop_mesh.depths,
                                    prop_mesh.uvs,
                                    prop_mesh.indices,
                                    [0.85, 0.72, 0.45, prop_mesh.opacity.clamp(0.0, 1.0)],
                                    prop_mesh.depth_test,
                                    prop_mesh.depth_write,
                                    prop_mesh.cull_backface,
                                    false,
                                );
                                mc.texture = TextureRef::SolidWhite;
                                commands.push(DrawCommand::Mesh(mc));
                            }
                        }
                        for (k, img) in textures {
                            compositor
                                .ensure_texture(device, queue, k, img.width, img.height, &img.rgba);
                        }
                        let mut meshes = inst.evaluate_meshes();
                        meshes.sort_by_key(|m| m.draw_order);
                        for mesh in meshes {
                            commands.push(DrawCommand::Mesh(MeshCommand::projected_3d(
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
                    }
                } else {
                    // Voice Gallery (`albumvoice.dat`)
                    let voices = self
                        .gallery_catalog
                        .as_ref()
                        .map(|c| c.toradora.album_voices.as_slice())
                        .unwrap_or(&[]);
                    let page_start = (self.gallery_ui.voice_selected / 8) * 8;
                    let page_end = (page_start + 8).min(voices.len());
                    let slice = &voices[page_start..page_end];
                    let items: Vec<GalleryListItemView<'_>> = slice
                        .iter()
                        .map(|v| GalleryListItemView {
                            index: v.index,
                            primary: &v.name,
                            secondary: "albumvoice.dat",
                            unlocked: true,
                            selected: self.gallery_ui.voice_selected == v.index,
                            active: self.gallery_ui.voice_playing_idx == Some(v.index),
                        })
                        .collect();
                    let rms = audio.map_or(0.0, AudioOutputBackend::current_voice_rms);
                    let cap = voices
                        .get(self.gallery_ui.voice_selected)
                        .map(|v| {
                            format!(
                                "Clip {}/{}: {} (Enter/Click: Play)",
                                v.index + 1,
                                voices.len(),
                                v.name
                            )
                        })
                        .unwrap_or_else(|| "Toradora Album Voice".into());
                    let ui_style =
                        ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
                    push_toradora_extras_list_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        sub_idx,
                        &items,
                        None,
                        &cap,
                        rms,
                        vp_scale,
                        &mut hits,
                        &ui_style,
                    );
                }
            }
            GalleryTab::FreePhoto => {}
            GalleryTab::Sns => {
                self.render_gen3_sns_overlay(
                    device, queue, compositor, ui_quads, vp_scale, &mut hits,
                );
            }
        }

        self.choice_hit_rects = hits;
    }
}

fn is_cg_unlocked_sets(
    disc_id: &str,
    group: &crate::gallery::CgGalleryGroup,
    sys_cgs: &std::collections::BTreeSet<String>,
    rt_cgs: &std::collections::BTreeSet<String>,
    unlock_all: bool,
) -> bool {
    if unlock_all {
        return true;
    }
    if !group.loose_gim_paths.is_empty() {
        return group.loose_gim_paths.iter().any(|p| {
            let stem = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
            let stem_no_ext = stem.strip_suffix(".gim").unwrap_or(&stem);
            let k1 = format!("{disc_id}:{stem_no_ext}");
            let k2 = format!("{disc_id}:{stem}");
            sys_cgs.contains(&k1)
                || rt_cgs.contains(&k1)
                || sys_cgs.contains(&k2)
                || rt_cgs.contains(&k2)
        });
    }
    group.event_image_ids.iter().any(|id| {
        let key = format!("{disc_id}:{id}");
        sys_cgs.contains(&key) || rt_cgs.contains(&key)
    })
}

fn is_bgm_unlocked_sets(
    disc_id: &str,
    track: &crate::gallery::MusicTrackEntry,
    sys_bgms: &std::collections::BTreeSet<String>,
    rt_bgms: &std::collections::BTreeSet<String>,
    unlock_all: bool,
) -> bool {
    if unlock_all {
        return true;
    }
    if track.is_loose_file {
        let stem = track.bank_label.to_ascii_lowercase();
        let stem_no_ext = stem.strip_suffix(".adx").unwrap_or(&stem);
        let k1 = format!("{disc_id}:{stem_no_ext}");
        let k2 = format!("{disc_id}:{stem}");
        return sys_bgms.contains(&k1)
            || rt_bgms.contains(&k1)
            || sys_bgms.contains(&k2)
            || rt_bgms.contains(&k2);
    }
    let key = format!("{disc_id}:{}", track.track_id);
    sys_bgms.contains(&key) || rt_bgms.contains(&key)
}
