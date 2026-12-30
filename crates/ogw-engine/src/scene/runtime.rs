use super::build_sos2_topic_presentation;
use super::clean_choice_label;
use super::is_silence_only_dialogue;
use super::AaaChoicePresentation;
use super::AudioCue;
use super::CameraState;
use super::ChoiceItemView;
use super::ChoicePresentation;
use super::ColorGradingState;
use super::DialoguePresentation;
use super::Gen3SubsystemState;
use super::MapSelectPlaceView;
use super::MapSelectPresentation;
use super::MovieHandoff;
use super::OisChoiceItemView;
use super::OisChoicePresentation;
use super::RuntimeBlock;
use super::SceneHost;
use super::SceneRuntime;
use super::SceneState;
use super::SceneTransitionState;
use super::ScreenOverlayState;
use super::ToradoraMapAction;
use super::ToradoraTownMapState;
use super::TsukkomiPresentation;
use super::VisualLayerState;
use super::MAX_BACKLOG_ENTRIES;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::diagnostics::DiagnosticConfig;
use crate::diagnostics::DiagnosticSeverity as Severity;
use crate::fingerprint::EngineError;
use crate::fingerprint::Result;
use crate::profile::canonical_series_save_id;
use crate::profile::PortraitActor;
use crate::save::AnohanaSubsystemState;
use crate::save::BacklogEntry;
use crate::save::HaganaiSubsystemState;
use crate::save::HennekoSubsystemState;
use crate::save::OokamiSubsystemState;
use crate::save::Sos2State;
use crate::save::SosState;
use crate::save::SystemSave;
use crate::save::ToaruSubsystemState;
use crate::settings::UserSettings;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_script::OisChoiceOption;
use ogw_script::ScriptVm;
use ogw_script::TownMapCsv;
use ogw_script::VmHost;
use ogw_script::VmYield;
use ogw_vfs::format_disc_id;
use ogw_vfs::DiscSlot;
use ogw_vfs::EngineGeneration;
use ogw_vfs::MountedVfs;
use ogw_vfs::MultiDiscMount;
use std::path::PathBuf;

impl SceneRuntime {
    /// Opens a `SceneRuntime` over an owned `MountedVfs`, starting at the disc entry script
    /// (`STARTPOINT` / `AASTARTPOINT`) unless `start_script` overrides it.
    pub fn open(vfs: MountedVfs, start_script: Option<&str>) -> Result<Self> {
        Self::open_with_diagnostics(vfs, start_script, DiagnosticConfig::from_env())
    }

    /// Configures logging before the first script and translation overrides are loaded.
    pub fn open_with_diagnostics(
        vfs: MountedVfs,
        start_script: Option<&str>,
        config: DiagnosticConfig,
    ) -> Result<Self> {
        let override_dirs = vfs.override_dirs().to_vec();
        let verify_crc = vfs.verify_crc();
        let host = SceneHost::open_with_diagnostics(vfs, config)?;
        let logical_series_id = host
            .tables()
            .envpsp
            .as_ref()
            .and_then(|e| e.multi_disc_save.as_ref())
            .map(|m| format_disc_id(&m.disc1_id))
            .unwrap_or_else(|| canonical_series_save_id(host.disc_id()));
        Self::from_host(
            host,
            Vec::new(),
            0,
            logical_series_id,
            override_dirs,
            verify_crc,
            start_script,
        )
    }

    /// Opens a `SceneRuntime` over a [`MultiDiscMount`] (supporting seamless Disc 1 ↔ Disc 2
    /// hot-swapping under one logical library session, e.g. *Oreimo Tsuzuku*).
    pub fn open_multi_disc(mount: MultiDiscMount, start_script: Option<&str>) -> Result<Self> {
        Self::open_multi_disc_with_diagnostics(mount, start_script, DiagnosticConfig::from_env())
    }

    pub fn open_multi_disc_with_diagnostics(
        mount: MultiDiscMount,
        start_script: Option<&str>,
        config: DiagnosticConfig,
    ) -> Result<Self> {
        let slots = mount.discs().to_vec();
        let active_index = mount.active_index();
        let series_id = mount.logical_series_id().to_string();
        let override_dirs = mount.override_dirs().to_vec();
        let verify_crc = mount.verify_crc();
        let host = SceneHost::open_with_diagnostics(mount.into_active_vfs(), config)?;
        Self::from_host(
            host,
            slots,
            active_index,
            series_id,
            override_dirs,
            verify_crc,
            start_script,
        )
    }

    fn from_host(
        mut host: SceneHost,
        disc_slots: Vec<DiscSlot>,
        active_disc_index: usize,
        logical_series_id: String,
        override_dirs: Vec<PathBuf>,
        verify_crc: bool,
        start_script: Option<&str>,
    ) -> Result<Self> {
        let zz2 = host.zz2().clone();
        let zz3 = host.zz3().clone();
        let mut vm = ScriptVm::new(Some(&zz2), Some(&zz3));

        let initial_id = match start_script {
            Some(query) => host
                .find_script(query)
                .map(|r| r.script_id)
                .ok_or_else(|| {
                    EngineError::Runtime(format!(
                        "script {query:?} not found (available: {})",
                        host.resolved_scripts().len()
                    ))
                })?,
            None => host.entry_script_id(),
        };
        vm.start_script(&mut host, initial_id)?;
        if host.generation == EngineGeneration::Gen1_0 {
            host.seed_gen10_inherited_bg(initial_id);
        }

        Ok(Self {
            vm,
            host,
            block: RuntimeBlock::Ready,
            disc_slots,
            active_disc_index,
            logical_series_id,
            override_dirs,
            verify_crc,
            auto_mode: false,
            skip_read_mode: false,
            skip_unread: false,
            typewriter_chars_per_sec: 48.0,
            auto_delay_secs: 1.2,
            ui_hidden: false,
            backlog_open: false,
            backlog_scroll: 0,
            external_voice_rms: 0.0,
            play_time_secs: 0.0,
            movie_elapsed_secs: 0.0,
            movie_skip_grace_secs: 0.85,
        })
    }

    pub fn play_time_secs(&self) -> u64 {
        self.play_time_secs.max(0.0).floor() as u64
    }

    pub fn reset_play_time(&mut self) {
        self.play_time_secs = 0.0;
    }

    pub fn disc_slots(&self) -> &[DiscSlot] {
        &self.disc_slots
    }

    pub fn disc_count(&self) -> usize {
        self.disc_slots.len().max(1)
    }

    pub fn active_disc_index(&self) -> usize {
        self.active_disc_index
    }

    pub fn can_switch_disc(&self) -> bool {
        self.disc_slots.len() > 1
    }

    pub fn logical_series_id(&self) -> &str {
        &self.logical_series_id
    }

    /// Dynamically adds a loose-file mod / translation override directory at runtime (e.g. Android SAF picker).
    pub fn push_override_dir(&mut self, dir: PathBuf) {
        if !self.override_dirs.iter().any(|p| p == &dir) {
            self.override_dirs.push(dir.clone());
        }
        self.host.push_override_dir(dir);
    }

    /// Enables or disables loose `.png` override aliasing on the active VFS and clears
    /// decoded texture caches when changed.
    pub fn set_allow_png_overrides(&mut self, allow: bool) {
        self.host.set_allow_png_overrides(allow);
    }

    /// Dynamically attaches another disc image/folder (e.g. Disc 2 chosen at runtime on Android).
    pub fn attach_disc(&mut self, path: PathBuf) -> Result<usize> {
        let mut mount = MultiDiscMount::open_single(&path, &self.override_dirs, self.verify_crc)?;
        let slot = mount.active_slot().clone();
        if self.disc_slots.is_empty() {
            // Seed slot 0 with the currently mounted disc metadata so slot indices stay consistent.
            self.disc_slots.push(DiscSlot {
                disc_number: 1,
                path: PathBuf::new(),
                disc_id: format_disc_id(self.host.disc_id()),
                title: self
                    .host
                    .tables()
                    .envpsp
                    .as_ref()
                    .map(|e| e.active_title().to_string()),
                generation: self.host.generation(),
                envpsp_flags: self
                    .host
                    .tables()
                    .envpsp
                    .as_ref()
                    .and_then(|e| e.disc_flags),
                partner_disc_ids: Vec::new(),
            });
        }
        if !mount.logical_series_id().is_empty() && mount.logical_series_id() != "UNKNOWN" {
            self.logical_series_id = mount.logical_series_id().to_string();
        }
        let _ = mount.active_vfs_mut();
        self.disc_slots.push(slot);
        Ok(self.disc_slots.len() - 1)
    }

    /// Applies shared cross-disc [`SystemSave`] progress (`global_vars`, current disc's
    /// `zz2.tmp` visited choices, `zz3.tmp` read messages, unlocked CGs/BGMs, and cleared endings).
    pub fn apply_system_save(&mut self, sys: &SystemSave) {
        let disc_id = self.host.disc_id().to_string();
        let vm_state = self.vm.state_mut();
        for (&k, &v) in &sys.global_vars {
            vm_state.global_vars.insert(k, v);
        }
        for (cid, chosen) in sys.visited_choices_for_disc(&disc_id) {
            vm_state
                .visited_choices
                .entry(cid)
                .or_default()
                .extend(chosen);
        }
        vm_state
            .read_messages
            .extend(sys.read_messages_for_disc(&disc_id));

        self.host
            .state
            .unlocked_cgs
            .extend(sys.unlocked_cgs.iter().cloned());
        self.host
            .state
            .unlocked_bgms
            .extend(sys.unlocked_bgms.iter().cloned());
        self.host
            .state
            .cleared_endings
            .extend(sys.cleared_endings.iter().cloned());
        self.host
            .state
            .visited_flowchart_nodes
            .extend(sys.visited_flowchart_nodes_for_disc(&disc_id));
    }

    /// Applies [`UserSettings`] playback preferences (`typewriter_chars_per_sec`, `auto_delay_secs`, `skip_unread`).
    pub fn apply_settings(&mut self, settings: &UserSettings) {
        self.typewriter_chars_per_sec = settings.typewriter_chars_per_sec.clamp(10.0, 240.0);
        self.auto_delay_secs = settings.auto_advance_delay_secs.clamp(0.2, 6.0);
        self.skip_unread = settings.skip_unread;
        if let Some(ref mut dlg) = self.host.state.dialogue {
            dlg.chars_per_second = self.typewriter_chars_per_sec;
        }
    }

    /// Exports an updated [`SystemSave`] merging current global flags, `zz2`/`zz3` progress,
    /// and unlocked CG/BGM/ending flags into `existing` (preserving other discs' data).
    pub fn export_system_save(&self, existing: Option<&SystemSave>) -> SystemSave {
        let mut sys = existing
            .cloned()
            .unwrap_or_else(|| SystemSave::new(&self.logical_series_id));
        if sys.series_id.is_empty() {
            sys.series_id = self.logical_series_id.clone();
        }
        let vm_state = self.vm.state();
        sys.merge_disc_progress(
            self.host.disc_id(),
            &vm_state.global_vars,
            &vm_state.visited_choices,
            &vm_state.read_messages,
        );
        sys.unlocked_cgs
            .extend(self.host.state.unlocked_cgs.iter().cloned());
        sys.unlocked_bgms
            .extend(self.host.state.unlocked_bgms.iter().cloned());
        sys.cleared_endings
            .extend(self.host.state.cleared_endings.iter().cloned());
        sys.merge_flowchart_nodes(
            self.host.disc_id(),
            &self.host.state.visited_flowchart_nodes,
        );
        sys
    }

    /// Hot-swaps seamlessly to another mounted disc (`disc_index`), preserving shared
    /// [`SystemSave`] flags (`global_vars`, `zz2`/`zz3` per disc, unlocked CGs/endings).
    pub fn switch_disc(
        &mut self,
        disc_index: usize,
        start_script: Option<&str>,
        system_save: &mut SystemSave,
    ) -> Result<String> {
        let Some(slot) = self.disc_slots.get(disc_index).cloned() else {
            return Err(EngineError::Runtime(format!(
                "disc index {disc_index} not mounted (count={})",
                self.disc_slots.len()
            )));
        };
        if slot.path.as_os_str().is_empty() {
            return Err(EngineError::Runtime(
                "cannot hot-swap back to a disc without a filesystem path".into(),
            ));
        }

        // Capture current disc's progress into SystemSave before unmounting.
        *system_save = self.export_system_save(Some(system_save));

        let mut vfs = MountedVfs::open(&slot.path)?;
        vfs.set_verify_crc(self.verify_crc);
        vfs.set_allow_png_overrides(self.host.vfs().allow_png_overrides());
        for dir in &self.override_dirs {
            vfs.push_override_dir(dir);
        }

        let verify_audio = self.host.verify_audio_headers;
        // The existing sink is transferred before the first VM instruction on the new disc.
        let mut new_host = SceneHost::open_with_diagnostics(vfs, DiagnosticConfig::default())?;
        new_host.verify_audio_headers = verify_audio;
        let zz2 = new_host.zz2().clone();
        let zz3 = new_host.zz3().clone();
        let mut new_vm = ScriptVm::new(Some(&zz2), Some(&zz3));

        let initial_id = match start_script {
            Some(query) => new_host
                .find_script(query)
                .map(|r| r.script_id)
                .ok_or_else(|| {
                    EngineError::Runtime(format!(
                        "script {query:?} not found on disc {}",
                        slot.disc_id
                    ))
                })?,
            None => new_host.entry_script_id(),
        };
        std::mem::swap(&mut new_host.diagnostics, &mut self.host.diagnostics);
        new_host.diagnostics.new_disc();
        if let Err(err) = new_vm.start_script(&mut new_host, initial_id) {
            std::mem::swap(&mut new_host.diagnostics, &mut self.host.diagnostics);
            let vm = self.vm.state();
            self.host.diagnostics.script(
                vm.script_id,
                self.host.current_script_stem.as_deref().unwrap_or_default(),
            );
            self.host.diagnostics.position(vm.script_id, vm.pc);
            return Err(err.into());
        }

        self.host = new_host;
        self.vm = new_vm;
        self.active_disc_index = disc_index;
        self.block = RuntimeBlock::Ready;
        self.backlog_open = false;
        self.backlog_scroll = 0;

        // Re-apply carried-over shared SystemSave onto the newly mounted disc!
        self.apply_system_save(system_save);
        Ok(self.host.disc_id().to_string())
    }

    /// Hot-swaps to the next mounted disc (`Disc 1` ↔ `Disc 2`), persisting `system_save`.
    pub fn switch_next_disc(
        &mut self,
        start_script: Option<&str>,
        system_save: &mut SystemSave,
    ) -> Result<String> {
        if self.disc_slots.len() <= 1 {
            return Err(EngineError::Runtime(
                "only one disc is mounted; pass --disc2 to enable disc switching".into(),
            ));
        }
        let next = (self.active_disc_index + 1) % self.disc_slots.len();
        self.switch_disc(next, start_script, system_save)
    }

    pub fn vm(&self) -> &ScriptVm {
        &self.vm
    }

    pub fn vm_mut(&mut self) -> &mut ScriptVm {
        &mut self.vm
    }

    pub fn vm_mut_global_sentinel(&mut self, var_id: u32, value: i32) {
        self.vm.set_var(ogw_script::VarScope::Global, var_id, value);
    }

    pub fn host(&self) -> &SceneHost {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut SceneHost {
        &mut self.host
    }

    pub fn state(&self) -> &SceneState {
        &self.host.state
    }

    pub fn block(&self) -> &RuntimeBlock {
        &self.block
    }

    /// Enables or disables CRI audio header verification during headless smoke tests.
    pub fn set_verify_audio_headers(&mut self, enabled: bool) {
        self.host.verify_audio_headers = enabled;
    }

    /// Feeds live voice PCM RMS (`0.0..=1.0`) from the audio player to blend with `.wav.vol` lip-sync.
    pub fn set_external_voice_rms(&mut self, rms: f32) {
        self.external_voice_rms = rms.clamp(0.0, 1.0);
    }

    /// Returns the most recently reported live voice PCM RMS (`0.0..=1.0`).
    pub fn external_voice_rms(&self) -> f32 {
        self.external_voice_rms
    }

    /// Notifies the runtime whether the audio backend is still actively playing the active voice clip.
    pub fn set_voice_playback_active(&mut self, active: bool) {
        if !active {
            self.host.state.active_voice_label = None;
        }
        if let Some(ref mut dlg) = self.host.state.dialogue {
            if !active && dlg.voice_elapsed_ms > 50.0 {
                dlg.voice_playing = false;
            }
        }
    }

    /// Drains queued `AudioCue` events emitted during script execution.
    pub fn drain_audio_cues(&mut self) -> Vec<AudioCue> {
        std::mem::take(&mut self.host.state.audio_cues)
    }

    /// Jumps cleanly to a script by numeric ID or stem (e.g. `1`, `AKYO_0000A`, `_0000ESS1`).
    pub fn jump_to_script(&mut self, query: &str) -> Result<()> {
        let script_id = self
            .host
            .resolve_script_name(query)
            .ok_or_else(|| EngineError::Runtime(format!("script {query:?} not found")))?;
        self.start_script_id(script_id)
    }

    /// Jumps cleanly to `(script_id, insn_index)` (used by Route Flowchart node jumps).
    pub fn start_script_at_insn(&mut self, script_id: usize, insn_index: usize) -> Result<()> {
        self.start_script_id(script_id)?;
        if insn_index > 0 {
            self.vm.state_mut().pc = insn_index;
            self.host.diagnostics.position(script_id, insn_index);
            let len = self
                .host
                .ir_cache
                .get(&script_id)
                .map_or(0, |s| s.instructions.len());
            if insn_index >= len {
                self.host
                    .on_invalid_target(script_id, insn_index, "script jump", insn_index, len);
            }
        }
        Ok(())
    }

    /// Launches a standalone `.pmf` cutscene (used by the Extras Movie Theater) via the shared
    /// `RuntimeBlock::Movie` pipeline so Desktop `PmfVideoPlayer` or fallback card handles it.
    pub fn launch_standalone_movie(&mut self, filename: String) {
        self.host.state.movie = Some(MovieHandoff {
            filename,
            skippable: true,
        });
        self.movie_elapsed_secs = 0.0;
        self.block = RuntimeBlock::Movie;
    }

    /// Jumps cleanly to `script_id`, resetting transient scene layers, overlays, subsystem visual state,
    /// pending host flags, playback toggles, dialogue, and prompts.
    pub fn start_script_id(&mut self, script_id: usize) -> Result<()> {
        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.live2d_portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.gen3.reset_transient_for_script();
        self.host.state.haganai.aaa_active = false;
        self.host.state.haganai.aaa_slots.clear();
        self.host.state.haganai.aaa_bubbles.clear();
        self.host.state.henneko.manpu_id = None;
        self.host.state.henneko.live2d_interactive_active = false;
        self.host.state.anohana.active_map_pins.clear();
        self.host.state.anohana.active_sprite_slots.clear();
        self.host.state.anohana.current_speaker_name = None;
        self.host.state.toaru.active_actors.clear();
        self.host.state.ookami.actpedia_toast = None;
        self.host.state.ookami.layer_group_stack.clear();
        self.host.state.sos_state = SosState::default();
        self.host.state.sos2_state.active = false;
        self.host.state.sos2_state.active_scene_union = None;
        self.host.state.chapter_title = None;
        self.host.state.location_name = None;
        self.host.state.active_bgm_label = [None, None];
        self.host.state.reset_transient_overlays();
        self.host.state.map_pins.clear();
        self.host.reset_pending_flags();
        self.host.state.portrait_tint = [1.0, 1.0, 1.0];
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
        self.host.state.camera = CameraState::default();
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.movie_elapsed_secs = 0.0;
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        self.host.state.audio_cues.push(AudioCue::StopBgm {
            channel: 0,
            fade_ms: 0,
        });
        self.host.state.audio_cues.push(AudioCue::StopBgm {
            channel: 1,
            fade_ms: 0,
        });
        self.vm.start_script(&mut self.host, script_id)?;
        if self.host.generation == EngineGeneration::Gen1_0 {
            self.host.seed_gen10_inherited_bg(script_id);
        }
        self.block = RuntimeBlock::Ready;
        Ok(())
    }

    /// Performs a full clean reset for a New Game session before launching `script_id`.
    pub fn reset_for_new_game(&mut self, script_id: usize) -> Result<()> {
        self.vm.state_mut().local_vars.clear();
        self.host.state.backlog.clear();
        self.host.state.chapter_title = None;
        self.host.state.location_name = None;
        self.host.state.location_bg_id = None;
        self.host.state.calendar_date = None;
        self.host.state.inventory.clear();
        self.host.state.sos_state = SosState::default();
        self.host.state.sos2_state = Sos2State::default();
        self.host.state.haganai = HaganaiSubsystemState::default();
        self.host.state.ookami = OokamiSubsystemState::default();
        self.host.state.henneko = HennekoSubsystemState::default();
        self.host.state.anohana = AnohanaSubsystemState::default();
        self.host.state.toaru = ToaruSubsystemState::default();
        self.host.state.gen3 = Gen3SubsystemState::default();
        self.host.state.sys_save_flags = [0, 1, 1];
        self.host.state.sys_transition_speed = 1.0;
        self.host.state.last_sys_transition = None;
        self.host.state.active_bgm_label = [None, None];
        self.host.state.last_se_label = None;
        self.host.state.active_voice_label = None;
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.play_time_secs = 0.0;
        self.host.reset_pending_flags();
        self.host.state.reset_transient_overlays();
        self.start_script_id(script_id)
    }

    /// Resets transient per-script VM `local_vars` and Gen 3.0 scene state before launching an
    /// isolated standalone script (used by `ogw-cli audit` so `L[200]` / transient actors never
    /// leak across unrelated scripts while keeping real in-game handoffs intact).
    pub fn reset_for_standalone_script(&mut self, script_id: usize) -> Result<()> {
        self.vm.state_mut().local_vars.clear();
        self.host.state.gen3.reset_transient_for_script();
        self.start_script_id(script_id)
    }

    /// Advances the scene runtime by real frame delta-time `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) -> Result<()> {
        let dt = dt_seconds.clamp(0.0, 0.1);
        self.play_time_secs += f64::from(dt);

        // 1. Interpolate visual layers, screen fade/flash, GPU transitions, color filters, camera, UI window & banner.
        for layer in self.host.state.layers.values_mut() {
            layer.update(dt);
        }
        self.host.state.screen_overlay.update(dt);
        self.host.state.scene_transition.update(dt);
        self.host.state.color_grading.update(dt);
        self.host.state.camera.update(dt);

        if self.host.state.window_fade_speed > 0.0 {
            let target = self.host.state.window_target_alpha;
            let step = self.host.state.window_fade_speed * dt;
            if self.host.state.window_alpha < target {
                self.host.state.window_alpha = (self.host.state.window_alpha + step).min(target);
            } else {
                self.host.state.window_alpha = (self.host.state.window_alpha - step).max(target);
            }
        }

        if self.host.state.banner_remaining_secs > 0.0 {
            self.host.state.banner_remaining_secs =
                (self.host.state.banner_remaining_secs - dt).max(0.0);
            if self.host.state.banner_remaining_secs <= 0.0 {
                self.host.state.banner_text = None;
                self.host.state.banner_texture_key = None;
                self.host.state.banner_texture = None;
            }
        }
        if self.host.state.last_ois_hit_remaining_secs > 0.0 {
            self.host.state.last_ois_hit_remaining_secs =
                (self.host.state.last_ois_hit_remaining_secs - dt).max(0.0);
            if self.host.state.last_ois_hit_remaining_secs <= 0.0 {
                self.host.state.last_ois_hit = None;
            }
        }
        // Tick Gen 2.0c keyword unlock toast & floating AAA bubbles
        if let Some(ref mut toast) = self.host.state.keyword_toast {
            toast.remaining_secs = (toast.remaining_secs - dt).max(0.0);
            if toast.remaining_secs <= 0.0 {
                self.host.state.keyword_toast = None;
            }
        }
        if !self.host.state.haganai.aaa_bubbles.is_empty() {
            let dt_ms = dt * 1000.0;
            for b in &mut self.host.state.haganai.aaa_bubbles {
                b.remaining_ms = (b.remaining_ms - dt_ms).max(0.0);
            }
            self.host
                .state
                .haganai
                .aaa_bubbles
                .retain(|b| b.remaining_ms > 0.0);
        }

        // 2. Update portrait animations & audio-synced lip-sync mouth openness.
        let (speaker_slot, mouth_open) = if let Some(ref dlg) = self.host.state.dialogue {
            (
                dlg.speaker_id,
                dlg.sample_mouth_open(self.external_voice_rms),
            )
        } else {
            (-1, 0.0)
        };
        let visible_count = self
            .host
            .state
            .portraits
            .values()
            .filter(|p| p.visible)
            .count();
        let active_mask = &self.host.state.active_speaker_slots;
        for (&slot, portrait) in self.host.state.portraits.iter_mut() {
            let is_speaking = (!active_mask.is_empty() && active_mask.contains(&slot))
                || (speaker_slot >= 0 && slot == speaker_slot as u16)
                || (speaker_slot < 0
                    && active_mask.is_empty()
                    && visible_count == 1
                    && portrait.visible);
            portrait.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            portrait.update(dt);
        }

        // Update Live2D portrait actors (`OP 1500`) with audio-synced lip-sync (`PARAM_MOUTH_OPEN_Y`).
        let visible_l2d_count = self
            .host
            .state
            .live2d_portraits
            .values()
            .filter(|p| p.visible)
            .count();
        let target_l2d_slot: Option<u32> = if speaker_slot >= 200 {
            Some((speaker_slot - 200) as u32)
        } else if speaker_slot >= 0 {
            Some(speaker_slot as u32)
        } else if let Some(b) = self.host.state.haganai.aaa_bubbles.last() {
            (b.speaker_id >= 0).then_some(b.speaker_id as u32)
        } else {
            None
        };
        let is_gen20c = self.host.generation == EngineGeneration::Gen2_0c;
        let target_char_exists = is_gen20c
            && target_l2d_slot.is_some_and(|tgt| {
                self.host
                    .state
                    .live2d_portraits
                    .values()
                    .any(|p| p.visible && p.character_id == tgt)
            });
        let target_l2d_exists = target_char_exists
            || target_l2d_slot
                .is_some_and(|tgt| self.host.state.live2d_portraits.contains_key(&tgt));
        let mut meshes_evaluated = 0usize;
        for (&slot, actor) in self.host.state.live2d_portraits.iter_mut() {
            let is_speaking = match target_l2d_slot {
                Some(tgt) => {
                    if target_char_exists {
                        actor.visible && actor.character_id == tgt
                    } else {
                        tgt == slot
                            || (visible_l2d_count == 1 && actor.visible && !target_l2d_exists)
                    }
                }
                None => false,
            };
            actor.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            actor.update(dt);
            if actor.visible && self.host.verify_audio_headers {
                meshes_evaluated += actor.evaluate_meshes_virtual().len();
            }
        }
        self.host.state.stats.live2d_meshes_evaluated += meshes_evaluated;

        // Update active MotionPortrait actor (`OP 800..823`) with audio-synced lip-sync.
        if let Some(ref mut mp_actor) = self.host.state.motion_portrait {
            let is_speaking = mouth_open > 0.001 && mp_actor.instance.visible;
            mp_actor.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            mp_actor.update(dt);
            if mp_actor.instance.visible && self.host.verify_audio_headers {
                self.host.state.stats.mp_meshes_evaluated +=
                    mp_actor.evaluate_meshes_virtual().len();
            }
        }

        // Update Gen 3.0 PhyreEngine 3D camera tweens, shake, and `.ags.phyre` skeletal animation.
        if self.host.generation == EngineGeneration::Gen3_0 {
            self.host.state.gen3.update_camera(dt);
            self.host.state.gen3.advance_animations(dt, mouth_open);
        }

        // 3. Advance blocking timers / presentation state.
        match self.block {
            RuntimeBlock::Wait {
                ref mut remaining_secs,
            } => {
                let speed = if self.skip_read_mode { 8.0 } else { 1.0 };
                *remaining_secs = (*remaining_secs - dt * speed).max(0.0);
                if *remaining_secs <= 0.0 {
                    if self.skip_read_mode {
                        for actor in self.host.state.live2d_portraits.values_mut() {
                            actor.finish_position_tween();
                        }
                    }
                    self.block = RuntimeBlock::Ready;
                }
            }
            RuntimeBlock::Dialogue => {
                if let Some(ref mut dlg) = self.host.state.dialogue {
                    dlg.chars_per_second = self.typewriter_chars_per_sec;
                    let should_advance = dlg.update(
                        dt,
                        self.auto_mode,
                        self.skip_read_mode,
                        self.skip_unread,
                        self.auto_delay_secs,
                    );
                    if should_advance {
                        self.block = RuntimeBlock::Ready;
                    }
                } else {
                    self.block = RuntimeBlock::Ready;
                }
            }
            RuntimeBlock::Tsukkomi => {
                let timed_out = if let Some(ref mut tsuk) = self.host.state.tsukkomi {
                    tsuk.remaining_secs = (tsuk.remaining_secs - dt).max(0.0);
                    tsuk.remaining_secs <= 0.0
                } else {
                    false
                };
                if timed_out {
                    self.resolve_tsukkomi(false)?;
                }
            }
            RuntimeBlock::AaaChoice => {
                let timed_out = if let Some(ref mut aaa) = self.host.state.aaa_choice {
                    aaa.remaining_secs = (aaa.remaining_secs - dt).max(0.0);
                    aaa.remaining_secs <= 0.0
                } else {
                    false
                };
                if timed_out {
                    self.resolve_aaa_timeout()?;
                }
            }
            RuntimeBlock::MapSelect => {
                let should_complete = if let Some(sc) = self
                    .host
                    .state
                    .toradora_map
                    .as_mut()
                    .and_then(|m| m.active_scene.as_mut())
                {
                    sc.remaining_secs = (sc.remaining_secs - dt).max(0.0);
                    sc.remaining_secs <= 0.0
                } else {
                    false
                };
                if should_complete {
                    let action = self
                        .host
                        .state
                        .toradora_map
                        .as_mut()
                        .map(|m| m.complete_active_scene())
                        .unwrap_or(ToradoraMapAction::StayInHub);
                    match action {
                        ToradoraMapAction::ExitToScript(stem) => {
                            self.exit_toradora_map_to_script(&stem)?;
                        }
                        ToradoraMapAction::StayInHub => {
                            self.apply_toradora_map_presentation(0)?;
                        }
                    }
                }
            }
            RuntimeBlock::Movie => {
                self.movie_elapsed_secs += dt;
            }
            RuntimeBlock::Ready
            | RuntimeBlock::Choice
            | RuntimeBlock::OisChoice
            | RuntimeBlock::MpTopicMenu
            | RuntimeBlock::DocumentPopup
            | RuntimeBlock::Halted => {}
        }

        // 4. Step the ScriptVm when unblocked until the next interactive yield.
        if self.block == RuntimeBlock::Ready {
            self.step_until_blocked(256)?;
        } else {
            self.host.check_anomalies();
        }

        Ok(())
    }

    /// Steps the VM until it hits a blocking yield (Dialogue, Choice, Wait, Movie, Tsukkomi, Halted).
    pub(super) fn step_until_blocked(&mut self, max_steps: usize) -> Result<()> {
        let result = self.run_until_blocked(max_steps);
        self.host.check_anomalies();
        if let Err(err) = &result {
            self.host
                .diagnostics
                .emit(Severity::Error, Category::Vm, "vm_error", err.to_string());
        }
        result
    }

    fn run_until_blocked(&mut self, max_steps: usize) -> Result<()> {
        for _ in 0..max_steps {
            match self.vm.step(&mut self.host)? {
                VmYield::Continue => {
                    if self.host.take_pending_gen11_clock_end() {
                        let script_id = self.vm.state().script_id;
                        let op_pc = self.vm.state().pc.saturating_sub(1);
                        let result = self.host.next_gen11_clock_result(script_id, op_pc);
                        self.vm.set_var(ogw_script::VarScope::Local, 120, 1);
                        self.vm.set_var(ogw_script::VarScope::Local, 125, result);
                    }
                    for (var_id, value) in self.host.take_pending_local_writes() {
                        self.vm.set_var(ogw_script::VarScope::Local, var_id, value);
                    }
                    if let Some(btd_pres) = self.host.take_pending_sos_btd_menu() {
                        self.host.state.mp_topic_menu = Some(btd_pres);
                        self.block = RuntimeBlock::MpTopicMenu;
                        return Ok(());
                    }
                    if self.host.take_pending_mp_topic_yield() {
                        if let Some(pres) = self.build_mp_topic_presentation() {
                            self.host.state.mp_topic_menu = Some(pres);
                            self.block = RuntimeBlock::MpTopicMenu;
                            return Ok(());
                        }
                    }
                    if self.host.take_pending_toradora_map_commit()
                        && self.try_enter_toradora_map_hub()?
                    {
                        return Ok(());
                    }
                    if self.host.take_pending_document_yield() {
                        self.block = RuntimeBlock::DocumentPopup;
                        return Ok(());
                    }
                    if let Some(wait_ms) = self.host.take_pending_wait_ms() {
                        if wait_ms > 0 {
                            self.block = RuntimeBlock::Wait {
                                remaining_secs: wait_ms as f32 / 1000.0,
                            };
                            return Ok(());
                        }
                    }
                    if let Some((prompt, title, var_expr)) = self.host.pending_gen3_route_ui.take()
                    {
                        // Verified `APR_NONE0000` `OP 721` contract: `0` = Yes (proceed), `1` = No (cancel).
                        self.host.active_gen3_route_ui_var = Some(var_expr);
                        let yes_label = if title.trim().is_empty() {
                            "Yes".to_string()
                        } else {
                            format!("Yes ({})", title.trim())
                        };
                        let no_label = "No".to_string();
                        self.host.state.choice = Some(ChoicePresentation {
                            script_id: self.vm.state().script_id,
                            insn_index: self.vm.state().pc.saturating_sub(1),
                            global_choice_id: None,
                            is_debug_menu: false,
                            options: vec![
                                ChoiceItemView {
                                    index: 0,
                                    text: yes_label,
                                    target_insn: 0,
                                    visited: false,
                                    enabled: true,
                                },
                                ChoiceItemView {
                                    index: 1,
                                    text: no_label,
                                    target_insn: 0,
                                    visited: false,
                                    enabled: true,
                                },
                            ],
                            cancel_option: None,
                            selected: 0,
                        });
                        if !prompt.trim().is_empty() {
                            self.host.state.banner_text = Some(prompt);
                            self.host.state.banner_remaining_secs = 3.0;
                        }
                        self.block = RuntimeBlock::Choice;
                        return Ok(());
                    }
                    continue;
                }
                VmYield::Wait { duration_ms } => {
                    if duration_ms > 0 {
                        self.block = RuntimeBlock::Wait {
                            remaining_secs: duration_ms as f32 / 1000.0,
                        };
                        return Ok(());
                    }
                }
                VmYield::Dialogue {
                    script_id,
                    insn_index,
                    global_msg_id,
                    already_read,
                    voice_id,
                    speaker_id,
                    line,
                    auto_wait_ms,
                    is_notice,
                } => {
                    let speaker_name = self.host.resolve_speaker_name(speaker_id, &line);
                    let pending_voice_name = self.host.take_pending_loose_voice_name();
                    let vp_entry = if voice_id >= 0 {
                        let entry = self.host.lookup_voicepack_entry(script_id, insn_index);
                        if entry
                            .as_ref()
                            .is_some_and(|e| !e.steps.is_empty() && e.duration_ms > 0)
                        {
                            self.host.state.stats.voicepack_entries_synced += 1;
                        } else if !is_silence_only_dialogue(&line) {
                            self.host.diagnostics.emit(
                                Severity::Warn,
                                Category::Audio,
                                "missing_lip_sync",
                                format!("Voice {voice_id} has no lip envelope"),
                            );
                        }
                        if self.host.verify_audio_headers {
                            match self.host.inspect_voice_header(voice_id as u32) {
                                Ok(Some(_)) => self.host.state.stats.voice_headers_ok += 1,
                                Ok(None) => self.host.missing(
                                    Category::Audio,
                                    format!("Voice bank or clip {voice_id} not found"),
                                ),
                                Err(err) => {
                                    self.host.resolution_error(
                                        Category::Audio,
                                        format!("Voice id={voice_id}: {err}"),
                                    );
                                }
                            }
                        }
                        self.host.state.audio_cues.push(AudioCue::PlayVoice {
                            voice_id: voice_id as u32,
                            script_id,
                            insn_index,
                            lip_sync: entry.clone(),
                        });
                        entry
                    } else if let Some(loose_env) = self.host.take_pending_loose_voice_lip_sync() {
                        Some(loose_env)
                    } else if pending_voice_name.is_some() {
                        None
                    } else {
                        self.host.state.audio_cues.push(AudioCue::StopVoice);
                        None
                    };

                    self.host.state.backlog.push_back(BacklogEntry {
                        script_id,
                        insn_index,
                        speaker: speaker_name.clone(),
                        line: line.clone(),
                        voice_id,
                        voice_name: pending_voice_name.clone(),
                        voice_volume: 1.0,
                    });
                    while self.host.state.backlog.len() > MAX_BACKLOG_ENTRIES {
                        self.host.state.backlog.pop_front();
                    }

                    let mut dlg = DialoguePresentation::new(
                        script_id,
                        insn_index,
                        global_msg_id,
                        already_read,
                        voice_id,
                        speaker_id,
                        speaker_name,
                        line,
                        auto_wait_ms,
                        is_notice,
                        vp_entry,
                    );
                    if pending_voice_name.is_some() {
                        dlg.voice_playing = true;
                    }
                    dlg.chars_per_second = self.typewriter_chars_per_sec;
                    if self.typewriter_chars_per_sec >= 220.0 {
                        dlg.reveal_all();
                    }
                    self.host.state.dialogue = Some(dlg);
                    if self.host.generation == EngineGeneration::Gen3_0 && speaker_id >= 0 {
                        if let Some(&sprite_idx) =
                            self.host.state.gen3.slot_sprites.get(&(speaker_id as u16))
                        {
                            self.host.apply_gen3_window_face_for_sprite(sprite_idx);
                        }
                    }
                    self.block = RuntimeBlock::Dialogue;
                    return Ok(());
                }
                VmYield::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                } => {
                    let visited = global_choice_id
                        .and_then(|cid| self.vm.state().visited_choices.get(&cid))
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<ChoiceItemView> = options
                        .into_iter()
                        .enumerate()
                        .map(|(i, opt)| {
                            let enabled = opt
                                .condition
                                .as_deref()
                                .map(|c| self.vm.eval_choice_condition(c))
                                .unwrap_or(true);
                            ChoiceItemView {
                                index: i,
                                text: clean_choice_label(&opt),
                                target_insn: opt.target_insn,
                                visited: visited.contains(&i),
                                enabled,
                            }
                        })
                        .collect();
                    let cancel_idx = items.len();
                    let cancel_view = cancel_option.map(|c| ChoiceItemView {
                        index: cancel_idx,
                        text: clean_choice_label(&c),
                        target_insn: c.target_insn,
                        visited: visited.contains(&cancel_idx),
                        enabled: true,
                    });
                    let selected = items.iter().position(|o| o.enabled).unwrap_or(0);
                    self.host.state.choice = Some(ChoicePresentation {
                        script_id,
                        insn_index,
                        global_choice_id,
                        is_debug_menu,
                        options: items,
                        cancel_option: cancel_view,
                        selected,
                    });
                    self.block = RuntimeBlock::Choice;
                    return Ok(());
                }
                VmYield::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                } => {
                    let visited = global_choice_id
                        .and_then(|cid| self.vm.state().visited_choices.get(&cid))
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<OisChoiceItemView> = options
                        .into_iter()
                        .enumerate()
                        .map(|(i, opt): (usize, OisChoiceOption)| OisChoiceItemView {
                            index: i,
                            icon_id: opt.icon_id,
                            style: opt.style,
                            target_insn: opt.target_insn,
                            visited: visited.contains(&i),
                        })
                        .collect();
                    self.host.state.ois_active = true;
                    self.host.state.ois_choice = Some(OisChoicePresentation {
                        script_id,
                        insn_index,
                        global_choice_id,
                        options: items,
                        selected: 0,
                    });
                    self.block = RuntimeBlock::OisChoice;
                    return Ok(());
                }
                VmYield::OisTsukkomi {
                    kind,
                    cutin_id,
                    target_hit,
                    target_miss,
                    timeout_ms,
                    rect,
                } => {
                    let (cutin_texture, cutin_asset_path) = match self
                        .host
                        .assets
                        .resolve_tukkomi_gim(&mut self.host.vfs, cutin_id)
                    {
                        Ok(Some(asset)) => {
                            self.host.state.stats.tukkomi_resolved += 1;
                            (Some(asset.layers), Some(asset.path))
                        }
                        Ok(None) => {
                            self.host.missing(
                                Category::Asset,
                                format!("Tukkomi cutin={cutin_id} not found"),
                            );
                            (None, None)
                        }
                        Err(err) => {
                            self.host.resolution_error(
                                Category::Asset,
                                format!("Tukkomi cutin={cutin_id}: {err}"),
                            );
                            (None, None)
                        }
                    };
                    let timeout_secs = (timeout_ms.max(1500) as f32) / 1000.0;
                    self.host.state.tsukkomi = Some(TsukkomiPresentation {
                        kind,
                        cutin_id,
                        target_hit,
                        target_miss,
                        timeout_secs,
                        remaining_secs: timeout_secs,
                        rect,
                        cutin_texture,
                        cutin_asset_path,
                    });
                    self.block = RuntimeBlock::Tsukkomi;
                    return Ok(());
                }
                VmYield::Sos2TopicMenu { groups, .. } => {
                    let pres = build_sos2_topic_presentation(&groups, &self.host.state.sos2_state);
                    if !pres.slots.is_empty() {
                        self.host.state.sos2_state.active = true;
                        self.host.state.mp_topic_menu = Some(pres);
                        self.block = RuntimeBlock::MpTopicMenu;
                        return Ok(());
                    }
                    self.vm.choose(0)?;
                }
                VmYield::MapSelect {
                    map_id, hide_flags, ..
                } => {
                    let places = self
                        .host
                        .tables
                        .map_csvs
                        .get(&map_id)
                        .map(|m| {
                            m.visible_places(&hide_flags)
                                .into_iter()
                                .map(|(raw_index, p)| MapSelectPlaceView {
                                    raw_index,
                                    map_name: p.map_name.clone(),
                                    place_name: p.place_name.clone(),
                                    x: p.x,
                                    y: p.y,
                                    script_stem: p.script_stem.clone(),
                                    chara_image: p.chara_image.clone(),
                                    scale: p.scale,
                                    target_script_id: None,
                                    place_id: None,
                                    event_key: None,
                                    is_jump: false,
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    self.host.state.map_select = Some(MapSelectPresentation {
                        map_id,
                        hide_flags,
                        places,
                        selected: 0,
                        toradora_hub: None,
                    });
                    self.block = RuntimeBlock::MapSelect;
                    return Ok(());
                }
                VmYield::HennekoMapSelect { entries, .. } => {
                    let places = entries
                        .into_iter()
                        .enumerate()
                        .map(|(raw_index, (target_sid, place_id, _icon))| {
                            let place_name = self
                                .host
                                .tables
                                .henneko_map_select
                                .as_ref()
                                .and_then(|t| {
                                    t.places
                                        .iter()
                                        .find(|p| p.data_id == place_id as u32)
                                        .map(|p| p.name.clone())
                                })
                                .unwrap_or_else(|| format!("place:{place_id}"));
                            let script_stem = (target_sid >= 0)
                                .then(|| {
                                    self.host
                                        .resolved_scripts
                                        .get(target_sid as usize)
                                        .map(|r| r.stem.clone())
                                })
                                .flatten()
                                .unwrap_or_default();
                            MapSelectPlaceView {
                                raw_index,
                                map_name: String::new(),
                                place_name,
                                x: 0,
                                y: 0,
                                script_stem,
                                chara_image: String::new(),
                                scale: 1.0,
                                target_script_id: (target_sid >= 0).then_some(target_sid as usize),
                                place_id: Some(place_id),
                                event_key: None,
                                is_jump: false,
                            }
                        })
                        .collect();
                    self.host.state.map_select = Some(MapSelectPresentation {
                        map_id: self
                            .host
                            .state
                            .chapter_title
                            .clone()
                            .unwrap_or_else(|| "MAP".into()),
                        hide_flags: Vec::new(),
                        places,
                        selected: 0,
                        toradora_hub: None,
                    });
                    self.block = RuntimeBlock::MapSelect;
                    return Ok(());
                }
                VmYield::AaaDialogue { .. } => {
                    // Non-blocking floating bubble already pushed via `on_aaa_dialogue`; keep stepping.
                    continue;
                }
                VmYield::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                } => {
                    let timeout_secs = 12.0f32;
                    self.host.state.aaa_choice = Some(AaaChoicePresentation {
                        script_id,
                        insn_index,
                        options,
                        default_target,
                        targets,
                        mode,
                        flag,
                        voice_id,
                        selected: 0,
                        timeout_secs,
                        remaining_secs: timeout_secs,
                    });
                    self.block = RuntimeBlock::AaaChoice;
                    return Ok(());
                }
                VmYield::Movie {
                    filename,
                    skippable,
                } => {
                    self.host.state.movie = Some(MovieHandoff {
                        filename,
                        skippable,
                    });
                    self.movie_elapsed_secs = 0.0;
                    self.block = RuntimeBlock::Movie;
                    return Ok(());
                }
                VmYield::Halted => {
                    self.block = RuntimeBlock::Halted;
                    return Ok(());
                }
                VmYield::StepLimitReached => return Ok(()),
            }
        }
        Ok(())
    }

    /// Enters a Gen 1.1 (*Toradora! Portable!*) interactive town-map hub when the current
    /// script ships a companion `_<stem>.csv` beside its `.obj(.gz)`. Returns `Ok(false)`
    /// when no hub CSV exists so non-hub `OP 1100` pin overlays remain untouched.
    pub(super) fn try_enter_toradora_map_hub(&mut self) -> Result<bool> {
        let script_id = self.vm.state().script_id;
        let Some((stem, obj_path)) = self
            .host
            .resolved_scripts()
            .get(script_id)
            .map(|r| (r.stem.clone(), r.obj_entry.path.clone()))
        else {
            return Ok(false);
        };
        let Some(csv_bytes) = self.host.assets.read_script_sibling_bytes(
            &mut self.host.vfs,
            &obj_path,
            &format!("{stem}.csv"),
        )?
        else {
            return Ok(false);
        };
        let csv = TownMapCsv::parse(&csv_bytes);
        let map_state = ToradoraTownMapState::new(
            stem,
            obj_path,
            csv,
            &self.host.toradora_disabled_events,
            self.host.toradora_spawn_override.as_ref(),
        );
        self.host.state.toradora_map = Some(map_state);
        self.apply_toradora_map_presentation(0)?;
        Ok(true)
    }

    /// Reloads the `MAP*_*B` background (`LayerSlot::Background`) and `MAP*_*F` foreground
    /// (`LayerSlot::CutIn`) GIM layers and `location_name` for `zone` inside an active hub.
    pub(super) fn refresh_toradora_map_zone_layers(&mut self, zone: &str) {
        let Some((obj_path, script_stem, bg_stem, fg_stem)) =
            self.host.state.toradora_map.as_ref().map(|m| {
                let (bg, fg) = m.zone_gim_stems(zone);
                (m.obj_path.clone(), m.script_stem.clone(), bg, fg)
            })
        else {
            return;
        };
        let apply_slot = |host: &mut SceneHost, slot: LayerSlot, gim_stem: Option<String>| {
            let Some(stem) = gim_stem else {
                host.state.layers.remove(&slot);
                return;
            };
            let asset = host
                .assets
                .resolve_script_local_gim(&mut host.vfs, &obj_path, &script_stem, &stem)
                .ok()
                .flatten();
            if let Some(resolved) = asset {
                let cmd = LayerImageCmd {
                    layer: slot,
                    image_id: 0,
                    alpha_from: 255,
                    alpha_to: 255,
                    duration_ms: 0,
                    mode: 0,
                    scale_pct: 100,
                };
                host.state
                    .layers
                    .insert(slot, VisualLayerState::from_cmd(&cmd, Some(resolved)));
            } else {
                host.state.layers.remove(&slot);
            }
        };
        apply_slot(&mut self.host, LayerSlot::Background, bg_stem);
        apply_slot(&mut self.host, LayerSlot::CutIn, fg_stem);
        self.host.state.location_name = (!zone.is_empty()).then(|| zone.to_string());
    }

    /// Synchronizes scene layers, clears fades/portraits/dialogue, rebuilds `map_select`, and
    /// blocks in `RuntimeBlock::MapSelect` for the active Gen 1.1 town-map hub.
    pub(super) fn apply_toradora_map_presentation(&mut self, selected_hint: usize) -> Result<()> {
        let Some(map) = self.host.state.toradora_map.as_ref() else {
            return Ok(());
        };
        let current_zone = map.current_zone.clone();
        let tables = &self.host.tables;
        let resolved = &self.host.resolved_scripts;
        let pres = map.build_map_select_presentation(selected_hint, |stem| {
            let trimmed = stem.trim();
            if trimmed.is_empty() {
                return None;
            }
            let find = |q: &str| {
                let cleaned = q
                    .trim()
                    .strip_suffix(".dat")
                    .or_else(|| q.trim().strip_suffix(".DAT"))
                    .unwrap_or(q.trim());
                let entry = tables
                    .script_list
                    .find(q)
                    .or_else(|| tables.script_list.find(cleaned))?;
                resolved.get(entry.script_id).map(|r| r.script_id)
            };
            find(trimmed)
                .or_else(|| find(&format!("_{trimmed}")))
                .or_else(|| trimmed.strip_prefix('_').and_then(find))
        });

        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.dialogue = None;
        self.host.state.map_overlay_active = false;
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.refresh_toradora_map_zone_layers(&current_zone);
        self.host.state.map_select = Some(pres);
        self.block = RuntimeBlock::MapSelect;
        Ok(())
    }

    /// Updates the previewed zone artwork when moving selection across zones during exploration.
    pub fn sync_toradora_map_preview_zone(&mut self) {
        let Some(target_zone) = self
            .host
            .state
            .toradora_map
            .as_ref()
            .filter(|m| m.active_scene.is_none())
            .and_then(|m| {
                let ms = self.host.state.map_select.as_ref()?;
                let place = ms.places.get(ms.selected)?;
                if !place.map_name.is_empty() && place.map_name != m.current_zone {
                    Some(place.map_name.clone())
                } else {
                    None
                }
            })
        else {
            return;
        };
        if let Some(ref mut map) = self.host.state.toradora_map {
            map.current_zone = target_zone.clone();
        }
        if let Some(ref mut ms) = self.host.state.map_select {
            if let Some(ref mut hub) = ms.toradora_hub {
                hub.current_zone = target_zone.clone();
            }
        }
        self.refresh_toradora_map_zone_layers(&target_zone);
    }

    /// Exits an active Gen 1.1 town-map hub into `script_stem`, preserving `local_vars`,
    /// `calendar_date`, `inventory`, `backlog`, `auto_mode`, and `skip_read_mode`.
    pub(super) fn exit_toradora_map_to_script(&mut self, script_stem: &str) -> Result<()> {
        let Some(target_sid) = self.host.find_script_flexible(script_stem) else {
            self.host.diagnostics.emit(
                Severity::Error,
                Category::Vm,
                "invalid_script",
                format!("Town map exit script {script_stem:?} not found"),
            );
            return Ok(());
        };
        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.dialogue = None;
        self.host.state.toradora_map = None;
        self.host.state.map_select = None;
        self.host.state.map_overlay_active = false;
        self.host.state.map_pins.clear();
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.reset_pending_flags();
        self.vm.start_script(&mut self.host, target_sid)?;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Handles player selection / advance inside an active Gen 1.1 town-map hub.
    pub(super) fn select_toradora_map_place(&mut self, visible_index: usize) -> Result<()> {
        let in_active_scene = self
            .host
            .state
            .toradora_map
            .as_ref()
            .is_some_and(|m| m.active_scene.is_some());
        let action = if in_active_scene {
            self.host
                .state
                .toradora_map
                .as_mut()
                .map(|m| m.complete_active_scene())
                .unwrap_or(ToradoraMapAction::StayInHub)
        } else {
            let Some(event_key) = self
                .host
                .state
                .map_select
                .as_ref()
                .and_then(|m| m.places.get(visible_index))
                .and_then(|p| p.event_key.clone())
            else {
                return Ok(());
            };
            self.host
                .state
                .toradora_map
                .as_mut()
                .map(|m| m.trigger_event(&event_key))
                .unwrap_or(ToradoraMapAction::StayInHub)
        };
        match action {
            ToradoraMapAction::ExitToScript(stem) => self.exit_toradora_map_to_script(&stem),
            ToradoraMapAction::StayInHub => self.apply_toradora_map_presentation(0),
        }
    }
}
