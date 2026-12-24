# Ookami Kakushi (おおかみかくし)

- **Platform**: PlayStation Portable (PSP — Single UMD Disc)
- **Release Date**: August 20, 2009 (Japan)
- **Publisher / Developer**: Konami Digital Entertainment / Guyzware
- **Known Game IDs**: `ULJM-05413` (Retail UMD — verified; `DISC_VERSION = 1.04`, `PSP_SYSTEM_VER = 5.55`, `UMD_DATA.BIN = ULJM-05413|C9B92F46176B0259|0001|G`)
- **EBOOT Module Name**: `ookami`
- **Engine Generation**: **`Gen1_1b`** *(Aug 2009 build — verified and implemented in Milestone 11! Shares Gen 1.1 packaging `first.dat`, `resource.dat`, `1flist.dir`, direct gzip `seekmap.dat`, `.afs`/`.adx`/`.ahx`, UTF-16LE `.obj.gz`, while portraits use **2D layered GPDA bust-up sprite bundles** (`.gim`-suffixed gzipped 13-entry GPDAs) instead of MotionPortrait or Live2D, and scripts use an earlier `.obj` dialect with `OP 101` choices, `OP 102` page breaks, trailing `u32` on `OP 100`/`104`, and `OP 709` Actpedia unlocks.)*
- **Fingerprint Status**: **100% Verified** against retail PSP UMD dump (`ULJM-05413`, 24 UMD files, `structure_sha256 = 2c645c88d6740219841529049cbfa91bb267dd306dc9365720a2b6866cfd0769`).

> **Note:** `ogw-cli` (`scan-library` / `fingerprint`) currently reports `ULJM-05413` as `Gen1_0` because `crates/ogw-vfs/src/detect.rs` falls back to `EngineGeneration::Gen1_0` for `(CriAfsAdxAhx, _, _, false) if has_resource_dat`. Direct binary inspection proves *Ookami Kakushi* shares Gen 1.1's `first.dat` + `resource.dat` + `seekmap.dat` + `AFS` + UTF-16LE `.obj.gz` architecture (4 months **after** *Toradora! Portable!* Apr 2009), with **zero** Gen 1.0 loose files, `OBJ\0` scripts, or MotionPortrait v1 `.mpb` rigs.

---

## Verified UMD & Archive Layout

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `PSP_GAME/PARAM.SFO` | 472 B | `version=0x00000101`, `BOOTABLE=1`, `CATEGORY=UG`, `DISC_ID=ULJM05413`, `DISC_NUMBER=1`, `DISC_TOTAL=1`, `DISC_VERSION=1.04`, `PARENTAL_LEVEL=7`, `PSP_SYSTEM_VER=5.55`, `REGION=32768`, `TITLE="おおかみかくし"` |
| `PSP_GAME/ICON0.PNG`, `PIC1.PNG` | 22,335 B / 136,018 B | `144×80` and `480×272` 8-bit RGB (`ct=2`); **no `SND0.AT3`** |
| `PSP_GAME/SYSDIR/` | 2 files + `UPDATE/` | `BOOT.BIN` (1,809,716 B, **100% zero-filled!**), `EBOOT.BIN` (1,810,064 B, `~PSP`, module `ookami`), 5.55 `UPDATE/` (`DATA.BIN`, `EBOOT.BIN`, `PARAM.SFO`) |
| `PSP_GAME/USRDIR/1flist.dir` | 166 B | CRLF ASCII list of 5 UMD AFS banks (`bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`, `comment.afs`); **no `3flist.dir`**, **no `envpsp.dat`**, **no `font.dat`** |
| `PSP_GAME/USRDIR/first.dat` | 1,216,512 B | **7 GPDA entries, NO trailing spaces** at top level (`unk=0`): `image_sharing.dat` (24 `.gim.gz`), `logo.dat` (4 `.gim.gz`: `tt_cri`, `tt_konami`, `tt_select`, `tt_warning`), `save.dat` (`ICON0.PNG` 23,520 B, `ICON1.PNG` 24,224 B, `PIC1.PNG` 136,018 B), `script.dat` (`zz1.tmp`, `zz2.tmp`, `zz3.tmp`), `seekmap.dat` (direct gzip, 60,920 B -> 202,772 B), `systemse.dat` (13 raw `.adx`), `text.dat` (10 `.gz` files — **ALL 10 inner names carry a trailing space!**) |
| `PSP_GAME/USRDIR/resource.dat` | 284,940,288 B | **7 top-level GPDA containers, NO trailing spaces** (`unk=0`): `actpedia.dat` (12 `.gim`, 28,672 B), `actpediathum.dat` (79 `.gim`, 370,688 B), `image_bg.dat` (155 `.gim`, 18,624,512 B), `image_charactor.dat` (69 **GPDA sprite bundles** named `*.gim`, 5,806,080 B), `image_event.dat` (155 `.gim`, 13,070,336 B), `script.dat` (176 script dirs, 245,927,936 B: 176 `.obj.gz` + 176 `.dat.gz` + 1,909 `.gim` incl. 786 preloaded sprite bundles + 691 preloaded `.adx`), `title.dat` (91 `.gim`, 1,110,016 B) |
| `PSP_GAME/USRDIR/*.afs` | 5 banks (9,407 tracks) | Standard CRI `AFS\0` (48 B filename dir at EOF): `bgm.afs` (24, 156,919,808 B, 44.1 kHz 2ch ADX v4, all looped), `bgm2.afs` (23, 201,625,600 B, 44.1 kHz 2ch ADX v4, all looped), `comment.afs` (7, 19,959,808 B, 44.1 kHz 1ch AHX v6), `se.afs` (194, 11,450,368 B, 44.1 kHz 177×1ch / 17×2ch ADX v4, all looped), `voice.afs` (9,159, 622,614,528 B, 44.1 kHz 1ch AHX v6). **100% unencrypted (`flags=0`)** |
| `PSP_GAME/USRDIR/*.pmf` | 4 cutscenes | All `PSMF0015`, `480×272`, video `0xE0`, audio `0xBD`: `OP_PSP.pmf` (17,938,432 B), `ed1.pmf` (82,794,496 B), `ed2.pmf` (75,454,464 B), `ed3.pmf` (56,471,552 B) |
| `PSP_GAME/USRDIR/*.prx` | 3 modules | `libfont.prx` (21,584 B), `libpsmfplayer.prx` (32,128 B), `psmf.prx` (6,800 B) |

*(Total ISO volume size: `1,645,674,496` B / ~1.53 GiB; `PVD sys_id = "PSP GAME"`, `vol_id = ""`, 24 files.)*

### `ogw-cli` Baseline Status
- **Works cleanly**: `info`, `fingerprint`, `seekmap`, and `verify --deep` stages 1–9 (first.dat GPDA, seekmap bounds, zz tables, 28/28 `first.dat` GIMs, **9,468/9,468** archive GIMs across 2,470 seekmap entries & 855 GPDA sprite bundles, **9,420/9,420** CRI audio headers incl. 6 sample decodes, **4/4** PSMF cutscenes, `1flist.dir` + `utf8`/`utf16`, `scriptname`/`selist`/`loadscriptimage`).
- **Fails**:
  - `verify --deep` & `verify-scripts`: stop immediately at script #0 (`A_AA01A`) instruction 9 (offset `0x120`): `unknown opcode 0x0066 (102)`.
  - `verify-live2d`: no `.moc`/`.mtn` (expected — 2D sprites only).
  - `verify-motionportrait`: no `aim.res`/`amm.res`/`act.res` (expected — 2D sprites only).
  - `gpda-list`: requires `--first-dat` (without it, tries reading sector 0 of the ISO).
  - `scan-library`/`fingerprint`: misclassifies generation as `Gen1_0` and `portrait_backend` as `Unknown`.

### Seekmap & GPDA Quirks
- `seekmap.dat` maps root **`resource.dat`** (`284,940,288` B, `nested_gpda=false`), **4,577 total entries** (`1,064` directories, `3,513` leaf files): `gim=2470`, `adx=691`, `dat.gz=176`, `obj.gz=176`. Every line in the decompressed seekmap ends with a single trailing space (`4,577/4,577`).
- **Trailing spaces (inner `text.dat` only!)**:
  - `first.dat` top-level (7): **0/7** trailing spaces.
  - `first.dat/{image_sharing,logo,save,script,systemse}.dat`: **0/47** trailing spaces.
  - `first.dat/text.dat` (10): **10/10** entries have a trailing ASCII space (`"utf8.txt.gz "`, `"scriptname.txt.gz "`, ...)!
  - `resource.dat` top-level (7): **0/7** trailing spaces.
  - Nested GPDA sprite bundles (855 × 13 = 11,115 entries): **anonymous** (`name_offset = 0`, 0 trailing spaces).
- **Un-suffixed gzip**: **ALL 2,470 `.gim` entries** inside `resource.dat` begin with gzip magic despite having **no `.gz` suffix** (`1F 8B 08 00` = 1,615 single GIMs; `1F 8B 08 08` = 855 GPDA sprite bundles with gzip FNAME header flag!).
- **Zero-filled `BOOT.BIN`**: All `1,809,716` bytes of `PSP_GAME/SYSDIR/BOOT.BIN` are `0x00` (stripped retail image).

### `first.dat/text.dat/` Tables (All 10 Gzipped, Trailing Spaces on Inner Names)
| Entry | GZ / Raw Bytes | Encoding | Records / Structure |
| :--- | :---: | :---: | :--- |
| `utf8.txt.gz ` | 110 / 210 B | UTF-8 | 6 lines: `ULJM05413`, `おおかみかくし`, save & install XMB descriptions |
| `utf16.txt.gz ` | 3,563 / 10,980 B | UTF-16LE (no BOM) | 397 UI strings (digits, route titles, menus, `©2009 Konami Digital Entertainment`) |
| `albumlist.txt.gz ` | 248 / 466 B | ASCII | 81 lines (CG gallery slots matching `title.dat` `EV00..EV80`), 120 unique numeric CG IDs (`0..147`), comma-separated diff variants (e.g., `4,5,6`) |
| `ap.dat.gz ` | 39,367 / 188,416 B | GPDA → Shift-JIS | **79 anonymous entries** (`START:\r\n...`), encyclopedia text for `AP01..AP79` with `《base：reading》` ruby |
| `actpedia.txt.gz ` | 1,096 / 2,716 B | Shift-JIS (CP932) | 29-line tab-separated box-drawing layout (`━┳┃┗`), entries formatted `人,九澄博士,AP01` / `物,...,AP35` |
| `apmap.dat.gz ` | 1,248 / 40,960 B | GPDA → Shift-JIS | **11 anonymous entries** (865–2,557 B each): progressive Actpedia/scenario flowchart snapshots (`"旗01,黄泉比良坂編 死,20"`, `"鍵01,A_AA14A"`) |
| `actpedialinklist.txt.gz ` | 386 / 1,203 B | ASCII | 79 lines (1 per `AP` entry): comma-separated cross-reference `AP` IDs |
| `scriptname.txt.gz ` | 444 / 2,291 B | ASCII | 176 lines (`A_AA01A.txt`..`D_AA12A.txt`, `StartPoint.txt`): exact 0-based order matching `zz1/2/3.tmp` & `OP 703` |
| `loadscriptimage.csv.gz ` | 591 / 4,051 B | ASCII | 176 lines, **6 columns** (`stem.txt,f1,f2,f3,f4,f5` — 1 extra flag vs Toradora/Oreimo!): `f1`: 152×`1`/24×`0`, `f2`: 114×`1`/62×`0`, `f3`: 176×`1`, `f4`: 176×`1`, **`f5`: 28×`1` / 148×`0` (100% exact match with scripts containing `OP 708`!)** |
| `selist.txt.gz ` | 403 / 2,328 B | ASCII | 194 lines (`se_001.adx`..`se_196.adx`, numeric gaps at **80** and **179**), exact match to `se.afs` |

---

## Verified Graphics, Sprite Bundles, Audio & Video

### Graphics (`MIG.00.1PSP` GIM — 9,496/9,496 Decoded, 0 Errors)
- **`first.dat` (28 GIMs, all swizzled `order=1`)**: `INDEX8`/`RGBA8888` (15), `INDEX4`/`RGBA8888` (10), `INDEX4`/`RGBA4444` (1), `RGBA5650` (2); sizes up to `512×272` / `480×272`.
- **`resource.dat` direct GIMs (1,615, all swizzled `order=1`, all un-suffixed gzip)**:
  - `actpedia.dat` (12): 11× `512×512` `INDEX4`/`RGBA4444`, 1× `128×48` `INDEX8`/`RGBA8888` (`ap_parts.gim`).
  - `actpediathum.dat` (79, `ap01..ap79.gim`): 46× `INDEX4` + 33× `INDEX8` (`128×72`, `RGBA8888` palette).
  - `image_bg.dat` (155, `BG01A..BG50A.gim`): 155× `512×272` `RGBA5650`.
  - `image_event.dat` (155, `EV01B..EV91E.gim`): 148× `512×272` `RGBA5650`, 6× `INDEX4`/`RGBA8888`, 1× `INDEX4`/`RGBA4444`.
  - `title.dat` (91: `CM00..CM06`, `EV00..EV80`, `tt_bg`, `tt_cloud`, `tt_logo`): 81× `128×56` `INDEX8`/`RGBA8888`, 8× `512×272` `RGBA5650`, 1× `512×512` `INDEX8`, 1× `512×80` `INDEX8`.
  - `script.dat/*` preloaded direct GIMs (1,123 = 1,909 − 786 sprite bundles): scene BG/EV/overlay copies.
- **2D Layered Bust-Up Sprite Bundles (855 GPDA bundles = 69 in `image_charactor.dat` + 786 preloaded in `script.dat/*`, 7,853 inner GIMs, 0 errors)**:
  - **Every single bundle** is a gzip-compressed (`1F 8B 08 08`) **13-entry anonymous GPDA** (`name_offset = 0`, `*.gim` filename).
  - Entry layout (verified on `AN_A1`, `IS_A1`, `NE_A1`):
    - `[0]`: ASCII canvas bounding box (`"x,y,w,h,\r\n"`, e.g. `"0,0,280,512,\r\n"`).
    - `[1]`: ASCII two-line overlay rect table — line 1 = face/eye expression patch rect, line 2 = mouth/lip-sync patch rect (e.g. `"100,65,88,64,\r\n135,115,36,32,\r\n"`).
    - `[2]`: `512×512` **`INDEX8` linear (`order=0`)** `RGBA8888`-palette base body GIM (`263,376` B; 855 total).
    - `[3..12]`: up to 10 **`INDEX8` linear (`order=0`)** expression/eye/mouth patch GIMs (e.g. `128×288`, `128×264`, `128×232`, `64×120`, ...; unused slots are 0 bytes — 1,552 empty slots across all 855 bundles, 6,998 non-empty patch GIMs, 855 base GIMs = 7,853 total).
  - **69 canonical character sprites (`image_charactor.dat`, alphabetical index `0..68` = `OP 100` `speaker_id`!)**: `AN` (2), `FU` (2), `HI` (2), `IS` (8), `JI` (1), `KA` (13), `KN` (6), `MA` (8), `MI` (1), `NE` (14), `OH` (3), `PA` (1), `SY` (5), `TU` (1), `ZO` (2).
  - **Zero** Live2D (`.moc`/`.mtn`), MotionPortrait (`.mpb`/`MP_*.dat`), 3D (`.fmdl`/`.fskl`/`.fmot`/`.fgeo2`/`.funi`), `.tga`, or `.pkg` files exist on disc.

### Audio & Video (9,420 Bank+System Streams + 691 Preloaded SE + 4 PMF)
- **`bgm.afs`** (24 tracks, `BGM01.adx`..`BGM24.adx`): ADX v4, `enc=0x03`, 44.1 kHz stereo, `flags=0`, all 24 looped.
- **`bgm2.afs`** (23 tracks, `BGMF01.adx`..`BGMF23.adx`): ADX v4, `enc=0x03`, 44.1 kHz stereo, `flags=0`, all 23 looped.
- **`comment.afs`** (7 tracks: `_1hiroshi.ahx`, `_2nemuru.ahx`, `_3isuzu.ahx`, `_4kaori.ahx`, `_5kaname.ahx`, `_6mana.ahx`, `_7syunichirou.ahx`): **AHX v6, `enc=0x11`, 44.1 kHz mono**, `flags=0`.
- **`se.afs`** (194 tracks, `se_001.adx`..`se_196.adx` minus 80/179): ADX v4, `enc=0x03`, 44.1 kHz (177 mono / 17 stereo), `flags=0`, all 194 looped.
- **`voice.afs`** (9,159 tracks, `AA_0000.ahx`, `AN_*`, `IS_*`, `NE_*`, `X*`, `Y*`, `ZO_*`, 70 prefixes): **AHX v6, `enc=0x11`, 44.1 kHz mono**, `flags=0`. *(Note: 44.1 kHz like Gen 1.0 *Haruhi Yakusoku*, whereas Gen 1.1 *Toradora!* used 22.05 kHz AHX!)*
- **`first.dat/systemse.dat`** (13 tracks, `se_901.adx`..`se_913.adx`): ADX v4, 44.1 kHz (12 mono / 1 stereo), `flags=0`, all 13 looped.
- **`resource.dat/script.dat/*/*.adx`** (691 files across 146 scripts, 177 unique names): **100% (691/691) MD5 byte-identical preloaded copies** of `se.afs` entries (`diff=0`, `missing=0`).
- **Companion voicepacks** (176/176 `<stem>.dat.gz`, 5 empty, **9,317 named `.wav.vol` entries**): standard ASCII `<duration_ms>,<0/1 steps>`, **~83.6 ms/step** (~12 Hz; 126,367 `'0'` / 464,530 `'1'`).
- **`.pmf` cutscenes** (4/4 `PSMF0015`, `480×272`, video `0xE0`, audio `0xBD`): `OP_PSP.pmf` (called at `A_AA14A@967`), `ed1.pmf`, `ed2.pmf`, `ed3.pmf` (`D_AA12A@335/339`). 51 total `OP 706` calls (most endings call the movie twice — skippable `1` and non-skippable `0`!).

---

## Verified Script Bytecode (176/176 `.obj.gz`, 76,071 Insns, 59 Opcodes)

- **Container**: Identical 48-byte (`0x30`) header (`u32 insn_count`, `u32 0x30`, UTF-16LE timestamp spanning `2008/10`–`2009/06`) and 16-byte-aligned `(u32 record_size, u16 opcode, payload)` records.
- **Exact `zz` Table Verification**:
  - `zz1.tmp`: **176/176** exact instruction count match.
  - `zz2.tmp`: **76/76** exact match — **all 76 point to `OP 101`** (NOT `OP 103`!).
  - `zz3.tmp`: **34,413/34,413** exact match — **all 34,413 point to `OP 100`**.
- **Real Entry Script vs. Debug Menu**:
  - **Entry script**: **`A_AA01A`** (index **`0`**, title `"黄泉比良坂編 始まりの朝"`).
  - **Debug jump menu**: **`StartPoint`** (index **`175`**, the **last** script; only untargeted script on disc; 153 `OP 703` calls + 44 `OP 104` flag toggle labels covering 22 story/true-end flags such as `危険感知フラグ１`, `かなめクリアフラグ`, `回答編クリアフラグ`).
- **Route Structure** (176 scripts):
  - `A_*` (19): 黄泉比良坂編 (prologue arc -> `OP_PSP.pmf` + unlocks 五色塚編).
  - `B_*` (99): 五色塚編 (main branching mystery chapters: 鬼宿りの章, 狼面宿儺の章, 双奏輪廻の章, 月痕艶女の章 -> `ed1`/`ed2`).
  - `C_*` (43): 復讐奔流編, 愛別離苦編, 折鶴比売命編, Include in (`ed1`).
  - `D_*` (14): 回答編 (answer arc -> `ed3.pmf`, unlocks Voice Commentary & config display toggles).
  - `StartPoint` (1): debug menu.
- **Inline Dialogue Control Codes**:
  - Line breaks: `＿` (U+FF3F) and `_` (U+005F).
  - **Ruby markup**: **474 occurrences** of **`《base：reading》`** (same as Oreimo 1/2, e.g. `《神人：かみびと》`, `《嫦娥町：じょうがまち》`, `《櫛名田：くしなだ》`). No `≪RUBY≫` or `<...>` tags.
- **Speaker IDs (`OP 100::speaker_id`)**: `-1` = narration/unattributed (29,486×); `0..68` map **1:1 alphabetically to `image_charactor.dat`'s 69 sprite bundles** (verified empirically against `voice.afs` prefixes: `0..1→AN`, `2..3→FU`, `4..5→HI`, `6..13→IS`, `14→JI`, `15..27→KA`, `28..33→KN`, `34..41→MA`, `42→MI`, `43..56→NE`, `57..59→OH`, `60→PA`, `61..65→SY`, `66→TU`, `67..68→ZO`). `OP 100::voice_id` spans `0..9,158` (`8,969` unique IDs used out of `voice.afs`'s `9,159` tracks).

### 10 New Opcodes (Not in Current `ALL_OPCODES` of 124)

| Opcode | Hex | Count | `rsz` | Verified Byte-Level Operand Schema |
| :---: | :---: | :---: | :---: | :--- |
| **`101`** | `0x0065` | 76 | 64–256 | **`CHOICE_OK` (indexed in `zz2.tmp` 76/76)**: `(count: u32, [(target_insn: u32, str_len: u32, utf16[str_len]); count])`. **76/76 parse cleanly** with 0 conditions, 0 trailing cancel option, option counts `2..7` (`2:21, 3:15, 4:4, 5:4, 6:8, 7:24`). |
| **`102`** | `0x0066` | 15,971 | 16 | **`PAGE_WAIT` / `MSG_PAGE_BREAK`**: `(0, 0)` (all 15,971 payloads are zero-filled). Wait for player advance / clear dialogue page between `OP 100` blocks. |
| **`207`** | `0x00cf` | 2 | 32 | **`LAYER_207_SET`**: 6-`i32` `ImageLayer` `(image_id [-1=clear], alpha_from, alpha_to, duration_ms, mode, scale_pct)`. |
| **`210`** | `0x00d2` | 13 | 32 | **`LAYER_210_SET`**: 6-`i32` `ImageLayer` `(image_id [-1=clear], alpha_from, alpha_to, duration_ms, mode, scale_pct)`. |
| **`217`** | `0x00d9` | 2 | 32 | **`LAYER_217_SET`**: 6-`i32` `ImageLayer` `(image_id [-1=clear], alpha_from, alpha_to, duration_ms, mode, scale_pct)`. |
| **`222`** | `0x00de` | 169 | 16 | **`LAYER_GROUP_BEGIN`**: `(bg_or_group_id: i32 [0..150], 0)`. Exact 1:1 paired bracket with `OP 224` (`sorted(222)==sorted(224)` = True, 58 unique IDs) wrapping `OP 500..508` + `OP 204/205/209` scene setup. |
| **`224`** | `0x00e0` | 169 | 16 | **`LAYER_GROUP_END`**: `(bg_or_group_id: i32 [0..150], 0)`. Closes `OP 222` block. |
| **`403`** | `0x0193` | 38 | 32 | **`SCREEN_FX_403`**: 6×`i32` — only two forms observed: `(1, 45, 0, 0, 0, 0)` (19×) and `(0, 0, 0, 0, 0, 0)` (19×) — matched enable/disable pairs (likely vignette/tint/filter). |
| **`708`** | `0x02c4` | 28 | 16 | **`ALT_SCENE_MARK`**: `(0, 0)` at instruction index `2`. Matches `loadscriptimage.csv` `col[5] == 1` **28/28 (100% exact!)** — marks alternate-branch/variant scripts (`*B`, `*C`, plus `StartPoint`). |
| **`709`** | `0x02c5` | 184 | 64–96 | **`ACTPEDIA_UNLOCK`**: `(ap_id: u32 [1..76], update_level: u32 [1..14], str_len: u32, utf16[str_len])`. Registers/updates 74 of 79 Actpedia entries (omitting `70, 71, 77, 78, 79`); displays banner e.g. `"九澄博士の情報が_アクトペディアに登録されました。"`. |

### Dialect Deltas on Shared Opcodes (49 Existing Opcodes Used)
- **`OP 0` (`VAR_SET`, 144×, `rsz=32`)**: 6×`i32` `(scope [0=local, 1=global], var_id, assign_op [0], value [0/1], 0, 0)` — matches 4-word `VarAssign` (trailing zeros).
- **`OP 1` (`IF_GUARD`, 164×, `rsz=32`)**: always `count = 1`, `(scope [0/1], var_id, cmp_op [0==], rhs_type [2=const], rhs_val [0/1])`.
- **`OP 100` (`MSG`, 34,413×) & `OP 104` (`NOTICE_MSG`, 49×)**: Uses **Gen 1.1 header** `(i16 voice_id, i16 speaker_id, u32 char_len, utf16[len])` **PLUS a mandatory trailing `u32 wait_flag`** immediately after the UTF-16LE string (`OP 100`: `0` = 33,346×, `2` = 1,067×; `OP 104`: `0` = 49×). **0 leftover non-zero bytes across all 34,462 instructions.**
- **`OP 302` (`UNLOCK_BANNER`, 13×)**: unlocks routes/extras (`五色塚編`, `復讐奔流編`, `Include in`, `折鶴比売命編`, `愛別離苦編`, `回答編`, `アルバム`, `ミュージック`, `声優コメント`).
- **`OP 405` (`SCREEN_FX`, 13×)**: `(enable [0/1], 2, 25, 3, 0, 0)` (7× on / 6× off).
- **`OP 406` (`SCREEN_BLUR`, 2×)**: `(0, 8, 500, 0, 0, 0)` / `(8, 0, 500, 0, 0, 0)`.
- **`OP 600` (`BGM_PLAY`, 655×)**: IDs `1..21` (21 unique; `bgm.afs` has 24 tracks).
- **`OP 602` (`BGM2_PLAY` / looping SE, 151×)**: IDs `3..193` (27 unique) — exceeds `bgm2.afs`'s 23 tracks! Just like Gen 2.0c *Haganai*, **`OP 602` routes to `se.afs` (looping ambient SE)** rather than `bgm2.afs`.
- **`OP 604` (`SE_PLAY`, 1,009×)**: IDs `0..191` (156 unique) → `se.afs` (194 tracks).
- **`OP 700` (`CHAPTER_TITLE`, 176×)**: `(str_len: u32, utf16[str_len], is_alt: u16 [0=149×, 1=27×], flag: u32 [1])`. Notice `is_alt == 1` (27×) matches `OP 708` on **100% of story scripts** (the sole difference is `StartPoint`, which has `OP 708` and `is_alt == 0`).
- **Remaining standard opcodes** (exact match to Gen 1.1): `200, 201, 202, 203, 204, 205, 206, 208, 209, 212, 213, 216, 218, 220, 300, 301, 400, 401, 402, 500 (w4=0), 501, 502, 503, 504, 505, 506, 507, 508, 511, 601, 603, 605, 701, 702, 703, 704, 705, 706`.

---

## Milestone 11 Verification Status

- [x] Implemented `EngineGeneration::Gen1_1b` & `PortraitBackend::LayeredSprite2d` auto-detection in `ogw-vfs` (with inner `first.dat/text.dat` trailing-space check).
- [x] Implemented 13-slot anonymous GPDA bust-up compositor (`ogw-gfx::BustUpBundle`), 10 new opcodes + Gen 1.1b dialect + Actpedia/album table parsers in `ogw-script`, and full playable runtime/flowchart/gallery/translation support in `ogw-engine`, `ogw-cli`, `ogw-desktop`, and `ogw-android`.
- [x] Passed `ogw-cli verify --deep`, `verify-scripts` (176/176 scripts, 76,071 insns, `zz1=176`/`zz2=76`/`zz3=34,413`, 0 errors), `scene-smoke` (136 yields, Save/Load round-trip OK, flowchart 175/170, CG 81, BGM 47, commentary 7, 4 PMFs), and `dump-translations` + `verify-translations` (176 files / 34,911 entries / 435 ruby, 0 errors).
