# Script Bytecode (`.obj`), Companion Voicepacks, & Unified VM

Scenario logic, dialogue, choices, portrait/Live2D/MotionPortrait cues, camera effects, BGM/SE/voice triggers, and PMF movie calls live inside compiled `.obj` bytecode files packed under `script/` inside `USRDIR/resource.dat` (Gen 1.1) or `INSDIR/RES.DAT` (Gen 2.0/2.1).

Verified across **100% of all 1,232 scripts (286,832 instructions, 95 unique opcodes, 0 unknown, 0 parse errors)** and **100% of all 1,232 companion voicepacks (67,130 `.wav.vol` entries)** across *Toradora! Portable!* (Gen 1.1), *Oreimo Portable* (Gen 2.0), and *Oreimo Tsuzuku* Disc 1 & 2 (Gen 2.1).

---

## Script & Companion Voicepack Pairing

| Engine Gen | Script Entry Example | Companion Voicepack Example | Scripts | Total Insns | Unique Opcodes | Voicepack Entries |
| :--- | :--- | :--- | :---: | :---: | :---: | :---: |
| **Gen 1.1** (*Toradora*) | `STARTPOINT.obj.gz` | `STARTPOINT.dat.gz` | 363 | 109,765 | 80 | 21,373 |
| **Gen 2.0** (*Oreimo 1*) | `AASTARTPOINT.obj.gz` | `AASTARTPOINT.dat.gz` | 300 | 59,833 | 59 | 14,107 |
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
3. **`VmHost` trait**: Clean callback interface (`load_script`, `on_dialogue`, `on_layer_image`, `on_portrait`, `on_play_bgm`, `on_play_se`, `on_play_movie`, etc.) implemented by `ogw-engine::VfsScriptHost` for headless smoke testing and ready for Milestone 3's graphical scene runtime.
