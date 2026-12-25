use crate::portrait::MpTopicSlot;
use crate::save::HaganaiAaaSlotBinding;
use crate::save::Sos2State;
use ogw_gfx::DecodedGim;
use ogw_motionportrait::MpEmotionLevel;
use ogw_script::AaaChoiceEntry;
use ogw_script::ChoiceOption;
use ogw_script::DialogueLine;
use ogw_script::Sos2TopicGroup;
use ogw_script::TextSegment;
use ogw_script::TopicMenuOption;
use ogw_script::VoicePackEntry;
use serde::Deserialize;
use serde::Serialize;
use std::sync::Arc;

/// Active dialogue box presentation state with typewriter reveal, auto-advance, and lip-sync.
#[derive(Debug, Clone)]
pub struct DialoguePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_msg_id: Option<usize>,
    pub already_read: bool,
    pub voice_id: i16,
    pub speaker_id: i16,
    pub speaker_name: Option<String>,
    pub line: DialogueLine,
    pub is_notice: bool,
    pub auto_wait_ms: Option<u32>,
    pub total_chars: usize,
    pub revealed_chars: usize,
    pub chars_per_second: f32,
    char_accum: f32,
    auto_elapsed_secs: f32,
    skip_elapsed_secs: f32,
    pub voicepack_entry: Option<VoicePackEntry>,
    pub voice_elapsed_ms: f32,
    pub voice_playing: bool,
}

impl DialoguePresentation {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        script_id: usize,
        insn_index: usize,
        global_msg_id: Option<usize>,
        already_read: bool,
        voice_id: i16,
        speaker_id: i16,
        speaker_name: Option<String>,
        line: DialogueLine,
        auto_wait_ms: Option<u32>,
        is_notice: bool,
        voicepack_entry: Option<VoicePackEntry>,
    ) -> Self {
        let total_chars = count_visible_chars(&line);
        let voice_playing = voice_id >= 0;
        Self {
            script_id,
            insn_index,
            global_msg_id,
            already_read,
            voice_id,
            speaker_id,
            speaker_name,
            line,
            is_notice,
            auto_wait_ms,
            total_chars,
            revealed_chars: 0,
            chars_per_second: 48.0,
            char_accum: 0.0,
            auto_elapsed_secs: 0.0,
            skip_elapsed_secs: 0.0,
            voicepack_entry,
            voice_elapsed_ms: 0.0,
            voice_playing,
        }
    }

    pub fn is_typewriter_complete(&self) -> bool {
        self.revealed_chars >= self.total_chars
    }

    pub fn reveal_all(&mut self) {
        self.revealed_chars = self.total_chars;
    }

    /// Evaluates lip-sync mouth openness (`0.0..=1.0`) from the companion `VoicePack` `.wav.vol`
    /// envelope, blended with optional live PCM RMS amplitude from the audio player.
    pub fn sample_mouth_open(&self, external_rms: f32) -> f32 {
        let vol_mouth = self
            .voicepack_entry
            .as_ref()
            .map(|e| e.sample_mouth_open(self.voice_elapsed_ms.max(0.0) as u32))
            .unwrap_or(0.0);
        let rms_mouth = (external_rms * 3.0).clamp(0.0, 1.0);
        vol_mouth.max(rms_mouth)
    }

    /// Advances typewriter reveal, voice lip-sync clock, and auto/skip timers.
    /// Returns `true` when Auto mode, script `mode == 2`, or Skip mode triggers automatic advance.
    pub fn update(
        &mut self,
        dt_seconds: f32,
        auto_mode: bool,
        skip_read_mode: bool,
        skip_unread: bool,
        auto_delay_secs: f32,
    ) -> bool {
        let dt = dt_seconds.max(0.0);
        if self.voice_playing {
            self.voice_elapsed_ms += dt * 1000.0;
            if let Some(ref vp) = self.voicepack_entry {
                if vp.duration_ms > 0 && self.voice_elapsed_ms >= vp.duration_ms as f32 {
                    self.voice_playing = false;
                }
            }
        }

        // Skip mode immediately reveals already-read lines (or all lines when `skip_unread == true`).
        if skip_read_mode && (self.already_read || skip_unread) {
            self.reveal_all();
            self.skip_elapsed_secs += dt;
            return self.skip_elapsed_secs >= 0.05;
        }

        if !self.is_typewriter_complete() {
            if self.chars_per_second >= 220.0 {
                self.reveal_all();
            } else {
                self.char_accum += dt * self.chars_per_second;
                let step = self.char_accum.floor() as usize;
                if step > 0 {
                    self.char_accum -= step as f32;
                    self.revealed_chars = (self.revealed_chars + step).min(self.total_chars);
                }
            }
            return false;
        }

        // Script-explicit auto-advance (`mode == 2` with `auto_wait_ms`)
        if let Some(wait_ms) = self.auto_wait_ms {
            self.auto_elapsed_secs += dt;
            return self.auto_elapsed_secs >= (wait_ms as f32 / 1000.0);
        }

        // User-toggled Auto mode: wait for voice clip (if any) + `auto_delay_secs`
        if auto_mode && !self.voice_playing {
            self.auto_elapsed_secs += dt;
            return self.auto_elapsed_secs >= auto_delay_secs;
        }

        false
    }
}

/// Returns `true` when `line` contains only silence/ellipsis/punctuation/quotes/whitespace
/// and no spoken alphanumeric, kana, or CJK characters (e.g. `"「……」"`).
pub(crate) fn is_silence_only_dialogue(line: &DialogueLine) -> bool {
    let mut saw_char = false;
    for seg in &line.segments {
        let text = match seg {
            TextSegment::Text(t) => t.as_str(),
            TextSegment::Ruby { base, .. } => base.as_str(),
            TextSegment::Tag { content, .. } => content.as_str(),
            TextSegment::LineBreak
            | TextSegment::Pause { .. }
            | TextSegment::VoiceSync { .. }
            | TextSegment::Color { .. } => continue,
        };
        for ch in text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            saw_char = true;
            if is_spoken_char(ch) {
                return false;
            }
        }
    }
    saw_char
}

fn is_spoken_char(ch: char) -> bool {
    if ch.is_ascii_alphanumeric() {
        return true;
    }
    matches!(
        ch as u32,
        0x3041..=0x309F // Hiragana
            | 0x30A1..=0x30FA // Katakana (excludes middle dot ・ and prolonged ー)
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFF10..=0xFF19 // Fullwidth digits
            | 0xFF21..=0xFF3A // Fullwidth uppercase
            | 0xFF41..=0xFF5A // Fullwidth lowercase
            | 0xFF66..=0xFF9F // Halfwidth Katakana
    )
}

/// Counts visible glyph units across a `DialogueLine` for typewriter character reveal.
pub fn count_visible_chars(line: &DialogueLine) -> usize {
    line.segments
        .iter()
        .map(|seg| match seg {
            TextSegment::Text(t) => t.chars().count(),
            TextSegment::Ruby { base, .. } => base.chars().count(),
            TextSegment::Tag { content, .. } => content.chars().count(),
            TextSegment::LineBreak
            | TextSegment::Pause { .. }
            | TextSegment::VoiceSync { .. }
            | TextSegment::Color { .. } => 0,
        })
        .sum()
}

/// Interactive choice item presented to the UI, annotated with `zz2.tmp` visited status.
#[derive(Debug, Clone)]
pub struct ChoiceItemView {
    pub index: usize,
    pub text: String,
    pub target_insn: u32,
    pub visited: bool,
    pub enabled: bool,
}

/// Active choice menu presentation (`OP 103` / `OP 105`).
#[derive(Debug, Clone)]
pub struct ChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_choice_id: Option<usize>,
    pub is_debug_menu: bool,
    pub options: Vec<ChoiceItemView>,
    pub cancel_option: Option<ChoiceItemView>,
    pub selected: usize,
}

/// Active Oreimo O.I.S. icon choice presentation (`OP 1301`).
#[derive(Debug, Clone)]
pub struct OisChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_choice_id: Option<usize>,
    pub options: Vec<OisChoiceItemView>,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct OisChoiceItemView {
    pub index: usize,
    pub icon_id: u32,
    pub style: u32,
    pub target_insn: u32,
    pub visited: bool,
}

/// Active timed Oreimo Tsukkomi prompt (`OP 1400`).
#[derive(Debug, Clone)]
pub struct TsukkomiPresentation {
    pub kind: u32,
    pub cutin_id: u32,
    pub target_hit: usize,
    pub target_miss: usize,
    pub timeout_secs: f32,
    pub remaining_secs: f32,
    /// Interactive hit rectangle `[x, y, w, h]` in virtual `480×272` PSP space.
    pub rect: [i32; 4],
    pub cutin_texture: Option<Arc<Vec<DecodedGim>>>,
    pub cutin_asset_path: Option<String>,
}

/// Active full-screen Sony PSP `.pmf` movie handoff state (`OP 706`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieHandoff {
    pub filename: String,
    pub skippable: bool,
}

/// Dispatch strategy backing an active [`MpTopicPresentation`] interactive topic menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopicMenuDispatch {
    /// Toradora! Portable! (Gen 1.1) `OP 803` + `mptable.dat` emotion target lookup.
    ToradoraMp,
    /// *Suzumiya Haruhi no Yakusoku* (Gen 1.0) `0x20` S.O.S. `BTD\0` topic menu -> script jump + mood delta.
    YakusokuSos {
        /// Parallel to `slots[topic_idx].options[opt_idx]`: `(target_script, mood_deltas)`.
        targets: Vec<Vec<(String, [i8; 4])>>,
    },
    /// *Suzumiya Haruhi no Tsuisou* (Gen 2.0b) `OP 1700` S.O.S. II topic menu -> `ScriptVm::choose(flat_index)`.
    TsuisouSos2 {
        /// Parallel to `slots[topic_idx].options[opt_idx]`: flat option index into `PendingBranch::Sos2TopicMenu`.
        flat_indices: Vec<Vec<usize>>,
    },
}

/// Active MotionPortrait / S.O.S. / S.O.S. II interactive conversation topic menu:
/// - Toradora! Portable! `OP 803` / `OP 804` backed by `mptable.dat`
/// - *Haruhi no Yakusoku* `0x20` S.O.S. backed by `data/mp/*.btd`
/// - *Haruhi no Tsuisou* `OP 1700` S.O.S. II multi-group topic menu
#[derive(Debug, Clone)]
pub struct MpTopicPresentation {
    pub character_key: String,
    pub emotion_level: MpEmotionLevel,
    pub emotion_state_index: usize,
    pub custom_header: Option<String>,
    pub dispatch: TopicMenuDispatch,
    pub slots: Vec<MpTopicSlot>,
    pub selected_topic: usize,
    /// When `Some(idx)`, shows the intensity/dialogue options of `slots[idx]`;
    /// when `None`, shows the top-level topic cards.
    pub expanded_topic: Option<usize>,
    pub selected_option: usize,
}

impl MpTopicPresentation {
    pub fn header_label(&self) -> &str {
        self.custom_header
            .as_deref()
            .unwrap_or_else(|| self.emotion_level.label())
    }
}

/// Result of hit-testing a virtual `480×272` pointer/touch coordinate against Live2D `hit*.txt` masks.
#[derive(Debug, Clone, PartialEq)]
pub struct Live2dHitResult {
    pub slot: u32,
    pub character_id: u32,
    pub mask_name: String,
    pub zone_index: usize,
    pub u: f32,
    pub v: f32,
}

/// Audio cue emitted by `SceneRuntime` for live playback in `ogw-desktop` (or inspection in `ogw-cli`).
#[derive(Debug, Clone)]
pub enum AudioCue {
    PlayBgm {
        channel: u8,
        track_id: u32,
        volume: f32,
        fade_ms: u32,
    },
    StopBgm {
        channel: u8,
        fade_ms: u32,
    },
    PlaySe {
        se_id: u32,
        volume: f32,
    },
    StopSe {
        fade_ms: u32,
    },
    PlayVoice {
        voice_id: u32,
        script_id: usize,
        insn_index: usize,
        lip_sync: Option<VoicePackEntry>,
    },
    /// Gen 1.0 loose-file BGM cue (`sound/bgm/<name>.adx`).
    PlayNamedBgm {
        path: String,
        volume: f32,
        fade_ms: u32,
    },
    /// Gen 1.0 loose-file SE cue (`sound/se/**/<name>.adx`).
    PlayNamedSe {
        path: String,
        volume: f32,
    },
    /// Gen 1.0 loose-file voice cue (`sound/voice/<name>.dat` with 60 Hz lip-sync envelope).
    PlayNamedVoice {
        path: String,
        lip_sync: Option<VoicePackEntry>,
    },
    StopVoice,
}

/// Metadata enabling the specialized Gen 1.1 (*Toradora! Portable!*) town-map hub UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToradoraMapSelectMeta {
    pub current_zone: String,
    pub trigger_scene_title: Option<String>,
    pub trigger_scene_actors: String,
}

/// Single visible destination pin inside a Gen 2.0c `OP 1005`, Gen 2.2 `OP 1003`, or Gen 1.1 town-map hub.
#[derive(Debug, Clone, PartialEq)]
pub struct MapSelectPlaceView {
    /// Original 0-based `SET_PLACE` index in `map*.csv` (or entry index in Gen 2.2 `OP 1003` / hub CSV).
    pub raw_index: usize,
    pub map_name: String,
    pub place_name: String,
    pub x: i32,
    pub y: i32,
    pub script_stem: String,
    pub chara_image: String,
    pub scale: f32,
    /// Populated on Gen 2.2 (*Henneko*) `OP 1003` and Gen 1.1 town-map hubs with resolved target script IDs.
    pub target_script_id: Option<usize>,
    /// Populated on Gen 2.2 (*Henneko*) `OP 1003` (`sharing_data.csv` `data_id`).
    pub place_id: Option<i32>,
    /// Populated on Gen 1.1 (*Toradora! Portable!*) town-map hubs (`TownMapEvent::name`).
    pub event_key: Option<String>,
    /// `true` for Gen 1.1 zone-transition (`JUMP`-only) pins so exploration prioritizes story events.
    pub is_jump: bool,
}

/// Active Gen 2.0c `OP 1005`, Gen 2.2 `OP 1003`, or Gen 1.1 town-map selection overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct MapSelectPresentation {
    pub map_id: String,
    pub hide_flags: Vec<u32>,
    pub places: Vec<MapSelectPlaceView>,
    pub selected: usize,
    pub toradora_hub: Option<ToradoraMapSelectMeta>,
}

/// Active Gen 2.0c `OP 1010` Neighbor's Club `AAA` real-time choice prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct AaaChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub options: Vec<AaaChoiceEntry>,
    pub default_target: usize,
    pub targets: Vec<usize>,
    pub mode: u32,
    pub flag: u32,
    pub voice_id: u32,
    pub selected: usize,
    pub timeout_secs: f32,
    pub remaining_secs: f32,
}

/// Transient toast notification displayed when Gen 2.0c `OP 1004` unlocks a keyword.
#[derive(Debug, Clone, PartialEq)]
pub struct HaganaiKeywordToast {
    pub keyword_id: u32,
    pub symbol: String,
    pub display_name: String,
    pub remaining_secs: f32,
}

/// Current blocking presentation state of `SceneRuntime`.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeBlock {
    Ready,
    Wait {
        remaining_secs: f32,
    },
    Dialogue,
    Choice,
    OisChoice,
    Tsukkomi,
    /// Toradora! Portable! `OP 803` / `OP 804` MotionPortrait topic & intensity selector.
    MpTopicMenu,
    /// Oreimo `OP 1600` (Clue/Chat) or `OP 1700` (Mail/BBS) document popup waiting confirmation.
    DocumentPopup,
    /// Gen 2.0c (*Haganai Portable*) `OP 1005` interactive destination map selector.
    MapSelect,
    /// Gen 2.0c (*Haganai Portable*) `OP 1010` Neighbor's Club `AAA` timed choice prompt.
    AaaChoice,
    Movie,
    Halted,
}

/// Telemetry collected by `SceneHost` for headless smoke testing & asset verification.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetResolutionStats {
    pub bg_resolved: usize,
    pub cg_resolved: usize,
    pub cutin_resolved: usize,
    pub effect_resolved: usize,
    pub portrait_resolved: usize,
    pub tukkomi_resolved: usize,
    pub live2d_models_loaded: usize,
    pub live2d_motions_loaded: usize,
    pub live2d_textures_loaded: usize,
    pub live2d_commands_handled: usize,
    pub live2d_meshes_evaluated: usize,
    pub mp_models_loaded: usize,
    pub mp_textures_loaded: usize,
    pub mp_commands_handled: usize,
    pub mp_meshes_evaluated: usize,
    pub bgm_headers_ok: usize,
    pub se_headers_ok: usize,
    pub voice_headers_ok: usize,
    pub voicepack_entries_synced: usize,
    pub translation_overrides_applied: usize,
    pub resolution_errors: Vec<String>,
}

pub(super) fn build_sos2_topic_presentation(
    groups: &[Sos2TopicGroup],
    sos2: &Sos2State,
) -> MpTopicPresentation {
    let mut slots = Vec::with_capacity(groups.len());
    let mut flat_indices = Vec::with_capacity(groups.len());
    let mut flat_cursor = 0usize;

    for (gi, g) in groups.iter().enumerate() {
        let mut opts = Vec::with_capacity(g.options.len());
        let mut idxs = Vec::with_capacity(g.options.len());
        for opt in &g.options {
            let label = if opt.label.trim().is_empty() {
                format!("Topic #{}", opt.topic_id)
            } else {
                opt.label.clone()
            };
            opts.push(TopicMenuOption {
                label,
                flag: opt.topic_id,
                emotion_targets: [opt.target_insn; 8],
            });
            idxs.push(flat_cursor);
            flat_cursor += 1;
        }
        if !opts.is_empty() {
            slots.push(MpTopicSlot {
                slot_id: g.group_id,
                title: if g.title.trim().is_empty() {
                    format!("S.O.S. II Group #{}", gi + 1)
                } else {
                    g.title.clone()
                },
                options: opts,
            });
            flat_indices.push(idxs);
        }
    }

    let phase_lbl = sos2.phase_id.as_deref().unwrap_or("A01");
    let header = format!(
        "S.O.S. II • Phase {phase_lbl} Day {} {:02}:{:02}",
        sos2.day, sos2.hour, sos2.minute
    );

    MpTopicPresentation {
        character_key: "sos2".into(),
        emotion_level: MpEmotionLevel::Joy1,
        emotion_state_index: 0,
        custom_header: Some(header),
        dispatch: TopicMenuDispatch::TsuisouSos2 { flat_indices },
        slots,
        selected_topic: 0,
        expanded_topic: None,
        selected_option: 0,
    }
}

pub(super) fn clean_choice_label(opt: &ChoiceOption) -> String {
    opt.text.trim_start_matches('\t').trim().to_string()
}

/// Empirically verified speaker names for Gen 2.0c (*Boku wa Tomodachi ga Sukunai Portable*).
pub fn haganai_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        0 => Some("夜空"),
        1 => Some("星奈"),
        2 => Some("幸村"),
        3 => Some("理科"),
        4 => Some("小鳩"),
        5 => Some("マリア"),
        6 => Some("天馬"),
        7 => Some("小鷹"),
        _ => None,
    }
}

/// Verified speaker ID table (`1..=22, 24`) for `CpkSsb` (*Toaru Majutsu to Kagaku no Ensemble*).
pub fn toaru_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        1 => Some("上条当麻"),
        2 => Some("インデックス"),
        3 => Some("ステイル"),
        4 => Some("神裂火織"),
        5 => Some("土御門"),
        6 => Some("舞夏"),
        7 => Some("御坂美琴"),
        8 => Some("白井黒子"),
        9 => Some("佐天涙子"),
        10 => Some("初春飾利"),
        11 => Some("総監督"),
        12 => Some("ウレアパディ"),
        13 => Some("ひびき"),
        14 => Some("フレンダ"),
        15 => Some("マス"),
        16 => Some("パン"),
        17 => Some("御坂妹"),
        18 => Some("一方通行"),
        19 => Some("打ち止め"),
        20 => Some("小萌"),
        21 => Some("アレ"),
        22 => Some("ヘブン"),
        24 => Some("婚后光子"),
        _ => None,
    }
}

pub(super) fn default_aaa_slot(slot: u32, character_id: u32) -> HaganaiAaaSlotBinding {
    HaganaiAaaSlotBinding {
        slot,
        character_id,
        visible: true,
        alpha: 1.0,
        pos_x: 0,
        pos_y: 0,
        scale_x: 1.0,
        scale_y: 1.0,
        idle_motion_id: None,
        expr_id: None,
    }
}

/// Derives the `mptable.dat.gz` character CSV key from a MotionPortrait bundle name
/// (e.g. `"MP_AMI_TIWAWA00"` -> `"ami_tiwawa"`, `"MP_TAIGA03"` -> `"taiga"`).
pub fn character_key_for_mp_bundle(bundle_name: &str) -> String {
    let low = bundle_name.trim().to_ascii_lowercase();
    let stripped = low.strip_prefix("mp_").unwrap_or(&low);
    let no_digits = stripped.trim_end_matches(|c: char| c.is_ascii_digit());
    let clean = no_digits.trim_end_matches('_');
    if clean.is_empty() {
        "taiga".to_string()
    } else {
        clean.to_string()
    }
}
