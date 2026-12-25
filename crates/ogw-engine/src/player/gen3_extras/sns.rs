use ogw_gfx::{DecodedGim, GimPixelFormat};
use ogw_script::{SnsPostEntry, SnsRecordKind};
use ogw_vfs::EngineGeneration;

use super::Gen3SnsPostFilter;
use crate::assets::UiSfxKind;
use crate::gen3_catalog::Gen3SnsRouteCatalog;
use crate::player::{AudioOutputBackend, PlayerAction, VnPlayerCore};

pub(super) fn sns_route_display_label(route_name: &str) -> String {
    let low = route_name.to_ascii_lowercase();
    if low.contains("kirino") {
        "Kirino".to_string()
    } else if low.contains("kuroneko") {
        "Kuroneko".to_string()
    } else if low.contains("ayase") {
        "Ayase".to_string()
    } else if low.contains("kanako") {
        "Kanako".to_string()
    } else if low.contains("manami") {
        "Manami".to_string()
    } else {
        route_name
            .trim()
            .split('_')
            .skip(1)
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .enumerate()
            .map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c })
            .collect()
    }
}

pub(super) fn sns_speaker_style(code: &str) -> (String, &'static str, [f32; 3]) {
    let low = code.trim().to_ascii_lowercase();
    if low.starts_with("kir") || code.contains("桐乃") || code.contains("きり") {
        ("Kirino".to_string(), "KI", [0.98, 0.56, 0.24])
    } else if low.starts_with("kur") || code.contains("黒猫") || code.contains("瑠璃") {
        ("Kuroneko".to_string(), "KU", [0.68, 0.50, 0.96])
    } else if low.starts_with("aya") || code.contains("あやせ") {
        ("Ayase".to_string(), "AY", [0.44, 0.78, 0.98])
    } else if low.starts_with("kan") || code.contains("加奈子") {
        ("Kanako".to_string(), "KA", [0.98, 0.46, 0.66])
    } else if low.starts_with("man") || code.contains("麻奈実") {
        ("Manami".to_string(), "MA", [0.44, 0.88, 0.62])
    } else if low.starts_with("kyo") || code.contains("京介") || code.contains("きょう") {
        ("Kyosuke".to_string(), "KY", [0.56, 0.70, 0.92])
    } else if low.starts_with("sao") || code.contains("沙織") {
        ("Saori".to_string(), "SA", [0.96, 0.76, 0.34])
    } else if low.starts_with("sen") || code.contains("瀬菜") {
        ("Sena".to_string(), "SE", [0.40, 0.86, 0.88])
    } else if low.starts_with("aka") || code.contains("赤城") || code.contains("浩平") {
        ("Akagi".to_string(), "AK", [0.76, 0.62, 0.96])
    } else if low.starts_with("dai") || code.contains("大介") {
        ("Daisuke".to_string(), "DA", [0.62, 0.68, 0.76])
    } else if low.starts_with("yos") || code.contains("佳乃") {
        ("Yoshino".to_string(), "YO", [0.92, 0.66, 0.56])
    } else if low.starts_with("bur") || code.contains("ブリジット") {
        ("Bridget".to_string(), "BR", [0.94, 0.54, 0.78])
    } else if low.starts_with("hin") || code.contains("日向") {
        ("Hinata".to_string(), "HI", [0.98, 0.68, 0.46])
    } else if low.starts_with("tam") || code.contains("珠希") {
        ("Tamaki".to_string(), "TA", [0.56, 0.84, 0.74])
    } else if low.starts_with("iwa") || code.contains("ロック") {
        ("Rock".to_string(), "RK", [0.58, 0.66, 0.86])
    } else if low.starts_with("jij") || code.contains("爺ちゃん") {
        ("Grandpa".to_string(), "GP", [0.74, 0.72, 0.64])
    } else if low.starts_with("kat") || code.contains("彼方") {
        ("Kanata".to_string(), "KT", [0.66, 0.62, 0.92])
    } else if low.starts_with("mis") || code.contains("美咲") {
        ("Misaki".to_string(), "MS", [0.88, 0.58, 0.66])
    } else if low.starts_with("mik") || code.contains("御鏡") {
        ("Mikagami".to_string(), "MK", [0.52, 0.74, 0.88])
    } else if low.starts_with("say") || code.contains("沙也佳") {
        ("Sayaka".to_string(), "SY", [0.92, 0.72, 0.50])
    } else {
        let name = if code.trim().is_empty() {
            "Unknown".to_string()
        } else {
            code.trim().to_string()
        };
        let monogram = if low.starts_with("a") {
            "A"
        } else if low.starts_with("m") {
            "M"
        } else if low.starts_with("k") {
            "K"
        } else {
            "SN"
        };
        (name, monogram, [0.52, 0.68, 0.88])
    }
}

/// Maps Gen 3.0 SNS speaker codes to their `RESOURCE.DAT/character_icon.dat/tweeticon_XX.dds.phyre`
/// sheet index (matching `ENV_SNS.DAT` account order `0..=19`).
fn sns_speaker_tweeticon_index(speaker_code: &str) -> Option<usize> {
    let low = speaker_code.trim().to_ascii_lowercase();
    if low.starts_with("kyo") || speaker_code.contains("京介") || speaker_code.contains("きょう")
    {
        Some(0)
    } else if low.starts_with("kir")
        || speaker_code.contains("桐乃")
        || speaker_code.contains("きり")
    {
        Some(1)
    } else if low.starts_with("kur")
        || speaker_code.contains("黒猫")
        || speaker_code.contains("瑠璃")
    {
        Some(2)
    } else if low.starts_with("aya") || speaker_code.contains("あやせ") {
        Some(3)
    } else if low.starts_with("kan") || speaker_code.contains("加奈子") {
        Some(4)
    } else if low.starts_with("man") || speaker_code.contains("麻奈実") {
        Some(5)
    } else if low.starts_with("sao") || speaker_code.contains("沙織") {
        Some(6)
    } else if low.starts_with("sen") || speaker_code.contains("瀬菜") {
        Some(7)
    } else if low.starts_with("aka")
        || speaker_code.contains("赤城")
        || speaker_code.contains("浩平")
    {
        Some(8)
    } else if low.starts_with("dai") || speaker_code.contains("大介") {
        Some(9)
    } else if low.starts_with("yos") || speaker_code.contains("佳乃") {
        Some(10)
    } else if low.starts_with("bur") || speaker_code.contains("ブリジット") {
        Some(11)
    } else if low.starts_with("hin") || speaker_code.contains("日向") {
        Some(12)
    } else if low.starts_with("tam") || speaker_code.contains("珠希") {
        Some(13)
    } else if low.starts_with("iwa") || speaker_code.contains("ロック") {
        Some(14)
    } else if low.starts_with("jij") || speaker_code.contains("爺ちゃん") {
        Some(15)
    } else if low.starts_with("kat") || speaker_code.contains("彼方") {
        Some(16)
    } else if low.starts_with("mis") || speaker_code.contains("美咲") {
        Some(17)
    } else if low.starts_with("mik") || speaker_code.contains("御鏡") {
        Some(18)
    } else if low.starts_with("say") || speaker_code.contains("沙也佳") {
        Some(19)
    } else {
        None
    }
}

pub(super) fn sns_kind_badge(kind: SnsRecordKind) -> &'static str {
    match kind {
        SnsRecordKind::Select => "SELECT",
        SnsRecordKind::Good => "GOOD",
        SnsRecordKind::Stick => "STICK",
        SnsRecordKind::Through => "PASS",
        SnsRecordKind::Chat => "CHAT",
        SnsRecordKind::Photo => "PHOTO",
        SnsRecordKind::Bad => "BAD",
        SnsRecordKind::Table => "TABLE",
        SnsRecordKind::CTable => "EVENT",
    }
}

pub(in crate::player) fn match_sns_avatar_name(
    avatar_names: &[String],
    speaker_code: &str,
    icon_expr_id: u16,
) -> Option<String> {
    if avatar_names.is_empty() {
        return None;
    }
    // 1. Real Gen 3.0 `tweeticon_00..19.dds.phyre` speaker-sheet lookup (1 file per account).
    if let Some(sheet_idx) = sns_speaker_tweeticon_index(speaker_code) {
        let token = format!("tweeticon_{sheet_idx:02}");
        if let Some(found) = avatar_names
            .iter()
            .find(|n| n.to_ascii_lowercase().contains(&token))
        {
            return Some(found.clone());
        }
    }
    // 2. Prefix-based matching fallback for standalone per-expression/synthetic icon sets.
    let low = speaker_code.trim().to_ascii_lowercase();
    let prefix = if low.starts_with("kir") || speaker_code.contains("桐乃") {
        "kir"
    } else if low.starts_with("kur") || speaker_code.contains("黒猫") {
        "kur"
    } else if low.starts_with("aya") || speaker_code.contains("あやせ") {
        "aya"
    } else if low.starts_with("kan") || speaker_code.contains("加奈子") {
        "kan"
    } else if low.starts_with("man") || speaker_code.contains("麻奈実") {
        "man"
    } else if low.starts_with("kyo") || speaker_code.contains("京介") {
        "kyo"
    } else if low.starts_with("sao") || speaker_code.contains("沙織") {
        "sao"
    } else if low.starts_with("sen") || speaker_code.contains("瀬菜") {
        "sen"
    } else if low.starts_with("aka") || speaker_code.contains("赤城") {
        "aka"
    } else {
        low.as_str()
    };
    if prefix.is_empty() {
        return None;
    }
    let id2 = format!("{icon_expr_id:02}");
    let id3 = format!("{icon_expr_id:03}");
    avatar_names
        .iter()
        .find(|n| {
            let nl = n.to_ascii_lowercase();
            nl.contains(prefix) && (nl.contains(&id3) || nl.contains(&id2))
        })
        .or_else(|| {
            avatar_names
                .iter()
                .find(|n| n.to_ascii_lowercase().contains(prefix))
        })
        .cloned()
}

/// Crops one `110×110` expression cell out of a Gen 3.0 5-column `tweeticon_XX.dds.phyre`
/// sprite sheet (`576×228`/`340`/`452`, `2px` margin, `112px` pitch). Returns `None` for
/// standalone non-sheet icon textures.
pub(in crate::player) fn crop_tweeticon_cell(
    sheet: &DecodedGim,
    icon_expr_id: u16,
) -> Option<(usize, DecodedGim)> {
    const COLS: usize = 5;
    const MARGIN: u32 = 2;
    const STRIDE: u32 = 112;
    const CELL_SIZE: u32 = 110;

    if sheet.width < 560 || sheet.height < 224 {
        return None;
    }
    let rows = (sheet.height.saturating_sub(MARGIN) / STRIDE).max(1) as usize;
    let total_cells = COLS * rows;
    let requested = icon_expr_id.saturating_sub(1) as usize;
    let primary = if requested < total_cells {
        requested
    } else {
        0
    };

    let extract = |cell_idx: usize| -> (DecodedGim, bool) {
        let col = (cell_idx % COLS) as u32;
        let row = (cell_idx / COLS) as u32;
        let sx0 = MARGIN + col * STRIDE;
        let sy0 = MARGIN + row * STRIDE;
        let mut rgba = vec![0u8; (CELL_SIZE * CELL_SIZE * 4) as usize];
        let mut has_opaque = false;
        for dy in 0..CELL_SIZE {
            let sy = sy0 + dy;
            if sy >= sheet.height {
                break;
            }
            for dx in 0..CELL_SIZE {
                let sx = sx0 + dx;
                if sx >= sheet.width {
                    break;
                }
                let si = ((sy * sheet.width + sx) * 4) as usize;
                let di = ((dy * CELL_SIZE + dx) * 4) as usize;
                let px = &sheet.rgba[si..si + 4];
                if px[3] > 8 {
                    has_opaque = true;
                }
                rgba[di..di + 4].copy_from_slice(px);
            }
        }
        (
            DecodedGim {
                width: CELL_SIZE,
                height: CELL_SIZE,
                rgba,
                pixel_format: GimPixelFormat::Rgba8888,
                swizzled: false,
                file_info: None,
            },
            has_opaque,
        )
    };

    let (img, non_empty) = extract(primary);
    if non_empty || primary == 0 {
        Some((primary, img))
    } else {
        let (fallback, _) = extract(0);
        Some((0, fallback))
    }
}

pub(super) fn filtered_sns_posts(
    route: &Gen3SnsRouteCatalog,
    filter: Gen3SnsPostFilter,
) -> Vec<&SnsPostEntry> {
    route
        .posts
        .iter()
        .filter(|p| filter.matches(p, route))
        .collect()
}

pub(super) fn sns_filter_counts(route: &Gen3SnsRouteCatalog) -> [usize; 4] {
    let mut counts = [0usize; 4];
    for post in &route.posts {
        counts[0] += 1;
        if Gen3SnsPostFilter::Choices.matches(post, route) {
            counts[1] += 1;
        }
        if Gen3SnsPostFilter::Events.matches(post, route) {
            counts[2] += 1;
        }
        if Gen3SnsPostFilter::Photos.matches(post, route) {
            counts[3] += 1;
        }
    }
    counts
}

impl VnPlayerCore {
    pub(in crate::player) fn has_gen3_sns_tab(&self) -> bool {
        self.gen3_sns_catalog.is_some()
            || self.runtime.host().generation() == EngineGeneration::Gen3_0
    }

    pub(in crate::player) fn step_gen3_sns_route(&mut self, delta: isize) {
        let Some(len) = self
            .gen3_sns_catalog
            .as_ref()
            .map(|c| c.routes.len())
            .filter(|&n| n > 0)
        else {
            return;
        };
        let next =
            (self.gallery_ui.sns.route_index as isize + delta).rem_euclid(len as isize) as usize;
        self.gallery_ui.sns.route_index = next;
        self.gallery_ui.sns.scroll_index = 0;
        self.gallery_ui.sns.drag_accum_px = 0.0;
    }

    pub(in crate::player) fn set_gen3_sns_filter(&mut self, filter: Gen3SnsPostFilter) {
        self.gallery_ui.sns.filter = filter;
        self.gallery_ui.sns.scroll_index = 0;
        self.gallery_ui.sns.drag_accum_px = 0.0;
    }

    pub(in crate::player) fn step_gen3_sns_scroll(&mut self, delta: isize) {
        let filter = self.gallery_ui.sns.filter;
        let post_count = self
            .gen3_sns_catalog
            .as_ref()
            .and_then(|c| c.routes.get(self.gallery_ui.sns.route_index))
            .map(|r| r.posts.iter().filter(|p| filter.matches(p, r)).count())
            .unwrap_or(0);
        if post_count == 0 {
            self.gallery_ui.sns.scroll_index = 0;
            return;
        }
        let max_idx = post_count.saturating_sub(1) as isize;
        self.gallery_ui.sns.scroll_index =
            (self.gallery_ui.sns.scroll_index as isize + delta).clamp(0, max_idx) as usize;
    }

    pub(in crate::player) fn handle_gen3_sns_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::CancelOrHideUi => self.exit_gallery(audio),
            PlayerAction::NavigateUp => {
                self.step_gen3_sns_scroll(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.step_gen3_sns_scroll(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.step_gen3_sns_route(-1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.step_gen3_sns_route(1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            _ => {}
        }
    }
}
