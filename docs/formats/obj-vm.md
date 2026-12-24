# Script Bytecode (`.obj`), Companion Voicepacks, & Unified VM

Scenario logic, dialogue, choices, portrait/Live2D/MotionPortrait cues, camera effects, BGM/SE/voice triggers, and PMF movie calls live inside compiled `.obj` bytecode files packed under `script/` inside `USRDIR/resource.dat` (Gen 1.1) or `INSDIR/RES.DAT` (Gen 2.0/2.1).

Verified across **100% of all 3,088 scripts (639,636 instructions)** across *Suzumiya Haruhi no Yakusoku* (Gen 1.0, 640 `OBJ\0` scripts), *Toradora! Portable!* (Gen 1.1, 363 `.obj` scripts), *Oreimo Portable* (Gen 2.0, 300 `.obj` scripts), *Suzumiya Haruhi no Tsuisou* (Gen 2.0b, 542 `.obj` scripts), *Haganai Portable* (Gen 2.0c, 674 `.obj` scripts), and *Oreimo Tsuzuku* Disc 1 & 2 (Gen 2.1, 569 `.obj` scripts), plus **100% of companion voicepacks**.

---

## Script & Companion Voicepack Pairing

| Engine Gen | Script Entry Example | Companion Voicepack Example | Scripts | Total Insns | Unique Opcodes | Voicepack Entries |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: |
| **Gen 1.0** (*Haruhi Yakusoku*) | `data/script/s_0000ess0.dat` (`OBJ\0`) | Inline `sound/voice/*.dat` envelope | 640 | 181,929 | 71 | 15,743 `.dat` |
| **Gen 1.1** (*Toradora*) | `STARTPOINT.obj.gz` | `STARTPOINT.dat.gz` | 363 | 109,765 | 80 | 21,373 |
| **Gen 2.0** (*Oreimo 1*) | `AASTARTPOINT.obj.gz` | `AASTARTPOINT.dat.gz` | 300 | 59,833 | 59 | 14,107 |
| **Gen 2.0b** (*Haruhi Tsuisou*) | `A01_07AA0.obj.gz` | `A01_07AA0.dat.gz` | 542 | 71,167 | 65 | Embedded |
| **Gen 2.0c** (*Haganai Portable*) | `_0011ess0.obj.gz` | `_0011ess0.dat.gz` | 674 | 99,708 | 58 | 15,653 |
| **Gen 2.1** (*Oreimo 2 D1*) | `000scriptAASTARTPOINT.obj.gz` | `001voicepack.gz` | 300 | 61,987 | 60 | 18,113 |
| **Gen 2.1** (*Oreimo 2 D2*) | `000script_AASTARTPOINT.obj.gz` | `001voicepack.gz` | 269 | 55,247 | 57 | 13,537 |

### Companion Voicepack Format (`<script>.dat.gz` / `001voicepack.gz`)
Every companion file (after transparent gzip decompression) is a standard 32-bit **`GPDA`** archive whose entries are ASCII **`.wav.vol` lip-sync volume envelopes** formatted as:
```text
<duration_ms>,<0/1 mouth-open steps>
e.g. "6409,000001111111111111100011111"
```
- In **Gen 1.1**, GPDA entries are anonymous (`name_offset == 0`, indexed `#0`, `#1`, ...).
- In **Gen 2.0/2.1**, GPDA entries carry clip filenames (e.g., `KY_0000.wav.vol`, `A_KU_0000.wav.vol`).
- Empty scripts (such as `STARTPOINT` / `AASTARTPOINT`) pair with a valid 0-entry GPDA (`2,048` bytes).

---

## `.obj` Binary Layout (Identical Container Framing Across Gen 1.1–2.1)

All integers are little-endian. All embedded strings in `.obj` files (including Gen 1.1 *Toradora!*) are **UTF-16LE** prefixed by a `u32 char_count` (with no NUL terminator).

### Fixed 48-Byte (`0x30`) Header
```text
Offset  Size  Type          Field
0x00    4     u32           instruction_count   Exact instruction count (matches zz1.tmp[script_id])
0x04    4     u32           header_size         Always 0x00000030 (48 bytes)
0x08    40    [u16; 20]     compile_timestamp   NUL-padded UTF-16LE timestamp (e.g. "2010/12/19 3:45:00")
```

### 16-Byte-Aligned Instruction Stream (`offset 0x30..EOF`)
Each instruction record is self-framed and zero-padded to a 16-byte boundary:
```text
Offset  Size        Type          Field
+0x00   4           u32           record_size   Total byte length of this record (multiple of 16)
+0x04   2           u16           opcode        Decimal-grouped opcode ID (0..1900)
+0x06   size - 6    [u8]          payload       Opcode-specific operands + trailing 0x00 alignment padding
```
Instruction indices (`0..instruction_count`) serve directly as jump targets for `OP 702` (`JMP`), `OP 103`/`105` (`CHOICE`/`JUMP_MENU`), `OP 1301` (`OIS_CHOICE`), `OP 1400` (`OIS_TSUKKOMI`), and indices in `zz2.tmp` / `zz3.tmp`.

---

## Complete Verified Opcode Map (95 Opcodes Across All 4 ROMs)

Opcodes are organized into decimal hundreds by subsystem. All 95 opcodes observed across all 1,232 scripts are registered in `ogw-script::opcode::ALL_OPCODES`:

| Group | Opcodes | Subsystem & Binary Operand Notes |
| :--- | :--- | :--- |
| **0xx** | `0` (`VAR_SET`), `1` (`IF_GUARD`) | `OP 0`: `(scope: u32 [0=local, 1=global], var_id: u32, assign_op: u32 [0:=, 1:+=, 2:-=], value: i32)`. `OP 1`: `count: u32` followed by `count` 20-byte AND-ed clauses `(scope, var_id, cmp_op, rhs_type [2=const], rhs_val)`; if false, skips the immediately following instruction (`pc += 2`). Comparison ops form negation pairs: `0==`, `1!=`, `2<=`, `3>`, `4>=`, `5<`. |
| **1xx** | `100` (`MSG`), `103` (`CHOICE`), `104` (`NOTICE_MSG`), `105` (`JUMP_MENU`), `106` (`MSG_CLEAR`) | `OP 100`/`104`: Gen 1.1 uses `(i16 voice_id, i16 speaker_id, u32 char_len, [u16])`; Gen 2.x prepends `u8 mode` (`0`=wait input, `2`=auto-advance in Oreimo 2 D2 with trailing `u32 wait_ms`). `OP 103`/`105`: `count: u32`, followed by `count` items of `(target_insn: u32, len: u32, [u16], has_cond: u32, [if !=0: cond_len, [u16]])` (e.g. `"?L1"` visibility condition in Toradora) plus optional trailing cancel option. |
| **2xx** | `200`–`203`, `204`–`206`, `208`–`209`, `212`–`216`, `218`–`220` | `200`/`201`: screen/fade wait (`ms`). `202`/`203`: screen fade/flash `(rgb_color, alpha_from, alpha_to, duration_ms, mode)`. `204`..`220`: unified 6-`i32` image layer command `(image_id [-1=clear], alpha_from, alpha_to, duration_ms, mode, scale_pct)` for BG (`204`), overlays (`205`/`206`), Event CGs (`208`/`209`), cut-ins (`212`/`213`), effects (`214`), and game-specific slots (`215`–`220`). |
| **3xx** | `300` (`WIN_OPEN`), `301` (`WIN_CLOSE`), `302` (`UNLOCK_BANNER`) | `300`/`301`: message box fade-in/out (`duration_ms`). `302`: UTF-16LE system unlock notification string. |
| **4xx** | `400`–`402`, `406`, `407` | Viewport camera pan/zoom (`400`), screen shake/effects (`401`/`402`), Gen 2.1 blur (`406`), and Gen 2.x float camera shake (`407`). |
| **5xx** | `500`–`508`, `511` | Character portrait slots (`u16 slot` first): `500` show/fade (`slot, alpha_from, alpha_to, duration_ms, mode`), `501` pos `(slot, x, y)` in `480×272`, `502` move `(slot, x, y, duration_ms)`, `503` scale `(slot, pct)`, `504` expression, `505` pose, `506` hide, `507` fadeout, `508` sync, `511` global RGB lighting tint `(r, g, b)`. |
| **6xx** | `600`–`605` | `600`/`601`: BGM play `(track_id, volume_pct)` / stop `(fade_ms)`. `602`/`603`: Gen 1.1 secondary `bgm2.afs` play/stop. `604`/`605`: SE play `(se_id, volume_pct)` / stop `(fade_ms)`. |
| **7xx** | `700`–`707`, `712` | `700`: chapter title UTF-16LE string. `701`: script header tag (`u32`). `702`: `JMP target_insn`. `703`: `JMP_SCRIPT target_script_id`. `704`: `WAIT ms`. `705`/`707`: `RETURN` / end mark. `706`: `MOVIE_PLAY (filename, skippable_flag)` for `.pmf` cutscenes. `712`: 6-`i16` UI/slot mask. |
| **8xx** | `800`, `803`–`807`, `811`–`816`, `818`, `820`–`823` | **Gen 1.1 Toradora MotionPortrait 3D rig**: viewport init (`800`), eye-contact topic menu (`803`), slot list (`804`), block begin/end (`805`/`806`), model ID (`807`), float gaze/head/camera/scale (`811`/`813`/`815`/`821`), waits (`812`/`814`), blink (`816`), reset/visibility/alpha/fade (`818`/`820`/`822`/`823`). |
| **9xx** | `900`–`902`, `904` | **Gen 1.1 Toradora flowchart & items**: branch link (`900`: dual strings `SEL2_*`, `NOD_*`), node tag (`901`), requirement tag (`902`: `RQ_*`), item discovery event (`904`: `D_ITM_*`). |
| **10xx** | `1000`–`1005` | System & calendar controls: save/backlog allow (`1002`), Toradora calendar date `(slot, month, day)` (`1004`), mode/timing flags (`1000`/`1001`/`1003`/`1005`). |
| **11xx** | `1100`–`1102` | **Gen 1.1 Toradora map**: commit map (`1100`), event label (`1101`), map pin `(name, x, y)` (`1102`). |
| **13xx–19xx** | `1300`, `1301`, `1400`, `1500`, `1600`, `1700`, `1800`, `1900` | **Gen 2.x Oreimo systems**: O.I.S. bar mode (`1300`), O.I.S. choice (`1301`: `count` triples `(icon_id, target_insn, style)`), timed Tsukkomi cut-in (`1400`: Gen 2.1 inserts 2 extra `u32` words before the 480×272 hit rectangle), Live2D 1.x command dispatch (`1500`: subcmds `2..21` for load/show/expr/motion/pos/scale/pivot/tint), clue overlay (`1600`), mail/blog viewer (`1700`), system mode (`1800`), Oreimo 2 D2 extension (`1900`). |

---

## Inline Dialogue Control Codes (`ogw-script::dialogue`)

- **Line breaks**: `＿` (U+FF3F full-width underscore), `\n`, and `_` (U+005F when not sandwiched between ASCII alphanumerics, preserving identifiers such as `VL_TAKASU_STICK`).
- **Ruby / Furigana**: `《base：reading》` (U+300A / U+FF1A / U+300B, e.g. `《稀人：まれびと》`, `《O.R.E.システム：オーダー・レコード・エフェクト》` — 228 occurrences in Oreimo 1 / Oreimo 2 D1, 185 in Oreimo 2 D2).
- **Speaker Prefix**: Leading `<Name>「...」` / `<Name>『...』` / `<Name>（...）` extracted cleanly while retaining opening quotes for typography.
- **Auto-Advance Pause**: Gen 2.1 `OP 100` with `mode == 2` carries a trailing `u32 auto_wait_ms` (e.g. `1000` ms) immediately after the UTF-16LE text buffer.
- **UI Emphasis & Extension Tags**: `≪...≫` system highlights (e.g. `≪OFF≫` in `envpsp.dat`), plus extensible `<w=ms>`, `<color=...>`, and `<v=id>` tags.

---

## Unified IR & Headless Runtime VM (`ogw-script::ir` & `ogw-script::vm`)

1. **`IrScript::lower`**: Lowers version-specific `ObjScript` instructions 1-to-1 into `IrOp` while preserving exact `source_index` values so intra-script jump targets and `zz2`/`zz3` lookup maps remain invariant.
2. **`ScriptVm`**: Deterministic headless VM maintaining `VmState` (local/global variables, call stack, `zz3.tmp` read-text `BTreeSet`, `zz2.tmp` visited-choice map, active BGM/layers, pending branch) with full JSON save-state snapshot/restore (`VmState::to_json` / `from_json`).
3. **`VmHost` trait**: Clean callback interface (`load_script`, `on_dialogue`, `on_layer_image`, `on_portrait`, `on_play_bgm`, `on_play_se`, `on_play_movie`, etc.) implemented by `ogw-engine::VfsScriptHost` for headless smoke testing and the graphical scene runtime.

---

## Gen 1.0 Compact `OBJ\0` Bytecode (*Suzumiya Haruhi no Yakusoku*, `ULJS-00124`)

Verified across **640/640 scripts** (`data/script/s_*.dat`, 181,929 instructions, 71 unique 1-byte opcodes, **19,442/19,442 valid jump/call/if/choice targets**):
- **Header (8 bytes)**: `"OBJ\0"` (`4F 42 4A 00`), `u32 file_size` (little-endian).
- **Encoding**: Variable-length 1-byte opcodes starting at `0x08`; strings are `u16 byte_len` + Shift-JIS bytes (`<str>`). Relative jumps/calls use signed `i16` offsets from `pc_after_insn`.
- **Key Opcodes**:
  - `0x00` `END`; `0x01` `PRINT_TEXT (<str>)`; `0x03` `PLAY_VOICE (<str>)`; `0x11` `CHOICE_ITEM (u8, u16, <str>, i16 rel)`; `0x12` `IF_FLAG_CONST (u16 flag, u8 cmp, u16 val, i16 rel)`; `0x13` `JMP (i16)`; `0x14` `CALL (i16)`; `0x15` `RET`; `0x18` `JMP_SCRIPT (<str>)`; `0x1c`/`0x1d` `CHOICE_BEGIN`/`CHOICE_END (u8)`; `0x1e` `IF_FLAG_FLAG (u16 f1, u8 cmp, u16 f2, i16 rel)`.
  - `0x20` `SOS_TALK (u16 mode)` (`mode != 0` enters `S.O.S.` using `data/mp/<script_stem_without_s_>.btd`, e.g. `s_0016har0.dat` → `0016har0.btd`; `mode == 0` closes `S.O.S.`); `0x21` `LOAD_MAP (<str>)` (School Festival `map*.bin`); `0x31` `RETURN_TITLE`.
  - `0x32`–`0x35` `CHARA_{SHOW,HIDE,MOVE,LOAD}`; `0x36`–`0x38` `BG_{SHOW,HIDE,LOAD}`; `0x39`–`0x3c` `OBJ_{SHOW,HIDE,LOAD}`; `0x3d` `TEXTBOX_SPEAKER (sub, u16 speaker_id, u16 style)`; `0x3e` `TEXTBOX_MODE (3 B)`.
  - `0x52`/`0x53` `BG_SCROLL`/`OBJ_SCROLL`; `0x56`/`0x57` `FADE_IN`/`FADE_OUT`; `0x59` `SCREEN_SHAKE`; `0x5b` `PLAY_MOVIE (<str>, u16)`; `0x5d` `SE_CMD`; `0x5e` `BGM_CMD`.
  - `0x60` `FLAG_OP (u16 flag, u8 op [0:=,1:+=,2:-=], u16 val)`; `0x61` `WAIT (u8, u16 frames)`; `0x66` `MP_EXPR`; `0x67` `MP_HEAD_GAZE`; `0x69` `PLAY_MP_VOICE (<str>)`; `0x6a` `MP_MOOD_DELTA`; `0x6b` `MP_TENSION_SET`; `0x75` `CHAPTER_TITLE (<str>)`; `0x77` `MSG_READ_ID (u16, u16)`; `0x7c` `ENDING_UNLOCK (u16)`.

---

## Gen 2.0b `.obj` Dialect Delta (*Suzumiya Haruhi no Tsuisou*, `ULJS-00371`)

Verified across **542/542 scripts** (71,167 instructions, 65 unique opcodes, 0 unknown):
- **`OP 100` / `OP 104`**: Uses the **Gen 1.1 layout** `(i16 voice_id, i16 speaker_id, u32 char_len, [u16])` without Gen 2.0's `u8 mode` byte.
- **11 New Opcodes**:
  - `107` (`COND_CHOICE`): Conditional choice menu (`u32 count`, per item: `target, utf16 label, has_cond, [utf16 cond]`).
  - `405` (`SCREEN_FX_20B`): Screen/camera effect `(sub, mode, frames, param)`.
  - `408` (`CAMERA_ZOOM_F`): Float camera pan/zoom (`sub=0`: 2×f32, `sub=1`: `i32 x, i32 y, f32 scale, i32 frames`, `sub=2`: reset).
  - `1200` (`TIMELINE_MODE`): Timeline/bookmark mode (`sub=0,2`).
  - `1701` (`SOS2_TOPIC_FLAG`): Unlock (`sub=1`) or complete (`sub=2`) S.O.S. II topic ID.
  - `1702` / `1703` (`SOS2_BEGIN` / `SOS2_END`): Begin / end S.O.S. II interactive talk block.
  - `1704` (`SOS2_ACTOR_SLOTS`): Bind S.O.S. II Union actor slot list.
  - `1705` (`SOS2_CAMERA`): 3D Union camera (`sub=0` eye `3×f32`, `sub=1` rot/target `3×f32`, `sub=2,3` fov/zoom `f32`).
  - `1706` (`SOS2_ACTOR_CMD`): Union 3D actor command (`u32 sub, utf16 actor`, `sub=0` TRS `3×f32, u32`, `sub=3` posture `utf16`, `sub=4` facial expr `utf16`, `sub=5` talk expr `utf16`, `sub=6` visibility `u32`, `sub=7` slot `u32`).
  - `2200` (`ENDING_COMPLETE`): Ending / timeline completion `(0, ending_id)`.
- **`zz2.tmp` Choice Table (65 records — 100% exact)**: Indexes `OP 103` (`ChoiceMenu`: 25), `OP 107` (`COND_CHOICE`: 4), and `OP 1300 sub=2` (Item-Presentation choice prompt: 36; `zz2_cnt = item_count + 1` including cancel).
- **Tsuisou-Specific Payloads on Shared Opcode IDs** (disambiguated via Gen 2.0b dialect):
  - `1100`: Phase-Jump Flowchart & Bookmark unlock/progress (`sub=0..9`).
  - `1300`: Item/Hint system (`sub=0` acquire, `sub=1` check, `sub=2` item-presentation choice prompt indexed in `zz2.tmp` with `(u32 item_id, utf16 hint_text, u32 target_insn)` entries, `sub=3` close, `sub=4` flag).
  - `1400`: Phase/Time-Loop clock & Scene Union (`sub=0` set day/time, `sub=1,2` fade/phase, `sub=3` load Scene Union `(funi_name, scene_name)`, `sub=4` end Scene Union, `sub=5,6` phase markers).
  - `1600`: Mikuru Hint Mail trigger `(0, mail_id)`.
  - `1700`: S.O.S. II multi-group topic menu (`group_cnt`, per group: `utf16 category, u32 id, u32 opt_cnt`, per opt: `utf16 label, u32 target_insn, u32 topic_id`).
  - `1800`: Chapter title banner `(0, utf16 asset_name, i32[6], f32)`.
  - `1900`: UI mode (`sub=0,1,4`).

---

## Gen 2.0c `.obj` Dialect Delta (*Haganai Portable*, `ULJS-00459`)

Verified across **674/674 scripts** (99,708 instructions, 58 unique opcodes, all timestamps `2012/01/12`, `zz1=674`, `zz2=95` all `OP 103`, `zz3=21,096` exact `OP 100`):
- **`OP 0` (`VAR_SET`)**: Uses a 6-word payload `(scope: u32, var_id: u32, assign_op: u32, rhs_scope: i32, rhs_value: i32, 0)` where `rhs_scope == -1` is an immediate constant and `rhs_scope == 0` copies local `L[rhs_value]`.
- **`OP 100` / `OP 104`**: Uses **Gen 2.0 layout** `(u8 mode, i16 voice_id, i16 speaker_id, u32 char_len, [u16])`; `mode = 0` on all 21,096 `OP 100` calls, `voice_id` `1..16,958`. `OP 103` also supports `cond_count > 1` (e.g. `_a3a0ed12@161`).
- **Entry Script**: `_0011ess0` (index `1`, `"プロローグ"`). Script `0` (`_0000Index`) is a developer jump menu with 676 `OP 703` calls.
- **New Inline Ruby Markup** (135 occurrences): `≪RUBY≫base≪RT COLOR=#FFFFFF≫reading≪/RUBY≫`.
- **17 New Opcodes** (not present in Gen 1.1/2.0/2.0b/2.1, bringing `ALL_OPCODES` to 124):
  - `226` (`DUAL_BG_EFFECT`, 1,313×, `rsz=32`): `(0, 3, 2, id_a: i32, id_b: i32, 0)`.
  - `227` (`BG_PRELOAD`, 2,726×, `rsz=16`): `(bg_id_a: i32, bg_id_b: i32)` (`-1` clear, `0..113`).
  - `229` (`LAYER_FX_229`, 1,337×, `rsz=32`): `(mode: i32 [0/120/240/245], duration_ms: i32 [0/400/1000], 0, 0, 0, 0)`.
  - `1007` (`AAA_SLOT_BIND`, 210×, `rsz=16`): `(slot: u32, char_id: u32)` (Neighbor's Club real-time group talk).
  - `1008` (`AAA_SLOT_CLEAR`, 43×, `rsz=16`): `(slot: u32, 0)`.
  - `1010` (`AAA_RESULT_SCORE`, 51×, `rsz=48/64`): `(mode: u32, default_target: u32, flag: u32, voice_id: u32, count: u32 [3..7], targets[count]: u32)` — branch jump-target table indexed directly by `OP 1013::option_idx` (timeout falls back to `default_target`).
  - `1011` (`AAA_SLOT_VIS`, 324×, `rsz=32`): `(slot: u32, alpha: u32 [0/255], param: u32 [12], flag: u32 [0/1])`.
  - `1012` (`AAA_DIALOGUE`, 445×, `rsz=64..112`): `(voice_id: u32, speaker_id: i32, text: utf16, count: u32 [0..2], pos_x: u32, pos_y: u32, scale: f32, dur_ms: u32, fade_ms: u32, arg0: u32, arg1: u32)` — timed floating bubble synced to `OP 1026/1027`.
  - `1013` (`AAA_CHOICE`, 245×, `rsz=32/48/64`): `(option_idx: u32, flag0: u32, flag1: u32, target_char: u32, text: utf16)`.
  - `1014` (`AAA_EXPR_PRESET`, 210×, `rsz=32/48`): `(slot: u32, base_expr: u32, count: u32 [3/4], expr_ids[count]: u32)`.
  - `1015` (`AAA_L2D_BIND`, 210×, `rsz=32`): `(char_slot: u32, l2d_slot: u32, 0, 0, 0, 0)`.
  - `1016` (`AAA_SLOT_OFFSET`, 216×, `rsz=32`): `(slot: u32, offset_x: i32, offset_y: i32, 0, 0, 0)`.
  - `1017` (`AAA_SLOT_ORDER`, 210×, `rsz=16`): `(slot: u32, order: u32 [41..157])`.
  - `1019` (`AAA_SLOT_SCALE`, 210×, `rsz=32`): `(slot: u32, sx: f32 [0.22], sy: f32 [0.22], 0, 0, 0)`.
  - `1026` (`AAA_MOTION_CUE`, 43×, `rsz=32`): `(slot: u32, motion_id: u32, duration_ms: u32, 0, 0, 0)`.
  - `1027` (`AAA_EXPR_CUE`, 276×, `rsz=32`): `(slot: u32, expr_id: u32, duration_ms: u32, 0, 0, 0)`.
  - `1901` (`TOMO_RANK_CHECK`, 1×, `rsz=16`): `(0, 0)` (only in `_tomo_aruaru@159` immediately before `IF L[997] >= ...`, writing local `L[997]` / `VL_TOMO_CHECK`).
- **Haganai Dialects on Shared Opcodes**:
  - `602` (`BGM2_PLAY`, 60×): IDs `49..=199` route to `se.awb` (221 tracks) rather than `music.awb`.
  - `1004` (`KEYWORD_UNLOCK`, 50×, `rsz=16`): `(keyword_id: u32 [1..23], 0)` (cross-checked with `vl_flg.txt.gz`).
  - `1005` (`MAP_SELECT`, 150×, `rsz=32/48`): `(map_id_str: utf16, slot_count: u32, hide_flags[slot_count]: u32...)` -> `image_map.dat/csv.dat/map*.csv`.
  - `1800` (`FLOWMAP_NODE`, 799×, `rsz=16`): `(node_id: u32 [0..441], 0)` matching `flowmap.dat/map.dat` (442 nodes, 552 edges).
  - `1900` (`HAGANAI_MODE_1900`, 85×, `rsz=16`): `(enable: u32 [0/1], mode_id: u32 [1..3])`.
  - `1500` (`LIVE2D_CMD`, 47,451×): adds subcmds `15, 19, 22, 24` (see `live2d-moc-mtn.md`).

---

## Gen 1.1b `.obj` Dialect Delta (*Ookami Kakushi*, `ULJM-05413`)

Verified across **176/176 scripts** (76,071 instructions, 59 unique opcodes, `zz1=176`, `zz2=76` all `OP 101`, `zz3=34,413` exact `OP 100`, entry `A_AA01A` `sid=0`, debug menu `StartPoint` `sid=175`):
- **`OP 100` / `OP 104`**: Gen 1.1 header `(i16 voice_id, i16 speaker_id, u32 char_len, utf16[len])` **+ mandatory trailing `u32 wait_flag`** (`0` or `2`).
- **`OP 700` (`CHAPTER_TITLE`)**: `(str_len: u32, utf16[len], is_alt: u16, flag: u32)` (`is_alt==1` matches `OP 708` on all 27 story alt-scenes).
- **`OP 602`**: routes IDs `3..193` to `se.afs` (looping ambient SE).
- **10 New Opcodes**: `101` (`CHOICE`, 76×, `(count, [(target, str_len, utf16); count])`), `102` (`PAGE_WAIT`, 15,971×, `(0, 0)`), `207`/`210`/`217` (6-`i32` image layers), `222`/`224` (`LAYER_GROUP_BEGIN/END`, 169 matched pairs), `403` (`SCREEN_FX_403`, 38×), `708` (`ALT_SCENE_MARK`, 28× matching `loadscriptimage col[5]`), `709` (`ACTPEDIA_UNLOCK`, 184×, `(ap_id, update_level, str_len, utf16)`).

---

## Gen 2.2 `.obj` Dialect Delta (*Henneko*, `ULJM-06305`)

Verified across **322/322 scripts** (112,042 instructions, 50 unique opcodes, `zz1=322`, `zz2=241` across `101/1006/1008`, `zz3=20,566` exact `OP 100`, entry `A_K00_prologue` `sid=0`):
- **Trailing Line-Map / Filename Footer (322/322 exact)**: after the last instruction record, every `.obj` appends `u32le source_line[insn_count]` + `u32le fn_char_len` + `utf16le["<stem>.txt"]`.
- **Breaking Core Opcode Layouts**:
  - `OP 0` (`VAR_SET`, 15,131×): 6-word `(scope, var_id, op, rhs_type=2, rhs_value, 0)`.
  - `OP 1` (`IF_GUARD`, 10,133×): **UTF-16LE expression string** `(u32 char_len, utf16le[char_len], u32 then_target, i32 else_or_mid_target, u32 end_target)` (e.g. `"?L310==1"`, `"?G9==0 && ?L10>=3"`).
  - `OP 100` (`MSG`, 20,566×): **16-byte header** `(u32 flags=0, i32 voice_id, i32 speaker_id, u32 char_len, utf16le[char_len])`.
  - `OP 101` (`CHOICE`, 159×): renumbered choice menu (`2..9` options, `(target, utf16 label, cond_count)`).
  - `OP 1080` (`LIVE2D_CMD`, 5,050×): renumbered Live2D dispatch (same subcmd schema as `OP 1500`).
- **Additional New / Repurposed Opcodes**: `102` (sync, 2,510×), `450` (screen fx, 53×), `512` (RGB portrait tint, 52×), `513` (slot clear, 10,078×), `515` (portrait state/accessory, 4,993×), `516` (portrait mode, 24×), `714` (screen zoom/offset, 53×), `1003` (Map Select, 19×), `1004`/`1005` (Daihinmin minigame, 18× each), `1006` (6s timed choice, 52×), `1007`/`1008` (Live2D interactive scene/branch, 97×/30×), `1009` (Manpu emoticon `0..18`, 1,284×), `1010`/`1011` (checkpoint/fx, 49×/8×).
