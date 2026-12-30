use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, Read, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use ogw_engine::load_gen3_ending_script;
use ogw_gfx::decode_phyre_texture;
use ogw_script::{MovieOverlayCommand, MovieOverlayLayerState, MovieOverlayScriptCsv};
use ogw_vfs::{maybe_gunzip, EngineGeneration, GpdaArchive, MountedVfs};
use ogw_video::{
    apply_luma_alpha_to_rgba, is_usm, wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind,
    UsmAlphaInfo, UsmAudioCodec, UsmDemuxer, UsmVideoCodec, PTS_CLOCK_HZ, USM_CHUNK_HEADER_SIZE,
};

use crate::audio_player::AudioPlayer;

/// Reference canvas dimensions used by Gen 3.0 `ending_movie_script.dat/*.csv` coordinates.
pub const ENDING_OVERLAY_REF_WIDTH: f32 = 1280.0;
pub const ENDING_OVERLAY_REF_HEIGHT: f32 = 720.0;

/// Stable GPU texture key used in `SceneCompositor::upsert_texture` for live PMF video frames.
pub const PMF_VIDEO_TEXTURE_KEY: &str = "__ogw_pmf_video_frame__";

/// Standard Sony PSP PMF frame interval (`1001 / 30000` = NTSC 29.97 fps).
const PSP_FRAME_INTERVAL_SECS: f64 = 1001.0 / 30_000.0;

/// Decoded Event CG texture cached for Gen 3.0 ending movie overlay compositing.
#[derive(Clone)]
struct CachedOverlayTexture {
    width: u32,
    height: u32,
    rgba: Arc<Vec<u8>>,
}

/// Active Gen 3.0 ending movie overlay script (`ending1..5.csv`), resolved Event CG textures,
/// and the latest PTS-evaluated layer cue list.
pub struct EndingOverlayState {
    pub movie_filename: String,
    pub ending_index: usize,
    pub script: MovieOverlayScriptCsv,
    textures: BTreeMap<u32, CachedOverlayTexture>,
    active_cues: Vec<MovieOverlayLayerState>,
}

impl EndingOverlayState {
    /// Returns the number of cached Event CG textures resolved from the disc.
    pub fn loaded_texture_count(&self) -> usize {
        self.textures.len()
    }

    /// Returns whether a decoded Event CG texture is cached for `img_idx`.
    pub fn has_texture(&self, img_idx: u32) -> bool {
        self.textures.contains_key(&img_idx)
    }

    /// Evaluates active overlay layers at `pts_secs` (converted to milliseconds, clamped to `>= 0`).
    pub fn evaluate_at(&self, pts_secs: f64) -> Vec<MovieOverlayLayerState> {
        let time_ms = pts_secs_to_ms(pts_secs);
        self.script.evaluate_at(time_ms)
    }

    /// Returns the most recently cached active cues from the last playback poll.
    #[allow(dead_code)]
    pub fn active_cues(&self) -> &[MovieOverlayLayerState] {
        &self.active_cues
    }
}

/// PTS-evaluated ending movie overlay cue with normalized opacity and display metadata.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveEndingOverlay {
    pub layer: MovieOverlayLayerState,
    /// Normalized opacity in `0.0..=1.0`.
    pub alpha_norm: f32,
    /// Whether a decoded Event CG texture is cached and composited for `layer.img_idx`.
    pub has_texture: bool,
    /// Concise display label for synchronized overlay HUD cues.
    pub label: String,
}

fn pts_secs_to_ms(pts_secs: f64) -> u32 {
    if pts_secs.is_finite() && pts_secs >= 0.0 {
        (pts_secs * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32
    } else {
        0
    }
}

fn parse_ending_movie_number(movie_filename: &str) -> Option<usize> {
    let base = movie_filename
        .trim()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(movie_filename)
        .to_ascii_lowercase();
    let stem = base.strip_suffix(".usm")?;
    let digits = stem
        .strip_prefix("ending")
        .or_else(|| stem.strip_prefix("ed"))?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

/// Maps a Gen 3.0 ending `.usm` movie filename (case-insensitive, stripping directory prefixes)
/// to its 1-based ending overlay script index (`ending1.csv`..`ending5.csv`).
///
/// Recognizes `ending01.usm`..`ending05.usm`, `ending1.usm`..`ending5.usm`,
/// `ed01.usm`..`ed05.usm`, `ed1.usm`..`ed5.usm`, and `ending00.usm` / `ed00.usm` (mapped to `1`).
/// Returns `None` for non-ending movies such as `op.usm`, `opening.usm`, or `.pmf` files.
pub fn ending_script_index_for_movie(movie_filename: &str) -> Option<usize> {
    match parse_ending_movie_number(movie_filename)? {
        0 => Some(1),
        n @ 1..=5 => Some(n),
        _ => None,
    }
}

/// Resolves the 1-based `ending<1..=5>.csv` index against the mounted disc layout.
///
/// On retail Gen 3.0 discs that use 0-based `ENDING00.USM`..`ENDING04.USM` (without `ENDING05.USM`),
/// shifts `0..=4` to `1..=5` so each ending route loads its corresponding `ending1..5.csv` script.
fn resolve_ending_script_index_for_vfs(vfs: &MountedVfs, movie_filename: &str) -> Option<usize> {
    let default_idx = ending_script_index_for_movie(movie_filename)?;
    let raw = parse_ending_movie_number(movie_filename)?;
    let has_zero_based_set = locate_movie_on_umd(vfs, "ending00.usm").is_some()
        && locate_movie_on_umd(vfs, "ending05.usm").is_none();
    if has_zero_based_set && raw <= 4 {
        Some(raw + 1)
    } else {
        Some(default_idx)
    }
}

fn parse_numeric_asset_stem(name: &str) -> Option<u32> {
    let base = name
        .trim()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let stem = base.split('.').next()?;
    let trimmed = stem.trim_end_matches(' ');
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return trimmed.parse::<u32>().ok();
    }
    // Also accept trailing numeric suffix (e.g. `ev_03.dds.phyre`, `cg02.dds.phyre`).
    let rev_digits: String = trimmed
        .bytes()
        .rev()
        .take_while(|b| b.is_ascii_digit())
        .map(|b| b as char)
        .collect();
    if rev_digits.is_empty() {
        return None;
    }
    let digits: String = rev_digits.chars().rev().collect();
    digits.parse::<u32>().ok()
}

fn load_ending_event_cg_textures(
    vfs: &mut MountedVfs,
    ending_index: usize,
    script: &MovieOverlayScriptCsv,
) -> BTreeMap<u32, CachedOverlayTexture> {
    let mut wanted: BTreeSet<u32> = BTreeSet::new();
    for cmd in &script.commands {
        if let MovieOverlayCommand::Layer { img_idx, .. } = *cmd {
            wanted.insert(img_idx);
        }
    }
    let mut textures = BTreeMap::new();
    if wanted.is_empty() {
        return textures;
    }

    let Some(seekmap) = vfs.seekmap() else {
        return textures;
    };

    let ed_one_based = format!("ending{ending_index}");
    let ed_one_pad = format!("ending{ending_index:02}");
    let ed_zero_pad = format!("ending{:02}", ending_index.saturating_sub(1));

    // Collect matching leaf entries (preferred route subfolder first) and any `ending_event_cg`
    // container entry for GPDA fallback if leaves are not enumerated in the seekmap.
    let mut leaf_candidates: Vec<(bool, u32, ogw_vfs::SeekmapEntry)> = Vec::new();
    let mut container_candidates: Vec<ogw_vfs::SeekmapEntry> = Vec::new();

    for entry in &seekmap.entries {
        let low_path = entry.path.to_ascii_lowercase();
        let low_name = entry.name.trim_end_matches(' ').to_ascii_lowercase();
        if !low_path.contains("ending_event_cg") && !low_name.contains("ending_event_cg") {
            continue;
        }
        if entry.child_count.is_some() || low_name.ends_with(".dat") {
            if low_name.contains("ending_event_cg") {
                container_candidates.push(entry.clone());
            }
            continue;
        }
        if let Some(idx) = parse_numeric_asset_stem(&entry.name) {
            if wanted.contains(&idx) {
                let preferred = low_path.contains(&ed_one_based)
                    || low_path.contains(&ed_one_pad)
                    || low_path.contains(&ed_zero_pad);
                leaf_candidates.push((preferred, idx, entry.clone()));
            }
        }
    }

    // Load preferred route entries first, then fill any remaining indices from generic entries.
    leaf_candidates.sort_by_key(|(preferred, idx, _)| (!*preferred, *idx));
    for (_preferred, img_idx, entry) in leaf_candidates {
        if textures.contains_key(&img_idx) {
            continue;
        }
        if let Ok(bytes) = vfs.read_seekmap_entry_decompressed(&entry) {
            if let Ok(decoded) = decode_phyre_texture(&bytes) {
                textures.insert(
                    img_idx,
                    CachedOverlayTexture {
                        width: decoded.width,
                        height: decoded.height,
                        rgba: Arc::new(decoded.rgba),
                    },
                );
            }
        }
    }

    if textures.len() < wanted.len() {
        for entry in container_candidates {
            let Ok(raw) = vfs.read_seekmap_entry(&entry) else {
                continue;
            };
            let Ok(gpda) = GpdaArchive::parse(&raw) else {
                continue;
            };
            for (eidx, sub) in gpda.entries().iter().enumerate() {
                let Some(img_idx) = parse_numeric_asset_stem(&sub.name) else {
                    continue;
                };
                if !wanted.contains(&img_idx) || textures.contains_key(&img_idx) {
                    continue;
                }
                let Ok(raw_sub) = gpda.entry_bytes(eidx) else {
                    continue;
                };
                let Ok(dec) = maybe_gunzip(raw_sub) else {
                    continue;
                };
                if let Ok(decoded) = decode_phyre_texture(&dec) {
                    textures.insert(
                        img_idx,
                        CachedOverlayTexture {
                            width: decoded.width,
                            height: decoded.height,
                            rgba: Arc::new(decoded.rgba),
                        },
                    );
                }
            }
        }
    }

    textures
}

/// Computes normalized `(pivot_u, pivot_v)` in `[0.0, 1.0]` for the 3×3 anchor grid (`4` = center).
fn anchor_pivot(anchor: u8) -> (f32, f32) {
    if anchor <= 8 {
        let col = f32::from(anchor % 3);
        let row = f32::from(anchor / 3);
        (col * 0.5, row * 0.5)
    } else {
        (0.5, 0.5)
    }
}

#[inline]
fn blend_src_over(dst: &mut [u8], sr: f32, sg: f32, sb: f32, sa: f32) {
    if sa <= 0.001 {
        return;
    }
    if sa >= 0.999 {
        dst[0] = sr.clamp(0.0, 255.0) as u8;
        dst[1] = sg.clamp(0.0, 255.0) as u8;
        dst[2] = sb.clamp(0.0, 255.0) as u8;
        dst[3] = 255;
        return;
    }
    let da = f32::from(dst[3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.001 {
        dst[0] = 0;
        dst[1] = 0;
        dst[2] = 0;
        dst[3] = 0;
        return;
    }
    let inv = 1.0 / out_a;
    dst[0] = ((sr * sa + f32::from(dst[0]) * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[1] = ((sg * sa + f32::from(dst[1]) * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[2] = ((sb * sa + f32::from(dst[2]) * da * (1.0 - sa)) * inv).clamp(0.0, 255.0) as u8;
    dst[3] = (out_a * 255.0).clamp(0.0, 255.0) as u8;
}

/// Blits a single transformed Event CG texture onto `dst` (`dst_w × dst_h` RGBA8888).
fn composite_overlay_layer(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    tex: &CachedOverlayTexture,
    layer: &MovieOverlayLayerState,
) {
    let layer_alpha = (layer.alpha / 255.0).clamp(0.0, 1.0);
    if layer_alpha <= 0.002 || tex.width == 0 || tex.height == 0 {
        return;
    }
    let sx_abs = layer.scale_x.abs();
    let sy_abs = layer.scale_y.abs();
    if sx_abs <= 0.001 || sy_abs <= 0.001 {
        return;
    }

    let coord_sx = dst_w as f32 / ENDING_OVERLAY_REF_WIDTH;
    let coord_sy = dst_h as f32 / ENDING_OVERLAY_REF_HEIGHT;
    let eff_sx = sx_abs * coord_sx;
    let eff_sy = sy_abs * coord_sy;
    let anchor_x = layer.x * coord_sx;
    let anchor_y = layer.y * coord_sy;
    let (pu, pv) = anchor_pivot(layer.anchor);
    let piv_x = tex.width as f32 * pu;
    let piv_y = tex.height as f32 * pv;

    let src_w = tex.width as usize;
    let src_h = tex.height as usize;
    let dst_w_us = dst_w as usize;
    let src = &tex.rgba;

    if layer.rotation_deg.abs() < 0.01 {
        let min_x = (anchor_x - piv_x * eff_sx).floor().max(0.0) as usize;
        let max_x = ((anchor_x + (tex.width as f32 - piv_x) * eff_sx).ceil() as isize)
            .clamp(0, dst_w as isize) as usize;
        let min_y = (anchor_y - piv_y * eff_sy).floor().max(0.0) as usize;
        let max_y = ((anchor_y + (tex.height as f32 - piv_y) * eff_sy).ceil() as isize)
            .clamp(0, dst_h as isize) as usize;
        if min_x >= max_x || min_y >= max_y {
            return;
        }
        let inv_sx = 1.0 / eff_sx;
        let inv_sy = 1.0 / eff_sy;
        for dy in min_y..max_y {
            let sy_f = (dy as f32 + 0.5 - anchor_y) * inv_sy + piv_y;
            let sy = sy_f as isize;
            if sy < 0 || sy >= src_h as isize {
                continue;
            }
            let src_row = (sy as usize) * src_w * 4;
            let dst_row = dy * dst_w_us * 4;
            for dx in min_x..max_x {
                let sx_f = (dx as f32 + 0.5 - anchor_x) * inv_sx + piv_x;
                let sx = sx_f as isize;
                if sx < 0 || sx >= src_w as isize {
                    continue;
                }
                let si = src_row + (sx as usize) * 4;
                let sa = (f32::from(src[si + 3]) / 255.0) * layer_alpha;
                if sa <= 0.002 {
                    continue;
                }
                let di = dst_row + dx * 4;
                blend_src_over(
                    &mut dst[di..di + 4],
                    f32::from(src[si]),
                    f32::from(src[si + 1]),
                    f32::from(src[si + 2]),
                    sa,
                );
            }
        }
        return;
    }

    // General rotated transform using the 4 corner bounds.
    let rad = layer.rotation_deg.to_radians();
    let (sin_r, cos_r) = rad.sin_cos();
    let corners = [
        (-piv_x * eff_sx, -piv_y * eff_sy),
        ((tex.width as f32 - piv_x) * eff_sx, -piv_y * eff_sy),
        (
            (tex.width as f32 - piv_x) * eff_sx,
            (tex.height as f32 - piv_y) * eff_sy,
        ),
        (-piv_x * eff_sx, (tex.height as f32 - piv_y) * eff_sy),
    ];
    let mut min_xf = f32::INFINITY;
    let mut max_xf = f32::NEG_INFINITY;
    let mut min_yf = f32::INFINITY;
    let mut max_yf = f32::NEG_INFINITY;
    for (cx, cy) in corners {
        let rx = anchor_x + cx * cos_r - cy * sin_r;
        let ry = anchor_y + cx * sin_r + cy * cos_r;
        min_xf = min_xf.min(rx);
        max_xf = max_xf.max(rx);
        min_yf = min_yf.min(ry);
        max_yf = max_yf.max(ry);
    }
    let min_x = min_xf.floor().max(0.0) as usize;
    let max_x = (max_xf.ceil() as isize).clamp(0, dst_w as isize) as usize;
    let min_y = min_yf.floor().max(0.0) as usize;
    let max_y = (max_yf.ceil() as isize).clamp(0, dst_h as isize) as usize;
    if min_x >= max_x || min_y >= max_y {
        return;
    }
    let inv_sx = 1.0 / eff_sx;
    let inv_sy = 1.0 / eff_sy;
    for dy in min_y..max_y {
        let rel_y = dy as f32 + 0.5 - anchor_y;
        let dst_row = dy * dst_w_us * 4;
        for dx in min_x..max_x {
            let rel_x = dx as f32 + 0.5 - anchor_x;
            let ux = rel_x * cos_r + rel_y * sin_r;
            let uy = -rel_x * sin_r + rel_y * cos_r;
            let sx = (ux * inv_sx + piv_x) as isize;
            let sy = (uy * inv_sy + piv_y) as isize;
            if sx < 0 || sy < 0 || sx >= src_w as isize || sy >= src_h as isize {
                continue;
            }
            let si = ((sy as usize) * src_w + (sx as usize)) * 4;
            let sa = (f32::from(src[si + 3]) / 255.0) * layer_alpha;
            if sa <= 0.002 {
                continue;
            }
            let di = dst_row + dx * 4;
            blend_src_over(
                &mut dst[di..di + 4],
                f32::from(src[si]),
                f32::from(src[si + 1]),
                f32::from(src[si + 2]),
                sa,
            );
        }
    }
}

/// Composites resolved Event CG overlay textures behind (`draw_layer <= 0`) and in front of
/// (`draw_layer > 0`) an `@ALP`-masked ending movie RGBA frame.
///
/// Returns `true` when at least one cached overlay texture was composited into `frame.rgba`.
fn composite_ending_overlay_frame(
    frame: &mut DecodedVideoFrame,
    layers: &[MovieOverlayLayerState],
    textures: &BTreeMap<u32, CachedOverlayTexture>,
) -> bool {
    let has_back = layers
        .iter()
        .any(|l| l.draw_layer <= 0 && l.alpha > 0.5 && textures.contains_key(&l.img_idx));
    let has_front = layers
        .iter()
        .any(|l| l.draw_layer > 0 && l.alpha > 0.5 && textures.contains_key(&l.img_idx));
    if !has_back && !has_front {
        return false;
    }

    let expected_len = (frame.width as usize) * (frame.height as usize) * 4;
    if frame.rgba.len() != expected_len {
        return false;
    }

    if has_back {
        let mut canvas = vec![0u8; expected_len];
        for px in canvas.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        for layer in layers.iter().filter(|l| l.draw_layer <= 0) {
            if let Some(tex) = textures.get(&layer.img_idx) {
                composite_overlay_layer(&mut canvas, frame.width, frame.height, tex, layer);
            }
        }
        // Composite the `@ALP`-masked ending video frame over the Event CG backdrop.
        for (dst_px, src_px) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(frame.rgba.as_chunks::<4>().0.iter())
        {
            let sa = f32::from(src_px[3]) / 255.0;
            blend_src_over(
                dst_px,
                f32::from(src_px[0]),
                f32::from(src_px[1]),
                f32::from(src_px[2]),
                sa,
            );
        }
        frame.rgba = canvas;
    }

    if has_front {
        for layer in layers.iter().filter(|l| l.draw_layer > 0) {
            if let Some(tex) = textures.get(&layer.img_idx) {
                composite_overlay_layer(&mut frame.rgba, frame.width, frame.height, tex, layer);
            }
        }
    }

    true
}

/// Decoded `RGBA8888` video frame streamed from the optional FFmpeg CLI pipe.
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decoded stereo PCM16 cutscene audio ready for `rodio` playback, paired with its 90 kHz A/V PTS offset.
struct DecodedMovieAudio {
    samples: Vec<i16>,
    channels: u16,
    sample_rate: u32,
    /// `(first_video_pts - first_audio_pts)` in seconds for lip-accurate A/V sync.
    av_pts_offset_secs: f64,
}

/// Frame poll result returned by [`PmfVideoPlayer::poll`].
pub enum PmfPollState {
    /// No external codec active (or decode failed before frame 0); render the graceful handoff card.
    FallbackCard,
    /// Active decoder is buffering/decoding frame 0; show a clean loading indicator instead of skip card.
    Loading,
    /// Active decoder emitted a new `RGBA8888` video frame to upload into `SceneCompositor`.
    NewFrame(DecodedVideoFrame),
    /// Active decoder is still playing or paused; keep displaying the previous uploaded frame.
    KeepCurrentFrame,
    /// Active `.pmf` cutscene finished naturally (EOF); caller should resume the script.
    Finished,
}

/// Runtime-detects an available `ffmpeg` executable on `PATH` or standard system paths.
pub fn detect_ffmpeg_binary() -> Option<PathBuf> {
    static DETECTED: OnceLock<Option<PathBuf>> = OnceLock::new();
    DETECTED
        .get_or_init(|| {
            let candidates = [
                PathBuf::from("ffmpeg"),
                PathBuf::from("/opt/homebrew/bin/ffmpeg"),
                PathBuf::from("/usr/local/bin/ffmpeg"),
                PathBuf::from("/usr/bin/ffmpeg"),
            ];
            for cand in candidates {
                let ok = Command::new(&cand)
                    .arg("-version")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    return Some(cand);
                }
            }
            None
        })
        .clone()
}

struct CancelInner {
    cancelled: bool,
    children: Vec<Arc<Mutex<Option<Child>>>>,
}

/// Shared cancellation token that also tracks live `ffmpeg` child processes so `stop()` can
/// terminate them immediately (unblocking any pipe reads/writes) without holding locks across waits.
struct PmfCancelState {
    cancelled: AtomicBool,
    inner: Mutex<CancelInner>,
}

impl PmfCancelState {
    fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            inner: Mutex::new(CancelInner {
                cancelled: false,
                children: Vec::new(),
            }),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Registers a spawned child process for immediate cancellation.
    /// Returns `None` (having already killed and reaped `child`) if cancellation already fired.
    fn register_child(&self, mut child: Child) -> Option<Arc<Mutex<Option<Child>>>> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.cancelled {
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let slot = Arc::new(Mutex::new(Some(child)));
        guard.children.push(Arc::clone(&slot));
        Some(slot)
    }

    /// Signals cancellation and terminates all active child processes immediately.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let slots = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelled = true;
            std::mem::take(&mut guard.children)
        };
        for slot in slots {
            if let Some(ref mut child) = *slot.lock().unwrap_or_else(|e| e.into_inner()) {
                let _ = child.kill();
            }
        }
    }
}

fn finish_child(slot: &Mutex<Option<Child>>, kill: bool) {
    let child = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut c) = child {
        if kill {
            let _ = c.kill();
        }
        let _ = c.wait();
    }
}

struct ActivePmfStream {
    filename: String,
    frame_rx: Option<Receiver<DecodedVideoFrame>>,
    audio_rx: Option<Receiver<DecodedMovieAudio>>,
    audio_started: bool,
    paused: bool,
    cancel: Arc<PmfCancelState>,
    worker: Option<JoinHandle<()>>,
    frame_interval_secs: f64,
    duration_secs: f64,
    av_pts_offset_secs: f64,
    clock_secs: f64,
    presented_frames: u64,
    has_presented_first_frame: bool,
}

impl ActivePmfStream {
    fn stop(&mut self) {
        // Signal cancellation and kill any active ffmpeg subprocesses immediately so blocked
        // stdout reads / stdin writes unblock right away.
        self.cancel.cancel();
        // Drop both bounded channel receivers BEFORE joining the worker thread! Otherwise a
        // worker blocked on `frame_tx.send(...)` (when the 8-frame sync_channel is full) or
        // `audio_tx.send(...)` would deadlock forever against `handle.join()`.
        self.frame_rx = None;
        self.audio_rx = None;
        if let Some(handle) = self.worker.take() {
            let _ = thread::Builder::new()
                .name("ogw-pmf-reaper".to_string())
                .spawn(move || {
                    let _ = handle.join();
                });
        }
    }
}

impl Drop for ActivePmfStream {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Optional desktop `.pmf` cutscene video & audio playback bridge.
///
/// Feeds `ogw-video::PsmfDemuxer`'s extracted H.264 video and Sony ATRAC3plus audio (wrapped in
/// Sony OpenMG `EA3` OMA) into a runtime-detected `ffmpeg` CLI pipe, producing live `RGBA8888`
/// frames for `SceneCompositor` and sample-synced PCM16 audio for `rodio` scaled by `UserSettings`
/// (`master_volume * bgm_volume`), with full pause/resume support and graceful fallback when no
/// system `ffmpeg` codec is present.
#[derive(Default)]
pub struct PmfVideoPlayer {
    active: Option<ActivePmfStream>,
    attempted_filename: Option<String>,
    ending_overlay: Option<EndingOverlayState>,
    attempted_overlay_filename: Option<String>,
}

impl PmfVideoPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_decoding_live(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.paused)
    }

    /// Returns whether a Gen 3.0 ending movie overlay script is currently loaded.
    pub fn has_ending_overlay(&self) -> bool {
        self.ending_overlay.is_some()
    }

    /// Returns the active Gen 3.0 ending overlay state, if loaded for the current movie.
    pub fn ending_overlay_state(&self) -> Option<&EndingOverlayState> {
        self.ending_overlay.as_ref()
    }

    /// Evaluates active Gen 3.0 ending overlay layers at the given playback timestamp (in seconds).
    pub fn evaluate_ending_overlays(&self, pts_secs: f64) -> Vec<MovieOverlayLayerState> {
        let Some(ref overlay) = self.ending_overlay else {
            return Vec::new();
        };
        overlay.evaluate_at(pts_secs)
    }

    /// Evaluates active Gen 3.0 ending overlay layers synchronized to live movie playback PTS.
    #[allow(dead_code)]
    pub fn active_ending_overlays(&self, audio: &AudioPlayer) -> Vec<MovieOverlayLayerState> {
        let Some((elapsed_secs, _)) = self.playback_progress(audio) else {
            return Vec::new();
        };
        self.evaluate_ending_overlays(elapsed_secs)
    }

    /// Evaluates active Gen 3.0 ending overlay cues with normalized alpha and display labels
    /// synchronized to live movie playback PTS.
    pub fn active_ending_overlay_cues(&self, audio: &AudioPlayer) -> Vec<ActiveEndingOverlay> {
        let Some(ref overlay) = self.ending_overlay else {
            return Vec::new();
        };
        let Some((elapsed_secs, _)) = self.playback_progress(audio) else {
            return Vec::new();
        };
        overlay
            .evaluate_at(elapsed_secs)
            .into_iter()
            .map(|layer| {
                let has_texture = overlay.has_texture(layer.img_idx);
                let alpha_norm = (layer.alpha / 255.0).clamp(0.0, 1.0);
                let placement = if layer.draw_layer <= 0 { "BG" } else { "FG" };
                let label = format!("CG {:02} [{placement}]", layer.img_idx);
                ActiveEndingOverlay {
                    layer,
                    alpha_norm,
                    has_texture,
                    label,
                }
            })
            .collect()
    }

    /// Detects a Gen 3.0 ending `.usm` cutscene and loads its `ending1..5.csv` overlay script
    /// and any available `ending_event_cg` Event CG textures from `vfs`.
    ///
    /// Safe to call repeatedly; loads once per movie filename and skips non-ending movies.
    pub fn ensure_ending_overlay_loaded(
        &mut self,
        vfs: &mut MountedVfs,
        movie_filename: &str,
    ) -> bool {
        if self
            .ending_overlay
            .as_ref()
            .is_some_and(|o| o.movie_filename.eq_ignore_ascii_case(movie_filename))
        {
            return true;
        }
        self.ending_overlay = None;
        if self
            .attempted_overlay_filename
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(movie_filename))
        {
            return false;
        }
        self.attempted_overlay_filename = Some(movie_filename.to_string());

        if vfs.features().generation != EngineGeneration::Gen3_0 {
            return false;
        }
        let Some(ending_index) = resolve_ending_script_index_for_vfs(vfs, movie_filename) else {
            return false;
        };
        let Ok(Some(script)) = load_gen3_ending_script(vfs, ending_index) else {
            return false;
        };
        let textures = load_ending_event_cg_textures(vfs, ending_index, &script);
        self.ending_overlay = Some(EndingOverlayState {
            movie_filename: movie_filename.to_string(),
            ending_index,
            script,
            textures,
            active_cues: Vec::new(),
        });
        true
    }

    /// Pauses or resumes active `.pmf` video and audio playback in lockstep.
    pub fn set_paused(&mut self, paused: bool, audio: &AudioPlayer) {
        if let Some(ref mut stream) = self.active {
            stream.paused = paused;
            audio.set_movie_paused(paused);
        }
    }

    /// Toggles pause/resume on an active `.pmf` cutscene and returns the new paused state.
    pub fn toggle_pause(&mut self, audio: &AudioPlayer) -> bool {
        let next = !self.is_paused();
        self.set_paused(next, audio);
        next
    }

    /// Returns `(elapsed_secs, total_duration_secs)` for an active cutscene if playing.
    pub fn playback_progress(&self, audio: &AudioPlayer) -> Option<(f64, f64)> {
        let stream = self.active.as_ref()?;
        let elapsed = audio.movie_playback_seconds().unwrap_or(stream.clock_secs);
        Some((elapsed, stream.duration_secs))
    }

    /// Stops any active `.pmf` decoder threads/processes, clears ending overlay state,
    /// and stops cutscene audio cleanly.
    pub fn stop(&mut self, audio: &mut AudioPlayer) {
        if let Some(mut stream) = self.active.take() {
            stream.stop();
        }
        self.attempted_filename = None;
        self.ending_overlay = None;
        self.attempted_overlay_filename = None;
        audio.stop_movie_audio();
    }

    /// Starts live playback for `movie_filename` from `vfs` if not already attempted,
    /// returning `true` when live video/audio decoding started or `false` to fall back to the
    /// skippable PMF handoff card.
    pub fn ensure_started(&mut self, vfs: &MountedVfs, movie_filename: &str) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.filename.eq_ignore_ascii_case(movie_filename))
        {
            return true;
        }
        if let Some(mut stale) = self.active.take() {
            stale.stop();
        }
        if self
            .attempted_filename
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(movie_filename))
        {
            return false;
        }
        self.attempted_filename = Some(movie_filename.to_string());

        let Some(ffmpeg_path) = detect_ffmpeg_binary() else {
            return false;
        };

        let Some(umd_path) = locate_movie_on_umd(vfs, movie_filename) else {
            return false;
        };
        let Ok(mut reader) = vfs.open_umd_reader(&umd_path) else {
            return false;
        };

        let mut peek = [0u8; USM_CHUNK_HEADER_SIZE];
        let peek_len = reader.read(&mut peek).unwrap_or(0);
        if std::io::Seek::seek(&mut reader, SeekFrom::Start(0)).is_err() {
            return false;
        }
        let is_usm_stream =
            umd_path.to_ascii_lowercase().ends_with(".usm") || is_usm(&peek[..peek_len]);

        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(8);
        let (audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let cancel = Arc::new(PmfCancelState::new());
        let cancel_worker = Arc::clone(&cancel);

        let (frame_interval_secs, duration_secs, worker) = if is_usm_stream {
            let buffered_video = BufReader::with_capacity(256 * 1024, reader);
            let Ok(demuxer) = UsmDemuxer::open(buffered_video) else {
                return false;
            };
            let info = demuxer.info().clone();
            let Some(ffmpeg_input_fmt) = usm_video_ffmpeg_format(info.video_codec) else {
                return false;
            };
            if info.width == 0 || info.height == 0 {
                return false;
            }
            let (fps_num, fps_den) = if info.fps_num > 0 && info.fps_den > 0 {
                (info.fps_num, info.fps_den)
            } else {
                (30_000, 1_001)
            };
            let frame_interval_secs = f64::from(fps_den) / f64::from(fps_num);
            let width = info.width;
            let height = info.height;
            let fps_arg = format!("{fps_num}/{fps_den}");
            let audio_codec = info.audio_codec;
            let alpha_info = info.alpha_info.clone();
            let duration_secs = info.duration_secs;
            // Open a second lightweight reader dedicated to `@SFA` audio extraction so audio
            // decodes concurrently via `Seek` (~4 MB) without blocking streaming `@SFV` startup.
            let audio_demuxer = vfs
                .open_umd_reader(&umd_path)
                .ok()
                .and_then(|r| UsmDemuxer::open(BufReader::with_capacity(64 * 1024, r)).ok());

            let worker = thread::spawn(move || {
                run_usm_decode_pipeline(
                    ffmpeg_path,
                    demuxer,
                    audio_demuxer,
                    ffmpeg_input_fmt,
                    fps_arg,
                    width,
                    height,
                    audio_codec,
                    alpha_info,
                    frame_tx,
                    audio_tx,
                    cancel_worker,
                );
            });
            (frame_interval_secs, duration_secs, worker)
        } else {
            let Ok(demuxer) = PsmfDemuxer::open(reader) else {
                return false;
            };

            let hdr = demuxer.header().clone();
            let width = u32::from(hdr.video_width.max(16));
            let height = u32::from(hdr.video_height.max(16));
            let audio_channels = u16::from(hdr.audio_channels.clamp(1, 2));
            let audio_rate = if hdr.audio_sample_rate > 0 {
                hdr.audio_sample_rate
            } else {
                44_100
            };
            let duration_secs = hdr.duration_seconds();

            let worker = thread::spawn(move || {
                run_pmf_decode_pipeline(
                    ffmpeg_path,
                    demuxer,
                    width,
                    height,
                    audio_channels,
                    audio_rate,
                    frame_tx,
                    audio_tx,
                    cancel_worker,
                );
            });
            (PSP_FRAME_INTERVAL_SECS, duration_secs, worker)
        };

        self.active = Some(ActivePmfStream {
            filename: movie_filename.to_string(),
            frame_rx: Some(frame_rx),
            audio_rx: Some(audio_rx),
            audio_started: false,
            paused: false,
            cancel,
            worker: Some(worker),
            frame_interval_secs,
            duration_secs,
            av_pts_offset_secs: 0.0,
            clock_secs: 0.0,
            presented_frames: 0,
            has_presented_first_frame: false,
        });
        true
    }

    /// Advances cutscene pacing by `dt_seconds` using sample-accurate audio master clock A/V
    /// synchronization, honors pause/resume cleanly, and returns the next RGBA video frame when due.
    pub fn poll(&mut self, dt_seconds: f32, audio: &mut AudioPlayer) -> PmfPollState {
        let Some(ref mut stream) = self.active else {
            return PmfPollState::FallbackCard;
        };

        // Start decoded ATRAC3plus PCM audio (volume automatically follows `master * bgm`)
        if !stream.audio_started {
            if let Some(ref audio_rx) = stream.audio_rx {
                if let Ok(decoded_audio) = audio_rx.try_recv() {
                    stream.av_pts_offset_secs = decoded_audio.av_pts_offset_secs;
                    let _ = audio.play_movie_pcm(
                        decoded_audio.samples,
                        decoded_audio.channels,
                        decoded_audio.sample_rate,
                    );
                    if stream.paused {
                        audio.set_movie_paused(true);
                    }
                    stream.audio_started = true;
                }
            }
        }

        if stream.paused {
            return if stream.has_presented_first_frame {
                PmfPollState::KeepCurrentFrame
            } else {
                PmfPollState::Loading
            };
        }

        // Advance master playback clock: prefer sample-accurate audio telemetry when active
        if stream.has_presented_first_frame {
            if let Some(audio_secs) = audio.movie_playback_seconds() {
                // Smoothly track audio clock without jumping backwards
                let drift = audio_secs - stream.clock_secs;
                if drift.abs() > 0.15 {
                    stream.clock_secs = audio_secs.max(stream.clock_secs);
                } else {
                    stream.clock_secs += f64::from(dt_seconds.max(0.0)) + drift * 0.25;
                }
            } else {
                stream.clock_secs += f64::from(dt_seconds.max(0.0));
            }
        }

        let target_frame = compute_target_video_frame(
            stream.clock_secs,
            stream.av_pts_offset_secs,
            stream.frame_interval_secs,
        );

        if stream.has_presented_first_frame && stream.presented_frames > target_frame {
            return PmfPollState::KeepCurrentFrame;
        }

        // Pull due frame(s), skipping stale frames if video fell > 1 frame behind audio
        let frames_behind = if stream.has_presented_first_frame {
            (target_frame.saturating_sub(stream.presented_frames) + 1).min(4)
        } else {
            1
        };

        let mut latest_frame: Option<DecodedVideoFrame> = None;
        let mut disconnected = false;
        if let Some(ref frame_rx) = stream.frame_rx {
            for _ in 0..frames_behind {
                match frame_rx.try_recv() {
                    Ok(frame) => {
                        stream.presented_frames += 1;
                        stream.has_presented_first_frame = true;
                        latest_frame = Some(frame);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        } else {
            disconnected = true;
        }

        if let Some(mut frame) = latest_frame {
            let pts_secs = stream.clock_secs;
            if let Some(ref mut overlay) = self.ending_overlay {
                let cues = overlay.evaluate_at(pts_secs);
                if !overlay.textures.is_empty() && !cues.is_empty() {
                    let _ = composite_ending_overlay_frame(&mut frame, &cues, &overlay.textures);
                }
                overlay.active_cues = cues;
            }
            return PmfPollState::NewFrame(frame);
        }

        let current_pts_secs = stream.clock_secs;
        let presented = stream.has_presented_first_frame;
        if let Some(ref mut overlay) = self.ending_overlay {
            overlay.active_cues = overlay.evaluate_at(current_pts_secs);
        }

        if disconnected {
            if presented {
                self.stop(audio);
                PmfPollState::Finished
            } else {
                // Keep `attempted_filename` set when decoding failed before frame 0 so
                // `ensure_started` does not respawn ffmpeg in a loop on subsequent frames.
                if let Some(mut stream) = self.active.take() {
                    stream.stop();
                }
                self.ending_overlay = None;
                self.attempted_overlay_filename = None;
                audio.stop_movie_audio();
                PmfPollState::FallbackCard
            }
        } else if presented {
            PmfPollState::KeepCurrentFrame
        } else {
            PmfPollState::Loading
        }
    }
}

/// Computes the expected 0-based video frame index given a master clock in seconds,
/// `(first_video_pts - first_audio_pts)` offset, and frame interval.
pub fn compute_target_video_frame(
    master_clock_secs: f64,
    av_pts_offset_secs: f64,
    frame_interval_secs: f64,
) -> u64 {
    let video_time = (master_clock_secs - av_pts_offset_secs).max(0.0);
    (video_time / frame_interval_secs.max(1e-4)).floor() as u64
}

fn usm_video_ffmpeg_format(codec: Option<UsmVideoCodec>) -> Option<&'static str> {
    match codec {
        Some(UsmVideoCodec::Mpeg1) => Some("mpegvideo"),
        Some(UsmVideoCodec::H264) => Some("h264"),
        _ => None,
    }
}

fn decode_usm_audio(audio_es: &[u8], codec: Option<UsmAudioCodec>) -> Option<DecodedMovieAudio> {
    if audio_es.is_empty() {
        return None;
    }
    let decoded = match codec {
        Some(UsmAudioCodec::Adx) => ogw_audio::decode_adx(audio_es).ok()?,
        Some(UsmAudioCodec::Hca) => ogw_audio::decode_hca(audio_es).ok()?,
        None if ogw_audio::is_adx(audio_es) => ogw_audio::decode_adx(audio_es).ok()?,
        None if ogw_audio::is_hca(audio_es) => ogw_audio::decode_hca(audio_es).ok()?,
        _ => return None,
    };
    Some(DecodedMovieAudio {
        channels: decoded.info.channels.clamp(1, 2),
        sample_rate: decoded.info.sample_rate.max(1),
        samples: decoded.samples,
        av_pts_offset_secs: 0.0,
    })
}

fn locate_movie_on_umd(vfs: &MountedVfs, filename: &str) -> Option<String> {
    let want = filename
        .trim()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(filename)
        .to_ascii_lowercase();
    let candidates = [
        format!("PSP_GAME/USRDIR/{want}"),
        format!("PS3_GAME/USRDIR/MOVIE/{want}"),
        format!("PS3_GAME/USRDIR/{want}"),
    ];
    for direct in candidates {
        if let Some(found) = vfs.umd().find(&direct) {
            return Some(found.path.clone());
        }
    }
    vfs.umd()
        .list_files()
        .into_iter()
        .find(|f| {
            let base = f
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&f.path)
                .to_ascii_lowercase();
            base == want
        })
        .map(|f| f.path)
}

#[allow(clippy::too_many_arguments)]
fn run_usm_decode_pipeline<R: Read + std::io::Seek + Send + 'static>(
    ffmpeg: PathBuf,
    mut demuxer: UsmDemuxer<R>,
    audio_demuxer: Option<UsmDemuxer<R>>,
    ffmpeg_input_fmt: &'static str,
    fps_arg: String,
    width: u32,
    height: u32,
    audio_codec: Option<UsmAudioCodec>,
    alpha_info: Option<UsmAlphaInfo>,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    audio_tx: mpsc::SyncSender<DecodedMovieAudio>,
    cancel: Arc<PmfCancelState>,
) {
    if cancel.is_cancelled() {
        return;
    }

    // Extract & decode CRI ADX / HCA audio on a parallel reader (skips `@SFV` via `Seek`) so
    // audio is ready quickly without blocking incremental `@SFV` video streaming.
    let audio_handle = audio_demuxer.map(|mut a_demux| {
        let cancel_a = Arc::clone(&cancel);
        thread::spawn(move || {
            if cancel_a.is_cancelled() {
                return;
            }
            if let Ok(audio_es) = a_demux.extract_audio_stream() {
                if !cancel_a.is_cancelled() && !audio_es.is_empty() {
                    if let Some(decoded) = decode_usm_audio(&audio_es, audio_codec) {
                        let _ = audio_tx.send(decoded);
                    }
                }
            }
        })
    });

    // Spawn the video FFmpeg pipe immediately so `@SFV` chunks stream straight to stdin
    // without buffering hundreds of megabytes in RAM before frame 0.
    let mut video_child = match Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            ffmpeg_input_fmt,
            "-r",
            &fps_arg,
            "-i",
            "pipe:0",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{width}x{height}"),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => {
            if let Some(h) = audio_handle {
                let _ = h.join();
            }
            return;
        }
    };
    let mut video_stdin = video_child.stdin.take();
    let mut video_stdout = video_child.stdout.take();
    let Some(video_slot) = cancel.register_child(video_child) else {
        drop(video_stdin);
        drop(video_stdout);
        if let Some(h) = audio_handle {
            let _ = h.join();
        }
        return;
    };

    // Optionally spawn a concurrent FFmpeg pipe for `@ALP` grayscale matte chunks.
    let (mut alpha_stdin, mut alpha_rx, alpha_full_range, alpha_slot, alpha_reader) =
        if let Some(info) = alpha_info.as_ref() {
            let alpha_fmt = usm_video_ffmpeg_format(info.codec).unwrap_or(ffmpeg_input_fmt);
            let alpha_w = if info.width > 0 { info.width } else { width };
            let alpha_h = if info.height > 0 { info.height } else { height };
            let alpha_fps = if info.fps_num > 0 && info.fps_den > 0 {
                format!("{}/{}", info.fps_num, info.fps_den)
            } else {
                fps_arg.clone()
            };
            let full_range = info.color_space == 0;
            match Command::new(&ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    alpha_fmt,
                    "-r",
                    &alpha_fps,
                    "-i",
                    "pipe:0",
                    "-f",
                    "rawvideo",
                    "-pix_fmt",
                    "gray",
                    "-s",
                    &format!("{alpha_w}x{alpha_h}"),
                    "pipe:1",
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut a_child) => {
                    let a_stdin = a_child.stdin.take();
                    let mut a_stdout = a_child.stdout.take();
                    if let Some(a_slot) = cancel.register_child(a_child) {
                        let (a_tx, a_rx) = mpsc::sync_channel::<Vec<u8>>(8);
                        let cancel_ar = Arc::clone(&cancel);
                        let frame_bytes = (alpha_w as usize) * (alpha_h as usize);
                        let handle = thread::spawn(move || {
                            if let Some(ref mut sout) = a_stdout {
                                while !cancel_ar.is_cancelled() {
                                    let mut buf = vec![0u8; frame_bytes];
                                    if read_exact_or_eof(sout, &mut buf, &cancel_ar)
                                        .unwrap_or(false)
                                    {
                                        if a_tx.send(buf).is_err() {
                                            break;
                                        }
                                    } else {
                                        break;
                                    }
                                }
                            }
                        });
                        (a_stdin, Some(a_rx), full_range, Some(a_slot), Some(handle))
                    } else {
                        drop(a_stdin);
                        drop(a_stdout);
                        (None, None, true, None, None)
                    }
                }
                Err(_) => (None, None, true, None, None),
            }
        } else {
            (None, None, true, None, None)
        };

    // Stream `@SFV` and `@ALP` chunks directly from disk/ISO into FFmpeg stdin pipes.
    let cancel_w = Arc::clone(&cancel);
    let demux_writer = thread::spawn(move || {
        if demuxer.reset().is_err() {
            return;
        }
        let mut video_ch: Option<u8> = None;
        let mut alpha_ch: Option<u8> = None;
        let mut video_broken = false;
        let mut alpha_broken = alpha_stdin.is_none();

        while !cancel_w.is_cancelled() && !video_broken {
            match demuxer.read_next_chunk() {
                Ok(Some(chunk)) => {
                    if !chunk.is_stream_payload() || chunk.payload.is_empty() {
                        continue;
                    }
                    if chunk.magic == *b"@SFV"
                        && *video_ch.get_or_insert(chunk.channel) == chunk.channel
                    {
                        if let Some(ref mut sin) = video_stdin {
                            if sin.write_all(&chunk.payload).is_err() {
                                video_broken = true;
                            }
                        }
                    } else if !alpha_broken
                        && chunk.magic == *b"@ALP"
                        && *alpha_ch.get_or_insert(chunk.channel) == chunk.channel
                    {
                        if let Some(ref mut asin) = alpha_stdin {
                            if asin.write_all(&chunk.payload).is_err() {
                                alpha_broken = true;
                                alpha_stdin = None;
                            }
                        }
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
        // Dropping `video_stdin` and `alpha_stdin` here signals EOF cleanly to FFmpeg.
    });

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let mut receiver_closed = false;
    if let Some(ref mut sout) = video_stdout {
        while !cancel.is_cancelled() {
            let mut buf = vec![0u8; frame_bytes];
            if read_exact_or_eof(sout, &mut buf, &cancel).unwrap_or(false) {
                if let Some(rx) = alpha_rx.as_ref() {
                    match rx.recv() {
                        Ok(plane) => {
                            composite_usm_alpha_plane(&mut buf, Some(&plane), alpha_full_range);
                        }
                        Err(_) => {
                            alpha_rx = None;
                        }
                    }
                }
                if frame_tx
                    .send(DecodedVideoFrame {
                        width,
                        height,
                        rgba: buf,
                    })
                    .is_err()
                {
                    receiver_closed = true;
                    break;
                }
            } else {
                break;
            }
        }
    }

    drop(alpha_rx);
    if receiver_closed || cancel.is_cancelled() {
        cancel.cancel();
    }
    finish_child(&video_slot, true);
    if let Some(ref a_slot) = alpha_slot {
        finish_child(a_slot, true);
    }
    let _ = demux_writer.join();
    if let Some(h) = alpha_reader {
        let _ = h.join();
    }
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pmf_decode_pipeline<R: Read + std::io::Seek + Send + 'static>(
    ffmpeg: PathBuf,
    mut demuxer: PsmfDemuxer<R>,
    width: u32,
    height: u32,
    audio_channels: u16,
    audio_rate: u32,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    audio_tx: mpsc::SyncSender<DecodedMovieAudio>,
    cancel: Arc<PmfCancelState>,
) {
    // 1. Demux elementary H.264 video + Sony ATRAC3plus audio packets via pure-Rust `PsmfDemuxer`,
    // recording leading 90 kHz PTS timestamps for A/V sync offset compensation.
    let mut h264_es = Vec::with_capacity(2 * 1024 * 1024);
    let mut at3_es = Vec::with_capacity(512 * 1024);
    let mut first_video_pts: Option<u64> = None;
    let mut first_audio_pts: Option<u64> = None;

    while !cancel.is_cancelled() {
        match demuxer.next_packet() {
            Ok(Some(pkt)) => match pkt.stream {
                StreamKind::VideoH264 => {
                    if first_video_pts.is_none() {
                        first_video_pts = pkt.pts;
                    }
                    h264_es.extend_from_slice(&pkt.payload);
                }
                StreamKind::AudioAtrac3Plus => {
                    if first_audio_pts.is_none() {
                        first_audio_pts = pkt.pts;
                    }
                    at3_es.extend_from_slice(&pkt.payload);
                }
            },
            Ok(None) => break,
            Err(_) => return,
        }
    }
    if cancel.is_cancelled() || h264_es.is_empty() {
        return;
    }

    let av_pts_offset_secs = match (first_video_pts, first_audio_pts) {
        (Some(v), Some(a)) => {
            ((v as i64 - a as i64) as f64 / (PTS_CLOCK_HZ as f64)).clamp(-1.5, 1.5)
        }
        _ => 0.0,
    };

    // 2. Decode Sony ATRAC3plus audio track (wrapped in Sony EA3 OMA) concurrently if present.
    let audio_handle = if let Some(oma_bytes) = wrap_psp_atrac3plus_as_oma(&at3_es) {
        let ff_audio = ffmpeg.clone();
        let cancel_a = Arc::clone(&cancel);
        Some(thread::spawn(move || {
            if let Some(pcm) = decode_oma_audio_via_ffmpeg(
                &ff_audio,
                &oma_bytes,
                audio_channels,
                audio_rate,
                &cancel_a,
            ) {
                let _ = audio_tx.send(DecodedMovieAudio {
                    samples: pcm,
                    channels: audio_channels,
                    sample_rate: audio_rate,
                    av_pts_offset_secs,
                });
            }
        }))
    } else {
        None
    };

    // 3. Stream raw Annex-B H.264 video through FFmpeg pipe into RGBA8888 frames.
    pipe_video_es_to_ffmpeg(
        &ffmpeg,
        "h264",
        "30000/1001",
        h264_es,
        width,
        height,
        None,
        true,
        frame_tx,
        &cancel,
    );
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}

/// Composites an optional decoded `@ALP` grayscale luma plane onto an RGBA8 video frame.
/// Leaves the frame untouched (opaque) when `alpha_y` is absent or empty.
fn composite_usm_alpha_plane(rgba: &mut [u8], alpha_y: Option<&[u8]>, full_range: bool) {
    if let Some(plane) = alpha_y {
        if !plane.is_empty() {
            apply_luma_alpha_to_rgba(rgba, plane, full_range);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pipe_video_es_to_ffmpeg(
    ffmpeg: &Path,
    input_fmt: &str,
    fps_arg: &str,
    video_es: Vec<u8>,
    width: u32,
    height: u32,
    mut alpha_rx: Option<Receiver<Vec<u8>>>,
    alpha_full_range: bool,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    cancel: &Arc<PmfCancelState>,
) {
    let mut child = match Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            input_fmt,
            "-r",
            fps_arg,
            "-i",
            "pipe:0",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{width}x{height}"),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return,
    };

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let Some(child_slot) = cancel.register_child(child) else {
        drop(stdin);
        drop(stdout);
        return;
    };
    let cancel_w = Arc::clone(cancel);

    let writer = thread::spawn(move || {
        if let Some(ref mut sin) = stdin {
            for chunk in video_es.chunks(64 * 1024) {
                if cancel_w.is_cancelled() || sin.write_all(chunk).is_err() {
                    break;
                }
            }
        }
    });

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let mut receiver_closed = false;
    if let Some(ref mut sout) = stdout {
        while !cancel.is_cancelled() {
            let mut buf = vec![0u8; frame_bytes];
            if read_exact_or_eof(sout, &mut buf, cancel).unwrap_or(false) {
                if let Some(rx) = alpha_rx.as_ref() {
                    match rx.recv() {
                        Ok(plane) => {
                            composite_usm_alpha_plane(&mut buf, Some(&plane), alpha_full_range);
                        }
                        Err(_) => {
                            // `@ALP` stream ended or failed to decode; continue opaque cleanly.
                            alpha_rx = None;
                        }
                    }
                }
                if frame_tx
                    .send(DecodedVideoFrame {
                        width,
                        height,
                        rgba: buf,
                    })
                    .is_err()
                {
                    receiver_closed = true;
                    break;
                }
            } else {
                break;
            }
        }
    }

    drop(alpha_rx);
    if receiver_closed || cancel.is_cancelled() {
        cancel.cancel();
    }
    finish_child(&child_slot, true);
    let _ = writer.join();
}

fn decode_oma_audio_via_ffmpeg(
    ffmpeg: &Path,
    oma_bytes: &[u8],
    channels: u16,
    sample_rate: u32,
    cancel: &Arc<PmfCancelState>,
) -> Option<Vec<i16>> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut child = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "oma",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-ac",
            &channels.to_string(),
            "-ar",
            &sample_rate.to_string(),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    let child_slot = cancel.register_child(child)?;
    let payload = oma_bytes.to_vec();
    let cancel_w = Arc::clone(cancel);
    let writer = thread::spawn(move || {
        for chunk in payload.chunks(64 * 1024) {
            if cancel_w.is_cancelled() || stdin.write_all(chunk).is_err() {
                break;
            }
        }
    });

    let mut raw_pcm = Vec::new();
    let mut tmp = [0u8; 32 * 1024];
    let mut read_failed = false;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        match stdout.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw_pcm.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                read_failed = true;
                break;
            }
        }
    }
    finish_child(&child_slot, cancel.is_cancelled() || read_failed);
    let _ = writer.join();

    if cancel.is_cancelled() || raw_pcm.len() < 2 {
        return None;
    }
    let samples: Vec<i16> = raw_pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| i16::from_le_bytes(c))
        .collect();
    Some(samples)
}

fn read_exact_or_eof(
    r: &mut impl Read,
    mut buf: &mut [u8],
    cancel: &PmfCancelState,
) -> std::io::Result<bool> {
    while !buf.is_empty() {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        match r.read(buf) {
            Ok(0) => return Ok(false),
            Ok(n) => {
                let tmp = buf;
                buf = &mut tmp[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::Duration;

    #[test]
    fn idle_pmf_player_reports_fallback_card_and_computes_av_sync_frame() {
        let mut player = PmfVideoPlayer::new();
        let mut audio = AudioPlayer::new();
        assert!(!player.is_decoding_live());
        assert!(!player.is_paused());
        assert!(matches!(
            player.poll(0.016, &mut audio),
            PmfPollState::FallbackCard
        ));
        player.stop(&mut audio);

        // 1.0 second at NTSC 29.97 fps with 0.05s video-ahead PTS offset -> ~28 frames
        let frame_idx = compute_target_video_frame(1.0, 0.05, PSP_FRAME_INTERVAL_SECS);
        assert_eq!(frame_idx, 28);
        assert_eq!(
            compute_target_video_frame(0.01, 0.10, PSP_FRAME_INTERVAL_SECS),
            0
        );
    }

    #[test]
    fn stopping_stream_with_full_frame_channel_does_not_deadlock() {
        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(2);
        let (_audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let (filled_tx, filled_rx) = mpsc::channel::<()>();
        let cancel = Arc::new(PmfCancelState::new());
        let cancel_worker = Arc::clone(&cancel);

        let worker = thread::spawn(move || {
            for i in 0..3 {
                if i == 2 {
                    let _ = filled_tx.send(());
                }
                if frame_tx
                    .send(DecodedVideoFrame {
                        width: 16,
                        height: 16,
                        rgba: vec![0; 16 * 16 * 4],
                    })
                    .is_err()
                {
                    break;
                }
                if cancel_worker.is_cancelled() {
                    break;
                }
            }
        });

        // Wait until the bounded channel is full and the worker is entering the blocking 3rd send.
        filled_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker should fill bounded frame channel");
        thread::sleep(Duration::from_millis(20));

        let mut stream = ActivePmfStream {
            filename: "TEST_OP.pmf".to_string(),
            frame_rx: Some(frame_rx),
            audio_rx: Some(audio_rx),
            audio_started: false,
            paused: false,
            cancel,
            worker: Some(worker),
            frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
            duration_secs: 10.0,
            av_pts_offset_secs: 0.0,
            clock_secs: 0.0,
            presented_frames: 0,
            has_presented_first_frame: false,
        };

        let (done_tx, done_rx) = mpsc::channel();
        let stopper = thread::spawn(move || {
            stream.stop();
            let _ = done_tx.send(());
        });

        done_rx.recv_timeout(Duration::from_secs(2)).expect(
            "ActivePmfStream::stop() deadlocked while frame_tx was blocked on full sync_channel",
        );
        stopper.join().expect("stopper thread should not panic");
    }

    #[test]
    fn read_exact_or_eof_returns_false_on_partial_frame_eof() {
        let cancel = PmfCancelState::new();
        // Exactly half a buffer previously fooled `total == buf.len()` into returning Ok(true).
        let mut cursor = Cursor::new(vec![1u8, 2, 3, 4]);
        let mut buf = vec![0u8; 8];
        assert!(!read_exact_or_eof(&mut cursor, &mut buf, &cancel).unwrap());

        let mut full = Cursor::new(vec![9u8; 8]);
        assert!(read_exact_or_eof(&mut full, &mut buf, &cancel).unwrap());
        assert_eq!(buf, vec![9u8; 8]);
    }

    #[test]
    fn locates_ps3_movie_subdir_and_decodes_usm_audio_pure_rust() {
        let root = std::env::temp_dir().join(format!(
            "ogw_desktop_ps3_movie_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("PS3_GAME/USRDIR/MOVIE")).unwrap();
        std::fs::write(root.join("PS3_GAME/USRDIR/MOVIE/op.usm"), b"CRID").unwrap();
        let mut sfb = vec![0u8; 0x300];
        sfb[0..4].copy_from_slice(b".SFB");
        sfb[0x220..0x22A].copy_from_slice(b"BLJS-10238");
        std::fs::write(root.join("PS3_DISC.SFB"), &sfb).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let found = locate_movie_on_umd(&vfs, "op.usm").expect("should locate PS3 MOVIE/op.usm");
        assert_eq!(found, "PS3_GAME/USRDIR/MOVIE/op.usm");

        // Pure-Rust ADX audio decode matches AudioPlayer handoff
        let pcm = vec![0i16; 128 * 2];
        let adx = ogw_audio::build_synthetic_adx(&pcm, 2, 48_000, None, 0);
        let decoded_adx = decode_usm_audio(&adx, Some(UsmAudioCodec::Adx)).unwrap();
        assert_eq!(decoded_adx.sample_rate, 48_000);
        assert_eq!(decoded_adx.channels, 2);
        assert!(!decoded_adx.samples.is_empty());

        // Pure-Rust HCA audio decode matches AudioPlayer handoff
        let hca = ogw_audio::build_synthetic_hca(2, 48_000, 2, 0, None);
        let decoded_hca = decode_usm_audio(&hca, Some(UsmAudioCodec::Hca)).unwrap();
        assert_eq!(decoded_hca.sample_rate, 48_000);
        assert_eq!(decoded_hca.channels, 2);
        assert!(!decoded_hca.samples.is_empty());

        assert_eq!(
            usm_video_ffmpeg_format(Some(UsmVideoCodec::Mpeg1)),
            Some("mpegvideo")
        );
        assert_eq!(
            usm_video_ffmpeg_format(Some(UsmVideoCodec::H264)),
            Some("h264")
        );
        assert_eq!(usm_video_ffmpeg_format(Some(UsmVideoCodec::Vp9)), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn composites_usm_alpha_luma_plane_and_falls_back_opaque() {
        let mut rgba = vec![10, 20, 30, 255, 40, 50, 60, 255];
        composite_usm_alpha_plane(&mut rgba, None, true);
        assert_eq!(rgba[3], 255);
        assert_eq!(rgba[7], 255);

        composite_usm_alpha_plane(&mut rgba, Some(&[0, 128]), true);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 128);
        assert_eq!(&rgba[0..3], &[10, 20, 30]);
        assert_eq!(&rgba[4..7], &[40, 50, 60]);

        // Studio range (16..=235) maps 16 -> 0 and 235 -> 255
        composite_usm_alpha_plane(&mut rgba, Some(&[16, 235]), false);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 255);
    }

    fn make_test_ending_script() -> MovieOverlayScriptCsv {
        let csv = "\
            ON,LAYER,1000,3000,0,0,0,1.0\r\n\
            ON,ALPHA,1000,2000,0,0,255\r\n\
            ON,ADD_ALPHA,2000,3000,0,-255\r\n\
            ON,POSITION,1000,3000,0,4,320,180,960,540\r\n\
            ON,SCALE,1000,3000,0,1.0,1.0,1.5,1.5\r\n\
            ON,ROTATE,1000,3000,0,0,900\r\n\
            ON,LAYER,2500,4000,2,1,0,2.0\r\n\
            ON,ALPHA,2500,3500,2,0,200\r\n";
        MovieOverlayScriptCsv::parse(csv.as_bytes()).expect("synthetic ending script should parse")
    }

    #[test]
    fn ending_script_index_matches_gen3_filenames_and_rejects_others() {
        assert_eq!(ending_script_index_for_movie("ending01.usm"), Some(1));
        assert_eq!(ending_script_index_for_movie("ending02.usm"), Some(2));
        assert_eq!(ending_script_index_for_movie("ending03.usm"), Some(3));
        assert_eq!(ending_script_index_for_movie("ending04.usm"), Some(4));
        assert_eq!(ending_script_index_for_movie("ending05.usm"), Some(5));
        assert_eq!(ending_script_index_for_movie("ending00.usm"), Some(1));
        assert_eq!(ending_script_index_for_movie("ENDING3.USM"), Some(3));
        assert_eq!(ending_script_index_for_movie("MOVIE/ending02.usm"), Some(2));
        assert_eq!(
            ending_script_index_for_movie("PS3_GAME\\USRDIR\\MOVIE\\ed04.USM"),
            Some(4)
        );
        assert_eq!(ending_script_index_for_movie("ed1.usm"), Some(1));
        assert_eq!(ending_script_index_for_movie("ed5.usm"), Some(5));

        assert_eq!(ending_script_index_for_movie("opening.usm"), None);
        assert_eq!(ending_script_index_for_movie("op.usm"), None);
        assert_eq!(ending_script_index_for_movie("test.pmf"), None);
        assert_eq!(ending_script_index_for_movie("ending01.pmf"), None);
        assert_eq!(ending_script_index_for_movie("ending.usm"), None);
        assert_eq!(ending_script_index_for_movie("ending06.usm"), None);
        assert_eq!(ending_script_index_for_movie("ending_extra.usm"), None);
    }

    #[test]
    fn ending_overlay_evaluates_pts_window_and_alpha_fades() {
        let mut player = PmfVideoPlayer::new();
        player.ending_overlay = Some(EndingOverlayState {
            movie_filename: "ending01.usm".to_string(),
            ending_index: 1,
            script: make_test_ending_script(),
            textures: BTreeMap::new(),
            active_cues: Vec::new(),
        });

        // Before [1000ms, 3000ms]
        assert!(player.evaluate_ending_overlays(0.5).is_empty());

        // Fade-in midpoint at 1.5s -> alpha = 127.5
        let at_1_5 = player.evaluate_ending_overlays(1.5);
        assert_eq!(at_1_5.len(), 1);
        assert_eq!(at_1_5[0].img_idx, 0);
        assert!((at_1_5[0].alpha - 127.5).abs() < 1e-2);
        assert!((at_1_5[0].x - 480.0).abs() < 1e-2);
        assert!((at_1_5[0].scale_x - 1.125).abs() < 1e-3);

        // Peak at 2.0s -> alpha = 255.0
        let at_2_0 = player.evaluate_ending_overlays(2.0);
        assert_eq!(at_2_0.len(), 1);
        assert!((at_2_0[0].alpha - 255.0).abs() < 1e-2);

        // Fade-out midpoint for layer 0 (2.5s) via ADD_ALPHA(-255) & layer 2 fade-in start
        let at_2_5 = player.evaluate_ending_overlays(2.5);
        assert_eq!(at_2_5.len(), 2);
        assert_eq!(at_2_5[0].img_idx, 0);
        assert!((at_2_5[0].alpha - 127.5).abs() < 1e-2);
        assert_eq!(at_2_5[1].img_idx, 2);
        assert_eq!(at_2_5[1].draw_layer, 1);
        assert!(at_2_5[1].alpha.abs() < 1e-2);

        // Layer 0 ended at 3.0s; layer 2 still active at 3.5s with alpha = 200.0
        let at_3_5 = player.evaluate_ending_overlays(3.5);
        assert_eq!(at_3_5.len(), 1);
        assert_eq!(at_3_5[0].img_idx, 2);
        assert!((at_3_5[0].alpha - 200.0).abs() < 1e-2);

        // After all windows end
        assert!(player.evaluate_ending_overlays(4.5).is_empty());
    }

    #[test]
    fn ending_overlay_clears_on_stop_and_movie_finish() {
        let mut player = PmfVideoPlayer::new();
        let mut audio = AudioPlayer::new();

        // 1. Verify stop() clears ending overlay state and attempted filename
        player.ending_overlay = Some(EndingOverlayState {
            movie_filename: "ending02.usm".to_string(),
            ending_index: 2,
            script: make_test_ending_script(),
            textures: BTreeMap::new(),
            active_cues: Vec::new(),
        });
        player.attempted_overlay_filename = Some("ending02.usm".to_string());
        assert!(player.has_ending_overlay());
        player.stop(&mut audio);
        assert!(!player.has_ending_overlay());
        assert!(player.ending_overlay_state().is_none());
        assert!(player.attempted_overlay_filename.is_none());
        assert!(player.active_ending_overlay_cues(&audio).is_empty());

        // 2. Verify PmfPollState::Finished clears ending overlay state cleanly
        let (_frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(1);
        drop(_frame_tx); // immediately disconnected
        let cancel = Arc::new(PmfCancelState::new());
        player.active = Some(ActivePmfStream {
            filename: "ending03.usm".to_string(),
            frame_rx: Some(frame_rx),
            audio_rx: None,
            audio_started: false,
            paused: false,
            cancel,
            worker: None,
            frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
            duration_secs: 10.0,
            av_pts_offset_secs: 0.0,
            clock_secs: 2.0,
            presented_frames: 1,
            has_presented_first_frame: true,
        });
        player.ending_overlay = Some(EndingOverlayState {
            movie_filename: "ending03.usm".to_string(),
            ending_index: 3,
            script: make_test_ending_script(),
            textures: BTreeMap::new(),
            active_cues: Vec::new(),
        });
        player.attempted_overlay_filename = Some("ending03.usm".to_string());

        let state = player.poll(0.016, &mut audio);
        assert!(matches!(state, PmfPollState::Finished));
        assert!(!player.has_ending_overlay());
        assert!(player.ending_overlay_state().is_none());
        assert!(player.attempted_overlay_filename.is_none());
        assert!(!player.is_decoding_live());
    }

    #[test]
    fn composites_ending_event_cg_behind_alp_masked_frame() {
        // 4×2 synthetic ending frame: left half transparent (alpha=0), right half opaque red.
        let mut rgba = Vec::with_capacity(4 * 2 * 4);
        for _y in 0..2 {
            for x in 0..4 {
                if x < 2 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    rgba.extend_from_slice(&[255, 0, 0, 255]);
                }
            }
        }
        let mut frame = DecodedVideoFrame {
            width: 4,
            height: 2,
            rgba,
        };
        // Full-coverage blue Event CG at 4×2 placed on draw_layer=0 behind the @ALP video.
        let mut tex_rgba = Vec::with_capacity(4 * 2 * 4);
        for _ in 0..8 {
            tex_rgba.extend_from_slice(&[0, 0, 255, 255]);
        }
        let mut textures = BTreeMap::new();
        textures.insert(
            0,
            CachedOverlayTexture {
                width: 4,
                height: 2,
                rgba: Arc::new(tex_rgba),
            },
        );
        let layers = vec![MovieOverlayLayerState {
            img_idx: 0,
            draw_layer: 0,
            img_layer: 0,
            z: 0.0,
            alpha: 255.0,
            anchor: 4,
            x: 640.0,
            y: 360.0,
            // Scale the 4×2 synthetic CG to cover the 1280×720 reference canvas.
            scale_x: ENDING_OVERLAY_REF_WIDTH / 4.0,
            scale_y: ENDING_OVERLAY_REF_HEIGHT / 2.0,
            rotation_deg: 0.0,
        }];

        assert!(composite_ending_overlay_frame(
            &mut frame, &layers, &textures
        ));
        // Transparent region reveals blue Event CG; opaque region preserves red movie frame.
        assert_eq!(&frame.rgba[0..4], &[0, 0, 255, 255]);
        assert_eq!(&frame.rgba[8..12], &[255, 0, 0, 255]);
    }

    #[test]
    fn poll_reports_loading_before_first_frame_then_new_frame_and_fallback_on_early_disconnect() {
        let mut audio = AudioPlayer::new();

        // 1. Active stream whose worker hasn't emitted frame 0 yet reports Loading, then
        //    NewFrame once frame 0 arrives, KeepCurrentFrame while pacing, then Finished on EOF.
        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(4);
        let (_audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let mut player = PmfVideoPlayer {
            active: Some(ActivePmfStream {
                filename: "op.usm".to_string(),
                frame_rx: Some(frame_rx),
                audio_rx: Some(audio_rx),
                audio_started: false,
                paused: false,
                cancel: Arc::new(PmfCancelState::new()),
                worker: None,
                frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
                duration_secs: 90.0,
                av_pts_offset_secs: 0.0,
                clock_secs: 0.0,
                presented_frames: 0,
                has_presented_first_frame: false,
            }),
            attempted_filename: Some("op.usm".to_string()),
            ending_overlay: None,
            attempted_overlay_filename: None,
        };

        assert!(matches!(
            player.poll(0.016, &mut audio),
            PmfPollState::Loading
        ));

        frame_tx
            .send(DecodedVideoFrame {
                width: 2,
                height: 2,
                rgba: vec![255; 16],
            })
            .unwrap();
        assert!(matches!(
            player.poll(0.016, &mut audio),
            PmfPollState::NewFrame(_)
        ));
        // Still within the first frame's pacing interval -> KeepCurrentFrame.
        assert!(matches!(
            player.poll(0.005, &mut audio),
            PmfPollState::KeepCurrentFrame
        ));

        // Closing the channel after frame 0 transitions cleanly to Finished.
        drop(frame_tx);
        assert!(matches!(
            player.poll(0.05, &mut audio),
            PmfPollState::Finished
        ));

        // 2. If the worker disconnects before emitting frame 0, fall back to FallbackCard.
        let (early_tx, early_rx) = mpsc::sync_channel::<DecodedVideoFrame>(1);
        drop(early_tx);
        let (_early_audio_tx, early_audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let mut failed_player = PmfVideoPlayer {
            active: Some(ActivePmfStream {
                filename: "broken.usm".to_string(),
                frame_rx: Some(early_rx),
                audio_rx: Some(early_audio_rx),
                audio_started: false,
                paused: false,
                cancel: Arc::new(PmfCancelState::new()),
                worker: None,
                frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
                duration_secs: 10.0,
                av_pts_offset_secs: 0.0,
                clock_secs: 0.0,
                presented_frames: 0,
                has_presented_first_frame: false,
            }),
            attempted_filename: Some("broken.usm".to_string()),
            ending_overlay: None,
            attempted_overlay_filename: None,
        };
        assert!(matches!(
            failed_player.poll(0.016, &mut audio),
            PmfPollState::FallbackCard
        ));
    }
}
