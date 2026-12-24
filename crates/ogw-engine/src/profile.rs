use ogw_vfs::{AudioMiddleware, EngineGeneration, PortraitBackend};
use serde::{Deserialize, Serialize};

/// Original PSP logical viewport dimensions used as the engine's virtual coordinate system.
pub const PSP_VIRTUAL_WIDTH: u32 = 480;
pub const PSP_VIRTUAL_HEIGHT: u32 = 272;

/// Static metadata for known Guyzware titles in the OpenGuyzware catalog.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KnownGame {
    pub disc_id: &'static str,
    pub title: &'static str,
    pub year: u16,
    pub expected_generation: EngineGeneration,
    pub expected_audio: AudioMiddleware,
    pub expected_portrait: PortraitBackend,
    pub disc_count: u8,
}

/// Known PSP Guyzware game catalog (non-exhaustive; unknown titles still work via feature auto-detection).
pub const KNOWN_GAMES: &[KnownGame] = &[
    KnownGame {
        disc_id: "ULJS-00123",
        title: "Suzumiya Haruhi no Yakusoku (Super Premium Box)",
        year: 2007,
        expected_generation: EngineGeneration::Gen1_0,
        expected_audio: AudioMiddleware::CriLooseAdxAhx,
        expected_portrait: PortraitBackend::MotionPortraitV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00124",
        title: "Suzumiya Haruhi no Yakusoku",
        year: 2007,
        expected_generation: EngineGeneration::Gen1_0,
        expected_audio: AudioMiddleware::CriLooseAdxAhx,
        expected_portrait: PortraitBackend::MotionPortraitV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00185",
        title: "Toradora! Portable! (Limited Edition)",
        year: 2009,
        expected_generation: EngineGeneration::Gen1_1,
        expected_audio: AudioMiddleware::CriAfsAdxAhx,
        expected_portrait: PortraitBackend::MotionPortrait,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00186",
        title: "Toradora! Portable!",
        year: 2009,
        expected_generation: EngineGeneration::Gen1_1,
        expected_audio: AudioMiddleware::CriAfsAdxAhx,
        expected_portrait: PortraitBackend::MotionPortrait,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00358",
        title: "Ore no Imouto ga Konna ni Kawaii Wake ga Nai Portable",
        year: 2011,
        expected_generation: EngineGeneration::Gen2_0,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00370",
        title: "Suzumiya Haruhi no Tsuisou (Limited Edition)",
        year: 2011,
        expected_generation: EngineGeneration::Gen2_0b,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::MotionPortraitUnion,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00371",
        title: "Suzumiya Haruhi no Tsuisou",
        year: 2011,
        expected_generation: EngineGeneration::Gen2_0b,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::MotionPortraitUnion,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "NPJH-50401",
        title: "Suzumiya Haruhi no Tsuisou (PSN / Best)",
        year: 2011,
        expected_generation: EngineGeneration::Gen2_0b,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::MotionPortraitUnion,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00458",
        title: "Boku wa Tomodachi ga Sukunai Portable (Limited Edition)",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_0c,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "ULJS-00459",
        title: "Boku wa Tomodachi ga Sukunai Portable",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_0c,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "NPJH-50526",
        title: "Boku wa Tomodachi ga Sukunai Portable",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_0c,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "NPJH-50568",
        title: "Oreimo Portable ga Tsuzuku Wake ga Nai (Disc 1)",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_1,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 2,
    },
    KnownGame {
        disc_id: "NPJH-50569",
        title: "Oreimo Portable ga Tsuzuku Wake ga Nai (Disc 2)",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_1,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 2,
    },
    KnownGame {
        disc_id: "NPJH-50625",
        title: "Ano Hi Mita Hana no Namae o Bokutachi wa Mada Shiranai.",
        year: 2012,
        expected_generation: EngineGeneration::Gen2_1,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "NPJH-50694",
        title: "Toaru Majutsu to Kagaku no Ensemble",
        year: 2013,
        expected_generation: EngineGeneration::Gen2_1,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
    KnownGame {
        disc_id: "NPJH-50811",
        title: "Hentai Ouji to Warawanai Neko.",
        year: 2013,
        expected_generation: EngineGeneration::Gen2_1,
        expected_audio: AudioMiddleware::CriAwbHca,
        expected_portrait: PortraitBackend::Live2dV1,
        disc_count: 1,
    },
];

/// Looks up a known game entry by serial (tolerates missing hyphen, e.g. `ULJS00358` == `ULJS-00358`).
pub fn lookup_known_game(disc_id: &str) -> Option<&'static KnownGame> {
    let norm = disc_id.replace('-', "").to_ascii_uppercase();
    KNOWN_GAMES
        .iter()
        .find(|g| g.disc_id.replace('-', "").to_ascii_uppercase() == norm)
}

/// Resolves the canonical logical series save ID for a disc ID so multi-disc releases
/// (e.g. *Oreimo Tsuzuku* Disc 1 `NPJH-50568` and Disc 2 `NPJH-50569`) and retail editions
/// (`ULJS-00185` / `ULJS-00186`) share one local save & `system.json` directory.
pub fn canonical_series_save_id(disc_id: &str) -> String {
    let norm = ogw_vfs::normalize_disc_id(disc_id);
    match norm.as_str() {
        "NPJH50568" | "NPJH50569" => "NPJH-50568".to_string(),
        "ULJS00185" | "ULJS00186" => "ULJS-00186".to_string(),
        "ULJS00123" | "ULJS00124" => "ULJS-00124".to_string(),
        "ULJS00370" | "ULJS00371" | "NPJH50401" => "ULJS-00371".to_string(),
        "ULJS00458" | "ULJS00459" | "NPJH50526" => "ULJS-00459".to_string(),
        _ => ogw_vfs::format_disc_id(disc_id),
    }
}

/// Unified portrait actor interface implemented by Live2D 1.x (M4),
/// MotionPortrait (M5), and static sprite fallback renderers (M3).
pub trait PortraitActor {
    fn update(&mut self, dt_seconds: f32);
    fn set_mouth_open(&mut self, value: f32);
    fn set_expression(&mut self, expression_id: &str);
    fn play_motion(&mut self, motion_name: &str, looping: bool);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_up_known_games_with_or_without_hyphen() {
        let oreimo = lookup_known_game("ULJS00358").unwrap();
        assert_eq!(oreimo.expected_generation, EngineGeneration::Gen2_0);
        assert_eq!(oreimo.expected_portrait, PortraitBackend::Live2dV1);

        let toradora = lookup_known_game("ULJS-00186").unwrap();
        assert_eq!(toradora.expected_generation, EngineGeneration::Gen1_1);
        assert_eq!(toradora.expected_portrait, PortraitBackend::MotionPortrait);

        let yakusoku = lookup_known_game("ULJS-00124").unwrap();
        assert_eq!(yakusoku.expected_generation, EngineGeneration::Gen1_0);
        assert_eq!(yakusoku.expected_audio, AudioMiddleware::CriLooseAdxAhx);
        assert_eq!(yakusoku.expected_portrait, PortraitBackend::MotionPortraitV1);

        let tsuisou = lookup_known_game("ULJS-00371").unwrap();
        assert_eq!(tsuisou.expected_generation, EngineGeneration::Gen2_0b);
        assert_eq!(tsuisou.expected_audio, AudioMiddleware::CriAwbHca);
        assert_eq!(
            tsuisou.expected_portrait,
            PortraitBackend::MotionPortraitUnion
        );
        assert_eq!(canonical_series_save_id("NPJH-50401"), "ULJS-00371");
        assert_eq!(canonical_series_save_id("ULJS00123"), "ULJS-00124");

        let haganai = lookup_known_game("ULJS-00459").unwrap();
        assert_eq!(haganai.expected_generation, EngineGeneration::Gen2_0c);
        assert_eq!(haganai.expected_audio, AudioMiddleware::CriAwbHca);
        assert_eq!(haganai.expected_portrait, PortraitBackend::Live2dV1);
        assert_eq!(
            lookup_known_game("ULJS00458").unwrap().expected_generation,
            EngineGeneration::Gen2_0c
        );
        assert_eq!(
            lookup_known_game("NPJH-50526").unwrap().expected_generation,
            EngineGeneration::Gen2_0c
        );
        assert_eq!(canonical_series_save_id("ULJS-00458"), "ULJS-00459");
        assert_eq!(canonical_series_save_id("NPJH-50526"), "ULJS-00459");
    }
}
