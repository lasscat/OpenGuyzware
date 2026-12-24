# Boku wa Tomodachi ga Sukunai Portable (僕は友達が少ない ぽーたぶる)

- **Platform**: PlayStation Portable (PSP — Single UMD Disc)
- **Release Date**: February 23, 2012 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00459` (Retail UMD — verified; `DISC_VERSION = 1.03`, `APP_VER = 01.00`, `PSP_SYSTEM_VER = 6.60`, `UMD_DATA.BIN = ULJS-00459|E97C537375D75E2B|0001|G`)
- **EBOOT Module Name**: `mysis`
- **Engine Generation**: **Gen 2.0c** *(transitional Feb 2012 build: Gen 2.0 `RES.DAT`/`seekmap.dat`/trailing-space GPDA packaging combined with mixed `CPK`+`AFS2` audio banks, Live2D v9 + new `OP 1500` subcmds, and Neighbor's Club `AAA` real-time conversation opcodes)*
- **Fingerprint Status**: **100% Verified** against retail PSP UMD dump (`ULJS-00459`, 34 UMD files, `structure_sha256 = 762e0f3e9228f18e1c1e90026a69c15aaba65f05f1dd7c30feb6d416b9418263`).

> **Note:** Previous estimates classified *Haganai Portable* as Gen 2.1; direct binary inspection proves it retains **Gen 2.0** packaging (`.dat` container extensions, trailing spaces, direct gzip `seekmap.dat`, root name `resource.dat`), **not** Gen 2.1's extensionless containers or nested `seekmap/res.map.gz`.

---

## Verified UMD & Archive Layout

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `PSP_GAME/PARAM.SFO` | 560 B | `DISC_ID=ULJS00459`, `TITLE="僕は友達が少ない　ぽーたぶる"`, `DISC_NUMBER=1`, `DISC_TOTAL=1`, `DISC_VERSION=1.03`, `CATEGORY=UG`, `REGION=32768`, `PARENTAL_LEVEL=7`, `HRKGMP_VER=19` |
| `PSP_GAME/ICON0.PNG`, `PIC1.PNG` | 11,669 B / 91,977 B | `144×80` and `480×272` 8-bit RGB (`ct=2`); `INSDIR/ICON0.PNG` = 15,274 B, `INSDIR/PIC1.PNG` = 91,977 B |
| `PSP_GAME/SND0.AT3` | 450,688 B | `RIFF`/`WAVE` ATRAC3plus XMB loop |
| `PSP_GAME/SYSDIR/` | 3 files + `UPDATE/` | `BOOT.BIN` (4,953,277 B), `EBOOT.BIN` (4,953,616 B, module `mysis`), `OPNSSMP.BIN` (880 B), 6.60 `UPDATE/` |
| `PSP_GAME/USRDIR/envpsp.dat` | 45,711 B | Gen 2.0 UTF-16LE header (`ver=1`, `active_id=ULJS00459`, `prompt_section_tag=7 @0x007e`, 3 install messages, `ui_body @0x01f6` = 45,209 B, 793 UI strings) |
| `PSP_GAME/USRDIR/font.dat` | 477,184 B | 6-entry GPDA (`01.gim.gz`..`06.gim.gz`), each decompressing to a `131,312` B `512×512` `INDEX4` swizzled glyph atlas |
| `PSP_GAME/USRDIR/first.dat` | 1,052,672 B | **9 GPDA entries, ALL with trailing space**: `font_location.dat `, `image_sharing.dat ` (18 `.gim.gz`), `logo.dat ` (6 `.gim.gz`), `save.dat ` (`ICON0/1.PNG`, `PIC1.PNG`), `script.dat ` (`zz1/2/3.tmp`), `seekmap.dat ` (direct gzip), `systemse.dat ` (26 `.hca`), `text.dat ` (4 `.gz` files incl. `vl_flg.txt.gz`), `voice.dat ` (empty 0-entry GPDA) |
| `PSP_GAME/INSDIR/RES.DAT` | 402,360,320 B | **14 top-level GPDA containers (trailing spaces, `.dat` extensions kept)**: `dummy.dat` (166,295,488 B zero-fill padding!), `image_bg.dat` (114 `.gim`), `image_block.dat` (480 files: 366 `.gim`, 21 `hit*.txt`, 92 `.hca`, 1 `block00.csv`), `image_cutin.dat` (1 `.gim`), `image_event.dat` (119 `.gim`), `image_main.dat` (109 `.gim`), `image_map.dat` (22 `map*.csv`, `settings.txt`, 130 `.gim.gz`), `image_rinzin_icon.dat` (6 `.gim`), `image_title.dat` (145 `.gim.gz`), `live2d.dat` (57 `.moc`, 175 `.mtn`, 114 `.gim`), `main_resource.dat` (`flowmap.dat/map.dat` 65,460 B), `omake.dat` (`AlbumList.txt` + 88 `.gim`), `script.dat` (674 scripts + voicepacks + 6,453 `.mtn` + 348 `.hca`), `system_voices.dat` (14 sub-GPDAs, 185 `.hca`) |
| `PSP_GAME/USRDIR/*.awb` | 5 banks (17,352 tracks) | **Mixed containers!** `bgm.awb` (**`CPK `**, 21, 44.1 kHz 2ch, all looped), `music.awb` (**`CPK `**, 21, 44.1 kHz 2ch), `comment.awb` (**`AFS2`**, 79, 22.05 kHz 1ch), `se.awb` (**`AFS2`**, 221, 44.1 kHz 175×1ch / 46×2ch), `voice.awb` (**`AFS2`**, 17,010, 22.05 kHz 16,831×1ch / 179×2ch). 100% **`ciph=0` (unencrypted)** HCA `0x0103`. |
| `PSP_GAME/USRDIR/*.pmf` | 9 cutscenes | All `PSMF0015`, `480×272`, video `0xE0`, audio `0xBD @0x91`: `HAGA_OP.pmf`, `ED1_{KOBA,MARI,RIKA,SENA,YOZO,YUKI}.pmf`, `ED2_YOZO.pmf`, `ED3_NORM.pmf`. |
| `PSP_GAME/USRDIR/*.prx` | 3 modules | `libfont.prx`, `libpsmfplayer.prx`, `psmf.prx` |

### Seekmap & GPDA Quirks
- `seekmap.dat` maps root **`resource.dat`** (402,360,320 B, `nested_gpda=false`), **15,698 total entries** (10,881 leaf files): `mtn=6628`, `dat=4818`, `gim=1900`, `dat.gz=674`, `obj.gz=674`, `hca=625`, `gim.gz=275`, `moc=57`, `csv=23`, `txt=23`.
- **Trailing spaces**: 5,491 entries carry trailing ASCII spaces; 10,206 do not.
- **Un-suffixed gzip**: **ALL 1,900 `.gim` files** inside `RES.DAT` begin with gzip magic `1F 8B 08 00` despite having **no `.gz` suffix** (`has_unsuffixed_gzip = true`!).
- **Zero-filled padding**: `RES.DAT/dummy.dat` is a 166,295,488-byte (~158.6 MB) raw zero-filled entry (`magic = 00 00 00 00`).
- **Graphics**: **100% of all 2,175 `RES.DAT` GIMs** + 24 `first.dat` GIMs decode cleanly (`MIG.00.1PSP`, swizzled `order=1`: 2,110 `INDEX8`, 65 `INDEX4`, 0 errors).

### `first.dat/text.dat/` & `first.dat/font_location.dat` Quirks
- `scriptname.txt.gz` (674 lines): exact 0-based script order matching `zz1/2/3.tmp` and `OP 703`.
- `selist.txt.gz` (221 lines): matches `se.awb`'s 221 tracks (`se001.hca`, ...).
- `loadscriptimage.csv.gz` (300 lines): **uncleaned *Oreimo Portable* leftover** (`AASTARTPOINT.txt,0,0,0,1`, `AKYO_0000A.txt,...`) — ignore for Haganai script indexing!
- `vl_flg.txt.gz` (13,327 B, Shift-JIS, 225 lines): `#define` header mapping **133 `?L*` local** and **52 `?G*` global** keyword/conversation/counter/pass/clear/movie flags (e.g. `?L9 = VL_KEYWORD_BEACHVOLLEY`, `?G40 = VG_KEYWORD_BEACHVOLLEY`).
- `font_location.dat` (29,704 B raw): **3,713 × 8-byte** `(u16 utf16_code, u16 x, u16 y, u16 page)` records mapping glyphs onto `USRDIR/font.dat`'s 6 `512×512` `INDEX4` pages (`0..4`: 625 cells each, `5`: 588 cells).

### Embedded `.hca` Audio Quirks
- `RES.DAT`: 625 `.hca` files (all `0x0103`, `ciph=0`): `image_block.dat` (92), `system_voices.dat` (185), `script.dat/*` (348).
- `first.dat/systemse.dat`: 26 `.hca` files (**mixed HCA versions**: `0x0101`: 9, `0x0102`: 10, `0x0103`: 7; all `ciph=0`).

---

## Verified Portrait, Script & Game-Specific Subsystems

- **Zero MotionPortrait / 3D Assets**: Confirmed **0** `.mpb`, `.fmdl`, `.funi`, `.fskl`, `.fmot`, `.fgeo2`, `.btd`, `.tga`, or `.pkg` files anywhere in the ISO.
- **Live2D 1.x (`moc\x09`, 57/57 models, 175 global + 6,453 script-local `.mtn`, 114 `.gim` atlases)**:
  - All 57 `.moc` files parse with **0 structural errors and valid EOF sentinel `0x88888888`** (4,278 deformers, 4,002 drawables, 244 unique param IDs, all `option_flag = 0`).
  - **Single authored orphan-vertex quirk**: `CG067.moc` drawable `"D_MOUTH_UN"` declares `num_points = 67` (`len(uvs) = 134`) while all 12 `pivot_points` hold `132` floats (66 vertices) and triangle indices span only `[0..65]` (`max_idx = 65`). Loaders should accept `pivot_points.len() < num_points * 2` when even and strictly greater than `max_index * 2`.
- **2 `.mtn` files contain Shift-JIS non-UTF-8 bytes**: `CG040_mtn02.mtn` and its script-local copy `CG040_MTN02.mtn` include `VISIBLE:PARTS_HOHO_ｃ=1` (full-width `ｃ` encoded as `0x82 0x83`); `ogw-live2d::MotionClip::parse` falls back to strict Shift-JIS decoding and verifies all **6,628/6,628** `.mtn` files.
  - **`OP 1500` (47,451 calls)**: adds **4 new subcommands** (`15, 19, 22, 24`) alongside `2, 3, 4, 6, 7, 9, 12, 13, 14, 16, 20`; `sub=2` has `max_model_id = 56` (57 models), `max_tex_id = 113` (114 atlases), 0 mismatches.
- **Script Bytecode (`.obj`, 674/674 scripts, 99,708 instructions, 58 unique opcodes, all timestamps `2012/01/12`)**:
  - Uses **Gen 2.0 `OP 100`/`104` layout** `(u8 mode, i16 voice_id, i16 speaker_id, u32 char_len, [u16])`; `mode = 0` on all 21,096 `OP 100` instructions, 0 extra tails.
  - **`zz1.tmp` (674)**, **`zz2.tmp` (95 — all `OP 103`, slot counts 2..154)**, and **`zz3.tmp` (21,096 — exact 1:1 `OP 100` match)** verified 100%.
  - **674/674 companion voicepacks** (`<stem>.dat.gz`, 23 empty, 15,653 named `.wav.vol` entries).
  - **Real Entry Script**: **`_0011ess0`** (index `1`, title `"プロローグ"`); **`_0000Index`** (index `0`, title `"INDEX"`) is a developer jump menu containing 676 `OP 703` calls across scripts `1..672`.
  - **Speaker IDs**: `-1`=narration/other, `0`=夜空 (Yozora), `1`=星奈 (Sena), `2`=幸村 (Yukimura), `3`=理科 (Rika), `4`=小鳩 (Kobato), `5`=マリア (Maria), `6`=天馬 (Pegasus), `7`=小鷹 (Kodaka).
  - **New Inline Ruby Markup** (135 occurrences): `≪RUBY≫base≪RT COLOR=#FFFFFF≫reading≪/RUBY≫` (replaces Oreimo's `《base：reading》`).
  - **17 New Opcodes** (not present in Gen 1.1/2.0/2.0b/2.1, bringing `ALL_OPCODES` to 124): `226, 227, 229` (BG preload/dual-BG/FX), `1007, 1008, 1010–1017, 1019, 1026, 1027` (**Neighbor's Club Real-Time `AAA` group conversation**, where `OP 1010` is a branch jump-target table indexed directly by `OP 1013::option_idx` with timeout fallback `default_target`), and `1901` (`_tomo_aruaru` rank check writing local `L[997]`). Plus Gen 2.0c dialects on `OP 0` (6-word `(scope, id, op, rhs_scope, rhs_value, 0)` supporting local var copies), `OP 103` (`cond_count > 1`), `OP 1004` (Keyword notify), `OP 1005` (`MAP_SELECT` -> `map*.csv`), `OP 1800` (Flowmap node `0..441`), `OP 1900` (mode `(enable, mode_id)`), and `OP 602` (routes IDs `49..=199` to `se.awb`).
- **Game-Specific Subsystems & Data Tables**:
  - **Flowchart**: `main_resource.dat/main_resource_data.dat/flowmap.dat/map.dat` (65,460 B, byte-exact parser: **442 nodes** `0..=441` indexed 1:1 by `OP 1800` + **552 directed edges** `[(u16le from, u16le to); 552]`).
  - **Interactive Destination Maps**: `image_map.dat/csv.dat/map00.csv`..`map21.csv` (22 CSVs, 62 places) + `settings.txt` (triggered by `OP 1005`, jumping directly to `SET_PLACE::script_stem`).
  - **Block-Breaker Minigame**: `image_block.dat/` (480 assets incl. `block00.csv` with `SIGMA_UNIVERSE`, `SENA_BIGBALL`, `KOBATO_SHADOW`, 21 `hit*.txt` `32×33` masks, 92 `.hca`).
  - **CG Gallery**: `omake.dat/omake_cg.dat/data.dat/AlbumList.txt` (79 entries, Shift-JIS `#line`-prefixed CSV with negated signed CG/commentary IDs `0, -1, -2, ...` matching `comment.awb`'s 79 tracks).

---

## Verification Checklist

- [x] Fingerprint PSP UMD dump (`ULJS-00459`) and classify as **Gen 2.0c** in `docs/engine-versions.md`.
- [x] Verify `first.dat` (9 entries incl. `font_location.dat`, `vl_flg.txt.gz`, empty `voice.dat`), `INSDIR/RES.DAT` (14 containers incl. `dummy.dat`), `envpsp.dat`, and `USRDIR/font.dat`.
- [x] Verify all 2,175 `RES.DAT` + 24 `first.dat` GIMs (100% decode, 1,900 un-suffixed gzip) and 6 `font.dat` GIMs.
- [x] Verify all 5 `.awb` banks (mixed `CPK` + `AFS2`), 625 `RES.DAT` `.hca`, 26 `first.dat/systemse.dat` `.hca` (`v1.01/1.02/1.03`), and 9 `PSMF0015` `.pmf` cutscenes.
- [x] Verify all 57 `.moc` v9 models (57/57 clean EOF; document single `CG067.moc` `D_MOUTH_UN` orphan vertex quirk) and 6,628 `.mtn` files.
- [x] Disassemble and cross-reference all 674 `.obj` scripts (99,708 instructions, 58 opcodes, 17 new opcodes, `zz1`/`zz2`/`zz3` 100% verified, 674/674 voicepacks).
- [x] Phase 2/3 implementation (`ogw-vfs`, `ogw-live2d`, `ogw-script`, `ogw-engine`, `ogw-cli`, `ogw-desktop`, `ogw-android`) & Phase 4 full 7-ROM verification/regression suite.
