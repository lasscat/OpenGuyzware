# MotionPortrait & 3D Character Rig (`.fskl`, `.fmdl`, `.fgeo2`, `.fmot`, `.aim`, `MP_*.dat`)

Gen 1 Guyzware PSP titles (*Suzumiya Haruhi no Yakusoku* 2007 and *Toradora! Portable!* 2009) combine **two** complementary character animation systems:

1. **MotionPortrait 2.5D Interactive Bust Portraits (`MP_*.dat` bundles + `OP 800..823` + `mptable.dat.gz`)** — used in all 24 `_MP_*.obj.gz` eye-contact conversation scripts and `clock.dat/MP_YASUKO.dat`. Each portrait combines a `33×33` depth-displaced facial mesh (`zmap.dat`), `ITOM` facial landmarks & 9 layer transform records (`face.dat`), `changelist.dat` expression/mouth/eyebrow presets, and layered `.gim.gz` textures (`base.dat` + `layer.dat`).
2. **Guyzware 3D Skinned Character Rig (`.fskl`, `.fmdl`, `.fgeo2`, `.fmot`, `.aim` + `aim.res` / `amm.res` / `act.res` / `card.res`)** — used in `Act.dat` (room/action sequences), `card.dat`, and `script.dat` (AIM flowchart / AMM map 3D skits). Characters assemble a hierarchical skeleton (`BASIC.fskl`) with modular PSP-batched skinned 3D body/face/hair/hand meshes (`.fmdl`), fixed-point keyframe animations (`.fmot`), 2D stage geometry (`.fgeo2`), and scene layout/camera graphs (`.aim`).

---

## Verified Asset Inventory (*Toradora! Portable!*, `ULJS-00186`)

Verified across **100% of files with 0 parse errors**:

| Asset / Format | Count | Compression | Magic / Framing | Role |
| :--- | :---: | :---: | :--- | :--- |
| `.fskl` | 340 | Un-suffixed gzip (`1F 8B`) | `FSKL` + `21 03 08 20` | Hierarchical bone skeleton (`BASIC.fskl`, 158 bones, 31 IK chains) |
| `.fmdl` | 5,766 | Un-suffixed gzip (`1F 8B`) | `FMDL` + `01 43 C2 3E` | Skinned 3D body/face/hair/hand meshes with 4-bone PSP GE skinning batches |
| `.fmot` | 1,478 | Un-suffixed gzip (`1F 8B`) | `FMOT` + `22 06 07 20` | Fixed-point TRS skeletal keyframe tracks |
| `.fgeo2` | 471 | Un-suffixed gzip (`1F 8B`) | `GEO2` + `00 56 C2 3E` | 2D collision/stage line-segment geometry |
| `.aim` | 286 | Uncompressed | `(u32 node_count, u32 link_count)` | Scene flowchart / 3D actor (`AC`), camera (`CM`), movement (`MV`) graph |
| `MP_*.dat` | 25 | Nested GPDA (`face.dat`, `zmap.dat`, `changelist.dat`, `base.dat`, `layer.dat`) | `ITOM` (15,488 B) + `zmap` (676,272 B) | 2.5D MotionPortrait head/bust rigs (`clock.dat` × 1 + `_MP_*` scripts × 24) |
| `text/mptable.dat.gz` | 1 (GPDA, 8 CSVs) | Gzip → GPDA → Shift-JIS CSV | 32 rows × `喜/怒/哀/楽 ①/②` | Emotion reaction table for 8 MotionPortrait characters |
| `text/aim.res.gz` | 1 (513 lines) | Gzip → Shift-JIS CSV | `SKL/HND/TEX/MDL/CHR/FACE/MTN/ICN` | AIM scene 3D rig assembly manifest |
| `text/amm.res.gz` | 1 (321 lines) | Gzip → Shift-JIS CSV | `CMNT/SKL/HND/TEX/MDL/CHR/FACE/GEO2/MTN` | AMM map 3D rig assembly manifest |
| `text/act.res.gz` | 1 (507 lines) | Gzip → Shift-JIS CSV | Same CSV schema | Action minigame 3D rig manifest |
| `text/card.res.gz` | 1 (119 lines) | Gzip → Shift-JIS CSV | Same CSV schema | Card mode 3D rig manifest |

---

## 1. Plain-Text Manifests (`aim.res`, `amm.res`, `act.res`, `card.res`) & `mptable.dat`

### Rig Manifest CSV Directives (`first.dat/text/{aim,amm,act,card}.res.gz`)
Shift-JIS line-oriented CSV files wiring skeletons, models, textures, hands, expressions, motions, and stage geometry:

- `CMNT,<text>` — Section comment.
- `SKL,<stem>` — Skeleton `.fskl` stem (always `BASIC`).
- `TEX,<alias>,<gim_stem>` — Maps logical texture alias to `.gim` filename stem (e.g. `TEX,TAIGA_BODY,Tra_body`, `TEX,CMN_HAND,Cmn_hand`).
- `MDL,<alias>,<fmdl_stem>,<tex_alias_or_->` — Maps logical mesh alias to `.fmdl` stem and optional texture override (`-` uses the texture embedded in `.fmdl` or overridden by `FACE`/`HND`).
- `HND,<hand_set_id>,<mdl_alias_0>,...` — Groups left/right hand pose models (`HandL_GU`, `HandL_P`, `HandL_ST`, `HandL_V`, `HandL_YA`).
- `FACE,<face_set_id>,<tex_alias_0>,...` — Ordered expression face texture list for a character (`TAIGA_FACE01`, `RYUJI_HEAD00`, etc.).
- `CHR,<char_id>,<skl>,<hand_tex>,<hnd_l>,<hnd_r>,<face_mdl>,<face_set>,<part_mdls...>` — Complete character rig assembly (e.g. `CHR,TAIGA00,BASIC,CMN_HAND,HND_L,HND_R,TAIGA_FACE,TAIGA_FACE00,TAIGA_HAIR_F,TAIGA_HAIR_B,TAIGA_BODY,TAIGA_LEG`).
- `MTN,<fmot_stem>` — Registers an `.fmot` skeletal animation clip.
- `GEO2,<alias>,<fgeo2_stem>` — Registers an `.fgeo2` geometry asset.
- `ICN,<id>,<tex_alias>,<u0>,<v0>,<u1>,<v1>` — UI icon UV sub-rectangle.

### `mptable.dat.gz` (Nested GPDA, 8 Entries)
Contains 8 Shift-JIS CSV tables (`ami.csv`, `ami_tiwawa.csv`, `inko.csv`, `minori.csv`, `sakura.csv`, `sumire.csv`, `taiga.csv`, `yasuko.csv`), each exactly **192 bytes** = **32 rows** mapping mood/topic indices to one of **8 emotion levels**:
`喜①` (`Joy1`), `喜②` (`Joy2`), `怒①` (`Anger1`), `怒②` (`Anger2`), `哀①` (`Sad1`), `哀②` (`Sad2`), `楽①` (`Fun1`), `楽②` (`Fun2`).
These 8 emotion slots correspond directly to the 8 target instruction indices per sub-option in `OP 803`.

---

## 2. `.fskl` Binary Format (Skeleton — 340/340 Verified)

Every `.fskl` file is gzip-compressed (no `.gz` extension). All multi-byte fields are little-endian.

### Header (25 bytes, `0x00..0x19`)
```text
Offset  Size  Type   Field
0x00    4     [u8;4] magic          "FSKL"
0x04    4     [u8;4] version        21 03 08 20 (BCD date 2008-03-21)
0x08    4     u32    crc32          Payload checksum
0x0C    4     u32    payload_size   Exact byte length following header (file_len - 25)
0x10    2     u16    str_table_len  Byte length of NUL-terminated ASCII name pool
0x12    1     u8     bone_count     Number of bone records (158 in BASIC.fskl)
0x13    1     u8     vec3_count     Number of unique [f32; 3] vectors (106 in BASIC.fskl)
0x14    1     u8     reserved_0     0
0x15    1     u8     ik_count       Number of 13-byte IK/aim chain descriptors (31)
0x16    1     u8     root_ref_count Number of 2-byte trailing bone-pair refs (1)
0x17    2     [u8;2] reserved_1     0, 0
```

### Sections (Contiguous, Exact to EOF)
1. **String Table** (`str_table_len` bytes): NUL-terminated ASCII bone names (`Root`, `Reference`, `Skeleton`, `Core`, `BodyU`, `Chest`, `Neck`, `Face`, ...).
2. **Bone Records** (`bone_count × 21` bytes):
   ```text
   +0x00  u16    name_off       Byte offset into String Table
   +0x02  u16    flags          Node flags (0x0000, 0x0008, 0x0020, 0x0040)
   +0x04  u16    reserved       0
   +0x06  u16    axis_x_idx     Vec3 index for local X basis column
   +0x08  u16    axis_y_idx     Vec3 index for local Y basis column
   +0x0A  u16    axis_z_idx     Vec3 index for local Z basis column
   +0x0C  u16    pos_idx        Vec3 index for local translation (e.g. Skeleton=(0, 0.75, 0))
   +0x0E  u8     sibling_idx    Next sibling bone index (0xFF = none)
   +0x0F  u8     parent_idx     Parent bone index (0xFF = root)
   +0x10  u8     child_idx      First child bone index (0xFF = leaf)
   +0x11  [u8;4] constraint_ids Auxiliary IK/aim bone references (0xFF = unused)
   ```
3. **Vec3 Pool** (`vec3_count × 12` bytes): `[f32; 3]` basis axes & translations.
4. **IK / Aim Chain Table** (`ik_count × 13` bytes):
   - `[u8; 4]` bone indices (`0xFF` = unused), `[f32; 2]` chain lengths, `u8` flags.
5. **Root Reference Table** (`root_ref_count × 2` bytes): `[u8; 2]` (`[6, 0xFF]` = `Core_P`).

Exact size identity: `25 + str_table_len + bone_count*21 + vec3_count*12 + ik_count*13 + root_ref_count*2 == file_len`.

---

## 3. `.fmdl` Binary Format (Skinned 3D Mesh — 5,766/5,766 Verified)

Every `.fmdl` file is gzip-compressed (no `.gz` extension). All fields are little-endian.

### Header (46 bytes, `0x00..0x2E`)
```text
Offset  Size  Type   Field
0x00    4     [u8;4] magic           "FMDL"
0x04    4     [u8;4] version         01 43 C2 3E
0x08    4     u32    crc32           Payload checksum
0x0C    4     u32    payload_size    file_len - 46
0x10    2     u16    str_table_len   NUL-terminated ASCII string pool byte length
0x12    2     u16    index_pool_len  Count of u16 entries in packed index/strip pool
0x14    2     u16    bone_pal_count  Count of skinning bone-name offsets (1..12)
0x16    2     u16    uv_count        Count of [f32; 2] texture coordinates
0x18    2     u16    vec3_count      Count of [f32; 3] positions / normals / weights / TRS
0x1A    2     u16    color_count     Count of [u8; 4] RGBA colors (always 6)
0x1C    2     u16    vertex_count    Count of 18-byte vertex records
0x1E    2     u16    texture_count   Count of 4-byte texture records (1)
0x20    2     u16    material_count  Count of 12-byte material records (2)
0x22    2     u16    batch_count     Count of 16-byte PSP 4-bone skinning batches (1..26)
0x24    2     u16    reserved_10     0
0x26    2     u16    aux_count       1 (10-byte sentinel block: 5 × 0x7FFF)
0x28    2     u16    mesh_count      1 (10-byte mesh-group record)
0x2A    2     u16    node_count      Count of 16-byte bind-pose hierarchy nodes (22..35)
0x2C    2     u16    root_count      1
```

### Sections (Contiguous, Exact to EOF)
1. **String Table** (`str_table_len` bytes): Texture stem, material names, bone names, and mesh name.
2. **Packed Index Pool** (`index_pool_len × 2` bytes, `Vec<u16>`): For each skinning batch, contains consecutively:
   - `vidx_count` vertex-record indices (`0..vertex_count`),
   - `strip_count` triangle-strip lengths (`L_0, L_1, ...`),
   - `sum(L_k)` local strip vertex indices (`0..vidx_count`), indexing into this batch's vertex slice.
3. **Bone Palette** (`bone_pal_count × 2` bytes, `Vec<u16>`): String-table offsets naming each skinning bone (e.g. `Chest_R`, `Breast`, `Neck`, `HandL_R`).
4. **UV Pool** (`uv_count × 8` bytes): `[f32; 2]` normalized `(u, v)` texture coordinates.
5. **Vec3 Pool** (`vec3_count × 12` bytes): Shared pool of `[f32; 3]` bind-pose node axes/translations, vertex positions, vertex normals, and 3-component skinning weight vectors `(w0, w1, w2)`.
6. **Color Pool** (`color_count × 4` bytes): `[u8; 4]` material/vertex RGBA values (0..100 scale in material entries).
7. **Vertex Records** (`vertex_count × 18` bytes, 9 × `u16`):
   - `pos_idx`, `norm_idx`, `color_idx`, `uv_idx`, `unk4 (1)`, `unk5 (1)`, `unk6 (1)`, `weight_vec_idx`, `aux_idx`.
   - Skinning weights for a batch's up to 4 bones: `(w0, w1, w2) = vec3[weight_vec_idx]`, and if bone slot 3 is active (`!= 0x7FFF`), `w3 = (1.0 - w0 - w1 - w2).max(0.0)`.
8. **Textures** (`texture_count × 4` bytes): `(name_off: u16, flags: u16 [0x7FFF])`.
9. **Materials** (`material_count × 12` bytes): `(name_off: u16, ambient_col: u16, diffuse_col: u16, spec_col: u16, emit_col: u16, param: u16)`.
10. **PSP 4-Bone Skinning Batches** (`batch_count × 16` bytes):
    ```text
    +0x00  [u16; 4]  bone_slots       Indices into Bone Palette (0x7FFF = unused)
    +0x08  u16       vidx_start       Start offset in Packed Index Pool of batch vertex IDs
    +0x0A  u16       vidx_count       Number of vertices in this batch
    +0x0C  u16       strip_len_start  Start offset of strip length array (always vidx_start + vidx_count)
    +0x0E  u16       strip_count      Number of triangle strips (strip indices start at strip_len_start + strip_count)
    ```
11. **Auxiliary Sentinel** (`aux_count × 10` bytes): `5 × 0x7FFF`.
12. **Mesh Group Descriptors** (`mesh_count × 10` bytes): `(batch_start: u16, batch_count: u16, name_off: u16, unk: u16, material_idx: u16)`.
13. **Bind-Pose Hierarchy Nodes** (`node_count × 16` bytes, 8 × `u16`):
    `(name_off, axis_x_idx, axis_y_idx, axis_z_idx, pos_idx, first_child [0x7FFF=none], child_count, mesh_idx [0x7FFF=none])`.
    Composing these node transforms from root to leaf yields the exact bind-pose world matrix `M_bind[bone]` for computing inverse bind matrices `inv(M_bind[bone])`.

---

## 4. `.fmot` Binary Format (Skeletal Animation — 1,478/1,478 Verified)

Every `.fmot` file is gzip-compressed (no `.gz` extension).

### Header (25 bytes, `0x00..0x19`)
```text
Offset  Size  Type   Field
0x00    4     [u8;4] magic          "FMOT"
0x04    4     [u8;4] version        22 06 07 20 (BCD date 2007-06-22)
0x08    4     u32    crc32          Payload checksum
0x0C    4     u32    payload_size   file_len - 25
0x10    2     u16    frame_count    Total clip length in frames (at 30 fps)
0x12    2     u16    str_table_len  NUL-terminated ASCII node-name pool length
0x14    1     u8     node_count     Number of animated bone/camera/event nodes
0x15    2     u16    track_count    Total scalar animation tracks across all nodes
0x17    2     u16    keyframe_count Total keyframes across all tracks
```

### Sections (Contiguous, Exact to EOF)
1. **String Table** (`str_table_len` bytes): Target bone/node names matching `.fskl` (`BodyU`, `Head_A`, `ArmL_U`, `Camera`, `Attack`, ...).
2. **Node Track Groups** (`node_count × 5` bytes): `(name_off: u16, track_start: u16, track_count: u8)`.
3. **Track Descriptors** (`track_count × 4` bytes): `(channel: u8, key_start: u16, key_count: u8)`.
   - Channels `0, 1, 2`: Translation `X, Y, Z` (`value as f32 / 1000.0` world units).
   - Channels `3, 4, 5`: Euler Rotation `X, Y, Z` (`value as f32 / 100.0` degrees).
   - Channels `6, 7, 8`: Scale `X, Y, Z` (`value as f32 / 100.0`).
4. **Keyframes** (`keyframe_count × 6` bytes): `(frame: u16, value: i16, tangent: i16)` evaluated via piecewise cubic Hermite / linear interpolation.

Exact size identity: `25 + str_table_len + node_count*5 + track_count*4 + keyframe_count*6 == file_len`.

---

## 5. `.fgeo2` Binary Format (2D Geometry — 471/471 Verified)

Every `.fgeo2` file is gzip-compressed (no `.gz` extension).

### Header (24 bytes, `0x00..0x18`)
- `0x00..0x04`: `"GEO2"`, `0x04..0x08`: `00 56 C2 3E`, `0x08..0x0C`: `crc32: u32`, `0x0C..0x10`: `payload_size: u32` (`segment_count * 8`).
- `0x10..0x16`: reserved zeros (`[u16; 3]`), `0x16..0x18`: `segment_count: u16`.
- Followed by `segment_count × 8` bytes: `[x0: u16, y0: u16, x1: u16, y1: u16]` 2D line segments.

---

## 6. `.aim` Binary Format (Scene Graph & Actor/Camera Directives — 286/286 Verified)

Uncompressed binary graph file (exact to EOF on 286/286 files):
- **Header** (16 bytes): `(node_count: u32, link_count: u32, reserved0: u32, reserved1: u32)`.
- **Nodes** (`node_count` variable-length records):
  - 48-byte fixed header: `12 × u32` (`id, col, row, name_len, text_len, flags, u4, u5, rect_x0, rect_y0, rect_x1, rect_y1`).
  - `name`: `align16(name_len)` bytes (ASCII, NUL-padded to 16-byte boundary; `0` bytes when `name_len == 0`).
  - `script_text`: `align16(text_len)` bytes (newline-delimited directives: `RQ,<tag>`, `AC,<char>,<motion>(<loop>),<node>(<x,y,z,yaw,pitch,roll,scale>)`, `CM,<tx,ty,tz,rx,ry,dist,...>`, `MV,<target>,<char>,<motion>(...),...`).
  - 16-byte tag: `"Rect\0..."`.
- **Links** (`link_count × 16` bytes): `(src_id: u32, dst_id: u32, flags: u32, reserved: u32)`.

---

## 7. MotionPortrait 2.5D Bundles (`MP_*.dat` — 25/25 Verified)

Each `MP_*.dat` nested GPDA (`clock.dat/MP_YASUKO.dat` and 24 `script.dat/_MP_*.dat/.../MP_*.dat`) contains:

1. **`face.dat` (`ITOM`, fixed 15,488 bytes = `0x3C80`)**:
   - `0x0000..0x0030`: `"ITOM"` magic + version `2` at `0x10`.
   - `0x0030..0x1278`: 18 facial landmark contours (`18 × 260` bytes; each `u32 count` + `[[f32; 2]; 32]` normalized Y-up UV points padded with `0.5`: face contour `[0]`, left/right eyes `[1..2]`, nose `[3]`, eyelids `[4..5]`, jaw `[9]`, mouth `[10]`, outer hair `[16..17]`).
   - `0x1278..0x3A30`: 19 deformable region descriptors (`0x210` bytes each starting at `0x1304`).
   - `0x3A30..0x3C80`: `u32 layer_count` (`9`) followed at `0x3A40` by **9 × 64-byte layer transform records** matching the 9 lines per preset in `changelist.dat` (`visible`, `z_order`, normalized `[center_x, center_y]` and `[scale_x, scale_y]`).
2. **`zmap.dat` (gzip → fixed 676,272 bytes)**:
   - `0x0000..0x0008`: `grid_cols: u32 = 32`, `grid_rows: u32 = 32`.
   - `0x0008..0x0110`: Non-uniform `grid_x: [f32; 33]` (`0.0..1.0`) and `grid_y: [f32; 33]` (`1.0..0.0`), denser across the eyes/nose/mouth.
   - `0x0110..0x0438`: `x_lut: [u32; 101]` and `y_lut: [u32; 101]` uniform-to-cell lookup tables.
   - `0x0438..0x0440`: `hi_w: u32 = 128`, `hi_h: u32 = 128`.
   - `0x0440..0x1544`: `face_z: [f32; 33 × 33]` (4,356 bytes) — 3D relief heightfield for the face mesh.
   - `0x1544..0x2648`: `hair_z: [f32; 33 × 33]` (4,356 bytes) — 3D relief heightfield for the front hair mesh.
   - `0x2648..0xA51B0`: High-resolution auxiliary warp/depth buffers.
3. **`changelist.dat`**: CSV matrix grouped in **9-line blocks**, one block per expression preset (`OP 807` ID `0..=10`):
   - Row 0: `backhair`, Row 1: `body`, Row 2–3: accessory overlays, Row 4: `mayu*s` (eyebrow shadow), Row 5: overlay, Row 6: `mayu*` (eyebrows), Row 7: `kuti*1,kuti*2,kuti*3` (closed / half / open lip-sync mouth sprites), Row 8: `hoho` (blush).
4. **`base.dat` & `layer.dat`**: Nested GPDAs of gzipped `.gim.gz` textures (`face`, `hair`, `leye`/`reye` + reflect/shadow, `lip_eyelash`, plus expression overlays) with `_list.txt.gz` manifests.

---

## 8. Verified `OP 800..823` Script Opcode Mapping (*Toradora! Portable!*)

Observed across all 24 `_MP_*.obj.gz` scripts (100% verified):

| Opcode | Mnemonic | Binary Operands | Runtime Semantics |
| :---: | :--- | :--- | :--- |
| `800` | `MP_INIT` | `i16[10]`: `(model_id, topic_count, _, pos_x, _, pos_y, _, width, _, height)` | Initializes MotionPortrait viewport (`400×400` at `(40, -88)` or `(0, -88)` in `480×272`) and selects character model (`0..18`) |
| `803` | `MP_TOPIC_MENU` | `u32 slot_id, u32 opt_count, utf16 title, [utf16 label, u32 flag, u32[8] targets; opt_count]` | Registers one eye-contact topic slot with 3 intensity choices and 8 emotion-indexed branch targets (verified 149/149) |
| `804` | `MP_SLOT_LIST` | `i32 count, i32 slot_ids[count]` | Sets active conversation topic slots (`[0, 1, 2, 3, 4, 5]`) |
| `805` | `MP_BEGIN` | `i32[2]` | Marks start of MotionPortrait interactive talk block |
| `806` | `MP_END` | `i32[2]` | Marks end of MotionPortrait interactive talk block |
| `807` | `MP_MODEL_SET` | `i32 preset_id` (`0..=10`) | Selects expression/layer preset row-group from `changelist.dat` |
| `811` | `MP_GAZE_TARGET` | `f32 lx, f32 ly, f32 rx, f32 ry, i32 duration_ms, i32 wait` | Smoothly tweens left/right eye gaze offsets |
| `812` | `MP_EXPR_WAIT` | `i32 duration_ms, i32 wait_flag` | Waits/syncs facial expression transition |
| `813` | `MP_HEAD_POSE` | `f32 pitch_x, f32 yaw_y, f32 roll_z, i32 duration_ms, i32 wait` | Smoothly tweens 3D head orientation (nods, shakes, tilts) |
| `814` | `MP_MOTION_WAIT` | `i32 duration_ms, i32 wait_flag` | Waits/syncs head motion completion |
| `815` | `MP_CAMERA_SET` | `f32 cam_a, f32 cam_b, f32 cam_c` (e.g. `0.8, 0.5, 2.0`) | Configures MotionPortrait 3D camera/projection parameters |
| `816` | `MP_BLINK_PARAM` | `i32 min_ms, i32 max_ms, i32 rate` (e.g. `2000, 4000, 40`) | Configures automatic blinking timing interval & speed |
| `818` | `MP_RESET` | `i32[2]` | Resets MotionPortrait gaze, head pose, and blink state |
| `820` | `MP_VISIBILITY` | `i32 flag` (`0` = show/normal, `1` = hide/alt) | Toggles MotionPortrait layer/rendering visibility mode |
| `821` | `MP_SCALE_F` | `f32 sx, f32 sy` (e.g. `0.01, 0.01` or `0.003, 0.003`) | Configures idle breathing/sway scale or motion amplitude |
| `822` | `MP_ALPHA` | `i32 alpha_0_255` (e.g. `255`) | Sets MotionPortrait opacity (`0..255`) |
| `823` | `MP_FADE` | `i32 mode (1=in, 0=out), i32 duration_ms` | Smoothly fades MotionPortrait opacity/visibility over `duration_ms` |

---

## 9. Gen 1.0 MotionPortrait v1 (*Suzumiya Haruhi no Yakusoku*, `ULJS-00124`)

Verified across **90/90 `.mpb` rigs** and **36/36 `.tga` depth maps** under `PSP_GAME/USRDIR/data/mp_{haruhi,mikuru,nagato,koizumi,turuya,shamisen}/`:

1. **`.mpb` (`ITOM` version 1, fixed 9,616 bytes = `0x2590`)**:
   - `0x0000..0x0030`: `"ITOM"` magic + `u32 version = 1` at `0x10`.
   - `0x0030..0x1278`: **Identical 18 × 260-byte facial landmark contour array** as Gen 1.1 `ITOM` v2 (`u32 count` + `[[f32; 2]; 32]`).
   - Omits Gen 1.1's `0x3A30` 9-layer transform block; instead pairs directly with loose `.gim` layers and `.tga` depth maps.
2. **Depth & Weight Maps (`Common_{0,1}/{facez,hairz,torso_factor}.tga`, fixed 16,428 bytes)**:
   - Standard uncompressed 8-bit grayscale TGA (`id_len = 0, cmap = 0, img_type = 3, width = 128, height = 128, bpp = 8, desc = 8`), directly providing 128×128 relief heightfields for face/hair parallax and torso weighting.
3. **Loose Layered Textures**: `face.gim`, `hair.gim`, `lip_eyelash.gim`, plus `Common_*/{eyelash,leye,reye,leye_reflect,reye_reflect,leye_shadow,reye_shadow,shadow_eyelash,upper_teeth,lower_teeth}.gim`.

---

## 10. Gen 2.0b `.funi` ("Union") 3D Rig Bundles & `FMDL` v2 (*Suzumiya Haruhi no Tsuisou*, `ULJS-00371`)

Verified across **171/171 `.funi` files** (`union.dat`: 51, `image_clock.dat`: 120), **1,608/1,608 `FMDL` v2 models** (480,747 verts, 299,327 tris, 0 bad indices), **168/168 `FSKL` skeletons**, **29,494/29,494 `FMOT` clips**, and **4,666/4,666 `GIM` textures**:

### `.funi` Container Header (`0x00..0x26`)
```text
Offset  Size  Type       Field
0x00    4     [u8;4]     magic          "FUNI"
0x04    4     [u8;4]     version        01 55 D1 3E
0x08    4     u32        crc32          Payload checksum
0x0C    4     u32        payload_size   file_len - 16
0x10    18    [u16;9]    counts         (str_len, entry_cnt, unit_cnt, part_cnt, mdl_cnt, tex_cnt, skl_cnt, mvm_cnt, mot_cnt)
0x22    4     u32        data_off_rel   data_base = 0x10 + data_off_rel (4-byte aligned)
```
- `[0x26 .. 0x26 + str_len]`: Shift-JIS NUL-terminated string table.
- `entry_cnt × 15 B`: `(u8 kind [0=FMDL, 1=GIM, 2=FSKL, 3=FMOT], u16 name_off, u32 crc32, u32 rel_off, u32 size)` where payload begins at `data_base + rel_off`.
- Metadata tables up to `align4`: `unit_cnt*14 + part_cnt*14 + mdl_cnt*4 + tex_cnt*4 + skl_cnt*4 + mvm_cnt*6 + mot_cnt*4`.
- **Alignment padding**: Embedded `FMDL`, `FSKL`, and `FMOT` payloads inside `.funi` carry `0..=3` trailing zero padding bytes (`blob.len() - (header_size + payload_size) ∈ 0..=3`). `FSKL` and `FMOT` binary layouts are otherwise **100% identical** to Gen 1.1 *Toradora!*.

### `FMDL` v2 (`01 45 D1 3E`, 54-Byte Header)
Evolves Gen 1.1 `FMDL` v1 by deduplicating all scalar floats into a single `fpool: Vec<f32>` table and indexing vec2/vec3/vec4 tuples via `u16` indices:
- Header (`0x00..0x36`): `"FMDL"`, `01 45 D1 3E`, `u32 crc32`, `u32 payload_size`, `19 × u16`:
  `(str_len, idx_pool_len, reserved=0, bone_pal_cnt, fpool_cnt, uv_cnt, pos_vec3_cnt, norm_vec3_cnt, weight4_cnt, color_cnt, vert_cnt, tex_cnt, mat_cnt, batch_cnt, draw_cnt_a, draw_cnt_b, mesh_cnt, node_cnt, root_cnt=1)`.
- Contiguous sections:
  1. `str_table` (`str_len` B), `idx_pool` (`idx_pool_len * 2` B), `bone_pal` (`bone_pal_cnt * 2` B), `fpool` (`fpool_cnt * 4` B).
  2. `uv_pool` (`uv_cnt * 4` B, `[u16; 2]` into `fpool`), `pos_vec3` (`pos_vec3_cnt * 6` B, `[u16; 3]`), `norm_vec3` (`norm_vec3_cnt * 6` B, `[u16; 3]`), `weight4` (`weight4_cnt * 8` B, `[u16; 4]`), `colors` (`color_cnt * 4` B, `[u8; 4]`).
  3. `vertices` (`vert_cnt * 34` B = `17 × u16`: `w[0]=pos_idx`, `w[1]=weight4_idx`, `w[2]=color_idx`, `w[3]=norm_idx`, `w[4]=color2_idx`, `w[5..9]=uv0..3_idx`).
  4. `textures` (`tex_cnt * 4` B = `(slot_name_off, gim_name_off)`), `materials` (`mat_cnt * 106` B, starts with `u16 name_off`).
  5. `batches` (`batch_cnt * 28` B = `14 × u16`: `w[0..4]=4 bone slots (0x7FFF=none)`, `u32(w[4],w[5])=vidx_start`, `w[6]=vidx_count`, `u32(w[7],w[8])=strip_idx_start`, `w[9]=strip_idx_total`, `u32(w[10],w[11])=strip_len_start`, `w[12]=strip_count`, `w[13]=active_bones`).
  6. `draw_chunks` (`draw_cnt_a * 70` B, always `draw_cnt_a == draw_cnt_b`), `meshes` (`mesh_cnt * 10` B, identical to v1), `nodes` (`node_cnt * 16` B, identical to v1, vectors index `pos_vec3`).
- Logical actors bind to `.funi` units/motions/expressions via Shift-JIS CSV tables in `union.dat/{jump,map,mg,scene}_union.dat/{Actor,Scene}.csv`.
