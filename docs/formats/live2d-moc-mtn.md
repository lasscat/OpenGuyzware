# Cybernoids Live2D 1.x Format (`.moc`, `.mtn`, `hit*.txt`, `OP 1500`)

*Oreimo Portable* (Jan 2011) was the **first commercial video game to ship Live2D**, built on early **Cybernoids Live2D 1.x** (`.moc` binary format version `9`, pre-Cubism 2.1/3). Because modern Cubism 4/5 SDKs do not load legacy `.moc` binaries and Cubism 2.1 SDK is closed-source, OpenGuyzware implements a 100% pure-Rust, Android-compatible clean-room **`ogw-live2d`** runtime.

Verified with **0 errors** across **100% of all 48 `.moc` models (3,352 deformers, 3,409 drawables)**, **100% of all 1,271 `.mtn` motions (22,952 curves)**, **100% of all 89 Live2D `.gim` texture atlases**, **100% of all 63 `hit*.txt` masks**, and **100% of all 168 `OP 1500` model/texture script bindings** across *Oreimo Portable* (`ULJS-00358`) and *Oreimo Tsuzuku* Disc 1 & 2 (`NPJH-50568`/`50569`).

---

## Verified Asset Inventory Across Oreimo 1 & Oreimo 2

| Game | `.moc` Models (`live2d_model`) | `.mtn` Motions (Global + Script-Local) | `live2d_texture` `.gim` Atlases | `hit*.txt` Masks (`block_data`) |
| :--- | :---: | :---: | :---: | :---: |
| **Oreimo 1** (`ULJS-00358`) | 11 (`v9`, 827 deformers, 761 drawables) | 201 (`54` global + `147` script-local) | 21 (all `512×512` `INDEX8` swizzled, gzipped) | 21 (`hit00..62.txt`, `32×33` grid) |
| **Haganai** (`ULJS-00459`) | 57 (`v9`, 4,278 deformers, 4,002 drawables) | 6,628 (`175` global + `6,453` script-local) | 114 (un-suffixed gzip `.gim`) | 21 (`hit00..62.txt`, `32×33` grid) |
| **Oreimo 2 D1** (`NPJH-50568`) | 13 (`v9`, 973 deformers, 908 drawables) | 689 (`105` global + `584` script-local) | 26 (all `512×512` `INDEX8` swizzled, gzipped) | 21 (`hit00..62.txt`, `32×33` grid) |
| **Oreimo 2 D2** (`NPJH-50569`) | 24 (`v9`, 1,552 deformers, 1,740 drawables) | 381 (`82` global + `299` script-local) | 42 (all `512×512` `INDEX8` swizzled, gzipped) | 21 (`hit00..62.txt`, `32×33` grid) |

*(Note: Each disc's seekmap `.txt` histogram shows 22 `.txt` entries: 21 `hit00..62.txt` masks inside `image_block/sharing/block_data` plus 1 `AlbumList.txt`.)*

---

## 1. `.moc` Binary Format Specification (Version 9)

All 48 Oreimo `.moc` files are uncompressed big-endian tagged object graphs.

### File Framing
```text
Offset  Size  Type   Field
0x00    3     [u8]   magic         ASCII "moc" (0x6D 0x6F 0x63)
0x03    1     u8     version       0x09 (Live2D 1.x / pre-2.1 format version 9)
0x04    ...   Obj    root_object   ModelImpl (class ID 136) object graph
EOF-4   4     u32BE  eof_sentinel  0x88888888
```

### Primitive Encodings
- **Endianness**: All multi-byte integers (`i16`, `i32`, `u32`) and IEEE-754 floats (`f32`, `f64`) are **big-endian**.
- **Variable-length unsigned integer (`c33`)**: 7-bit big-endian continuation coding where bit 7 (`0x80`) indicates another byte follows (e.g. `0x81 0x08` -> `(1 << 7) | 8 = 136`).
- **Packed bit booleans (`readBit`)**: Consecutive booleans pack MSB-first into a single byte (`bit 7`, `bit 6`, ...); the bit buffer flushes on the next non-bit read.
- **Object stream & back-references**: Each object begins with its `c33` class ID `cno`:
  - `cno == 0`: `null`
  - `cno == 33` (`0x21`): back-reference followed by `i32BE pool_index` into previously deserialized objects
  - Any other `cno`: read body for that class, then append the completed object to the reference pool.

### Verified Class ID Table (17 Class IDs Observed Across All 48 Models)

| Class ID | Hex | Type | Binary Layout |
| :---: | :---: | :--- | :--- |
| `1` | `0x01` | `String` | `c33 byte_len`, UTF-8 bytes |
| `15` | `0x0F` | `ArrayList` | `c33 count`, `count` tagged objects |
| `25` | `0x19` | `int[]` | `c33 count`, `count × i32BE` |
| `26` | `0x1A` | `double[]` | `c33 count`, `count × f64BE` |
| `27` | `0x1B` | `float[]` | `c33 count`, `count × f32BE` |
| `28` | `0x1C` | `short[]` | `c33 count`, `count × i16BE` |
| `50` | `0x32` | `DrawDataID` | `c33 byte_len`, UTF-8 ID string (e.g. `D_EYE.00`) |
| `51` | `0x33` | `BaseDataID` | `c33 byte_len`, UTF-8 ID string (e.g. `B_FACE.01`, `DST_BASE`) |
| `60` | `0x3C` | `ParamID` | `c33 byte_len`, UTF-8 ID string (e.g. `PARAM_ANGLE_X`) |
| `65` | `0x41` | `BDBoxGrid` (Warp) | `id: Obj`, `target_id: Obj`, `row: i32`, `col: i32`, `pivots: Obj(66)`, `pivot_points: Obj(15 of 27)` |
| `66` | `0x42` | `PivotManager` | `param_pivots: Obj(15 of 67)` |
| `67` | `0x43` | `ParamPivots` | `param_id: Obj(60)`, `count: i32`, `values: Obj(27)` |
| `68` | `0x44` | `BDAffine` (Rotation) | `id: Obj`, `target_id: Obj`, `pivots: Obj(66)`, `entries: Obj(15 of 69)` |
| `69` | `0x45` | `BDAffineEnt` | `origin_x: f32`, `origin_y: f32`, `scale_x: f32`, `scale_y: f32`, `angle_deg: f32` *(v10+ adds 2 reflect bits)* |
| `70` | `0x46` | `DDTexture` (ArtMesh) | `id: Obj`, `target_id: Obj`, `pivots: Obj(66)`, `avg_draw_order: i32`, **raw** `pivot_draw_order: i32[]`, **raw** `pivot_opacity: f32[]`, `tex_no: i32`, `num_pts: i32`, `num_polys: i32`, `indices: Obj(25/28)`, `pivot_points: Obj(15 of 27)`, `uvs: Obj(27)`, `option_flag: i32` *(v8+)* |
| `131` | `0x83` | `ParamDefFloat` | `min: f32`, `max: f32`, `default: f32`, `id: Obj(60)` |
| `133` | `0x85` | `PartsData` | `locked: bit` (`0x80`), `visible: bit` (`0x40`), `id: Obj(134)`, `base_list: Obj(15)`, `draw_list: Obj(15)` |
| `134` | `0x86` | `PartsDataID` | `c33 byte_len`, UTF-8 part folder ID |
| `136` | `0x88` | `ModelImpl` | `param_def_set: Obj(137)`, `parts_list: Obj(15 of 133)`, `canvas_width: i32`, `canvas_height: i32` |
| `137` | `0x89` | `ParamDefSet` | `params: Obj(15 of 131)` |

### Verified Evaluation & Geometry Invariants
- **Canvas Sizes**: Observed dimensions are `1000×1280` (Kuroneko), `1280×1380` (Kirino/Ayase/Kanako/Manami), `1280×1500` (Manami Dai/Sena), `1280×1800` (Saori Shifuku), and `2000×1800` (Saori Ojousama).
- **Pivot Indexing Order**: Multi-parameter `PivotManager` tables store combinations in **column-major order** where `params[0]` varies fastest (`flat_idx = i0 + n0 * (i1 + n1 * (i2 + ...))`). Up to 4 simultaneous parameters per `PivotManager` appear in Oreimo models.
- **`BDBoxGrid` (Warp Deformer)**: Each pivot grid stores `(row + 1) × (col + 1)` 2D control points indexed as `iy * (col + 1) + ix` (`ix` along horizontal `col`, `iy` along vertical `row`). Children live in normalized `[0, 1] × [0, 1]` grid coordinates (bilinearly interpolated, with linear extrapolation outside `[0, 1]`).
- **`BDAffine` (Rotation Deformer)**: Angles are degrees clockwise in Y-down canvas coordinates (`x' = ox + (x*sx*cos - y*sy*sin)`, `y' = oy + (x*sx*sin + y*sy*cos)`). When parented to a `BDBoxGrid`, the rotation deformer transforms its `(ox, oy)` origin and a local up-probe `(ox, oy - ε)` through its parent warp chain to inherit canvas-space position and tangent angle (`atan2(dx, -dy)`).
- **`DDTexture` (Art Mesh)**:
  - UVs are direct top-down `[u, v]` in `[0.0, 1.0]` (`v = 0` at top of decoded `.gim` texture).
  - Draw orders span `50..=1000` (sorted ascending with stable drawable index tie-breaker).
- **`option_flag` bits `1..=4`** encode blend mode: `0 = Alpha`, `1 = Additive`, `2 = Multiply` (all 48 Oreimo models and all 57 Haganai models use `option_flag = 0` / `Alpha`; `ogw-live2d` and `ogw-gfx` support all three).
- **Orphan-Vertex Quirk (*Haganai Portable* `CG067.moc`)**: Drawable `"D_MOUTH_UN"` declares `num_points = 67` (`len(uvs) = 134`), while all 12 `pivot_points` arrays hold only `132` floats (66 vertices) and triangle indices span `[0..65]`. Parsers should accept `pivot_points[i].len() < num_points * 2` when even and strictly greater than `max_index * 2`.

---

## 2. `.mtn` Motion Curve Format

All 1,271 `.mtn` files are uncompressed ASCII keyframe files (CRLF or LF endings):
```text
# Live2D Animator Motion Data
$fps=30
$fadein=500
$fadeout=500
PARAM_ANGLE_X=0,0.018,0.07,0.16,0.27,...
PARAM_EYE_L_OPEN=1
```
- Supports `$fps`, `$fadein`, `$fadeout`, `$fadein:<PARAM>`, `$fadeout:<PARAM>`, single-value constant tracks, and multi-frame comma-separated float arrays sampled with linear sub-frame interpolation and cosine cross-fade blending.
- Global reusable motions live under `live2d/live2d_motion` (`54` / `105` / `82` per disc), indexed directly by `OP 1500` subcommands `4` and `16`; per-script copies also appear inside O.I.S. script containers (`script/*/*.mtn`).

---

## 3. `hit*.txt` Interaction Masks

Located inside `image_block/sharing/block_data/hit00.txt`..`hit62.txt` (21 files per disc, each 1,122 bytes = 33 rows × 32 ASCII `'0'`/`'1'` cells + `\r\n`), defining normalized 2D hit-test bitmasks. `ogw-live2d::HitMask` parses both binary grid masks and optional named rectangular regions (`NAME=x,y,w,h`).

---

## 4. `OP 1500` Script Command Dispatch (Verified Across All 3 Discs)

Confirmed via live O.I.S. scripts (`AKYO_0020T`, `_BKIR_0004T`, `FAYA_0034T`) and the `AASTARTPOINT` developer Live2D test menu:

| Subcmd | Meaning | Operands (`slot`, `args_u32` / `args_f32`) |
| :---: | :--- | :--- |
| `2` | `LOAD_MODELS` | `slot = model_count`, `args = [model_ids[mc], mc, (tex_cnt, tex_ids[tex_cnt]) * mc]` |
| `3` | `SET_VISIBLE` | `slot`, `visible: u32 != 0` |
| `4` | `PLAY_MOTION` | `slot`, `motion_id: u32` (0-based index into `live2d/live2d_motion`) |
| `5` | `SET_HINT` | `slot`, `hint_id: u32` (`0..=12`: `NO_HINT`, `MESEN_HAZUSHI`, `SOWASOWA`, `MAYU_PIKUPIKU`, `YUBI_TONTON`, `PURUPURU`, `UTSUMUKI`, `UTSUMUKI_CHIRAMI`, `MANAMI_MOJIMOJI`, `SAORI_KAKIKAKI`, `AYASE_ONEGAI`, `MIGIMUKI`, `HIDARIMUKI`) |
| `6` | `SET_EXPRESSION` | `slot`, `expr_id: u32` (`0..=16`: `NASI`, `HOHOEMI`, `ZYOUKIGEN`, `WARAI`, `HUKIGEN`, `IKARI`, `KANASI`, `KONWAKU`, `NAKI`, `KUYASI`, `MOERU`, `ODOROKI`, `AKIRE`, `SINKEN`, `MUKIRYOKU`, `TERE`, `TEREKAKUSI`), `weight: f32` |
| `7` | `SET_CHARACTER_ID` | `slot`, `char_id: u32` |
| `8` | `SET_POSE` | `slot`, `pose_id: u32` (`0..=4`), `weight: f32` |
| `9` | `SET_DIRECTION` | `slot`, `dir_id: u32` (`0=front, 1=left, 2=right`), `weight: f32` |
| `10` | `SET_BLUSH` | `slot`, `enabled: u32 != 0` (drives `PARAM_TERE`) |
| `11` | `SET_YANDERE` | `slot`, `enabled: u32 != 0` (drives `PARAM_YAMI`) |
| `12` | `SET_POSITION` | `slot`, `x: f32, y: f32` in `480×272` virtual PSP space, optional `duration_ms: u32` |
| `13` | `SET_SCALE` | `slot`, `sx: f32, sy: f32` (typically `0.32..0.36`), optional `duration_ms: u32` |
| `14` | `SET_PIVOT` | `slot`, `px: f32, py: f32` in `.moc` canvas pixels (maps `(cx, cy) -> pos + (c - pivot) * scale`) |
| `15` | `SLOT_RESET` *(2.0c)* | `slot` (1,872× in Haganai; paired right after `sub=22`) |
| `16` | `SET_IDLE_MOTION` | `slot`, `motion_id: u32` (looping idle motion index into `live2d/live2d_motion`) |
| `19` | `SLOT_SPECIAL_19` *(2.0c)* | `slot` (116× in Haganai) |
| `20` | `SET_TWO_SHOT_MODE` | `slot`, `enabled: u32 != 0` |
| `21` | `SET_TINT` | `slot`, `r: u32, g: u32, b: u32, a: u32` (`0..=255`) |
| `22` | `SLOT_LAYER_22` *(2.0c)* | `slot`, `flag: u32 [0..2]`, `0, 0, 0` (1,836× in Haganai) |
| `24` | `GLOBAL_TINT` *(2.0c)* | `slot_or_all: i32 [-1]`, `r: u32, g: u32, b: u32, duration_ms: u32` (955× in Haganai) |

- **Lip-Sync Speaker Mapping**: In Oreimo 1 / Oreimo 2 D1, `OP 100` `speaker_id` `0`/`1` targets Live2D slot `0`/`1`; in Oreimo 2 D2, `speaker_id` `200`/`201` targets Live2D slot `0`/`1` (`slot = speaker_id - 200`), driving `PARAM_MOUTH_OPEN_Y` from companion `VoicePack` `.wav.vol` envelopes blended with live PCM RMS.

---

## 5. Gen 2.2 (*Henneko*) & `.lbd` Bundles (*Toaru Ensemble*)

- **Gen 2.2 (*Henneko*, `ULJM-06305`)**: 18 `moc\x09` models + 78 UTF-8 `.mtn` + 26 `512×512` `INDEX8` `.gim` atlases (11 swizzled `order=1`, 15 unswizzled `order=0`), controlled by **renumbered `OP 1080`** (5,050 calls across 47 scripts; `0` calls to `OP 1500`; subcmds `2, 3, 4, 6, 7, 12, 13, 14, 15, 16, 20`; `sub=2` always loads 2 models).
- **Toaru Ensemble (`NPJH-50700`) `.lbd` Bundles**: 10 self-contained `.lbd` archives inside `DATA.cpk` (`u32 ver=8`, `u32 first_chunk_off`, ASCII motion + `PARAM_*` name list, then 16-byte chunk stream `(u32 type, u32 chunk_len, u32 param_a, u32 param_b)` where `type=0` is raw `moc\x09`, `type=1` is raw `512×512` `INDEX8` `MIG.00.1PSP`, `type=2` is UTF-8 `.mtn`, and `type=3..7` are metadata/variant flags). Total: 10 `.moc` (all `0x88888888` EOF), 180 UTF-8 `.mtn`, 22 `.gim` atlases.

---

## HiDPI Advantage

Because `.moc` drawables are floating-point triangle meshes textured from `.gim` atlases, `ogw-live2d` evaluates the deformer tree in full `f32` precision and `ogw-gfx::SceneCompositor` rasterizes the indexed `MeshCommand`s directly at **native display resolution (1080p/4K/mobile retina)** inside the `480×272` virtual coordinate space.
