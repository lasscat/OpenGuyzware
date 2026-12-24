use std::collections::{HashMap, VecDeque};
use std::io::Read;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Live2dError, Result};

/// 3-byte ASCII signature at the start of every Live2D 1.x/2.x `.moc` file.
pub const MOC_MAGIC: &[u8; 3] = b"moc";

/// 4-byte big-endian EOF sentinel at the end of every Live2D `.moc` stream.
pub const MOC_EOF_SENTINEL: u32 = 0x8888_8888;

/// Blend mode encoded in `DDTexture.option_flag` bits `1..=4`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
pub enum BlendMode {
    #[default]
    Alpha,
    Additive,
    Multiply,
}

impl BlendMode {
    pub fn from_option_flag(option_flag: i32) -> Self {
        match (option_flag >> 1) & 0x0F {
            1 => Self::Additive,
            2 => Self::Multiply,
            _ => Self::Alpha,
        }
    }

    pub fn to_option_flag(self) -> i32 {
        match self {
            Self::Alpha => 0,
            Self::Additive => 1 << 1,
            Self::Multiply => 2 << 1,
        }
    }
}

/// Floating-point parameter definition (`ParamDefFloat`, class `131`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParamDef {
    pub id: String,
    pub min: f32,
    pub default: f32,
    pub max: f32,
}

/// Model part folder (`PartsData`, class `133`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PartData {
    pub id: String,
    pub visible: bool,
    pub locked: bool,
}

/// Pivot values along a single bound parameter (`ParamPivots`, class `67`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParamPivots {
    pub param_id: String,
    pub param_index: Option<usize>,
    pub values: Vec<f32>,
}

/// Multi-parameter pivot table (`PivotManager`, class `66`).
///
/// Pivot entries are stored in column-major order where `params[0]` is the fastest-varying
/// (stride-1) axis: `flat = i0 + n0 * (i1 + n1 * (i2 + ...))`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct PivotManager {
    pub params: Vec<ParamPivots>,
}

impl PivotManager {
    /// Total number of pivot combinations (product of all bound parameter pivot counts; `1` when empty).
    pub fn total_pivots(&self) -> usize {
        self.params
            .iter()
            .map(|p| p.values.len().max(1))
            .product::<usize>()
            .max(1)
    }
}

/// Single keyframe transform inside a rotation deformer (`BDAffineEnt`, class `69`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct RotationPivot {
    pub origin_x: f32,
    pub origin_y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Rotation angle in degrees (clockwise in Y-down canvas space).
    pub angle_deg: f32,
    pub reflect_x: bool,
    pub reflect_y: bool,
}

/// Rotation deformer (`BDAffine`, class `68`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RotationDeformer {
    pub id: String,
    pub part_index: usize,
    pub target_id: String,
    pub parent_index: Option<usize>,
    pub pivots: PivotManager,
    pub pivot_entries: Vec<RotationPivot>,
}

/// Warp / curved-surface control-grid deformer (`BDBoxGrid`, class `65`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WarpDeformer {
    pub id: String,
    pub part_index: usize,
    pub target_id: String,
    pub parent_index: Option<usize>,
    /// Number of vertical subdivisions (grid has `row + 1` points along Y).
    pub row: u32,
    /// Number of horizontal subdivisions (grid has `col + 1` points along X).
    pub col: u32,
    pub pivots: PivotManager,
    /// Per-pivot control-point arrays; each array has `(row + 1) * (col + 1) * 2` floats `[x0, y0, ...]`,
    /// indexed as `iy * (col + 1) + ix` where `ix` spans `[0, 1]` along X and `iy` spans `[0, 1]` along Y.
    pub pivot_points: Vec<Vec<f32>>,
}

/// Hierarchical deformer node (`BDBoxGrid` warp or `BDAffine` rotation).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum Deformer {
    Warp(WarpDeformer),
    Rotation(RotationDeformer),
}

impl Deformer {
    pub fn id(&self) -> &str {
        match self {
            Self::Warp(w) => &w.id,
            Self::Rotation(r) => &r.id,
        }
    }

    pub fn target_id(&self) -> &str {
        match self {
            Self::Warp(w) => &w.target_id,
            Self::Rotation(r) => &r.target_id,
        }
    }

    pub fn parent_index(&self) -> Option<usize> {
        match self {
            Self::Warp(w) => w.parent_index,
            Self::Rotation(r) => r.parent_index,
        }
    }

    fn set_parent_index(&mut self, parent: Option<usize>) {
        match self {
            Self::Warp(w) => w.parent_index = parent,
            Self::Rotation(r) => r.parent_index = parent,
        }
    }
}

/// Textured art-mesh drawable (`DDTexture`, class `70`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Drawable {
    pub id: String,
    pub part_index: usize,
    pub target_id: String,
    pub parent_index: Option<usize>,
    pub pivots: PivotManager,
    pub avg_draw_order: i32,
    pub pivot_draw_orders: Vec<i32>,
    pub pivot_opacities: Vec<f32>,
    pub texture_index: u32,
    pub num_points: usize,
    /// Triangle vertex indices (`indices.len() == num_polygons * 3`).
    pub indices: Vec<u16>,
    /// Per-pivot vertex arrays; each array holds `num_points * 2` floats `[x0, y0, ...]`.
    pub pivot_points: Vec<Vec<f32>>,
    /// Per-vertex top-down normalized UVs `[u0, v0, ...]` (`uvs.len() == num_points * 2`).
    pub uvs: Vec<f32>,
    pub blend_mode: BlendMode,
    pub option_flag: i32,
}

/// Complete parsed Cybernoids Live2D 1.x `.moc` binary model rig.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MocModel {
    pub version: u8,
    pub canvas_width: u32,
    pub canvas_height: u32,
    pub params: Vec<ParamDef>,
    pub parts: Vec<PartData>,
    pub deformers: Vec<Deformer>,
    pub drawables: Vec<Drawable>,
    /// Topological deformer evaluation order (parents strictly before children).
    pub deformer_order: Vec<usize>,
    /// Number of texture slots referenced (`max(texture_index) + 1`, or `0` if no drawables).
    pub texture_count: usize,
}

impl MocModel {
    /// Parses a Live2D 1.x/2.x `.moc` binary buffer (raw or gzip-compressed).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let owned;
        let bytes: &[u8] = if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
            let mut dec = GzDecoder::new(data);
            let mut buf = Vec::new();
            dec.read_to_end(&mut buf)?;
            owned = buf;
            &owned
        } else {
            data
        };

        if bytes.len() < 8 {
            return Err(Live2dError::InvalidMoc(
                "buffer shorter than 8 bytes".into(),
            ));
        }
        if &bytes[0..3] != MOC_MAGIC {
            return Err(Live2dError::InvalidMoc(format!(
                "bad magic {:?} (expected b\"moc\")",
                &bytes[0..3]
            )));
        }
        let version = bytes[3];
        if !(6..=11).contains(&version) {
            return Err(Live2dError::UnsupportedMocVersion(version));
        }

        let mut reader = MocReader::new(bytes, version);
        let root = reader.read_object()?;

        // Verify 4-byte EOF sentinel (0x88888888) when present at stream end.
        if reader.remaining() >= 4 {
            let eof = reader.read_u32()?;
            if eof != MOC_EOF_SENTINEL {
                return Err(Live2dError::InvalidMoc(format!(
                    "expected EOF sentinel 0x{MOC_EOF_SENTINEL:08x}, got 0x{eof:08x} at offset 0x{:x}",
                    reader.pos - 4
                )));
            }
        }
        if reader.remaining() != 0 {
            return Err(Live2dError::InvalidMoc(format!(
                "{} unexpected trailing byte(s) after EOF sentinel",
                reader.remaining()
            )));
        }

        let RawObj::ModelImpl {
            params,
            parts: raw_parts,
            canvas_width,
            canvas_height,
        } = root
        else {
            return Err(Live2dError::InvalidMoc(
                "root object is not ModelImpl (class 136)".into(),
            ));
        };

        if canvas_width <= 0 || canvas_height <= 0 {
            return Err(Live2dError::InvalidMoc(format!(
                "invalid canvas dimensions {canvas_width}x{canvas_height}"
            )));
        }

        let param_map: HashMap<String, usize> = params
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), i))
            .collect();

        let mut parts = Vec::with_capacity(raw_parts.len());
        let mut deformers = Vec::new();
        let mut drawables = Vec::new();
        let mut deformer_map: HashMap<String, usize> = HashMap::new();
        let mut max_tex: Option<u32> = None;

        for (part_idx, rp) in raw_parts.into_iter().enumerate() {
            parts.push(PartData {
                id: rp.id,
                visible: rp.visible,
                locked: rp.locked,
            });

            for rb in rp.base_list {
                match rb {
                    RawBase::Warp {
                        id,
                        target_id,
                        row,
                        col,
                        mut pivots,
                        pivot_points,
                    } => {
                        if row <= 0 || col <= 0 {
                            return Err(Live2dError::InvalidMoc(format!(
                                "warp deformer {id:?} has non-positive grid {row}x{col}"
                            )));
                        }
                        resolve_pivots(&mut pivots, &param_map);
                        let expected_pivots = pivots.total_pivots();
                        if pivot_points.len() != expected_pivots {
                            return Err(Live2dError::InvalidMoc(format!(
                                "warp deformer {id:?}: expected {expected_pivots} pivot grids, got {}",
                                pivot_points.len()
                            )));
                        }
                        let expected_floats = ((row as usize) + 1) * ((col as usize) + 1) * 2;
                        for (k, pts) in pivot_points.iter().enumerate() {
                            if pts.len() != expected_floats {
                                return Err(Live2dError::InvalidMoc(format!(
                                    "warp deformer {id:?} pivot {k}: expected {expected_floats} floats, got {}",
                                    pts.len()
                                )));
                            }
                        }
                        let idx = deformers.len();
                        deformer_map.insert(id.clone(), idx);
                        deformers.push(Deformer::Warp(WarpDeformer {
                            id,
                            part_index: part_idx,
                            target_id,
                            parent_index: None,
                            row: row as u32,
                            col: col as u32,
                            pivots,
                            pivot_points,
                        }));
                    }
                    RawBase::Rotation {
                        id,
                        target_id,
                        mut pivots,
                        pivot_entries,
                    } => {
                        resolve_pivots(&mut pivots, &param_map);
                        let expected_pivots = pivots.total_pivots();
                        if pivot_entries.len() != expected_pivots {
                            return Err(Live2dError::InvalidMoc(format!(
                                "rotation deformer {id:?}: expected {expected_pivots} pivot entries, got {}",
                                pivot_entries.len()
                            )));
                        }
                        let idx = deformers.len();
                        deformer_map.insert(id.clone(), idx);
                        deformers.push(Deformer::Rotation(RotationDeformer {
                            id,
                            part_index: part_idx,
                            target_id,
                            parent_index: None,
                            pivots,
                            pivot_entries,
                        }));
                    }
                }
            }

            for rd in rp.draw_list {
                let mut pivots = rd.pivots;
                resolve_pivots(&mut pivots, &param_map);
                let expected_pivots = pivots.total_pivots();
                if rd.pivot_draw_orders.len() != expected_pivots {
                    return Err(Live2dError::InvalidMoc(format!(
                        "drawable {:?}: expected {expected_pivots} draw orders, got {}",
                        rd.id,
                        rd.pivot_draw_orders.len()
                    )));
                }
                if rd.pivot_opacities.len() != expected_pivots {
                    return Err(Live2dError::InvalidMoc(format!(
                        "drawable {:?}: expected {expected_pivots} opacities, got {}",
                        rd.id,
                        rd.pivot_opacities.len()
                    )));
                }
                if rd.pivot_points.len() != expected_pivots {
                    return Err(Live2dError::InvalidMoc(format!(
                        "drawable {:?}: expected {expected_pivots} vertex arrays, got {}",
                        rd.id,
                        rd.pivot_points.len()
                    )));
                }
                let num_points = rd.num_points.max(0) as usize;
                let num_polygons = rd.num_polygons.max(0) as usize;
                if rd.indices.len() != num_polygons * 3 {
                    return Err(Live2dError::InvalidMoc(format!(
                        "drawable {:?}: index count {} != {} * 3",
                        rd.id,
                        rd.indices.len(),
                        num_polygons
                    )));
                }
                let mut indices_u16 = Vec::with_capacity(rd.indices.len());
                let mut max_index: Option<usize> = None;
                for &idx in &rd.indices {
                    if idx < 0 || (idx as usize) >= num_points || idx > i32::from(u16::MAX) {
                        return Err(Live2dError::InvalidMoc(format!(
                            "drawable {:?}: triangle index {idx} out of bounds (num_points={num_points})",
                            rd.id
                        )));
                    }
                    let u = idx as usize;
                    max_index = Some(max_index.map_or(u, |m| m.max(u)));
                    indices_u16.push(idx as u16);
                }
                if rd.uvs.len() != num_points * 2 {
                    return Err(Live2dError::InvalidMoc(format!(
                        "drawable {:?}: UV count {} != {}",
                        rd.id,
                        rd.uvs.len(),
                        num_points * 2
                    )));
                }
                let expected_floats = num_points * 2;
                for (k, pts) in rd.pivot_points.iter().enumerate() {
                    // Live2D 1.x occasionally emits orphan vertices (e.g., Haganai CG067.moc
                    // `D_MOUTH_UN`: num_points=67, uvs=134, pivot_points=132, max_index=65).
                    // Accept even-length arrays <= num_points * 2 as long as every triangle index
                    // is strictly in bounds for that pivot's vertex count.
                    if pts.len() > expected_floats || pts.len() % 2 != 0 {
                        return Err(Live2dError::InvalidMoc(format!(
                            "drawable {:?} pivot {k}: vertex float count {} incompatible with num_points={num_points}",
                            rd.id,
                            pts.len()
                        )));
                    }
                    let pivot_verts = pts.len() / 2;
                    if let Some(mx) = max_index {
                        if mx >= pivot_verts {
                            return Err(Live2dError::InvalidMoc(format!(
                                "drawable {:?} pivot {k}: triangle index {mx} out of bounds for pivot vertex count {pivot_verts}",
                                rd.id
                            )));
                        }
                    }
                }
                let tex_idx = u32::try_from(rd.texture_no).map_err(|_| {
                    Live2dError::InvalidMoc(format!(
                        "drawable {:?}: negative texture_no {}",
                        rd.id, rd.texture_no
                    ))
                })?;
                max_tex = Some(max_tex.map_or(tex_idx, |m| m.max(tex_idx)));

                drawables.push(Drawable {
                    id: rd.id,
                    part_index: part_idx,
                    target_id: rd.target_id,
                    parent_index: None,
                    pivots,
                    avg_draw_order: rd.avg_draw_order,
                    pivot_draw_orders: rd.pivot_draw_orders,
                    pivot_opacities: rd.pivot_opacities,
                    texture_index: tex_idx,
                    num_points,
                    indices: indices_u16,
                    pivot_points: rd.pivot_points,
                    uvs: rd.uvs,
                    blend_mode: BlendMode::from_option_flag(rd.option_flag),
                    option_flag: rd.option_flag,
                });
            }
        }

        // Resolve parent indices for all deformers and drawables.
        for d in &mut deformers {
            let tid = d.target_id();
            let parent = if tid.is_empty() || tid == "DST_BASE" {
                None
            } else {
                deformer_map.get(tid).copied()
            };
            d.set_parent_index(parent);
        }
        for dr in &mut drawables {
            let tid = dr.target_id.as_str();
            dr.parent_index = if tid.is_empty() || tid == "DST_BASE" {
                None
            } else {
                deformer_map.get(tid).copied()
            };
        }

        let deformer_order = topo_sort_deformers(&deformers)?;
        let texture_count = max_tex.map_or(0, |m| m as usize + 1);

        Ok(Self {
            version,
            canvas_width: canvas_width as u32,
            canvas_height: canvas_height as u32,
            params,
            parts,
            deformers,
            drawables,
            deformer_order,
            texture_count,
        })
    }

    /// Looks up a parameter index by exact ID (e.g. `"PARAM_ANGLE_X"`).
    pub fn find_param_index(&self, param_id: &str) -> Option<usize> {
        self.params.iter().position(|p| p.id == param_id)
    }

    /// Looks up a part index by exact ID.
    pub fn find_part_index(&self, part_id: &str) -> Option<usize> {
        self.parts.iter().position(|p| p.id == part_id)
    }
}

fn resolve_pivots(pivots: &mut PivotManager, param_map: &HashMap<String, usize>) {
    for pp in &mut pivots.params {
        pp.param_index = param_map.get(&pp.param_id).copied();
    }
}

fn topo_sort_deformers(deformers: &[Deformer]) -> Result<Vec<usize>> {
    let n = deformers.len();
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut indegree: Vec<usize> = vec![0; n];

    for (idx, d) in deformers.iter().enumerate() {
        if let Some(parent) = d.parent_index() {
            if parent == idx {
                return Err(Live2dError::InvalidMoc(format!(
                    "deformer {:?} targets itself",
                    d.id()
                )));
            }
            children[parent].push(idx);
            indegree[idx] += 1;
        }
    }

    let mut queue: VecDeque<usize> = (0..n).filter(|&i| indegree[i] == 0).collect();
    let mut order = Vec::with_capacity(n);

    while let Some(u) = queue.pop_front() {
        order.push(u);
        for &v in &children[u] {
            indegree[v] -= 1;
            if indegree[v] == 0 {
                queue.push_back(v);
            }
        }
    }

    if order.len() != n {
        return Err(Live2dError::InvalidMoc(
            "cycle detected in deformer hierarchy".into(),
        ));
    }
    Ok(order)
}

// ============================================================================
// Internal Big-Endian Tagged Object-Stream Reader (Live2D 1.x / 2.x BReader)
// ============================================================================

#[derive(Debug, Clone)]
enum RawObj {
    Null,
    Str(String),
    Array(Vec<RawObj>),
    IntArray(Vec<i32>),
    FloatArray(Vec<f32>),
    DoubleArray(Vec<f64>),
    ShortArray(Vec<i16>),
    ParamDef(ParamDef),
    ParamDefSet(Vec<ParamDef>),
    ParamPivots(ParamPivots),
    PivotManager(PivotManager),
    RotationPivot(RotationPivot),
    Base(RawBase),
    Draw(RawDraw),
    Part(RawPart),
    ModelImpl {
        params: Vec<ParamDef>,
        parts: Vec<RawPart>,
        canvas_width: i32,
        canvas_height: i32,
    },
}

#[derive(Debug, Clone)]
enum RawBase {
    Warp {
        id: String,
        target_id: String,
        row: i32,
        col: i32,
        pivots: PivotManager,
        pivot_points: Vec<Vec<f32>>,
    },
    Rotation {
        id: String,
        target_id: String,
        pivots: PivotManager,
        pivot_entries: Vec<RotationPivot>,
    },
}

#[derive(Debug, Clone)]
struct RawDraw {
    id: String,
    target_id: String,
    pivots: PivotManager,
    avg_draw_order: i32,
    pivot_draw_orders: Vec<i32>,
    pivot_opacities: Vec<f32>,
    texture_no: i32,
    num_points: i32,
    num_polygons: i32,
    indices: Vec<i32>,
    pivot_points: Vec<Vec<f32>>,
    uvs: Vec<f32>,
    option_flag: i32,
}

#[derive(Debug, Clone)]
struct RawPart {
    id: String,
    visible: bool,
    locked: bool,
    base_list: Vec<RawBase>,
    draw_list: Vec<RawDraw>,
}

struct MocReader<'a> {
    data: &'a [u8],
    pos: usize,
    version: u8,
    bit_count: u8,
    bit_buff: u8,
    objects: Vec<RawObj>,
}

impl<'a> MocReader<'a> {
    fn new(data: &'a [u8], version: u8) -> Self {
        Self {
            data,
            pos: 4, // skip "moc" + version byte
            version,
            bit_count: 0,
            bit_buff: 0,
            objects: Vec::new(),
        }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn flush_bits(&mut self) {
        self.bit_count = 0;
    }

    fn ensure(&self, n: usize) -> Result<()> {
        if self.pos.saturating_add(n) > self.data.len() {
            Err(Live2dError::InvalidMoc(format!(
                "unexpected EOF at 0x{:x} (need {n} bytes, len=0x{:x})",
                self.pos,
                self.data.len()
            )))
        } else {
            Ok(())
        }
    }

    fn read_bit(&mut self) -> Result<bool> {
        if self.bit_count == 0 || self.bit_count == 8 {
            self.ensure(1)?;
            self.bit_buff = self.data[self.pos];
            self.pos += 1;
            self.bit_count = 0;
        }
        let bit = (self.bit_buff >> (7 - self.bit_count)) & 1;
        self.bit_count += 1;
        Ok(bit != 0)
    }

    fn read_u8(&mut self) -> Result<u8> {
        self.flush_bits();
        self.ensure(1)?;
        let v = self.data[self.pos];
        self.pos += 1;
        Ok(v)
    }

    fn read_u32(&mut self) -> Result<u32> {
        self.flush_bits();
        self.ensure(4)?;
        let v = u32::from_be_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        Ok(v)
    }

    fn read_i32(&mut self) -> Result<i32> {
        Ok(self.read_u32()? as i32)
    }

    fn read_f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    fn read_f64(&mut self) -> Result<f64> {
        self.flush_bits();
        self.ensure(8)?;
        let v = f64::from_be_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        Ok(v)
    }

    /// Reads Live2D's big-endian 7-bit continuation-coded unsigned integer (`c33`).
    fn read_num(&mut self) -> Result<usize> {
        self.flush_bits();
        let mut acc: usize = 0;
        for _ in 0..5 {
            let b = self.read_u8()?;
            acc = acc
                .checked_shl(7)
                .ok_or_else(|| Live2dError::InvalidMoc("varint overflow".into()))?
                | usize::from(b & 0x7F);
            if (b & 0x80) == 0 {
                return Ok(acc);
            }
        }
        Err(Live2dError::InvalidMoc(format!(
            "varint exceeds 5 bytes at offset 0x{:x}",
            self.pos
        )))
    }

    fn read_str(&mut self) -> Result<String> {
        let len = self.read_num()?;
        self.ensure(len)?;
        let s = String::from_utf8_lossy(&self.data[self.pos..self.pos + len]).into_owned();
        self.pos += len;
        Ok(s)
    }

    fn read_i32_array(&mut self) -> Result<Vec<i32>> {
        let n = self.read_num()?;
        let bytes = n
            .checked_mul(4)
            .ok_or_else(|| Live2dError::InvalidMoc("i32 array length overflow".into()))?;
        self.ensure(bytes)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_i32()?);
        }
        Ok(out)
    }

    fn read_i16_array(&mut self) -> Result<Vec<i16>> {
        let n = self.read_num()?;
        let bytes = n
            .checked_mul(2)
            .ok_or_else(|| Live2dError::InvalidMoc("i16 array length overflow".into()))?;
        self.ensure(bytes)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let v = i16::from_be_bytes(self.data[self.pos..self.pos + 2].try_into().unwrap());
            self.pos += 2;
            out.push(v);
        }
        Ok(out)
    }

    fn read_f32_array(&mut self) -> Result<Vec<f32>> {
        let n = self.read_num()?;
        let bytes = n
            .checked_mul(4)
            .ok_or_else(|| Live2dError::InvalidMoc("f32 array length overflow".into()))?;
        self.ensure(bytes)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_f32()?);
        }
        Ok(out)
    }

    fn read_f64_array(&mut self) -> Result<Vec<f64>> {
        let n = self.read_num()?;
        let bytes = n
            .checked_mul(8)
            .ok_or_else(|| Live2dError::InvalidMoc("f64 array length overflow".into()))?;
        self.ensure(bytes)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.read_f64()?);
        }
        Ok(out)
    }

    fn read_object(&mut self) -> Result<RawObj> {
        let cno = self.read_num()?;
        if cno == 0 {
            return Ok(RawObj::Null);
        }
        if cno == 33 {
            let idx = self.read_i32()?;
            if idx < 0 || (idx as usize) >= self.objects.len() {
                return Err(Live2dError::InvalidMoc(format!(
                    "object reference {idx} out of bounds (pool len={})",
                    self.objects.len()
                )));
            }
            return Ok(self.objects[idx as usize].clone());
        }
        let obj = self.read_object_body(cno)?;
        self.objects.push(obj.clone());
        Ok(obj)
    }

    fn read_object_body(&mut self, cno: usize) -> Result<RawObj> {
        match cno {
            // Strings and typed IDs: String(1), DrawDataID(50), BaseDataID(51), ParamID(60), PartsDataID(134)
            1 | 50 | 51 | 60 | 134 => Ok(RawObj::Str(self.read_str()?)),
            // ArrayList / Object[] (15)
            15 => {
                let n = self.read_num()?;
                let mut arr = Vec::with_capacity(n);
                for _ in 0..n {
                    arr.push(self.read_object()?);
                }
                Ok(RawObj::Array(arr))
            }
            // int[] (25)
            25 => Ok(RawObj::IntArray(self.read_i32_array()?)),
            // double[] (26)
            26 => Ok(RawObj::DoubleArray(self.read_f64_array()?)),
            // float[] (27)
            27 => Ok(RawObj::FloatArray(self.read_f32_array()?)),
            // short[] (28)
            28 => Ok(RawObj::ShortArray(self.read_i16_array()?)),
            // BDBoxGrid (65) — Warp / Curved-Surface Deformer
            65 => {
                let id = expect_str(self.read_object()?, "BDBoxGrid.id")?;
                let target_id = expect_str_or_empty(self.read_object()?)?;
                let row = self.read_i32()?;
                let col = self.read_i32()?;
                let pivots = expect_pivot_mgr(self.read_object()?, "BDBoxGrid.pivots")?;
                let pivot_points =
                    expect_float_arrays(self.read_object()?, "BDBoxGrid.pivot_points")?;
                Ok(RawObj::Base(RawBase::Warp {
                    id,
                    target_id,
                    row,
                    col,
                    pivots,
                    pivot_points,
                }))
            }
            // PivotManager (66)
            66 => {
                let raw_list = expect_array(self.read_object()?, "PivotManager.table")?;
                let mut params = Vec::with_capacity(raw_list.len());
                for item in raw_list {
                    match item {
                        RawObj::ParamPivots(pp) => params.push(pp),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected ParamPivots in PivotManager, got {other:?}"
                            )))
                        }
                    }
                }
                Ok(RawObj::PivotManager(PivotManager { params }))
            }
            // ParamPivots (67)
            67 => {
                let param_id = expect_str(self.read_object()?, "ParamPivots.id")?;
                let count = self.read_i32()?;
                let values = expect_float_array(self.read_object()?, "ParamPivots.values")?;
                if count < 0 || (count as usize) != values.len() {
                    return Err(Live2dError::InvalidMoc(format!(
                        "ParamPivots {param_id:?}: count {count} != values len {}",
                        values.len()
                    )));
                }
                Ok(RawObj::ParamPivots(ParamPivots {
                    param_id,
                    param_index: None,
                    values,
                }))
            }
            // BDAffine (68) — Rotation Deformer
            68 => {
                let id = expect_str(self.read_object()?, "BDAffine.id")?;
                let target_id = expect_str_or_empty(self.read_object()?)?;
                let pivots = expect_pivot_mgr(self.read_object()?, "BDAffine.pivots")?;
                let raw_pivots = expect_array(self.read_object()?, "BDAffine.pivot_entries")?;
                let mut pivot_entries = Vec::with_capacity(raw_pivots.len());
                for item in raw_pivots {
                    match item {
                        RawObj::RotationPivot(ent) => pivot_entries.push(ent),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected BDAffineEnt in BDAffine, got {other:?}"
                            )))
                        }
                    }
                }
                Ok(RawObj::Base(RawBase::Rotation {
                    id,
                    target_id,
                    pivots,
                    pivot_entries,
                }))
            }
            // BDAffineEnt (69) — Rotation Deformer Pivot Entry
            69 => {
                let origin_x = self.read_f32()?;
                let origin_y = self.read_f32()?;
                let scale_x = self.read_f32()?;
                let scale_y = self.read_f32()?;
                let angle_deg = self.read_f32()?;
                let (reflect_x, reflect_y) = if self.version >= 10 {
                    (self.read_bit()?, self.read_bit()?)
                } else {
                    (false, false)
                };
                Ok(RawObj::RotationPivot(RotationPivot {
                    origin_x,
                    origin_y,
                    scale_x,
                    scale_y,
                    angle_deg,
                    reflect_x,
                    reflect_y,
                }))
            }
            // DDTexture (70) — Textured Art Mesh Drawable
            70 => {
                let id = expect_str(self.read_object()?, "DDTexture.id")?;
                let target_id = expect_str_or_empty(self.read_object()?)?;
                let pivots = expect_pivot_mgr(self.read_object()?, "DDTexture.pivots")?;
                let avg_draw_order = self.read_i32()?;
                let pivot_draw_orders = self.read_i32_array()?;
                let pivot_opacities = self.read_f32_array()?;
                if self.version >= 11 {
                    // Cubism 2.1 clipping ID (unused in PSP Oreimo v9)
                    let _clip_id = self.read_object()?;
                }
                let texture_no = self.read_i32()?;
                let num_points = self.read_i32()?;
                let num_polygons = self.read_i32()?;
                let indices = match self.read_object()? {
                    RawObj::IntArray(v) => v,
                    RawObj::ShortArray(v) => v.into_iter().map(i32::from).collect(),
                    other => {
                        return Err(Live2dError::InvalidMoc(format!(
                            "expected int[]/short[] for DDTexture.indices, got {other:?}"
                        )))
                    }
                };
                let pivot_points =
                    expect_float_arrays(self.read_object()?, "DDTexture.pivot_points")?;
                let uvs = expect_float_array(self.read_object()?, "DDTexture.uvs")?;
                let option_flag = if self.version >= 8 {
                    self.read_i32()?
                } else {
                    0
                };
                Ok(RawObj::Draw(RawDraw {
                    id,
                    target_id,
                    pivots,
                    avg_draw_order,
                    pivot_draw_orders,
                    pivot_opacities,
                    texture_no,
                    num_points,
                    num_polygons,
                    indices,
                    pivot_points,
                    uvs,
                    option_flag,
                }))
            }
            // ParamDefFloat (131)
            131 => {
                let min = self.read_f32()?;
                let max = self.read_f32()?;
                let default = self.read_f32()?;
                let id = expect_str(self.read_object()?, "ParamDefFloat.id")?;
                Ok(RawObj::ParamDef(ParamDef {
                    id,
                    min,
                    default,
                    max,
                }))
            }
            // PartsData (133)
            133 => {
                let locked = self.read_bit()?;
                let visible = self.read_bit()?;
                let id = expect_str(self.read_object()?, "PartsData.id")?;
                let raw_bases = expect_array(self.read_object()?, "PartsData.base_list")?;
                let raw_draws = expect_array(self.read_object()?, "PartsData.draw_list")?;
                let mut base_list = Vec::with_capacity(raw_bases.len());
                for item in raw_bases {
                    match item {
                        RawObj::Base(b) => base_list.push(b),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected deformer in PartsData.base_list, got {other:?}"
                            )))
                        }
                    }
                }
                let mut draw_list = Vec::with_capacity(raw_draws.len());
                for item in raw_draws {
                    match item {
                        RawObj::Draw(d) => draw_list.push(d),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected DDTexture in PartsData.draw_list, got {other:?}"
                            )))
                        }
                    }
                }
                Ok(RawObj::Part(RawPart {
                    id,
                    visible,
                    locked,
                    base_list,
                    draw_list,
                }))
            }
            // ModelImpl (136)
            136 => {
                let params = match self.read_object()? {
                    RawObj::ParamDefSet(p) => p,
                    RawObj::Null => Vec::new(),
                    other => {
                        return Err(Live2dError::InvalidMoc(format!(
                            "expected ParamDefSet in ModelImpl, got {other:?}"
                        )))
                    }
                };
                let raw_parts = expect_array(self.read_object()?, "ModelImpl.parts")?;
                let mut parts = Vec::with_capacity(raw_parts.len());
                for item in raw_parts {
                    match item {
                        RawObj::Part(p) => parts.push(p),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected PartsData in ModelImpl.parts, got {other:?}"
                            )))
                        }
                    }
                }
                let canvas_width = self.read_i32()?;
                let canvas_height = self.read_i32()?;
                Ok(RawObj::ModelImpl {
                    params,
                    parts,
                    canvas_width,
                    canvas_height,
                })
            }
            // ParamDefSet (137)
            137 => {
                let raw_list = expect_array(self.read_object()?, "ParamDefSet.list")?;
                let mut defs = Vec::with_capacity(raw_list.len());
                for item in raw_list {
                    match item {
                        RawObj::ParamDef(p) => defs.push(p),
                        other => {
                            return Err(Live2dError::InvalidMoc(format!(
                                "expected ParamDefFloat in ParamDefSet, got {other:?}"
                            )))
                        }
                    }
                }
                Ok(RawObj::ParamDefSet(defs))
            }
            unknown => Err(Live2dError::InvalidMoc(format!(
                "unsupported Live2D class ID {unknown} (0x{unknown:x}) at offset 0x{:x}",
                self.pos
            ))),
        }
    }
}

fn expect_str(obj: RawObj, field: &str) -> Result<String> {
    match obj {
        RawObj::Str(s) => Ok(s),
        other => Err(Live2dError::InvalidMoc(format!(
            "expected string for {field}, got {other:?}"
        ))),
    }
}

fn expect_str_or_empty(obj: RawObj) -> Result<String> {
    match obj {
        RawObj::Str(s) => Ok(s),
        RawObj::Null => Ok(String::new()),
        other => Err(Live2dError::InvalidMoc(format!(
            "expected string or null, got {other:?}"
        ))),
    }
}

fn expect_array(obj: RawObj, field: &str) -> Result<Vec<RawObj>> {
    match obj {
        RawObj::Array(a) => Ok(a),
        RawObj::Null => Ok(Vec::new()),
        other => Err(Live2dError::InvalidMoc(format!(
            "expected ArrayList for {field}, got {other:?}"
        ))),
    }
}

fn expect_pivot_mgr(obj: RawObj, field: &str) -> Result<PivotManager> {
    match obj {
        RawObj::PivotManager(pm) => Ok(pm),
        RawObj::Null => Ok(PivotManager::default()),
        other => Err(Live2dError::InvalidMoc(format!(
            "expected PivotManager for {field}, got {other:?}"
        ))),
    }
}

fn expect_float_array(obj: RawObj, field: &str) -> Result<Vec<f32>> {
    match obj {
        RawObj::FloatArray(v) => Ok(v),
        RawObj::DoubleArray(v) => Ok(v.into_iter().map(|x| x as f32).collect()),
        other => Err(Live2dError::InvalidMoc(format!(
            "expected float[] for {field}, got {other:?}"
        ))),
    }
}

fn expect_float_arrays(obj: RawObj, field: &str) -> Result<Vec<Vec<f32>>> {
    let arr = expect_array(obj, field)?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(expect_float_array(item, field)?);
    }
    Ok(out)
}

// ============================================================================
// Synthetic `.moc` v9 Binary Builder (for Clean-Room Unit & Integration Tests)
// ============================================================================

fn write_num(out: &mut Vec<u8>, val: usize) {
    if val < 0x80 {
        out.push(val as u8);
    } else if val < 0x4000 {
        out.push(((val >> 7) as u8 & 0x7F) | 0x80);
        out.push((val as u8) & 0x7F);
    } else {
        out.push(((val >> 14) as u8 & 0x7F) | 0x80);
        out.push(((val >> 7) as u8 & 0x7F) | 0x80);
        out.push((val as u8) & 0x7F);
    }
}

fn write_tagged_str(out: &mut Vec<u8>, cno: usize, s: &str) {
    write_num(out, cno);
    write_num(out, s.len());
    out.extend_from_slice(s.as_bytes());
}

fn write_f32_arr_obj(out: &mut Vec<u8>, vals: &[f32]) {
    write_num(out, 27);
    write_num(out, vals.len());
    for &v in vals {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn write_i32_arr_obj(out: &mut Vec<u8>, vals: &[i32]) {
    write_num(out, 25);
    write_num(out, vals.len());
    for &v in vals {
        out.extend_from_slice(&v.to_be_bytes());
    }
}

fn write_pivot_mgr(out: &mut Vec<u8>, params: &[(&str, &[f32])]) {
    write_num(out, 66); // PivotManager
    write_num(out, 15); // ArrayList
    write_num(out, params.len());
    for &(pid, pvals) in params {
        write_num(out, 67); // ParamPivots
        write_tagged_str(out, 60, pid);
        out.extend_from_slice(&(pvals.len() as i32).to_be_bytes());
        write_f32_arr_obj(out, pvals);
    }
}

/// Builds a valid clean-room Live2D 1.x `.moc` (version 9) binary containing:
/// - Parameters: `PARAM_ANGLE_X`, `PARAM_ANGLE_Z`, `PARAM_EYE_L_OPEN`, `PARAM_MOUTH_OPEN_Y`, `PARAM_BREATH`
/// - A root `BDBoxGrid` warp deformer (`B_BODY`) reacting to `PARAM_ANGLE_X`
/// - A child `BDAffine` rotation deformer (`B_HEAD` -> `B_BODY`) reacting to `PARAM_ANGLE_Z`
/// - Two `DDTexture` drawables: a body/face quad mesh (`D_FACE`, `Alpha`) and a mouth mesh (`D_MOUTH`, `blend_mode`) reacting to `PARAM_MOUTH_OPEN_Y`.
pub fn build_synthetic_moc(canvas_w: u32, canvas_h: u32, mouth_blend: BlendMode) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MOC_MAGIC);
    out.push(9); // version 9

    write_num(&mut out, 136); // ModelImpl

    // ParamDefSet (137)
    let defs: &[(&str, f32, f32, f32)] = &[
        ("PARAM_ANGLE_X", -30.0, 0.0, 30.0),
        ("PARAM_ANGLE_Z", -30.0, 0.0, 30.0),
        ("PARAM_EYE_L_OPEN", 0.0, 1.0, 1.0),
        ("PARAM_MOUTH_OPEN_Y", 0.0, 0.0, 1.0),
        ("PARAM_BREATH", 0.0, 0.0, 1.0),
    ];
    write_num(&mut out, 137);
    write_num(&mut out, 15);
    write_num(&mut out, defs.len());
    for &(id, mn, df, mx) in defs {
        write_num(&mut out, 131);
        out.extend_from_slice(&mn.to_be_bytes());
        out.extend_from_slice(&mx.to_be_bytes());
        out.extend_from_slice(&df.to_be_bytes());
        write_tagged_str(&mut out, 60, id);
    }

    // PartsData list (1 part)
    write_num(&mut out, 15);
    write_num(&mut out, 1);

    write_num(&mut out, 133); // PartsData
    out.push(0x40); // locked=false, visible=true
    write_tagged_str(&mut out, 134, "PARTS_01_TEST");

    // base_list: 2 deformers (B_BODY warp -> DST_BASE, B_HEAD rotation -> B_BODY)
    write_num(&mut out, 15);
    write_num(&mut out, 2);

    // 1. B_BODY (BDBoxGrid 1x1 warp reacting to PARAM_ANGLE_X [-30, 0, 30])
    write_num(&mut out, 65);
    write_tagged_str(&mut out, 51, "B_BODY");
    write_tagged_str(&mut out, 51, "DST_BASE");
    out.extend_from_slice(&1i32.to_be_bytes()); // row = 1
    out.extend_from_slice(&1i32.to_be_bytes()); // col = 1
    write_pivot_mgr(&mut out, &[("PARAM_ANGLE_X", &[-30.0, 0.0, 30.0])]);
    write_num(&mut out, 15);
    write_num(&mut out, 3);
    let cw = canvas_w as f32;
    let ch = canvas_h as f32;
    for shift in [-20.0f32, 0.0, 20.0] {
        // 2x2 grid: (0,0), (1,0), (0,1), (1,1)
        write_f32_arr_obj(
            &mut out,
            &[shift, 0.0, cw + shift, 0.0, shift, ch, cw + shift, ch],
        );
    }

    // 2. B_HEAD (BDAffine rotation -> B_BODY reacting to PARAM_ANGLE_Z [-30, 0, 30])
    write_num(&mut out, 68);
    write_tagged_str(&mut out, 51, "B_HEAD");
    write_tagged_str(&mut out, 51, "B_BODY");
    write_pivot_mgr(&mut out, &[("PARAM_ANGLE_Z", &[-30.0, 0.0, 30.0])]);
    write_num(&mut out, 15);
    write_num(&mut out, 3);
    for deg in [-30.0f32, 0.0, 30.0] {
        write_num(&mut out, 69); // BDAffineEnt
        out.extend_from_slice(&0.5f32.to_be_bytes()); // ox in B_BODY [0..1]
        out.extend_from_slice(&0.5f32.to_be_bytes()); // oy in B_BODY [0..1]
        out.extend_from_slice(&1.0f32.to_be_bytes()); // sx
        out.extend_from_slice(&1.0f32.to_be_bytes()); // sy
        out.extend_from_slice(&deg.to_be_bytes()); // rot
    }

    // draw_list: 2 drawables (D_FACE, D_MOUTH)
    write_num(&mut out, 15);
    write_num(&mut out, 2);

    // Drawable 0: D_FACE -> B_HEAD, draw_order=400, Alpha
    write_num(&mut out, 70);
    write_tagged_str(&mut out, 50, "D_FACE");
    write_tagged_str(&mut out, 51, "B_HEAD");
    write_pivot_mgr(&mut out, &[]);
    out.extend_from_slice(&400i32.to_be_bytes());
    write_num(&mut out, 1);
    out.extend_from_slice(&400i32.to_be_bytes());
    write_num(&mut out, 1);
    out.extend_from_slice(&1.0f32.to_be_bytes());
    out.extend_from_slice(&0i32.to_be_bytes()); // tex 0
    out.extend_from_slice(&4i32.to_be_bytes()); // 4 pts
    out.extend_from_slice(&2i32.to_be_bytes()); // 2 tris
    write_i32_arr_obj(&mut out, &[0, 1, 2, 0, 2, 3]);
    write_num(&mut out, 15);
    write_num(&mut out, 1);
    write_f32_arr_obj(
        &mut out,
        &[-50.0, -50.0, 50.0, -50.0, 50.0, 50.0, -50.0, 50.0],
    );
    write_f32_arr_obj(&mut out, &[0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0]);
    out.extend_from_slice(&BlendMode::Alpha.to_option_flag().to_be_bytes());

    // Drawable 1: D_MOUTH -> B_HEAD, reacting to PARAM_MOUTH_OPEN_Y [0.0, 1.0], draw_order=500
    write_num(&mut out, 70);
    write_tagged_str(&mut out, 50, "D_MOUTH");
    write_tagged_str(&mut out, 51, "B_HEAD");
    write_pivot_mgr(&mut out, &[("PARAM_MOUTH_OPEN_Y", &[0.0, 1.0])]);
    out.extend_from_slice(&500i32.to_be_bytes());
    write_num(&mut out, 2);
    out.extend_from_slice(&500i32.to_be_bytes());
    out.extend_from_slice(&500i32.to_be_bytes());
    write_num(&mut out, 2);
    out.extend_from_slice(&0.5f32.to_be_bytes());
    out.extend_from_slice(&1.0f32.to_be_bytes());
    out.extend_from_slice(&0i32.to_be_bytes()); // tex 0
    out.extend_from_slice(&4i32.to_be_bytes()); // 4 pts
    out.extend_from_slice(&2i32.to_be_bytes()); // 2 tris
    write_i32_arr_obj(&mut out, &[0, 1, 2, 0, 2, 3]);
    write_num(&mut out, 15);
    write_num(&mut out, 2);
    write_f32_arr_obj(
        &mut out,
        &[-10.0, 10.0, 10.0, 10.0, 10.0, 12.0, -10.0, 12.0],
    );
    write_f32_arr_obj(
        &mut out,
        &[-10.0, 10.0, 10.0, 10.0, 10.0, 30.0, -10.0, 30.0],
    );
    write_f32_arr_obj(&mut out, &[0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0]);
    out.extend_from_slice(&mouth_blend.to_option_flag().to_be_bytes());

    // Canvas dimensions
    out.extend_from_slice(&(canvas_w as i32).to_be_bytes());
    out.extend_from_slice(&(canvas_h as i32).to_be_bytes());

    // EOF sentinel
    out.extend_from_slice(&MOC_EOF_SENTINEL.to_be_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_moc_v9_rig() {
        let bytes = build_synthetic_moc(1280, 1380, BlendMode::Additive);
        let model = MocModel::parse(&bytes).unwrap();
        assert_eq!(model.version, 9);
        assert_eq!(model.canvas_width, 1280);
        assert_eq!(model.canvas_height, 1380);
        assert_eq!(model.params.len(), 5);
        assert_eq!(model.parts.len(), 1);
        assert!(model.parts[0].visible);
        assert!(!model.parts[0].locked);
        assert_eq!(model.deformers.len(), 2);
        assert_eq!(model.deformer_order, vec![0, 1]);
        assert_eq!(model.drawables.len(), 2);
        assert_eq!(model.drawables[0].blend_mode, BlendMode::Alpha);
        assert_eq!(model.drawables[1].blend_mode, BlendMode::Additive);
        assert_eq!(model.texture_count, 1);
    }

    #[test]
    fn rejects_corrupt_magic_and_version() {
        assert!(MocModel::parse(b"bad\x090000").is_err());
        assert!(matches!(
            MocModel::parse(b"moc\x030000"),
            Err(Live2dError::UnsupportedMocVersion(3))
        ));
    }

    #[test]
    fn accepts_orphan_vertex_drawable_and_rejects_invalid_pivot_counts() {
        // Build a synthetic v9 .moc with a drawable where num_points=4, uvs=8,
        // triangle indices only reference [0, 1, 2], and pivot_points has 6 floats (3 verts).
        let build_with_orphan = |pivot_floats: &[f32], indices: &[i32]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(MOC_MAGIC);
            out.push(9);
            write_num(&mut out, 136); // ModelImpl
            write_num(&mut out, 137); // ParamDefSet
            write_num(&mut out, 15);
            write_num(&mut out, 0);
            write_num(&mut out, 15); // parts
            write_num(&mut out, 1);
            write_num(&mut out, 133); // PartsData
            out.push(0x40);
            write_tagged_str(&mut out, 134, "PARTS_ORPHAN");
            write_num(&mut out, 15); // base_list
            write_num(&mut out, 0);
            write_num(&mut out, 15); // draw_list
            write_num(&mut out, 1);
            write_num(&mut out, 70); // DDTexture
            write_tagged_str(&mut out, 50, "D_MOUTH_UN");
            write_tagged_str(&mut out, 51, "DST_BASE");
            write_pivot_mgr(&mut out, &[]);
            out.extend_from_slice(&500i32.to_be_bytes());
            write_num(&mut out, 1);
            out.extend_from_slice(&500i32.to_be_bytes());
            write_num(&mut out, 1);
            out.extend_from_slice(&1.0f32.to_be_bytes());
            out.extend_from_slice(&0i32.to_be_bytes()); // tex 0
            out.extend_from_slice(&4i32.to_be_bytes()); // num_points = 4
            out.extend_from_slice(&((indices.len() / 3) as i32).to_be_bytes());
            write_i32_arr_obj(&mut out, indices);
            write_num(&mut out, 15);
            write_num(&mut out, 1);
            write_f32_arr_obj(&mut out, pivot_floats);
            write_f32_arr_obj(&mut out, &[0.0, 0.0, 1.0, 0.0, 0.5, 1.0, 0.0, 1.0]); // 8 UV floats
            out.extend_from_slice(&0i32.to_be_bytes());
            out.extend_from_slice(&256i32.to_be_bytes());
            out.extend_from_slice(&256i32.to_be_bytes());
            out.extend_from_slice(&MOC_EOF_SENTINEL.to_be_bytes());
            out
        };

        // Valid orphan vertex: 6 floats (3 verts), max_index = 2 < 3
        let valid = build_with_orphan(&[0.0, 0.0, 10.0, 0.0, 5.0, 10.0], &[0, 1, 2]);
        let model = MocModel::parse(&valid).unwrap();
        assert_eq!(model.drawables[0].num_points, 4);
        assert_eq!(model.drawables[0].pivot_points[0].len(), 6);

        // Odd length rejected
        let odd = build_with_orphan(&[0.0, 0.0, 10.0, 0.0, 5.0], &[0, 1, 2]);
        assert!(MocModel::parse(&odd).is_err());

        // Overflowing length (> num_points * 2) rejected
        let overflow = build_with_orphan(
            &[0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0],
            &[0, 1, 2],
        );
        assert!(MocModel::parse(&overflow).is_err());

        // Triangle index out of bounds for shorter pivot array rejected
        let oob_idx = build_with_orphan(&[0.0, 0.0, 10.0, 0.0, 5.0, 10.0], &[0, 1, 3]);
        assert!(MocModel::parse(&oob_idx).is_err());
    }
}
