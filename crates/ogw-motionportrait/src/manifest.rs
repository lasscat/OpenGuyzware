use std::collections::HashMap;

use encoding_rs::SHIFT_JIS;
use ogw_vfs::{maybe_gunzip, GpdaArchive};
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

/// Hand model pose group (`HND,<id>,<mdl0>,<mdl1>,...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HandSetDef {
    pub id: String,
    pub model_aliases: Vec<String>,
}

/// Model-to-texture binding (`MDL,<alias>,<fmdl_stem>,<tex_alias_or_->`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelPartDef {
    pub alias: String,
    pub fmdl_stem: String,
    pub texture_alias: Option<String>,
}

/// Face expression texture list (`FACE,<id>,<tex_alias0>,...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FaceSetDef {
    pub id: String,
    pub texture_aliases: Vec<String>,
}

/// Full assembled character rig (`CHR,<id>,<skl>,<hand_tex>,<hnd_l>,<hnd_r>,<face_mdl>,<face_set>,<parts...>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterRigDef {
    pub id: String,
    pub skeleton: String,
    pub hand_texture_alias: String,
    pub left_hand_set: String,
    pub right_hand_set: String,
    pub face_model_alias: String,
    pub face_set_id: String,
    pub body_part_aliases: Vec<String>,
}

/// Icon UV sub-rectangle (`ICN,<id>,<tex_alias>,<u0>,<v0>,<u1>,<v1>`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IconDef {
    pub id: String,
    pub texture_alias: String,
    pub uv_rect: [f32; 4],
}

/// Parsed plain-text 3D rig manifest (`aim.res`, `amm.res`, `act.res`, `card.res`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RigManifest {
    pub skeletons: Vec<String>,
    pub textures: HashMap<String, String>,
    pub texture_order: Vec<(String, String)>,
    pub models: HashMap<String, ModelPartDef>,
    pub model_order: Vec<String>,
    pub hand_sets: HashMap<String, HandSetDef>,
    pub face_sets: HashMap<String, FaceSetDef>,
    pub characters: Vec<CharacterRigDef>,
    pub motions: Vec<String>,
    pub geo2_entries: Vec<(String, String)>,
    pub icons: Vec<IconDef>,
    pub comments: Vec<String>,
}

impl RigManifest {
    /// Parses a raw or gzipped Shift-JIS/UTF-8 `.res` manifest (`aim.res.gz`, `amm.res.gz`, `act.res.gz`, `card.res.gz`).
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let (decoded, _, _) = SHIFT_JIS.decode(&raw);
        let mut manifest = Self::default();

        for (line_idx, raw_line) in decoded.lines().enumerate() {
            let line = raw_line.trim();
            if line.is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split(',').map(str::trim).collect();
            let tag = cols[0];
            match tag {
                "CMNT" => {
                    manifest.comments.push(cols[1..].join(","));
                }
                "SKL" => {
                    if cols.len() < 2 || cols[1].is_empty() {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed SKL directive",
                            line_idx + 1
                        )));
                    }
                    manifest.skeletons.push(cols[1].to_string());
                }
                "TEX" => {
                    if cols.len() < 3 {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed TEX directive",
                            line_idx + 1
                        )));
                    }
                    let alias = cols[1].to_string();
                    let stem = cols[2].to_string();
                    manifest.textures.insert(alias.clone(), stem.clone());
                    manifest.texture_order.push((alias, stem));
                }
                "MDL" => {
                    if cols.len() < 3 {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed MDL directive",
                            line_idx + 1
                        )));
                    }
                    let alias = cols[1].to_string();
                    let fmdl_stem = cols[2].to_string();
                    let texture_alias = cols
                        .get(3)
                        .copied()
                        .filter(|s| !s.is_empty() && *s != "-")
                        .map(str::to_string);
                    manifest.model_order.push(alias.clone());
                    manifest.models.insert(
                        alias.clone(),
                        ModelPartDef {
                            alias,
                            fmdl_stem,
                            texture_alias,
                        },
                    );
                }
                "HND" => {
                    if cols.len() < 3 {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed HND directive",
                            line_idx + 1
                        )));
                    }
                    let id = cols[1].to_string();
                    let model_aliases = cols[2..]
                        .iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| (*s).to_string())
                        .collect();
                    manifest
                        .hand_sets
                        .insert(id.clone(), HandSetDef { id, model_aliases });
                }
                "FACE" => {
                    if cols.len() < 3 {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed FACE directive",
                            line_idx + 1
                        )));
                    }
                    let id = cols[1].to_string();
                    let texture_aliases = cols[2..]
                        .iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| (*s).to_string())
                        .collect();
                    manifest.face_sets.insert(
                        id.clone(),
                        FaceSetDef {
                            id,
                            texture_aliases,
                        },
                    );
                }
                "CHR" => {
                    if cols.len() < 8 {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: malformed CHR directive (cols={})",
                            line_idx + 1,
                            cols.len()
                        )));
                    }
                    manifest.characters.push(CharacterRigDef {
                        id: cols[1].to_string(),
                        skeleton: cols[2].to_string(),
                        hand_texture_alias: cols[3].to_string(),
                        left_hand_set: cols[4].to_string(),
                        right_hand_set: cols[5].to_string(),
                        face_model_alias: cols[6].to_string(),
                        face_set_id: cols[7].to_string(),
                        body_part_aliases: cols[8..]
                            .iter()
                            .filter(|s| !s.is_empty())
                            .map(|s| (*s).to_string())
                            .collect(),
                    });
                }
                "MTN" => {
                    if cols.len() >= 2 && !cols[1].is_empty() {
                        manifest.motions.push(cols[1].to_string());
                    }
                }
                "GEO2" => {
                    if cols.len() >= 3 {
                        manifest
                            .geo2_entries
                            .push((cols[1].to_string(), cols[2].to_string()));
                    }
                }
                "ICN" => {
                    if cols.len() >= 7 {
                        let u0 = cols[3].parse::<f32>().unwrap_or(0.0);
                        let v0 = cols[4].parse::<f32>().unwrap_or(0.0);
                        let u1 = cols[5].parse::<f32>().unwrap_or(1.0);
                        let v1 = cols[6].parse::<f32>().unwrap_or(1.0);
                        manifest.icons.push(IconDef {
                            id: cols[1].to_string(),
                            texture_alias: cols[2].to_string(),
                            uv_rect: [u0, v0, u1, v1],
                        });
                    }
                }
                _ => {
                    // Forward-compatible: ignore empty or comment lines cleanly without failing.
                    if !tag.starts_with('#') && !tag.starts_with("//") {
                        return Err(MotionPortraitError::InvalidManifest(format!(
                            "line {}: unrecognized directive {tag:?}",
                            line_idx + 1
                        )));
                    }
                }
            }
        }

        Ok(manifest)
    }

    /// Resolves a character definition by case-insensitive ID.
    pub fn find_character(&self, id: &str) -> Option<&CharacterRigDef> {
        let q = id.trim();
        self.characters
            .iter()
            .find(|c| c.id.eq_ignore_ascii_case(q))
    }

    /// Resolves the `.gim` stem for a texture alias.
    pub fn resolve_texture_stem(&self, alias: &str) -> Option<&str> {
        self.textures.get(alias).map(String::as_str).or_else(|| {
            self.textures
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(alias))
                .map(|(_, v)| v.as_str())
        })
    }

    /// Resolves the model part definition by alias (case-insensitive fallback).
    pub fn resolve_model(&self, alias: &str) -> Option<&ModelPartDef> {
        self.models.get(alias).or_else(|| {
            self.models
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(alias))
                .map(|(_, v)| v)
        })
    }

    /// Resolves the ordered list of `.fmdl` stems and their target `.gim` texture stems
    /// for a character rig definition (using `face_index` and `hand_pose_index`).
    pub fn resolve_character_parts(
        &self,
        chr: &CharacterRigDef,
        face_index: usize,
        hand_pose_index: usize,
    ) -> Vec<(String, String, Option<String>)> {
        let mut out = Vec::new();
        let hand_tex = self
            .resolve_texture_stem(&chr.hand_texture_alias)
            .map(str::to_string);

        // Face model + face texture from FACE set
        if let Some(face_mdl) = self.resolve_model(&chr.face_model_alias) {
            let face_tex = self
                .face_sets
                .get(&chr.face_set_id)
                .and_then(|fs| {
                    fs.texture_aliases
                        .get(face_index)
                        .or_else(|| fs.texture_aliases.first())
                })
                .and_then(|alias| self.resolve_texture_stem(alias))
                .map(str::to_string)
                .or_else(|| {
                    face_mdl
                        .texture_alias
                        .as_deref()
                        .and_then(|a| self.resolve_texture_stem(a))
                        .map(str::to_string)
                });
            out.push((
                chr.face_model_alias.clone(),
                face_mdl.fmdl_stem.clone(),
                face_tex,
            ));
        }

        // Left & right hands
        for hand_set_id in [&chr.left_hand_set, &chr.right_hand_set] {
            if let Some(hset) = self.hand_sets.get(hand_set_id) {
                if let Some(mdl_alias) = hset
                    .model_aliases
                    .get(hand_pose_index)
                    .or_else(|| hset.model_aliases.first())
                {
                    if let Some(mdef) = self.resolve_model(mdl_alias) {
                        out.push((mdl_alias.clone(), mdef.fmdl_stem.clone(), hand_tex.clone()));
                    }
                }
            }
        }

        // Hair, body, legs, accessories
        for part_alias in &chr.body_part_aliases {
            if let Some(mdef) = self.resolve_model(part_alias) {
                let tex = mdef
                    .texture_alias
                    .as_deref()
                    .and_then(|a| self.resolve_texture_stem(a))
                    .map(str::to_string);
                out.push((part_alias.clone(), mdef.fmdl_stem.clone(), tex));
            }
        }

        out
    }
}

/// One of the 8 Toradora MotionPortrait emotion categories (`喜怒哀楽 ①/②`) indexing `OP 803` jump targets.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum MpEmotionLevel {
    /// `喜①` (Joy, level 1) -> target slot 0
    Joy1 = 0,
    /// `喜②` (Joy, level 2) -> target slot 1
    Joy2 = 1,
    /// `怒①` (Anger, level 1) -> target slot 2
    Anger1 = 2,
    /// `怒②` (Anger, level 2) -> target slot 3
    Anger2 = 3,
    /// `哀①` (Sadness, level 1) -> target slot 4
    Sad1 = 4,
    /// `哀②` (Sadness, level 2) -> target slot 5
    Sad2 = 5,
    /// `楽①` (Fun/Elation, level 1) -> target slot 6
    Fun1 = 6,
    /// `楽②` (Fun/Elation, level 2) -> target slot 7
    Fun2 = 7,
}

impl MpEmotionLevel {
    pub fn parse_label(s: &str) -> Result<Self> {
        match s.trim() {
            "喜①" => Ok(Self::Joy1),
            "喜②" => Ok(Self::Joy2),
            "怒①" => Ok(Self::Anger1),
            "怒②" => Ok(Self::Anger2),
            "哀①" => Ok(Self::Sad1),
            "哀②" => Ok(Self::Sad2),
            "楽①" => Ok(Self::Fun1),
            "楽②" => Ok(Self::Fun2),
            other => Err(MotionPortraitError::InvalidManifest(format!(
                "unrecognized mptable emotion label {other:?}"
            ))),
        }
    }

    pub const fn as_slot_index(self) -> usize {
        self as usize
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Joy1 => "喜①",
            Self::Joy2 => "喜②",
            Self::Anger1 => "怒①",
            Self::Anger2 => "怒②",
            Self::Sad1 => "哀①",
            Self::Sad2 => "哀②",
            Self::Fun1 => "楽①",
            Self::Fun2 => "楽②",
        }
    }
}

/// Single character's 32-entry emotion lookup table from `mptable.dat.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterEmotionTable {
    pub character_key: String,
    pub filename: String,
    pub entries: Vec<MpEmotionLevel>,
}

/// Complete `first.dat/text/mptable.dat.gz` (nested GPDA of 8 character emotion CSVs).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MpEmotionTable {
    pub characters: Vec<CharacterEmotionTable>,
}

impl MpEmotionTable {
    /// Parses `first.dat/text/mptable.dat.gz` (raw or gzipped nested GPDA archive).
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let gpda = GpdaArchive::parse(&raw)?;
        let mut characters = Vec::with_capacity(gpda.entries().len());
        for idx in 0..gpda.entries().len() {
            let entry_name = gpda.entries()[idx].name.clone();
            let sub_raw = maybe_gunzip(gpda.entry_bytes(idx)?)?;
            let (decoded, _, _) = SHIFT_JIS.decode(&sub_raw);
            let mut levels = Vec::new();
            for line in decoded.lines() {
                let s = line.trim();
                if s.is_empty() {
                    continue;
                }
                levels.push(MpEmotionLevel::parse_label(s)?);
            }
            if levels.is_empty() {
                return Err(MotionPortraitError::InvalidManifest(format!(
                    "mptable entry {entry_name:?} contains 0 rows"
                )));
            }
            let key = entry_name
                .trim()
                .to_ascii_lowercase()
                .strip_suffix(".csv")
                .unwrap_or(&entry_name.to_ascii_lowercase())
                .to_string();
            characters.push(CharacterEmotionTable {
                character_key: key,
                filename: entry_name,
                entries: levels,
            });
        }
        Ok(Self { characters })
    }

    /// Looks up a character emotion table by key (e.g. `"taiga"`, `"ami"`, `"ami_tiwawa"`, `"yasuko"`).
    pub fn find_character(&self, key: &str) -> Option<&CharacterEmotionTable> {
        let low = key.trim().to_ascii_lowercase();
        self.characters
            .iter()
            .find(|c| c.character_key == low || low.starts_with(&c.character_key))
    }

    /// Looks up the emotion level for `(character_key, state_index)`.
    pub fn lookup(&self, character_key: &str, state_index: usize) -> Option<MpEmotionLevel> {
        let tbl = self.find_character(character_key)?;
        tbl.entries.get(state_index % tbl.entries.len()).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_vfs::build_synthetic_gpda;

    #[test]
    fn parses_synthetic_rig_manifest_and_resolves_parts() {
        let txt = "\
CMNT,Common resources
SKL,BASIC
TEX,CMN_HAND,Cmn_hand
TEX,TAIGA_BODY,Tra_body
TEX,TAIGA_FACE00,Tra_face_00
MDL,HandL_GU,Common_HandL_GU,-
MDL,HandR_GU,Common_HandR_GU,-
MDL,TAIGA_FACE,Taiga_Face,-
MDL,TAIGA_BODY,Taiga_Body,TAIGA_BODY
HND,HND_L,HandL_GU
HND,HND_R,HandR_GU
FACE,TAIGA_FACE,TAIGA_FACE00
CHR,TAIGA,BASIC,CMN_HAND,HND_L,HND_R,TAIGA_FACE,TAIGA_FACE,TAIGA_BODY
MTN,AMM_STAND
GEO2,GEO10G,1g
ICN,IT_END,CMN_HAND,0.0,0.0,1.0,1.0
";
        let manifest = RigManifest::parse(txt.as_bytes()).unwrap();
        assert_eq!(manifest.skeletons, vec!["BASIC"]);
        assert_eq!(manifest.characters.len(), 1);
        assert_eq!(manifest.motions, vec!["AMM_STAND"]);
        assert_eq!(manifest.geo2_entries.len(), 1);
        assert_eq!(manifest.icons.len(), 1);

        let chr = manifest.find_character("taiga").unwrap();
        let parts = manifest.resolve_character_parts(chr, 0, 0);
        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0].1, "Taiga_Face");
        assert_eq!(parts[0].2.as_deref(), Some("Tra_face_00"));
        assert_eq!(parts[3].1, "Taiga_Body");
        assert_eq!(parts[3].2.as_deref(), Some("Tra_body"));
    }

    #[test]
    fn parses_synthetic_mptable_gpda() {
        let csv_text = "喜①\r\n喜②\r\n怒①\r\n怒②\r\n哀①\r\n哀②\r\n楽①\r\n楽②\r\n";
        let (sjis, _, _) = SHIFT_JIS.encode(csv_text);
        let gpda =
            build_synthetic_gpda(&[("taiga.csv", sjis.as_ref()), ("ami.csv", sjis.as_ref())]);
        let table = MpEmotionTable::parse(&gpda).unwrap();
        assert_eq!(table.characters.len(), 2);
        assert_eq!(table.lookup("taiga", 0), Some(MpEmotionLevel::Joy1));
        assert_eq!(table.lookup("ami", 7), Some(MpEmotionLevel::Fun2));
    }
}
