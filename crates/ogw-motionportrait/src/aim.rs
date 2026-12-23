use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

/// Parsed directive line inside an `.aim` node's script text (`RQ`, `AC`, `CM`, `MV`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum AimDirective {
    /// `RQ,<requirement_tag>`
    Requirement { tag: String },
    /// `AC,<character>,<motion>(<loop>),<node>(<x,y,z,yaw,pitch,roll,scale>)`
    Actor {
        character: String,
        motion: String,
        loop_flag: i32,
        anchor: String,
        pose: [f32; 7],
    },
    /// `CM,<tx,ty,tz,rx,ry,dist,p6,p7>`
    Camera { params: Vec<f32> },
    /// `MV,<target>,<character>,<motion>,...`
    Move {
        target: String,
        character: String,
        motion: String,
        raw_args: String,
    },
    /// Any other directive line preserved faithfully.
    Other(String),
}

/// Single flowchart / scene node in an `.aim` file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AimNode {
    pub id: u32,
    pub col: u32,
    pub row: u32,
    pub flags: u32,
    pub rect: [u32; 4],
    pub name: String,
    pub script_text: String,
    pub tag: String,
    pub directives: Vec<AimDirective>,
}

/// Directed edge connecting two `.aim` nodes.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct AimLink {
    pub src_id: u32,
    pub dst_id: u32,
    pub flags: u32,
}

/// Parsed `.aim` scene animation & camera/actor control graph (286/286 verified in Toradora).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AimScene {
    pub nodes: Vec<AimNode>,
    pub links: Vec<AimLink>,
}

impl AimScene {
    /// Parses a binary `.aim` file (handles uncompressed and gzipped inputs transparently).
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 16 {
            return Err(MotionPortraitError::InvalidAim(format!(
                "file too short ({} bytes, need >= 16)",
                data.len()
            )));
        }

        let node_count = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let link_count = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let mut pos = 16usize;
        let mut nodes = Vec::with_capacity(node_count);

        for ni in 0..node_count {
            if pos + 48 > data.len() {
                return Err(MotionPortraitError::UnexpectedEof {
                    context: ".aim node header",
                    offset: pos,
                });
            }
            let u = |k: usize| -> u32 {
                let o = pos + k * 4;
                u32::from_le_bytes(data[o..o + 4].try_into().unwrap())
            };
            let id = u(0);
            let col = u(1);
            let row = u(2);
            let name_len = u(3) as usize;
            let text_len = u(4) as usize;
            let flags = u(5);
            let rect = [u(8), u(9), u(10), u(11)];
            pos += 48;

            let name_padded = align16(name_len);
            if pos + name_padded > data.len() {
                return Err(MotionPortraitError::UnexpectedEof {
                    context: ".aim node name",
                    offset: pos,
                });
            }
            let name = String::from_utf8_lossy(&data[pos..pos + name_len])
                .trim_end_matches('\0')
                .to_string();
            pos += name_padded;

            let text_padded = align16(text_len);
            if pos + text_padded > data.len() {
                return Err(MotionPortraitError::UnexpectedEof {
                    context: ".aim node script",
                    offset: pos,
                });
            }
            let script_text = String::from_utf8_lossy(&data[pos..pos + text_len])
                .trim_end_matches('\0')
                .to_string();
            pos += text_padded;

            if pos + 16 > data.len() {
                return Err(MotionPortraitError::UnexpectedEof {
                    context: ".aim node tag",
                    offset: pos,
                });
            }
            let tag_slice = &data[pos..pos + 16];
            let nul = tag_slice.iter().position(|&b| b == 0).unwrap_or(16);
            let tag = String::from_utf8_lossy(&tag_slice[..nul]).into_owned();
            if tag.is_empty() {
                return Err(MotionPortraitError::InvalidAim(format!(
                    "node {ni} missing class tag at 0x{pos:x}"
                )));
            }
            pos += 16;

            let directives = parse_aim_directives(&script_text);
            nodes.push(AimNode {
                id,
                col,
                row,
                flags,
                rect,
                name,
                script_text,
                tag,
                directives,
            });
        }

        let links_bytes = link_count * 16;
        if pos + links_bytes != data.len() {
            return Err(MotionPortraitError::InvalidAim(format!(
                "trailing length mismatch: pos=0x{pos:x}, links={link_count}*16, file_len=0x{:x}",
                data.len()
            )));
        }

        let mut links = Vec::with_capacity(link_count);
        for _ in 0..link_count {
            let src_id = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            let dst_id = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap());
            let flags = u32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap());
            pos += 16;
            links.push(AimLink {
                src_id,
                dst_id,
                flags,
            });
        }

        Ok(Self { nodes, links })
    }

    /// Returns the first `AC` (actor) directive in this scene, if any.
    pub fn primary_actor(&self) -> Option<(&str, &str, [f32; 7])> {
        for n in &self.nodes {
            for d in &n.directives {
                if let AimDirective::Actor {
                    character,
                    motion,
                    pose,
                    ..
                } = d
                {
                    return Some((character.as_str(), motion.as_str(), *pose));
                }
            }
        }
        None
    }

    /// Returns the first non-sentinel `CM` (camera) directive in this scene, if any.
    pub fn primary_camera(&self) -> Option<&[f32]> {
        for n in &self.nodes {
            for d in &n.directives {
                if let AimDirective::Camera { params } = d {
                    if params.len() >= 6 && params[5].abs() > 0.1 {
                        return Some(params.as_slice());
                    }
                }
            }
        }
        None
    }
}

fn align16(n: usize) -> usize {
    if n == 0 {
        0
    } else {
        (n + 15) & !15
    }
}

fn parse_aim_directives(text: &str) -> Vec<AimDirective> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("RQ,") {
            out.push(AimDirective::Requirement {
                tag: rest.trim().to_string(),
            });
        } else if let Some(rest) = line.strip_prefix("CM,") {
            let params: Vec<f32> = rest
                .split(',')
                .filter_map(|s| s.trim().parse::<f32>().ok())
                .collect();
            out.push(AimDirective::Camera { params });
        } else if let Some(rest) = line.strip_prefix("AC,") {
            // AC,RYUJI,TOJO(0),CRT_000(0,0,0,90,0,0,0)
            let parts: Vec<&str> = rest.splitn(3, ',').collect();
            if parts.len() == 3 {
                let character = parts[0].trim().to_string();
                let (motion, loop_flag) = parse_call_int(parts[1]);
                let (anchor, pose) = parse_call_pose(parts[2]);
                out.push(AimDirective::Actor {
                    character,
                    motion,
                    loop_flag,
                    anchor,
                    pose,
                });
            } else {
                out.push(AimDirective::Other(line.to_string()));
            }
        } else if let Some(rest) = line.strip_prefix("MV,") {
            let parts: Vec<&str> = rest.splitn(4, ',').collect();
            if parts.len() >= 3 {
                let target = parts[0].trim().to_string();
                let character = parts[1].trim().to_string();
                let motion = parts[2]
                    .split('(')
                    .next()
                    .unwrap_or(parts[2])
                    .trim()
                    .to_string();
                let raw_args = parts.get(3).copied().unwrap_or("").to_string();
                out.push(AimDirective::Move {
                    target,
                    character,
                    motion,
                    raw_args,
                });
            } else {
                out.push(AimDirective::Other(line.to_string()));
            }
        } else {
            out.push(AimDirective::Other(line.to_string()));
        }
    }
    out
}

fn parse_call_int(s: &str) -> (String, i32) {
    if let Some((name, rest)) = s.trim().split_once('(') {
        let arg = rest
            .trim_end_matches(')')
            .trim()
            .parse::<i32>()
            .unwrap_or(0);
        (name.trim().to_string(), arg)
    } else {
        (s.trim().to_string(), 0)
    }
}

fn parse_call_pose(s: &str) -> (String, [f32; 7]) {
    let mut pose = [0.0f32; 7];
    if let Some((name, rest)) = s.trim().split_once('(') {
        let inner = rest.trim_end_matches(')');
        for (i, tok) in inner.split(',').take(7).enumerate() {
            pose[i] = tok.trim().parse::<f32>().unwrap_or(0.0);
        }
        (name.trim().to_string(), pose)
    } else {
        (s.trim().to_string(), pose)
    }
}

/// Builds a synthetic `.aim` binary scene graph for unit testing.
pub fn build_synthetic_aim() -> Vec<u8> {
    let name = b"CRT_000";
    let text =
        b"RQ,RQ_CRT_000\nAC,TAIGA,AMM_STAND(1),CRT_000(0,0,0,90,0,0,0)\nCM,0,0,0,-15,0,4.5,0,1";
    let mut out = Vec::new();
    out.extend_from_slice(&1u32.to_le_bytes()); // node_count
    out.extend_from_slice(&1u32.to_le_bytes()); // link_count
    out.extend_from_slice(&0u64.to_le_bytes());

    let hdr: [u32; 12] = [
        0,
        0,
        0,
        name.len() as u32,
        text.len() as u32,
        4,
        0,
        0,
        12,
        88,
        139,
        159,
    ];
    for w in hdr {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(name);
    out.resize(out.len() + align16(name.len()) - name.len(), 0);
    out.extend_from_slice(text);
    out.resize(out.len() + align16(text.len()) - text.len(), 0);
    let mut tag = [0u8; 16];
    tag[..4].copy_from_slice(b"Rect");
    out.extend_from_slice(&tag);

    // 1 link (16B)
    for w in [0u32, 0, 0, 0] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_aim_and_directives() {
        let raw = build_synthetic_aim();
        let scene = AimScene::parse(&raw).unwrap();
        assert_eq!(scene.nodes.len(), 1);
        assert_eq!(scene.links.len(), 1);
        assert_eq!(scene.nodes[0].name, "CRT_000");
        assert_eq!(scene.nodes[0].tag, "Rect");
        let (chr, mtn, pose) = scene.primary_actor().unwrap();
        assert_eq!(chr, "TAIGA");
        assert_eq!(mtn, "AMM_STAND");
        assert_eq!(pose[3], 90.0);
        let cam = scene.primary_camera().unwrap();
        assert!((cam[5] - 4.5).abs() < 1e-4);
    }
}
