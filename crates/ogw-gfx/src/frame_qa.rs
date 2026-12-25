//! Pure-Rust deterministic rendered-frame defect detection, virtual `480×272` UI geometry
//! linting, and golden-frame RGBA visual diffing.

use serde::{Deserialize, Serialize};

use std::collections::HashSet;

use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::hub_ui::HIT_DELETE_BASE;
use crate::vn_ui::UiHitRect;

/// Severity level for a visual or layout QA flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualQaSeverity {
    Info,
    Warn,
    Error,
}

/// Classification of a pixel-level or UI geometry defect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisualQaKind {
    /// Unexpected solid, black, or blank frame when visible content is expected.
    SolidBlackFrame,
    /// Solid right/bottom black strips inside active content (e.g., uncropped 512×512 textures).
    PaddedEdgeBleed,
    /// High ratio of clipped-magenta/corrupt pixels or suspicious uniform-flat clipping regions.
    CorruptFlatArtifact,
    /// UI quad crosses virtual `480×272` bounds beyond 1px tolerance.
    UiQuadOutOfBounds,
    /// Interactive `UiHitRect` crosses virtual `480×272` bounds beyond 1px tolerance.
    HitRectOutOfBounds,
    /// Two interactive `UiHitRect`s overlap unexpectedly.
    HitRectOverlap,
    /// Interactive `UiHitRect` has zero or negative width/height.
    HitRectDegenerate,
}

/// Structured visual or UI geometry QA defect emitted by [`analyze_rendered_frame`] or
/// [`lint_ui_layout`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualQaFlag {
    pub kind: VisualQaKind,
    pub severity: VisualQaSeverity,
    pub code: String,
    pub message: String,
    /// Optional offending rectangle in virtual `480×272` coordinates `[x, y, w, h]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f32; 4]>,
    /// Optional numeric metric supporting the flag (e.g. non-black ratio, bleed px, overlap area).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<f32>,
}

/// Context describing what the engine expected to be visible in the analyzed frame.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameQaContext {
    pub expects_visible_content: bool,
    pub has_visible_dialogue: bool,
    pub has_visible_bg: bool,
    pub has_visible_actors: bool,
    /// Active screen fade alpha (`0.0` = clear, `1.0` = fully faded). Solid frames during deep
    /// fades (`fade_alpha >= 0.85`) are considered intentional.
    pub fade_alpha: f32,
    /// Optional active content viewport `[x, y, w, h]` in physical pixels (excluding letterboxing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_viewport_px: Option<[u32; 4]>,
}

/// Configuration for pixel-level golden-frame diffing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FrameDiffOptions {
    /// Per-channel absolute difference threshold (`0..=255`) above which a pixel counts as changed.
    pub channel_tolerance: u8,
    /// Changed-pixel ratio (`0.0..=1.0`) threshold used by callers to decide pass/fail.
    pub max_changed_ratio: f32,
}

impl Default for FrameDiffOptions {
    fn default() -> Self {
        Self {
            channel_tolerance: 4,
            max_changed_ratio: 0.005,
        }
    }
}

/// Quantitative comparison metrics between a baseline RGBA frame and a candidate RGBA frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameDiffMetrics {
    pub baseline_width: u32,
    pub baseline_height: u32,
    pub candidate_width: u32,
    pub candidate_height: u32,
    pub dimensions_match: bool,
    pub total_pixels: usize,
    pub changed_pixels: usize,
    pub changed_ratio: f32,
    pub rmse: f32,
    pub max_channel_delta: u8,
    pub mean_abs_delta: f32,
}

const OOB_TOLERANCE: f32 = 1.0;
const MAX_QUAD_OOB_FLAGS: usize = 64;
const MAX_HIT_OVERLAP_FLAGS: usize = 64;
const DEEP_FADE_THRESHOLD: f32 = 0.85;
const SOLID_BLACK_LUMA_THRESHOLD: f64 = 10.0;
const SOLID_BLACK_NON_BLACK_RATIO_MAX: f32 = 0.015;
const SOLID_BLACK_LUMA_VARIANCE_MAX: f64 = 1.0;
const EDGE_BLACK_MAX_CHANNEL: u8 = 4;
const EDGE_BLEED_MIN_PX: u32 = 8;
const EDGE_BLEED_MIN_RATIO: f32 = 0.04;
const MAGENTA_RATIO_THRESHOLD: f32 = 0.01;
const FLAT_CLIPPING_RATIO_THRESHOLD: f32 = 0.65;
const DELETE_INDEX_WINDOW: usize = 1_000;
const HIT_OVERLAP_MIN_AXIS: f32 = 0.5;
const DIVIDER_WIDTH_PX: u32 = 2;
const DIVIDER_COLOR_RGBA: [u8; 4] = [0, 128, 148, 255];
const MISSING_PANEL_RGBA: [u8; 4] = [24, 0, 24, 255];
const MISMATCH_OVERLAY_RGBA: [u8; 4] = [255, 0, 200, 255];

/// Outer padding around the grid in [`compose_contact_sheet_rgba`].
pub const CONTACT_SHEET_PADDING_PX: u32 = 8;
/// Horizontal and vertical gap between adjacent contact-sheet cells.
pub const CONTACT_SHEET_GUTTER_PX: u32 = 8;
/// Height of the per-tile label header bar rendered above each contact-sheet image.
pub const CONTACT_SHEET_HEADER_PX: u32 = 18;
/// Border thickness around each contact-sheet cell.
pub const CONTACT_SHEET_BORDER_PX: u32 = 1;

const CONTACT_SHEET_BG_RGBA: [u8; 4] = [13, 17, 23, 255];
const CONTACT_SHEET_BORDER_RGBA: [u8; 4] = [48, 54, 61, 255];
const CONTACT_SHEET_HEADER_RGBA: [u8; 4] = [22, 27, 34, 255];
const CONTACT_SHEET_TEXT_RGBA: [u8; 4] = [230, 237, 243, 255];
const FONT_5X7_WIDTH: u32 = 5;
const FONT_5X7_HEIGHT: u32 = 7;
const FONT_5X7_ADVANCE: u32 = 6;
const CONTACT_SHEET_LABEL_PAD_X: u32 = 4;

#[inline]
fn srgb_luma(r: u8, g: u8, b: u8) -> f64 {
    0.2126 * r as f64 + 0.7152 * g as f64 + 0.0722 * b as f64
}

#[inline]
fn pixel_offset(width: u32, x: u32, y: u32) -> usize {
    (y as usize * width as usize + x as usize) * 4
}

#[inline]
fn is_near_black_edge_px(rgba: &[u8], off: usize) -> bool {
    rgba[off] <= EDGE_BLACK_MAX_CHANNEL
        && rgba[off + 1] <= EDGE_BLACK_MAX_CHANNEL
        && rgba[off + 2] <= EDGE_BLACK_MAX_CHANNEL
}

fn is_solid_black_column(width: u32, rgba: &[u8], x: u32, y0: u32, y1: u32) -> bool {
    let vp_h = (y1 - y0) as usize;
    if vp_h == 0 {
        return false;
    }
    let mut black = 0usize;
    for y in y0..y1 {
        let off = pixel_offset(width, x, y);
        if is_near_black_edge_px(rgba, off) {
            black += 1;
        }
    }
    // >= 99.5% near-black pixels using exact integer math.
    black * 1000 >= vp_h * 995
}

fn is_solid_black_row(width: u32, rgba: &[u8], y: u32, x0: u32, x1: u32) -> bool {
    let vp_w = (x1 - x0) as usize;
    if vp_w == 0 {
        return false;
    }
    let mut black = 0usize;
    for x in x0..x1 {
        let off = pixel_offset(width, x, y);
        if is_near_black_edge_px(rgba, off) {
            black += 1;
        }
    }
    black * 1000 >= vp_w * 995
}

fn is_symmetric_bar(primary: u32, opposite: u32) -> bool {
    if opposite < 4 {
        return false;
    }
    let min_side = primary.min(opposite) as f32;
    let max_side = primary.max(opposite).max(1) as f32;
    let diff = (primary as i64 - opposite as i64).abs();
    let max_allowed_diff = (primary.max(opposite) as i64 / 3).max(4);
    min_side / max_side >= 0.6 && diff <= max_allowed_diff
}

fn rect_oob_overflow(rect: [f32; 4]) -> f32 {
    let [x, y, w, h] = rect;
    let left = (0.0 - x).max(0.0);
    let top = (0.0 - y).max(0.0);
    let right = (x + w - VIRTUAL_WIDTH).max(0.0);
    let bottom = (y + h - VIRTUAL_HEIGHT).max(0.0);
    left.max(top).max(right).max(bottom)
}

fn is_rect_oob(rect: [f32; 4]) -> bool {
    let [x, y, w, h] = rect;
    x < -OOB_TOLERANCE
        || x + w > VIRTUAL_WIDTH + OOB_TOLERANCE
        || y < -OOB_TOLERANCE
        || y + h > VIRTUAL_HEIGHT + OOB_TOLERANCE
}

fn is_delete_hit_index(idx: usize) -> bool {
    (HIT_DELETE_BASE..HIT_DELETE_BASE + DELETE_INDEX_WINDOW).contains(&idx)
}

fn is_contained_in_card(del: &UiHitRect, card: &UiHitRect) -> bool {
    if !is_delete_hit_index(del.index) || card.index >= HIT_DELETE_BASE {
        return false;
    }
    if card.index == del.index - HIT_DELETE_BASE {
        return true;
    }
    let [dx, dy, dw, dh] = del.rect;
    let [cx, cy, cw, ch] = card.rect;
    let tol = 0.5;
    dw * dh < cw * ch
        && dx >= cx - tol
        && dy >= cy - tol
        && dx + dw <= cx + cw + tol
        && dy + dh <= cy + ch + tol
}

fn is_intentional_delete_card_pair(a: &UiHitRect, b: &UiHitRect) -> bool {
    is_contained_in_card(a, b) || is_contained_in_card(b, a)
}

#[inline]
fn sample_rgba_opt(w: u32, h: u32, rgba: &[u8], x: u32, y: u32) -> Option<[u8; 4]> {
    if x >= w || y >= h {
        return None;
    }
    let idx = (y as usize * w as usize + x as usize).checked_mul(4)?;
    if idx + 4 > rgba.len() {
        return None;
    }
    Some([rgba[idx], rgba[idx + 1], rgba[idx + 2], rgba[idx + 3]])
}

/// Runs deterministic pixel-level QA checks on an RGBA8 framebuffer.
pub fn analyze_rendered_frame(
    width: u32,
    height: u32,
    rgba: &[u8],
    ctx: &FrameQaContext,
) -> Vec<VisualQaFlag> {
    if width == 0 || height == 0 {
        return Vec::new();
    }
    let needed = match (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) => n,
        None => return Vec::new(),
    };
    if rgba.len() < needed {
        return Vec::new();
    }

    let (x0, y0, x1, y1) = match ctx.active_viewport_px {
        Some([vx, vy, vw, vh]) => {
            let x0 = vx.min(width);
            let y0 = vy.min(height);
            let x1 = vx.saturating_add(vw).min(width);
            let y1 = vy.saturating_add(vh).min(height);
            (x0, y0, x1, y1)
        }
        None => (0, 0, width, height),
    };
    if x1 <= x0 || y1 <= y0 {
        return Vec::new();
    }

    let vp_w = x1 - x0;
    let vp_h = y1 - y0;
    let total_px = vp_w as usize * vp_h as usize;

    let mut sum_luma = 0.0_f64;
    let mut sum_luma_sq = 0.0_f64;
    let mut non_black_count = 0usize;
    let mut magenta_count = 0usize;
    let mut saturated_buckets = vec![0u32; 4096];

    for y in y0..y1 {
        let row_start = y as usize * width as usize;
        for x in x0..x1 {
            let off = (row_start + x as usize) * 4;
            let r = rgba[off];
            let g = rgba[off + 1];
            let b = rgba[off + 2];
            let a = rgba[off + 3];

            let luma = srgb_luma(r, g, b);
            sum_luma += luma;
            sum_luma_sq += luma * luma;
            if luma > SOLID_BLACK_LUMA_THRESHOLD {
                non_black_count += 1;
            }

            if r >= 240 && g <= 20 && b >= 240 && a >= 200 {
                magenta_count += 1;
            }

            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            if max_c > 24 && min_c < 232 && max_c - min_c >= 48 {
                let bucket =
                    (((r >> 4) as usize) << 8) | (((g >> 4) as usize) << 4) | ((b >> 4) as usize);
                saturated_buckets[bucket] += 1;
            }
        }
    }

    let total_f64 = total_px as f64;
    let total_f32 = total_px as f32;
    let mean_luma = sum_luma / total_f64;
    let luma_variance = (sum_luma_sq / total_f64 - mean_luma * mean_luma).max(0.0);
    let non_black_ratio = non_black_count as f32 / total_f32;
    let magenta_ratio = magenta_count as f32 / total_f32;
    let is_deep_fade = ctx.fade_alpha >= DEEP_FADE_THRESHOLD;
    let expects_content = ctx.expects_visible_content
        || ctx.has_visible_dialogue
        || ctx.has_visible_bg
        || ctx.has_visible_actors;

    let mut flags = Vec::new();
    let mut flagged_solid_black = false;

    if expects_content && !is_deep_fade {
        let too_dark = non_black_ratio < SOLID_BLACK_NON_BLACK_RATIO_MAX;
        let flat_uniform = luma_variance < SOLID_BLACK_LUMA_VARIANCE_MAX
            && magenta_ratio <= MAGENTA_RATIO_THRESHOLD;
        if too_dark || flat_uniform {
            flagged_solid_black = true;
            let message = if too_dark {
                format!(
                    "Unexpected solid/black frame (non-black coverage {:.2}%, mean luma {:.1}, std {:.2})",
                    non_black_ratio * 100.0,
                    mean_luma,
                    luma_variance.sqrt()
                )
            } else {
                format!(
                    "Unexpected flat uniform frame (mean luma {:.1}, variance {:.3}, non-black coverage {:.2}%)",
                    mean_luma,
                    luma_variance,
                    non_black_ratio * 100.0
                )
            };
            flags.push(VisualQaFlag {
                kind: VisualQaKind::SolidBlackFrame,
                severity: VisualQaSeverity::Error,
                code: "pixel_solid_black_frame".to_string(),
                message,
                rect: Some([0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT]),
                metric: Some(non_black_ratio),
            });
        }
    }

    if !flagged_solid_black && !is_deep_fade {
        let mut right_black = 0u32;
        for step in 0..vp_w {
            let x = x1 - 1 - step;
            if is_solid_black_column(width, rgba, x, y0, y1) {
                right_black += 1;
            } else {
                break;
            }
        }
        let mut left_black = 0u32;
        for step in 0..vp_w {
            let x = x0 + step;
            if is_solid_black_column(width, rgba, x, y0, y1) {
                left_black += 1;
            } else {
                break;
            }
        }
        let right_frac = right_black as f32 / vp_w as f32;
        let right_matches_pot = (right_frac - 32.0 / 512.0).abs() <= 0.015;
        if right_black >= EDGE_BLEED_MIN_PX
            && right_frac >= EDGE_BLEED_MIN_RATIO
            && !is_symmetric_bar(right_black, left_black)
        {
            let rect_w = VIRTUAL_WIDTH * right_frac;
            let pot_note = if right_matches_pot {
                " (matches PSP 512->480 padding)"
            } else {
                ""
            };
            flags.push(VisualQaFlag {
                kind: VisualQaKind::PaddedEdgeBleed,
                severity: VisualQaSeverity::Warn,
                code: "pixel_padded_edge_bleed".to_string(),
                message: format!(
                    "Asymmetric right-edge black bleed: {right_black}px ({:.2}% of active width, left={left_black}px){pot_note}",
                    right_frac * 100.0
                ),
                rect: Some([VIRTUAL_WIDTH - rect_w, 0.0, rect_w, VIRTUAL_HEIGHT]),
                metric: Some(right_frac),
            });
        }

        let mut bottom_black = 0u32;
        for step in 0..vp_h {
            let y = y1 - 1 - step;
            if is_solid_black_row(width, rgba, y, x0, x1) {
                bottom_black += 1;
            } else {
                break;
            }
        }
        let mut top_black = 0u32;
        for step in 0..vp_h {
            let y = y0 + step;
            if is_solid_black_row(width, rgba, y, x0, x1) {
                top_black += 1;
            } else {
                break;
            }
        }
        let bottom_frac = bottom_black as f32 / vp_h as f32;
        let bottom_matches_pot = (bottom_frac - 240.0 / 512.0).abs() <= 0.025;
        if bottom_black >= EDGE_BLEED_MIN_PX
            && bottom_frac >= EDGE_BLEED_MIN_RATIO
            && !is_symmetric_bar(bottom_black, top_black)
        {
            let rect_h = VIRTUAL_HEIGHT * bottom_frac;
            let pot_note = if bottom_matches_pot {
                " (matches PSP 512->272 padding)"
            } else {
                ""
            };
            flags.push(VisualQaFlag {
                kind: VisualQaKind::PaddedEdgeBleed,
                severity: VisualQaSeverity::Warn,
                code: "pixel_padded_edge_bleed".to_string(),
                message: format!(
                    "Asymmetric bottom-edge black bleed: {bottom_black}px ({:.2}% of active height, top={top_black}px){pot_note}",
                    bottom_frac * 100.0
                ),
                rect: Some([0.0, VIRTUAL_HEIGHT - rect_h, VIRTUAL_WIDTH, rect_h]),
                metric: Some(bottom_frac),
            });
        }
    }

    if magenta_ratio > MAGENTA_RATIO_THRESHOLD {
        flags.push(VisualQaFlag {
            kind: VisualQaKind::CorruptFlatArtifact,
            severity: VisualQaSeverity::Error,
            code: "pixel_corrupt_magenta".to_string(),
            message: format!(
                "Detected corrupt hot-magenta pixels covering {:.2}% of active viewport",
                magenta_ratio * 100.0
            ),
            rect: None,
            metric: Some(magenta_ratio),
        });
    } else if ctx.has_visible_dialogue || ctx.has_visible_actors {
        let mut best_bucket = 0usize;
        let mut best_count = 0u32;
        for (idx, &count) in saturated_buckets.iter().enumerate() {
            if count > best_count {
                best_count = count;
                best_bucket = idx;
            }
        }
        let best_ratio = best_count as f32 / total_f32;
        if best_ratio >= FLAT_CLIPPING_RATIO_THRESHOLD {
            let br = ((best_bucket >> 8) & 0x0f) * 16 + 8;
            let bg = ((best_bucket >> 4) & 0x0f) * 16 + 8;
            let bb = (best_bucket & 0x0f) * 16 + 8;
            flags.push(VisualQaFlag {
                kind: VisualQaKind::CorruptFlatArtifact,
                severity: VisualQaSeverity::Warn,
                code: "pixel_flat_clipping".to_string(),
                message: format!(
                    "Large uniform saturated region (~RGB({br},{bg},{bb})) covers {:.2}% of active viewport",
                    best_ratio * 100.0
                ),
                rect: None,
                metric: Some(best_ratio),
            });
        }
    }

    flags
}

/// Lints virtual `480×272` UI quads and interactive hit rectangles for bounds violations,
/// unexpected overlaps, and degenerate targets.
pub fn lint_ui_layout(quads: &[QuadCommand], hits: &[UiHitRect]) -> Vec<VisualQaFlag> {
    let mut flags = Vec::new();
    let mut seen_oob_quads: HashSet<[u32; 4]> = HashSet::new();
    let mut oob_quad_count = 0usize;

    for q in quads {
        if oob_quad_count >= MAX_QUAD_OOB_FLAGS {
            break;
        }
        if q.apply_camera || q.color[3] <= 0.001 {
            continue;
        }
        let [x, y, w, h] = q.rect;
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
            continue;
        }
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
        if is_rect_oob(q.rect) {
            let key = [x.to_bits(), y.to_bits(), w.to_bits(), h.to_bits()];
            if seen_oob_quads.insert(key) {
                oob_quad_count += 1;
                let overflow = rect_oob_overflow(q.rect);
                flags.push(VisualQaFlag {
                    kind: VisualQaKind::UiQuadOutOfBounds,
                    severity: VisualQaSeverity::Warn,
                    code: "ui_quad_oob".to_string(),
                    message: format!(
                        "UI quad [{x:.1}, {y:.1}, {w:.1}, {h:.1}] extends {overflow:.1}px beyond 480×272 bounds"
                    ),
                    rect: Some(q.rect),
                    metric: Some(overflow),
                });
            }
        }
    }

    let mut valid_hits = Vec::with_capacity(hits.len());
    for hit in hits {
        let [x, y, w, h] = hit.rect;
        let finite = x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite();
        if !finite || w <= 0.0 || h <= 0.0 {
            flags.push(VisualQaFlag {
                kind: VisualQaKind::HitRectDegenerate,
                severity: VisualQaSeverity::Error,
                code: "ui_hit_degenerate".to_string(),
                message: format!(
                    "Interactive hit rect #{} is degenerate: [{x:.2}, {y:.2}, {w:.2}, {h:.2}]",
                    hit.index
                ),
                rect: finite.then_some(hit.rect),
                metric: (w.is_finite() && h.is_finite()).then_some(w * h),
            });
            continue;
        }
        if is_rect_oob(hit.rect) {
            let overflow = rect_oob_overflow(hit.rect);
            flags.push(VisualQaFlag {
                kind: VisualQaKind::HitRectOutOfBounds,
                severity: VisualQaSeverity::Error,
                code: "ui_hit_oob".to_string(),
                message: format!(
                    "Interactive hit rect #{} [{x:.1}, {y:.1}, {w:.1}, {h:.1}] extends {overflow:.1}px beyond 480×272 bounds",
                    hit.index
                ),
                rect: Some(hit.rect),
                metric: Some(overflow),
            });
        }
        valid_hits.push(*hit);
    }

    let mut overlap_count = 0usize;
    'outer: for i in 0..valid_hits.len() {
        let a = valid_hits[i];
        let [ax, ay, aw, ah] = a.rect;
        for b in &valid_hits[i + 1..] {
            if is_intentional_delete_card_pair(&a, b) {
                continue;
            }
            let [bx, by, bw, bh] = b.rect;
            let ix0 = ax.max(bx);
            let iy0 = ay.max(by);
            let ix1 = (ax + aw).min(bx + bw);
            let iy1 = (ay + ah).min(by + bh);
            let iw = ix1 - ix0;
            let ih = iy1 - iy0;
            if iw > HIT_OVERLAP_MIN_AXIS && ih > HIT_OVERLAP_MIN_AXIS {
                let area = iw * ih;
                flags.push(VisualQaFlag {
                    kind: VisualQaKind::HitRectOverlap,
                    severity: VisualQaSeverity::Warn,
                    code: "ui_hit_overlap".to_string(),
                    message: format!(
                        "Interactive hit rects #{} and #{} overlap by {iw:.1}×{ih:.1}px (area {area:.1})",
                        a.index, b.index
                    ),
                    rect: Some([ix0, iy0, iw, ih]),
                    metric: Some(area),
                });
                overlap_count += 1;
                if overlap_count >= MAX_HIT_OVERLAP_FLAGS {
                    break 'outer;
                }
            }
        }
    }

    flags
}

/// Computes RMSE, max channel delta, mean absolute delta, and changed-pixel ratio between two
/// RGBA8 frames.
///
/// Metrics (`rmse`, `mean_abs_delta`, `max_channel_delta`) are calculated across all 4 RGBA
/// channels over the union `(max_w, max_h)`. Pixels absent from either frame (dimension mismatch
/// or truncated input) count as changed with channel delta `255` on every channel.
pub fn diff_rgba_frames(
    baseline_w: u32,
    baseline_h: u32,
    baseline_rgba: &[u8],
    candidate_w: u32,
    candidate_h: u32,
    candidate_rgba: &[u8],
    options: FrameDiffOptions,
) -> FrameDiffMetrics {
    let max_w = baseline_w.max(candidate_w);
    let max_h = baseline_h.max(candidate_h);
    let dimensions_match = baseline_w == candidate_w && baseline_h == candidate_h;
    let total_pixels = (max_w as usize)
        .checked_mul(max_h as usize)
        .unwrap_or_default();
    if total_pixels == 0 {
        return FrameDiffMetrics {
            baseline_width: baseline_w,
            baseline_height: baseline_h,
            candidate_width: candidate_w,
            candidate_height: candidate_h,
            dimensions_match,
            total_pixels: 0,
            changed_pixels: 0,
            changed_ratio: 0.0,
            rmse: 0.0,
            max_channel_delta: 0,
            mean_abs_delta: 0.0,
        };
    }

    let mut sum_sq = 0u64;
    let mut sum_abs = 0u64;
    let mut max_channel_delta = 0u8;
    let mut changed_pixels = 0usize;

    for y in 0..max_h {
        for x in 0..max_w {
            match (
                sample_rgba_opt(baseline_w, baseline_h, baseline_rgba, x, y),
                sample_rgba_opt(candidate_w, candidate_h, candidate_rgba, x, y),
            ) {
                (Some(a), Some(b)) => {
                    let mut px_max = 0u8;
                    for c in 0..4 {
                        let d = (a[c] as i32 - b[c] as i32).unsigned_abs() as u8;
                        sum_sq += (d as u64) * (d as u64);
                        sum_abs += d as u64;
                        if d > px_max {
                            px_max = d;
                        }
                    }
                    if px_max > max_channel_delta {
                        max_channel_delta = px_max;
                    }
                    if px_max > options.channel_tolerance {
                        changed_pixels += 1;
                    }
                }
                _ => {
                    sum_sq += 4 * 255 * 255;
                    sum_abs += 4 * 255;
                    max_channel_delta = 255;
                    changed_pixels += 1;
                }
            }
        }
    }

    let total_channels = (total_pixels * 4) as f64;
    let rmse = (sum_sq as f64 / total_channels).sqrt() as f32;
    let mean_abs_delta = (sum_abs as f64 / total_channels) as f32;
    let changed_ratio = changed_pixels as f32 / total_pixels as f32;

    FrameDiffMetrics {
        baseline_width: baseline_w,
        baseline_height: baseline_h,
        candidate_width: candidate_w,
        candidate_height: candidate_h,
        dimensions_match,
        total_pixels,
        changed_pixels,
        changed_ratio,
        rmse,
        max_channel_delta,
        mean_abs_delta,
    }
}

/// Renders a red-highlight diff RGBA8 image highlighting changed pixels over dimmed grayscale.
///
/// Unchanged pixels render at `0.35×` luminance grayscale, changed pixels render in vivid red
/// scaled by max RGBA channel delta, and out-of-bounds mismatch regions render in bright magenta.
pub fn render_diff_overlay_rgba(
    baseline_w: u32,
    baseline_h: u32,
    baseline_rgba: &[u8],
    candidate_w: u32,
    candidate_h: u32,
    candidate_rgba: &[u8],
    channel_tolerance: u8,
) -> (u32, u32, Vec<u8>) {
    let w = baseline_w.max(candidate_w);
    let h = baseline_h.max(candidate_h);
    let total_bytes = match (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };
    let mut out = vec![0u8; total_bytes];

    for y in 0..h {
        for x in 0..w {
            let dst = pixel_offset(w, x, y);
            let px = match (
                sample_rgba_opt(baseline_w, baseline_h, baseline_rgba, x, y),
                sample_rgba_opt(candidate_w, candidate_h, candidate_rgba, x, y),
            ) {
                (Some(a), Some(b)) => {
                    let mut px_max = 0u8;
                    for c in 0..4 {
                        let d = (a[c] as i32 - b[c] as i32).unsigned_abs() as u8;
                        if d > px_max {
                            px_max = d;
                        }
                    }
                    if px_max > channel_tolerance {
                        [px_max.saturating_add(160), 20, 20, 255]
                    } else {
                        let g = (srgb_luma(b[0], b[1], b[2]) * 0.35)
                            .round()
                            .clamp(0.0, 255.0) as u8;
                        [g, g, g, 255]
                    }
                }
                _ => MISMATCH_OVERLAY_RGBA,
            };
            out[dst..dst + 4].copy_from_slice(&px);
        }
    }

    (w, h, out)
}

/// Renders a side-by-side `[Baseline | Candidate | Red-Highlight Diff]` RGBA8 comparison strip
/// with 2px dark-cyan dividers between panels (`width = max_w * 3 + 4`, `height = max_h`).
pub fn render_side_by_side_diff_rgba(
    baseline_w: u32,
    baseline_h: u32,
    baseline_rgba: &[u8],
    candidate_w: u32,
    candidate_h: u32,
    candidate_rgba: &[u8],
    channel_tolerance: u8,
) -> (u32, u32, Vec<u8>) {
    let max_w = baseline_w.max(candidate_w);
    let max_h = baseline_h.max(candidate_h);
    if max_w == 0 || max_h == 0 {
        return (0, 0, Vec::new());
    }
    let total_w = match max_w
        .checked_mul(3)
        .and_then(|n| n.checked_add(DIVIDER_WIDTH_PX * 2))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };
    let total_bytes = match (total_w as usize)
        .checked_mul(max_h as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };

    let (_, _, diff_rgba) = render_diff_overlay_rgba(
        baseline_w,
        baseline_h,
        baseline_rgba,
        candidate_w,
        candidate_h,
        candidate_rgba,
        channel_tolerance,
    );

    let mut out = vec![0u8; total_bytes];
    let x_div0 = max_w;
    let x_cand = max_w + DIVIDER_WIDTH_PX;
    let x_div1 = x_cand + max_w;
    let x_diff = x_div1 + DIVIDER_WIDTH_PX;

    for y in 0..max_h {
        for x in 0..max_w {
            let base_px = sample_rgba_opt(baseline_w, baseline_h, baseline_rgba, x, y)
                .unwrap_or(MISSING_PANEL_RGBA);
            let b_dst = pixel_offset(total_w, x, y);
            out[b_dst..b_dst + 4].copy_from_slice(&base_px);

            let cand_px = sample_rgba_opt(candidate_w, candidate_h, candidate_rgba, x, y)
                .unwrap_or(MISSING_PANEL_RGBA);
            let c_dst = pixel_offset(total_w, x_cand + x, y);
            out[c_dst..c_dst + 4].copy_from_slice(&cand_px);

            let d_src = pixel_offset(max_w, x, y);
            let d_dst = pixel_offset(total_w, x_diff + x, y);
            out[d_dst..d_dst + 4].copy_from_slice(&diff_rgba[d_src..d_src + 4]);
        }

        for dx in 0..DIVIDER_WIDTH_PX {
            let d0 = pixel_offset(total_w, x_div0 + dx, y);
            out[d0..d0 + 4].copy_from_slice(&DIVIDER_COLOR_RGBA);
            let d1 = pixel_offset(total_w, x_div1 + dx, y);
            out[d1..d1 + 4].copy_from_slice(&DIVIDER_COLOR_RGBA);
        }
    }

    (total_w, max_h, out)
}

/// Stitches three same-size RGBA8 panels (`[Before | After | Diff]`) horizontally with 2px
/// dark-cyan dividers (`width = width * 3 + 4`, `height = height`).
///
/// Returns `(0, 0, Vec::new())` when `width == 0`, `height == 0`, or on arithmetic overflow.
/// Any panel shorter than `width * height * 4` falls back to a solid dark-magenta sentinel color
/// for missing pixels.
pub fn compose_before_after_strip_rgba(
    before: &[u8],
    after: &[u8],
    diff: &[u8],
    width: u32,
    height: u32,
) -> (u32, u32, Vec<u8>) {
    if width == 0 || height == 0 {
        return (0, 0, Vec::new());
    }
    let total_w = match width
        .checked_mul(3)
        .and_then(|n| n.checked_add(DIVIDER_WIDTH_PX * 2))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };
    let total_bytes = match (total_w as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };

    let mut out = vec![0u8; total_bytes];
    let x_div0 = width;
    let x_after = width + DIVIDER_WIDTH_PX;
    let x_div1 = x_after + width;
    let x_diff = x_div1 + DIVIDER_WIDTH_PX;

    for y in 0..height {
        for x in 0..width {
            let before_px =
                sample_rgba_opt(width, height, before, x, y).unwrap_or(MISSING_PANEL_RGBA);
            let b_dst = pixel_offset(total_w, x, y);
            out[b_dst..b_dst + 4].copy_from_slice(&before_px);

            let after_px =
                sample_rgba_opt(width, height, after, x, y).unwrap_or(MISSING_PANEL_RGBA);
            let a_dst = pixel_offset(total_w, x_after + x, y);
            out[a_dst..a_dst + 4].copy_from_slice(&after_px);

            let diff_px = sample_rgba_opt(width, height, diff, x, y).unwrap_or(MISSING_PANEL_RGBA);
            let d_dst = pixel_offset(total_w, x_diff + x, y);
            out[d_dst..d_dst + 4].copy_from_slice(&diff_px);
        }

        for dx in 0..DIVIDER_WIDTH_PX {
            let d0 = pixel_offset(total_w, x_div0 + dx, y);
            out[d0..d0 + 4].copy_from_slice(&DIVIDER_COLOR_RGBA);
            let d1 = pixel_offset(total_w, x_div1 + dx, y);
            out[d1..d1 + 4].copy_from_slice(&DIVIDER_COLOR_RGBA);
        }
    }

    (total_w, height, out)
}

/// Input tile descriptor for [`compose_contact_sheet_rgba`].
#[derive(Debug, Clone, Copy)]
pub struct ContactSheetTile<'a> {
    pub label: &'a str,
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// Stitches labeled RGBA8 screenshots into a dark-slate contact-sheet grid.
///
/// When `tiles.len() < cols`, the grid clamps `effective_cols = cols.max(1).min(tiles.len())` so
/// small sweeps do not leave empty trailing columns. When `tiles.len() >= cols`, it uses
/// `cols.max(1)` columns and `tiles.len().div_ceil(effective_cols)` rows.
///
/// Each cell has a [`CONTACT_SHEET_BORDER_PX`] border, a [`CONTACT_SHEET_HEADER_PX`] bar with
/// built-in 5×7 pixel-bitmap ASCII text (truncated with `..` when wider than `tile_w - 8`), and a
/// `tile_w × tile_h` image area. Tiles whose dimensions differ from `(tile_w, tile_h)` are
/// rescaled via [`crate::image_io::downscale_rgba_bilinear`]; empty or truncated tiles render with
/// the dark-magenta sentinel color.
///
/// Returns `(0, 0, Vec::new())` if `tiles.is_empty()`, `tile_w == 0`, `tile_h == 0`, or on
/// arithmetic overflow.
pub fn compose_contact_sheet_rgba(
    tiles: &[ContactSheetTile<'_>],
    cols: usize,
    tile_w: u32,
    tile_h: u32,
) -> (u32, u32, Vec<u8>) {
    if tiles.is_empty() || tile_w == 0 || tile_h == 0 {
        return (0, 0, Vec::new());
    }
    let effective_cols = cols.max(1).min(tiles.len());
    let rows = tiles.len().div_ceil(effective_cols);
    let cols_u32 = match u32::try_from(effective_cols) {
        Ok(c) => c,
        Err(_) => return (0, 0, Vec::new()),
    };
    let rows_u32 = match u32::try_from(rows) {
        Ok(r) => r,
        Err(_) => return (0, 0, Vec::new()),
    };

    let cell_w = match tile_w.checked_add(CONTACT_SHEET_BORDER_PX * 2) {
        Some(w) => w,
        None => return (0, 0, Vec::new()),
    };
    let cell_h = match CONTACT_SHEET_HEADER_PX
        .checked_add(tile_h)
        .and_then(|h| h.checked_add(CONTACT_SHEET_BORDER_PX * 2))
    {
        Some(h) => h,
        None => return (0, 0, Vec::new()),
    };
    let sheet_w = match cols_u32
        .checked_mul(cell_w)
        .and_then(|w| {
            w.checked_add(
                cols_u32
                    .saturating_sub(1)
                    .checked_mul(CONTACT_SHEET_GUTTER_PX)?,
            )
        })
        .and_then(|w| w.checked_add(CONTACT_SHEET_PADDING_PX * 2))
    {
        Some(w) => w,
        None => return (0, 0, Vec::new()),
    };
    let sheet_h = match rows_u32
        .checked_mul(cell_h)
        .and_then(|h| {
            h.checked_add(
                rows_u32
                    .saturating_sub(1)
                    .checked_mul(CONTACT_SHEET_GUTTER_PX)?,
            )
        })
        .and_then(|h| h.checked_add(CONTACT_SHEET_PADDING_PX * 2))
    {
        Some(h) => h,
        None => return (0, 0, Vec::new()),
    };
    let total_bytes = match (sheet_w as usize)
        .checked_mul(sheet_h as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) => n,
        None => return (0, 0, Vec::new()),
    };

    let mut out = vec![0u8; total_bytes];
    for px in out.as_chunks_mut::<4>().0 {
        *px = CONTACT_SHEET_BG_RGBA;
    }

    for (idx, tile) in tiles.iter().enumerate() {
        let col = (idx % effective_cols) as u32;
        let row = (idx / effective_cols) as u32;
        let cell_x = CONTACT_SHEET_PADDING_PX + col * (cell_w + CONTACT_SHEET_GUTTER_PX);
        let cell_y = CONTACT_SHEET_PADDING_PX + row * (cell_h + CONTACT_SHEET_GUTTER_PX);

        fill_rect_rgba(
            &mut out,
            sheet_w,
            cell_x,
            cell_y,
            cell_w,
            cell_h,
            CONTACT_SHEET_BORDER_RGBA,
        );

        let inner_x = cell_x + CONTACT_SHEET_BORDER_PX;
        let header_y = cell_y + CONTACT_SHEET_BORDER_PX;
        fill_rect_rgba(
            &mut out,
            sheet_w,
            inner_x,
            header_y,
            tile_w,
            CONTACT_SHEET_HEADER_PX,
            CONTACT_SHEET_HEADER_RGBA,
        );

        let text_x = inner_x + CONTACT_SHEET_LABEL_PAD_X;
        let text_y = header_y + (CONTACT_SHEET_HEADER_PX.saturating_sub(FONT_5X7_HEIGHT)) / 2;
        let max_text_w = tile_w.saturating_sub(CONTACT_SHEET_LABEL_PAD_X * 2);
        draw_label_5x7(
            &mut out,
            sheet_w,
            sheet_h,
            tile.label,
            text_x,
            text_y,
            max_text_w,
            CONTACT_SHEET_TEXT_RGBA,
        );

        let img_y = header_y + CONTACT_SHEET_HEADER_PX;
        let expected_tile_bytes = (tile.width as usize)
            .checked_mul(tile.height as usize)
            .and_then(|n| n.checked_mul(4));
        let valid_tile = tile.width > 0
            && tile.height > 0
            && expected_tile_bytes.is_some_and(|n| tile.rgba.len() >= n);

        if !valid_tile {
            fill_rect_rgba(
                &mut out,
                sheet_w,
                inner_x,
                img_y,
                tile_w,
                tile_h,
                MISSING_PANEL_RGBA,
            );
        } else if tile.width == tile_w && tile.height == tile_h {
            blit_rgba(&mut out, sheet_w, inner_x, img_y, tile_w, tile_h, tile.rgba);
        } else {
            let scaled = crate::image_io::downscale_rgba_bilinear(
                tile.width,
                tile.height,
                tile.rgba,
                tile_w,
                tile_h,
            );
            blit_rgba(&mut out, sheet_w, inner_x, img_y, tile_w, tile_h, &scaled);
        }
    }

    (sheet_w, sheet_h, out)
}

fn fill_rect_rgba(dst: &mut [u8], dst_w: u32, x0: u32, y0: u32, w: u32, h: u32, color: [u8; 4]) {
    for dy in 0..h {
        let row_start = pixel_offset(dst_w, x0, y0 + dy);
        for dx in 0..w {
            let off = row_start + dx as usize * 4;
            dst[off..off + 4].copy_from_slice(&color);
        }
    }
}

fn blit_rgba(dst: &mut [u8], dst_w: u32, x0: u32, y0: u32, w: u32, h: u32, src: &[u8]) {
    let row_bytes = w as usize * 4;
    for dy in 0..h {
        let dst_off = pixel_offset(dst_w, x0, y0 + dy);
        let src_off = dy as usize * row_bytes;
        dst[dst_off..dst_off + row_bytes].copy_from_slice(&src[src_off..src_off + row_bytes]);
    }
}

fn format_label_for_width(label: &str, max_width_px: u32) -> String {
    if max_width_px < FONT_5X7_WIDTH {
        return String::new();
    }
    let max_chars = ((max_width_px + 1) / FONT_5X7_ADVANCE) as usize;
    let sanitized: Vec<char> = label
        .chars()
        .map(|ch| {
            if ch.is_control() {
                ' '
            } else if ch.is_ascii() && (0x20..=0x7E).contains(&(ch as u8)) {
                ch
            } else {
                '?'
            }
        })
        .collect();
    if sanitized.len() <= max_chars {
        sanitized.into_iter().collect()
    } else if max_chars <= 2 {
        ".".repeat(max_chars)
    } else {
        let mut out: String = sanitized.into_iter().take(max_chars - 2).collect();
        out.push_str("..");
        out
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_label_5x7(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    label: &str,
    start_x: u32,
    start_y: u32,
    max_width_px: u32,
    color: [u8; 4],
) {
    let text = format_label_for_width(label, max_width_px);
    for (idx, ch) in text.bytes().enumerate() {
        let gx = start_x + idx as u32 * FONT_5X7_ADVANCE;
        let glyph = glyph_5x7(ch);
        for (row_idx, &bits) in glyph.iter().enumerate() {
            let py = start_y + row_idx as u32;
            if py >= dst_h {
                break;
            }
            for col_idx in 0..FONT_5X7_WIDTH {
                if (bits & (1u8 << (FONT_5X7_WIDTH - 1 - col_idx))) != 0 {
                    let px = gx + col_idx;
                    if px < dst_w {
                        let off = pixel_offset(dst_w, px, py);
                        dst[off..off + 4].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

/// Built-in crisp 5×7 pixel-bitmap font for printable ASCII (`0x20..=0x7E`).
/// Bit 4 is the leftmost column and bit 0 is the rightmost column.
fn glyph_5x7(ch: u8) -> [u8; 7] {
    match ch {
        b' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        b'!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        b'"' => [0x0A, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00],
        b'#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        b'$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        b'%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        b'&' => [0x08, 0x14, 0x14, 0x08, 0x15, 0x12, 0x0D],
        b'\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        b'(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        b')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        b'*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        b'+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        b',' => [0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08],
        b'-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        b'.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        b'/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        b'0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        b'1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        b'3' => [0x1F, 0x02, 0x04, 0x06, 0x01, 0x11, 0x0E],
        b'4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        b'5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        b'6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        b'7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        b'9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        b':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        b';' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x04, 0x08],
        b'<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        b'=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        b'>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        b'?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        b'@' => [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E],
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        b'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        b'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        b'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        b'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        b'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        b'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        b'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        b'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        b'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        b'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        b'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        b'[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        b'\\' => [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01],
        b']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        b'^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        b'`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        b'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        b'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        b'c' => [0x00, 0x00, 0x0E, 0x11, 0x10, 0x11, 0x0E],
        b'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        b'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        b'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        b'g' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E],
        b'h' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x11],
        b'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        b'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        b'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        b'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x11],
        b'n' => [0x00, 0x00, 0x1E, 0x11, 0x11, 0x11, 0x11],
        b'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        b'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        b'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        b'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        b's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        b't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        b'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        b'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        b'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        b'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        b'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        b'{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        b'|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        b'~' => [0x00, 0x08, 0x15, 0x02, 0x00, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_solid_frame(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let mut buf = Vec::with_capacity(w as usize * h as usize * 4);
        for _ in 0..(w as usize * h as usize) {
            buf.extend_from_slice(&px);
        }
        buf
    }

    fn make_rich_frame(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        for y in 0..h {
            for x in 0..w {
                let off = pixel_offset(w, x, y);
                let r = ((x * 255) / w.max(1)) as u8;
                let g = ((y * 255) / h.max(1)) as u8;
                let b = (((x + y) * 127) / (w + h).max(1)) as u8;
                buf[off..off + 4].copy_from_slice(&[r, g, b, 255]);
            }
        }
        buf
    }

    fn set_px(buf: &mut [u8], w: u32, x: u32, y: u32, px: [u8; 4]) {
        let off = pixel_offset(w, x, y);
        buf[off..off + 4].copy_from_slice(&px);
    }

    fn get_px(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let off = pixel_offset(w, x, y);
        [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
    }

    #[test]
    fn empty_or_truncated_buffers_return_no_flags() {
        let ctx = FrameQaContext {
            expects_visible_content: true,
            ..Default::default()
        };
        assert!(analyze_rendered_frame(0, 10, &[], &ctx).is_empty());
        assert!(analyze_rendered_frame(10, 0, &[], &ctx).is_empty());
        assert!(analyze_rendered_frame(10, 10, &[0u8; 100], &ctx).is_empty());
    }

    #[test]
    fn solid_black_detected_and_suppressed_by_deep_fade() {
        let black = make_solid_frame(160, 90, [0, 0, 0, 255]);
        let visible_ctx = FrameQaContext {
            expects_visible_content: true,
            has_visible_bg: true,
            fade_alpha: 0.0,
            ..Default::default()
        };
        let flags = analyze_rendered_frame(160, 90, &black, &visible_ctx);
        assert_eq!(flags.len(), 1);
        assert_eq!(flags[0].kind, VisualQaKind::SolidBlackFrame);
        assert_eq!(flags[0].severity, VisualQaSeverity::Error);
        assert_eq!(flags[0].code, "pixel_solid_black_frame");
        assert_eq!(flags[0].metric, Some(0.0));

        let fade_ctx = FrameQaContext {
            fade_alpha: 0.95,
            ..visible_ctx
        };
        assert!(analyze_rendered_frame(160, 90, &black, &fade_ctx).is_empty());

        let rich = make_rich_frame(160, 90);
        assert!(analyze_rendered_frame(160, 90, &rich, &visible_ctx).is_empty());
    }

    #[test]
    fn flat_non_black_uniform_screen_triggers_solid_black_error() {
        let flat_gray = make_solid_frame(120, 68, [96, 96, 96, 255]);
        let ctx = FrameQaContext {
            has_visible_dialogue: true,
            ..Default::default()
        };
        let flags = analyze_rendered_frame(120, 68, &flat_gray, &ctx);
        assert!(flags.iter().any(
            |f| f.kind == VisualQaKind::SolidBlackFrame && f.code == "pixel_solid_black_frame"
        ));
    }

    #[test]
    fn padded_edge_bleed_detects_right_and_bottom_and_ignores_symmetry() {
        let ctx = FrameQaContext {
            expects_visible_content: true,
            has_visible_bg: true,
            ..Default::default()
        };

        // 512 -> 480 right-side black bar (32px / 512px = 6.25%).
        let mut right_padded = make_rich_frame(512, 272);
        for y in 0..272 {
            for x in 480..512 {
                set_px(&mut right_padded, 512, x, y, [0, 0, 0, 255]);
            }
        }
        let flags = analyze_rendered_frame(512, 272, &right_padded, &ctx);
        let right_flag = flags
            .iter()
            .find(|f| f.kind == VisualQaKind::PaddedEdgeBleed)
            .expect("expected right-edge bleed flag");
        assert_eq!(right_flag.severity, VisualQaSeverity::Warn);
        assert_eq!(right_flag.code, "pixel_padded_edge_bleed");
        let rect = right_flag.rect.expect("bleed rect");
        assert!((rect[0] + rect[2] - VIRTUAL_WIDTH).abs() < 0.1);
        assert!((rect[2] - 30.0).abs() < 0.5);

        // Bottom padded black bar (240px / 512px).
        let mut bottom_padded = make_rich_frame(480, 512);
        for y in 272..512 {
            for x in 0..480 {
                set_px(&mut bottom_padded, 480, x, y, [0, 0, 0, 255]);
            }
        }
        let bottom_flags = analyze_rendered_frame(480, 512, &bottom_padded, &ctx);
        let bottom_flag = bottom_flags
            .iter()
            .find(|f| f.kind == VisualQaKind::PaddedEdgeBleed)
            .expect("expected bottom-edge bleed flag");
        assert_eq!(bottom_flag.code, "pixel_padded_edge_bleed");
        let brect = bottom_flag.rect.expect("bottom bleed rect");
        assert!((brect[1] + brect[3] - VIRTUAL_HEIGHT).abs() < 0.1);

        // Symmetrical letterboxing should NOT trigger PaddedEdgeBleed.
        let mut letterboxed = make_rich_frame(480, 272);
        for y in 0..24 {
            for x in 0..480 {
                set_px(&mut letterboxed, 480, x, y, [0, 0, 0, 255]);
                set_px(&mut letterboxed, 480, x, 271 - y, [0, 0, 0, 255]);
            }
        }
        let lb_flags = analyze_rendered_frame(480, 272, &letterboxed, &ctx);
        assert!(lb_flags
            .iter()
            .all(|f| f.kind != VisualQaKind::PaddedEdgeBleed));
    }

    #[test]
    fn corrupt_magenta_and_flat_clipping_detected() {
        let ctx = FrameQaContext {
            has_visible_dialogue: true,
            ..Default::default()
        };

        let mut magenta_scene = make_rich_frame(100, 100);
        for y in 0..5 {
            for x in 0..100 {
                set_px(&mut magenta_scene, 100, x, y, [255, 0, 255, 255]);
            }
        }
        let mag_flags = analyze_rendered_frame(100, 100, &magenta_scene, &ctx);
        let mag_flag = mag_flags
            .iter()
            .find(|f| f.code == "pixel_corrupt_magenta")
            .expect("expected magenta flag");
        assert_eq!(mag_flag.kind, VisualQaKind::CorruptFlatArtifact);
        assert_eq!(mag_flag.severity, VisualQaSeverity::Error);
        assert!((mag_flag.metric.unwrap() - 0.05).abs() < 1e-4);

        // 75% saturated cyan + 25% varied content -> flat clipping warning.
        let mut clipped = make_rich_frame(100, 100);
        for y in 0..75 {
            for x in 0..100 {
                set_px(&mut clipped, 100, x, y, [0, 200, 255, 255]);
            }
        }
        let clip_flags = analyze_rendered_frame(100, 100, &clipped, &ctx);
        let clip_flag = clip_flags
            .iter()
            .find(|f| f.code == "pixel_flat_clipping")
            .expect("expected flat clipping flag");
        assert_eq!(clip_flag.kind, VisualQaKind::CorruptFlatArtifact);
        assert_eq!(clip_flag.severity, VisualQaSeverity::Warn);
        assert!((clip_flag.metric.unwrap() - 0.75).abs() < 1e-4);
    }

    #[test]
    fn active_viewport_restricts_pixel_analysis() {
        // Outer frame is solid black, inner active viewport is rich.
        let mut buf = make_solid_frame(200, 120, [0, 0, 0, 255]);
        for y in 20..100 {
            for x in 40..160 {
                let r = ((x - 40) * 2) as u8;
                let g = ((y - 20) * 3) as u8;
                set_px(&mut buf, 200, x, y, [r, g, 120, 255]);
            }
        }
        let ctx = FrameQaContext {
            expects_visible_content: true,
            active_viewport_px: Some([40, 20, 120, 80]),
            ..Default::default()
        };
        assert!(analyze_rendered_frame(200, 120, &buf, &ctx).is_empty());
    }

    #[test]
    fn lint_ui_layout_flags_defects_and_excludes_delete_in_card() {
        let clean_quads = vec![
            QuadCommand::solid_hud([0.0, 0.0, 480.0, 272.0], [0.1, 0.1, 0.2, 0.9]),
            // Fully transparent out-of-bounds quad should be ignored.
            QuadCommand::solid_hud([-50.0, 0.0, 20.0, 20.0], [1.0, 1.0, 1.0, 0.0]),
            // World-space camera quad should be ignored.
            QuadCommand::textured_world("bg", [-20.0, 0.0, 520.0, 272.0], [1.0, 1.0, 1.0, 1.0]),
        ];
        let clean_hits = vec![
            UiHitRect {
                index: 3,
                rect: [20.0, 40.0, 200.0, 60.0],
            },
            // Touching edge (no interior overlap) should pass.
            UiHitRect {
                index: 4,
                rect: [220.0, 40.0, 200.0, 60.0],
            },
            // Intentional delete button inside card 3.
            UiHitRect {
                index: HIT_DELETE_BASE + 3,
                rect: [196.0, 44.0, 20.0, 16.0],
            },
        ];
        assert!(lint_ui_layout(&clean_quads, &clean_hits).is_empty());

        let bad_quads = vec![QuadCommand::solid_hud(
            [470.0, 10.0, 30.0, 20.0],
            [1.0, 1.0, 1.0, 1.0],
        )];
        let bad_hits = vec![
            UiHitRect {
                index: 0,
                rect: [-5.0, 10.0, 40.0, 20.0],
            },
            UiHitRect {
                index: 1,
                rect: [100.0, 100.0, 0.0, 20.0],
            },
            UiHitRect {
                index: 2,
                rect: [200.0, 150.0, 60.0, 30.0],
            },
            UiHitRect {
                index: 5,
                rect: [230.0, 160.0, 60.0, 30.0],
            },
        ];
        let flags = lint_ui_layout(&bad_quads, &bad_hits);
        assert!(flags
            .iter()
            .any(|f| f.kind == VisualQaKind::UiQuadOutOfBounds && f.code == "ui_quad_oob"));
        assert!(flags
            .iter()
            .any(|f| f.kind == VisualQaKind::HitRectOutOfBounds && f.code == "ui_hit_oob"));
        assert!(flags
            .iter()
            .any(|f| f.kind == VisualQaKind::HitRectDegenerate && f.code == "ui_hit_degenerate"));
        let overlap = flags
            .iter()
            .find(|f| f.kind == VisualQaKind::HitRectOverlap && f.code == "ui_hit_overlap")
            .expect("expected overlap flag");
        assert_eq!(overlap.rect, Some([230.0, 160.0, 30.0, 20.0]));
        assert_eq!(overlap.metric, Some(600.0));
    }

    #[test]
    fn diff_rgba_frames_covers_identical_noise_regression_and_mismatch() {
        let base = make_rich_frame(20, 10);
        let opts = FrameDiffOptions {
            channel_tolerance: 4,
            max_changed_ratio: 0.005,
        };

        let same = diff_rgba_frames(20, 10, &base, 20, 10, &base, opts);
        assert!(same.dimensions_match);
        assert_eq!(same.total_pixels, 200);
        assert_eq!(same.changed_pixels, 0);
        assert_eq!(same.changed_ratio, 0.0);
        assert_eq!(same.rmse, 0.0);
        assert_eq!(same.max_channel_delta, 0);
        assert_eq!(same.mean_abs_delta, 0.0);

        // Sub-tolerance noise should report 0 changed pixels.
        let mut noisy = base.clone();
        for i in (0..noisy.len()).step_by(4) {
            noisy[i] = noisy[i].saturating_add(3);
        }
        let noisy_metrics = diff_rgba_frames(20, 10, &base, 20, 10, &noisy, opts);
        assert_eq!(noisy_metrics.changed_pixels, 0);
        assert!(noisy_metrics.max_channel_delta <= 3);
        assert!(noisy_metrics.rmse > 0.0);

        // Exact regression region: 10 pixels with delta 200 on red channel only.
        let mut regressed = make_solid_frame(20, 10, [10, 20, 30, 255]);
        let flat_base = regressed.clone();
        for x in 0..10 {
            set_px(&mut regressed, 20, x, 0, [210, 20, 30, 255]);
        }
        let reg_metrics = diff_rgba_frames(20, 10, &flat_base, 20, 10, &regressed, opts);
        assert_eq!(reg_metrics.changed_pixels, 10);
        assert!((reg_metrics.changed_ratio - 0.05).abs() < 1e-6);
        assert_eq!(reg_metrics.max_channel_delta, 200);
        let expected_rmse = ((10.0_f64 * 200.0 * 200.0) / (200.0 * 4.0)).sqrt() as f32;
        assert!((reg_metrics.rmse - expected_rmse).abs() < 1e-4);

        // Dimension mismatch: 20x10 vs 22x10 => 20 extra pixels at delta 255.
        let wider = make_solid_frame(22, 10, [10, 20, 30, 255]);
        let mis = diff_rgba_frames(20, 10, &flat_base, 22, 10, &wider, opts);
        assert!(!mis.dimensions_match);
        assert_eq!(mis.total_pixels, 220);
        assert_eq!(mis.changed_pixels, 20);
        assert_eq!(mis.max_channel_delta, 255);
    }

    #[test]
    fn diff_overlay_and_side_by_side_render_expected_layout_and_highlights() {
        let base = make_solid_frame(8, 6, [100, 100, 100, 255]);
        let mut cand = base.clone();
        set_px(&mut cand, 8, 3, 2, [255, 100, 100, 255]);

        let (ow, oh, overlay) = render_diff_overlay_rgba(8, 6, &base, 8, 6, &cand, 4);
        assert_eq!((ow, oh), (8, 6));
        assert_eq!(overlay.len(), 8 * 6 * 4);
        let changed = get_px(&overlay, ow, 3, 2);
        assert!(changed[0] >= 200 && changed[1] <= 32 && changed[2] <= 32 && changed[3] == 255);
        let unchanged = get_px(&overlay, ow, 0, 0);
        assert_eq!(unchanged[0], unchanged[1]);
        assert_eq!(unchanged[1], unchanged[2]);
        assert!(unchanged[0] < 60 && unchanged[3] == 255);

        let (sw, sh, strip) = render_side_by_side_diff_rgba(8, 6, &base, 8, 6, &cand, 4);
        assert_eq!((sw, sh), (8 * 3 + 4, 6));
        assert_eq!(strip.len(), sw as usize * sh as usize * 4);
        assert_eq!(get_px(&strip, sw, 8, 0), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 18, 0), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 20 + 3, 2), changed);
        assert_eq!(get_px(&strip, sw, 10 + 3, 2), [255, 100, 100, 255]);
    }

    #[test]
    fn compose_before_after_strip_places_panels_dividers_and_guards() {
        assert_eq!(
            compose_before_after_strip_rgba(&[], &[], &[], 0, 4),
            (0, 0, Vec::new())
        );
        assert_eq!(
            compose_before_after_strip_rgba(&[], &[], &[], 4, 0),
            (0, 0, Vec::new())
        );
        assert_eq!(
            compose_before_after_strip_rgba(&[], &[], &[], u32::MAX, 1),
            (0, 0, Vec::new())
        );

        let before = make_solid_frame(6, 4, [10, 20, 30, 255]);
        let after = make_solid_frame(6, 4, [40, 200, 60, 255]);
        let diff = make_solid_frame(6, 4, [240, 20, 20, 255]);

        let (sw, sh, strip) = compose_before_after_strip_rgba(&before, &after, &diff, 6, 4);
        assert_eq!((sw, sh), (6 * 3 + DIVIDER_WIDTH_PX * 2, 4));
        assert_eq!(strip.len(), sw as usize * sh as usize * 4);
        assert_eq!(get_px(&strip, sw, 0, 0), [10, 20, 30, 255]);
        assert_eq!(get_px(&strip, sw, 5, 3), [10, 20, 30, 255]);
        assert_eq!(get_px(&strip, sw, 6, 0), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 7, 3), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 8, 0), [40, 200, 60, 255]);
        assert_eq!(get_px(&strip, sw, 14, 1), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 15, 2), DIVIDER_COLOR_RGBA);
        assert_eq!(get_px(&strip, sw, 16, 0), [240, 20, 20, 255]);
        assert_eq!(get_px(&strip, sw, 21, 3), [240, 20, 20, 255]);

        // Truncated input buffer falls back to MISSING_PANEL_RGBA for absent pixels.
        let truncated = &before[..4];
        let (tw, th, tstrip) = compose_before_after_strip_rgba(truncated, &after, &[], 6, 4);
        assert_eq!((tw, th), (22, 4));
        assert_eq!(get_px(&tstrip, tw, 0, 0), [10, 20, 30, 255]);
        assert_eq!(get_px(&tstrip, tw, 1, 0), MISSING_PANEL_RGBA);
        assert_eq!(get_px(&tstrip, tw, 8, 0), [40, 200, 60, 255]);
        assert_eq!(get_px(&tstrip, tw, 16, 0), MISSING_PANEL_RGBA);
    }

    #[test]
    fn compose_contact_sheet_layout_rescaling_labels_and_guards() {
        assert_eq!(
            compose_contact_sheet_rgba(&[], 4, 64, 36),
            (0, 0, Vec::new())
        );
        let red = make_solid_frame(32, 18, [220, 30, 40, 255]);
        assert_eq!(
            compose_contact_sheet_rgba(
                &[ContactSheetTile {
                    label: "A",
                    width: 32,
                    height: 18,
                    rgba: &red,
                }],
                4,
                0,
                18
            ),
            (0, 0, Vec::new())
        );

        let cell_w = 32 + CONTACT_SHEET_BORDER_PX * 2;
        let cell_h = CONTACT_SHEET_HEADER_PX + 18 + CONTACT_SHEET_BORDER_PX * 2;

        // Single tile clamps columns to 1.
        let one = [ContactSheetTile {
            label: "SC_01",
            width: 32,
            height: 18,
            rgba: &red,
        }];
        let (w1, h1, s1) = compose_contact_sheet_rgba(&one, 4, 32, 18);
        assert_eq!(w1, CONTACT_SHEET_PADDING_PX * 2 + cell_w);
        assert_eq!(h1, CONTACT_SHEET_PADDING_PX * 2 + cell_h);
        assert_eq!(get_px(&s1, w1, 0, 0), CONTACT_SHEET_BG_RGBA);
        assert_eq!(
            get_px(&s1, w1, CONTACT_SHEET_PADDING_PX, CONTACT_SHEET_PADDING_PX),
            CONTACT_SHEET_BORDER_RGBA
        );
        let img_x = CONTACT_SHEET_PADDING_PX + CONTACT_SHEET_BORDER_PX;
        let img_y = CONTACT_SHEET_PADDING_PX + CONTACT_SHEET_BORDER_PX + CONTACT_SHEET_HEADER_PX;
        assert_eq!(get_px(&s1, w1, img_x, img_y), [220, 30, 40, 255]);

        // Verify crisp header text pixels were actually drawn inside header strip.
        let hdr_y0 = CONTACT_SHEET_PADDING_PX + CONTACT_SHEET_BORDER_PX;
        let mut text_px = 0usize;
        for y in hdr_y0..hdr_y0 + CONTACT_SHEET_HEADER_PX {
            for x in img_x..img_x + 32 {
                if get_px(&s1, w1, x, y) == CONTACT_SHEET_TEXT_RGBA {
                    text_px += 1;
                }
            }
        }
        assert!(
            text_px > 10,
            "expected rendered 5x7 label pixels, got {text_px}"
        );

        // Partial row (`tiles.len() == 2 < cols == 4`) clamps to 2 columns.
        let blue_big = make_solid_frame(64, 36, [20, 80, 230, 255]);
        let two = [
            ContactSheetTile {
                label: "FIRST_LONG_LABEL_TRUNCATED",
                width: 32,
                height: 18,
                rgba: &red,
            },
            ContactSheetTile {
                label: "SCALED",
                width: 64,
                height: 36,
                rgba: &blue_big,
            },
        ];
        let (w2, h2, s2) = compose_contact_sheet_rgba(&two, 4, 32, 18);
        assert_eq!(
            w2,
            CONTACT_SHEET_PADDING_PX * 2 + 2 * cell_w + CONTACT_SHEET_GUTTER_PX
        );
        assert_eq!(h2, CONTACT_SHEET_PADDING_PX * 2 + cell_h);
        let tile2_img_x = img_x + cell_w + CONTACT_SHEET_GUTTER_PX;
        assert_eq!(get_px(&s2, w2, tile2_img_x, img_y), [20, 80, 230, 255]);

        // Multi-row (`tiles.len() == 3 > cols == 2`) wraps to 2 rows, and invalid tile falls back.
        let three = [
            two[0],
            two[1],
            ContactSheetTile {
                label: "EMPTY",
                width: 32,
                height: 18,
                rgba: &[0u8; 8],
            },
        ];
        let (w3, h3, s3) = compose_contact_sheet_rgba(&three, 2, 32, 18);
        assert_eq!(
            w3,
            CONTACT_SHEET_PADDING_PX * 2 + 2 * cell_w + CONTACT_SHEET_GUTTER_PX
        );
        assert_eq!(
            h3,
            CONTACT_SHEET_PADDING_PX * 2 + 2 * cell_h + CONTACT_SHEET_GUTTER_PX
        );
        let row2_img_y = img_y + cell_h + CONTACT_SHEET_GUTTER_PX;
        assert_eq!(get_px(&s3, w3, img_x, row2_img_y), MISSING_PANEL_RGBA);

        // Verify label truncation helper appends "..".
        assert_eq!(format_label_for_width("ABCDEFGH", 5 * 6 - 1), "ABC..");
        assert_eq!(format_label_for_width("AB", 100), "AB");
        assert_eq!(format_label_for_width("ABCDEF", 11), "..");
    }
}
