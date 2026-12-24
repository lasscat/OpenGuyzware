# Ano Hi Mita Hana no Namae o Bokutachi wa Mada Shiranai. (あの日見た花の名前を僕達はまだ知らない。)

- **Platform**: PlayStation Portable (PSP — Single UMD Disc)
- **Release Date**: August 30, 2012 (Japan)
- **Publisher**: 5pb. (MAGES.)
- **Known Game IDs**: `ULJM-06115` (Retail UMD — verified; `DISC_VERSION = 1.01`, `APP_VER = 01.00`, `PSP_SYSTEM_VER = 6.60`, `UMD_DATA.BIN = ULJM-06115|6DF1B6940E48070E|0001|G`)
- **EBOOT Module Name**: `anohana`
- **Engine Generation**: **`CpkAno`** *(5pb. `CRI CPK` + `CRILAYLA` + `ACB`/`AFS2` + `ANO*_CMD/MES` + swizzled `.PSP` + Sony `.GMO` 3D — verified and implemented in Milestone 11!)*
- **Fingerprint Status**: **100% Verified** against retail PSP UMD dump (`ULJM-06115`, 26 UMD files, `structure_sha256 = 9a98f50a98c732aca1c784fdb5d0ecf5bbbedd4f44d11e327e84183cd3191a89`, ISO size `802,553,856` B / `391,872` sectors, PVD creation `2012-03-14`).

> **Note:** Earlier estimates in `docs/engine-versions.md` grouped *Anohana* (Aug 2012, 5pb.) under "Other Expected Gen 2.1 Titles." Direct binary inspection proves this title uses a **completely different engine family**: **no `first.dat`, `RES.DAT`, `resource.dat`, `GPDA`, `seekmap`, `envpsp.dat`, `.obj`, `zz1–3.tmp`, Live2D `.moc`/`.mtn`, MotionPortrait `.mpb`/`.fmdl`/`.funi`, or `AFS`/`ADX`/`AHX` exist anywhere on the disc**. Supporting it in OpenGuyzware requires either a separate `5pb./Anohana` engine backend (CRI `CPK`/`CRILAYLA` + `ACB`/`AWB` + `ANO*_CMD/MES` + `ano3d` + `.PSP` + `.GMO` + `PGF`) or explicit out-of-scope classification.

---

## Verified `ogw-cli` Baseline

| Subcommand | Result on `ULJM-06115` |
| :--- | :--- |
| `ogw-cli info` | Succeeds — reports `Engine Generation: Unknown`, `Audio Middleware: CriAwbHca`, `Portrait Backend: Unknown`, `EBOOT Module: anohana`, all quirk flags `false`, lists 26 UMD files. |
| `ogw-cli fingerprint` | Succeeds — `known_catalog_title: null`, `pmf_count: 3`, `structure_sha256: 9a98f50a98c732aca1c784fdb5d0ecf5bbbedd4f44d11e327e84183cd3191a89`. |
| `ogw-cli seekmap` | Fails — `entry not found: PSP_GAME/USRDIR/first.dat`. |
| `ogw-cli verify --deep` | Fails — `entry not found: PSP_GAME/USRDIR/first.dat`. |
| `ogw-cli verify-scripts` | Fails — `VFS error: entry not found: PSP_GAME/USRDIR/first.dat`. |
| `ogw-cli verify-live2d` | Fails — `disc has no seekmap`. |
| `ogw-cli verify-motionportrait` | Fails — `disc has no seekmap`. |

---

## Verified UMD & Archive Layout

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `PSP_GAME/PARAM.SFO` | 560 B | `DISC_ID=ULJM06115`, `TITLE="あの日見た花の名前を僕達はまだ知らない。"`, `DISC_NUMBER=1`, `DISC_TOTAL=1`, `DISC_VERSION=1.01`, `APP_VER=01.00`, `CATEGORY=UG`, `REGION=32768`, `PARENTAL_LEVEL=5`, `PSP_SYSTEM_VER=6.60`, `HRKGMP_VER=19`, `USE_USB=0` |
| `PSP_GAME/ICON0.PNG`, `PIC1.PNG` | 16,594 B / 156,433 B | `144×80` and `480×272` 8-bit RGB (`ct=2`, non-interlaced); `INSDIR/ICON0.PNG` = 24,833 B, `INSDIR/PIC1.PNG` = 156,442 B (distinct hashes) |
| `PSP_GAME/SYSDIR/` | 3 files + `UPDATE/` | `BOOT.BIN` (2,090,917 B, **zero-filled**), `EBOOT.BIN` (2,091,264 B, `~PSP` encrypted ELF, module `anohana`), `OPNSSMP.BIN` (880 B), 6.60 `UPDATE/` (`DATA.BIN`, `EBOOT.BIN`, `PARAM.SFO`) |
| `PSP_GAME/INSDIR/GRAPH.DNS` | 35,026,144 B | Sony **`\x00PGD`** DRM-wrapped media-install mirror of `USRDIR/GRAPH.CPK` (`+539,016` B overhead = 16 B/1 KiB MAC + 152 B header/align). **Ignore**; read unencrypted `GRAPH.CPK`. |
| `PSP_GAME/INSDIR/SE.DNS` | 4,702,880 B | Sony **`\x00PGD`** DRM-wrapped media-install mirror of `USRDIR/SE.CPK` (`+72,496` B overhead = 16 B/1 KiB MAC + 144 B header/align). **Ignore**; read unencrypted `SE.CPK`. |
| `PSP_GAME/USRDIR/FONT00.PGF` | 1,041,296 B | Sony **`PGF0`** font (rev `2`, ver `6`, `hdr_sz=0x188`), **`DFMinchoP-W5` `Regular`**, `charmap_len=65,509`, `charptr_len=7,515` glyphs, `charmap_bpe=13`, `charptr_bpe=18`, 4-bit AA |
| `PSP_GAME/USRDIR/LIBFONT.PRX` | 20,688 B | `~SCE`/`~PSP` Sony `sceFont_Library` module (no `libpsmfplayer.prx` / `psmf.prx` on disc) |
| `PSP_GAME/USRDIR/SCRIPT.cpk` | 2,685,920 B | **CRI `CPK ` v7.1** (`CpkMode=1`, `Align=2048`, `Tvers="CPKFBSTD1.30.07, DLL3.00.07"`, unencrypted `@UTF` TOC+ETOC). **1,133 entries** (all `.dat`), **1,101 `CRILAYLA`-compressed**, 100% decompress cleanly. |
| `PSP_GAME/USRDIR/GRAPH.CPK` | 34,487,128 B | **CRI `CPK ` v7.1** (`CpkMode=1`, `Align=2048`, unencrypted `@UTF` TOC+ETOC). **860 entries** (`769` `.psp`, `73` `.gmo`, `18` `.gim`), **860/860 `CRILAYLA`-compressed**, 100% decompress cleanly. |
| `PSP_GAME/USRDIR/SE.CPK` | 4,630,384 B | **CRI `CPK ` v7.1** (`CpkMode=3` with **`GTOC`**, `Groups=225`, `Align=2048`, unencrypted `@UTF` TOC+ETOC+GTOC). **223 uncompressed `.hca`** (`ID 0..5` = `sys000..005_hca.hca`, `ID 6..222` = `se001..216_hca.hca`). |
| `PSP_GAME/USRDIR/BGM.acb` + `BGM.AWB` | 7,872 B / 33,650,780 B | Unencrypted `@UTF` **ACB** (`PSP Ver.1.03.00`, 32 cues `BGM001`–`BGM032`) + **`AFS2`** AWB (`ver=1`, `off_sz=4`, `id_sz=2`, `align=32`, `subkey=0x0000`, 32 tracks, contiguous IDs `0..31`). |
| `PSP_GAME/USRDIR/VOICE.acb` + `VOICE.AWB` | 1,664,416 B / 531,510,862 B | Unencrypted `@UTF` **ACB** (`PSP Ver.1.03.00`, **24,752** cues `AKI_0000`..`YTT_0345`) + **`AFS2`** AWB (`ver=1`, `off_sz=4`, `id_sz=2`, `align=32`, `subkey=0x0000`, 24,752 tracks, contiguous IDs `0..24751`). |
| `PSP_GAME/USRDIR/*.pmf` | 3 cutscenes | All **`PSMF0015`**, `480×272`, `stream_off=0x800`, video `0xE0 @0x82`, audio `0xBD @0x92`: `opening.pmf` (12,812,288 B, ~89.99 s), `ending.pmf` (13,174,784 B, ~92.03 s), `ending2.pmf` (13,182,976 B, ~92.03 s). |

### Missing / Absent Legacy Files
- No `SND0.AT3`, `envpsp.dat`, `font.dat`, `font_location.dat`, `first.dat`, `RES.DAT`/`resource.dat`, `seekmap`, `1flist.dir`/`3flist.dir`, `scriptname.txt`, `selist.txt`, `vl_flg.txt`, `loadscriptimage.csv`, `zz1/2/3.tmp`, or `dummy.dat`.
- Zero `GPDA` archives, zero `Live2D` (`.moc`/`.mtn`/`hit*.txt`), zero `MotionPortrait`/Guyzware 3D (`.mpb`/`MP_*.dat`/`.fmdl`/`.fskl`/`.fmot`/`.fgeo2`/`.funi`/`.btd`/`.tga`/`.pkg`), zero `AFS`/`ADX`/`AHX` audio.
- Note: **no `filename` trailing spaces**, **no un-suffixed gzip** — compression is exclusively **CRI `CRILAYLA`** (`0x10`-byte header + backward bit-stream + `0x100`-byte trailing raw header).

---

## Verified Graphics & 3D Assets (`GRAPH.CPK`, 860 / 860)

Every entry in `GRAPH.CPK` decompresses cleanly (`860/860`, `0` errors; `198,935,928` B total uncompressed). **533 / 533** unique `.PSP` filenames referenced by `ANO*_CMD.DAT` (`0x00FE` & `0x00EC`) resolve in `GRAPH.CPK` (**0 missing**).

### Asset Prefix Breakdown
- **`.psp` (769)**: `CHR*` (246), `BG*` (217), `EVE*` (131), `CUT*` (56), `SUB_TITLE_*` (50), `THUM_*` (12), `TODAY_BG_*` (9), `TODAY_*` (8), `END*` (6), `VOICE_*` (5), `LOGO_*` (3), `BGCOL_*` (2), `MEMORY_*` (2), `OPTION_*` (2), `OPTION_BG_*` (2), `ROOM_*` (2), `TITLE_*` (2), plus 1 each of `ADV_`, `CG_`, `COMMING_`, `CUTIN`, `EDLIST_`, `EMOTION_`, `END_`, `HOUSE_`, `MAP_`, `MAP_BG_`, `MUSIC_`, `OMAKE_`, `SAVE_`, `TITLE`.
- **`.gmo` (73)**: `menma.gmo` (1), `menma01..68.gmo` (67 motion clips), `bg3d_000..003.gmo` (4), `shadow.gmo` (1).
- **`.gim` (18)**: `face01.gim`..`face18.gim` (18 Menma 3D facial expression swap textures).

### Custom `.PSP` Texture Format (769 / 769)
- **Header (16 bytes)**: `u16le fmt`, `u16le width`, `u16le height`, `u16le id_or_hash`, `u32le 0xCDCDCDCD`, `u32le 0xCDCDCDCD` (**769/769** carry MSVC debug-heap `0xCDCDCDCD` sentinel padding at `0x08..0x0F`).
- **Layout**: `[16 B header][CLUT bytes][PSP 16×8-byte hardware-swizzled pixel data]`. Swizzle verified empirically via adjacent-pixel coherence on all 3 formats (e.g., `BG051_01_00.PSP`: linear `0.1484` → unswizzled `0.2145`; `CHR01_00_00_00.PSP`: `0.8251` → `0.8539`; `ADV_00.PSP`: `0.8715` → `0.8955`).

| `fmt` | Count | Dimensions (count) | CLUT | Pixel Format | Verified Evidence |
| :---: | :---: | :--- | :--- | :--- | :--- |
| `9` | 431 | `512×512` (427), `256×512` (3), `128×128` (1) | 512 B (`256×16-bit`) | `INDEX8` + **`RGBA5551`** | `256/256` CLUT entries have MSB `0x8000` set (e.g. `BG051_01_00.PSP`, `BG000_00_00.PSP`). |
| `11` | 305 | `256×512` (243), `128×128` (56), `512×512` (6) | 1,024 B (`256×32-bit`) | `INDEX8` + **`RGBA8888`** | `CHR01_00_00_00.PSP` index 0 = `00 ff 00 00` transparent key, `239/256` entries `alpha=0xFF`. |
| `3` | 33 | `512×512` (13), `512×256` (12), `256×512` (8) | none | 16-bit direct **`RGBA4444`** (`ABGR4444`) | `ADV_00.PSP` (`524,304` B) starts with `0x0FFF`, top-nibble histogram heavily concentrated at `0` (`174,984`), `11` (`38,558`), `15` (`37,235`). |

### Sony `.GIM` Textures (18 / 18)
- `face01.gim`..`face18.gim`: all `66,840` B, `MIG.00.1PSP`, **linear (`order=0`)**, `256×256`, `INDEX8` (`fmt=5`), `RGBA8888` CLUT (`fmt=3`, `256×1`).

### Sony `.GMO` 3D Models & Animations (73 / 73)
- All 73 begin with `OMG.00.1PSP\0\0\0\0\0`. Aggregate chunks: `73` `FILE`/`MODEL`, `7,992` `BONE`, `25` `PART`, `70` `MESH`, `68` `ARRAYS`, `18` `MATERIAL`/`LAYER`/`TEXTURE`, `69` `MOTION`, `7,795` `FCURVE`.
- **6 geometry models**:
  - `menma.gmo` (1,373,004 B): **146 bones**, 20 parts, 63 meshes, 12 materials/textures (**12 embedded `MIG.00.1PSP`**), **2 embedded motions** (`190` FCurves).
  - `bg3d_000.gmo` (537,724 B): 1 bone, 3 meshes, 2 textures (3D Secret Base / room backdrop).
  - `bg3d_001.gmo` (67,460 B), `bg3d_002.gmo` (67,460 B), `bg3d_003.gmo` (67,464 B): 1 bone, 1 mesh, 1 texture each.
  - `shadow.gmo` (66,356 B): 1 bone, 1 mesh, 1 texture.
- **67 motion-only files**: `menma01.gmo`..`menma68.gmo` (67 motion clips + 2 embedded in `menma.gmo` = 69 total `MOTION` chunks).

---

## Verified Audio & Video (25,007 / 25,007 HCA + 3 PMF)

**100.000% of audio streams on disc are unencrypted (`ciph = 0`) CRI HCA `0x0103` at `22,050 Hz`:**

| Bank / Archive | Container | Tracks | Channels | Looped | Notes |
| :--- | :--- | :---: | :---: | :---: | :--- |
| `USRDIR/BGM.AWB` + `BGM.acb` | `AFS2` + `@UTF` ACB | 32 | 2ch | **32 / 32** | `BGM001`–`BGM032`; **32/32** match `0x00FD` script refs (0 missing). |
| `USRDIR/SE.CPK` | `CPK ` (`CpkMode=3`, `GTOC`) | 223 | 1ch | 7 / 223 | Uncompressed `.hca`: `ID 0..5` = `sys000..005_hca.hca`, `ID 6..222` = `se001..216_hca.hca`. |
| `USRDIR/VOICE.AWB` + `VOICE.acb` | `AFS2` + `@UTF` ACB | 24,752 | 1ch | 0 / 24,752 | Largest prefixes: `JNT` (7,227), `MNM` (4,632), `TTD` (2,113), `NRK` (2,019), `ATM` (1,805), `TRK` (1,685), `YMN` (927), `YJN` (919), `YAT` (418), `YTR` (401), `YNR` (350), `YTT` (347), `STS` (331), `ILN` (267), `ATS` (228), `MNB` (200), `TUK` (146), `E` (138), `GOS` (134), `YMS` (116), `YST` (88), `HRN` (54), `AKI` (34), etc. (36 prefixes total). |

- **PMF cutscenes (3/3)**: All `PSMF0015`, `480×272`, video `0xE0 @0x82`, audio `0xBD @0x92`: `opening.pmf` (~89.99 s), `ending.pmf` (~92.03 s), `ending2.pmf` (~92.03 s).

---

## Verified Scripts & Game-Specific Data Tables (`SCRIPT.cpk`, 1,133 / 1,133)

Exact file breakdown of `SCRIPT.cpk`: **534** `ANO*_CMD.DAT` + **534** `ANO*_MES.DAT` + **1** `ANO00_00_00_00_KEY.DAT` + **6** `3d_start_*.dat` + **53** `ano3d_*.dat` + **5** `dat_*.dat` = **1,133**.

- **Story Grouping (534 `ANO*` pairs)**:
  - Main days/chapters: `ANO00_00` (62), `ANO00_01` (44), `ANO00_02` (46), `ANO00_03` (44), `ANO00_04` (40), `ANO00_05` (39), `ANO00_06` (39), `ANO00_07` (38), `ANO00_08` (24), `ANO00_09` (41) — 417 scripts.
  - Memory / "Kyou no Omoide" / keyword scenes: `ANO80_00_00_01..99` (99 scripts).
  - Endings / route epilogues: `ANO90_{02,03,04,05,06,53}_00_{00..02}` (18 scripts).
  - Entry/index script: `ANO00_00_00_00_CMD.DAT` (288 B, initializes flags via `0x00F3`, jumps via `0x00F6` to **`ANO00_00_01_01`**, `"永遠の夏"`).

### `ANO*_MES.DAT` Dialogue Table (534 / 534 — 100% Exact)
- **Fixed `144`-byte (`0x90`) records** = **3 lines × 48 bytes**, Shift-JIS (`cp932`), NUL-padded.
- **Total**: **27,519** records (11 empty files), `max_line_bytes = 48`, `non_zero_after_nul = 0`, **`cp932_decode_errs = 0`**.
- **Exact coverage**: **`27,471` (`0x00FA` dialogue) + `48` (`0x00F5` choice labels across 23 menus: 21×2 + 2×3) = `27,519` (0 out-of-bounds, 0 orphan records)**.

### `ANO*_CMD.DAT` Bytecode VM (534 / 534 — 209,261 Instructions, 0 Errors)
2-byte-aligned command stream headed by `(u8 sub, u8 opcode)` (35 `(sub, op)` pairs total). String operands are NUL-terminated CP932/ASCII padded with `0x00 0x00` words to 2-byte alignment:

| `(sub, op)` | Count | Len (B) | Role & Verified Schema |
| :--- | :---: | :---: | :--- |
| `0x00 0xE7` | 92,573 | var | Sprite control `(u16 slot, u16 sub, ...)`; `sub=0` (12 B, 17,566), `1` (16 B, 2), `2` (6 B, 2), `3` (8 B, 17,475), `4` (8 B, 4,832), `5` (8 B, 17,611), `9` (8 B, 17,609), `10` (8 B, 17,476) |
| `0x00 0xFA` | 27,471 | 4 | Display message `(u16 mes_idx)` → `ANO*_MES.DAT[mes_idx * 144]` (`oob = 0`) |
| `0x00 0xF8` | 27,470 | var | Set speaker name (CP932 string; **63 unique**: `仁太` 7,742, `めんま` 5,218, `鉄道` 2,132, `鳴子` 2,047, `集` 1,844, `知利子` 1,738, `じんたん` 1,686, ...) |
| `0x00 0xFB` | 26,152 | var | Play voice cue (ASCII; **22,094 unique**, **22,086/22,094** in `VOICE.acb`; 8 missing: `ATM_1069`, `JNT_5555_B`, `NARK_0159_B`, `NRK_0071_B`, `NRK_0117_B`, `NRK_0204_B`, `NRK_0895_B`, `NRK_1116_B`) |
| `0x00 0xF2` | 6,494 | 4 or 6 | Fade / transition `(u16 sub, [u16 frames])`; `sub ∈ {0,1,2,3,5,6}` (`sub=6` is 4 B) |
| `0x00 0xFE` | 6,354 | var | Load sprite `(u16 slot, ASCII .PSP filename)` |
| `0x00 0xF9` | 3,694 | 4 | Dialogue window / speaker mode `(u8 a, u8 b)` |
| `0x00 0xF7` | 3,626 | 4 | Wait `(u16 frames)` |
| `0x01/02/03 0xFC` | 2,774 | 8 | Play SE `(u16 mode, u16 delay, u16 se_cpk_id)`; **206 unique IDs `6..223`** (`se001..216`; only `223` dangling in `ANO00_00_04_{31,51}`) |
| `0x00 0xEC` | 2,390 | var or 4 | Load BG / special graphic `(u16 sub, [ASCII .PSP])`; `sub=0` (2,231), `2` (12), `3` (147) |
| `0x00 0xD9` | 2,271 | 2 | Clear / reset sprites |
| `0x00 0xDB` | 1,598 | 4 | Sprite/layer toggle `(u16 arg)` |
| `0x10 0xFC` / `0x30 0xFC` | 1,126 | 4 / 6 | Stop / fade SE channel |
| `0x00 0xFD` / `0x10 0xFD` | 1,927 | var / 4 | Play BGM (`BGM001`–`BGM032`, **32/32** match `BGM.acb`) / stop BGM |
| `0x00 0xFF` | 681 | 8 | Scene header `(u16 unk, u16 chapter_scene, u16 sub)` |
| `0x00 0xF3` | 518 | 12 | Flag / variable assignment |
| `0x00 0xDF` | 413 | 4 | Time-of-day / header arg `(u16 arg)` |
| `0x00 0xE1` | 406 | var | Scene title (CP932 string) |
| `0x00 0xF6` | 401 | 8 | Jump to next script `(u16 pad, u16 chap_scene_hi, u16 sub_lo)` |
| `0x00 0xDD` | 207 | 12 | Unlock keyword / "Kyou no Omoide" / diary entry |
| `0x00 0xF4` | 198 | 18 | Conditional branch (`if` flag op target) |
| `0x00 0xDC` | 117 | 2 | Return from `ANO80` memory scene |
| `0x00 0xE4` | 92 | 6 | Memory / event trigger `(u16 a, u16 b)` |
| `0x00 0xD8` | 84 | 2 | Transition/chapter marker |
| `0x00 0xF1` | 73 | `6+6n` | Keyword / map multi-way branch (`n` 6-byte targets) |
| `0x00 0xE0` / `0x00 0xF0` | 37 / 37 | 4 | Paired scene-end / mode toggles |
| `0x00 0xED` | 35 | 8 | Screen shake `(u16 dur, u16 amp_x, u16 amp_y)` |
| `0x00 0xF5` | 23 | `4+8n[+8]` | Choice menu (`n` × `(u16 pad, u32 target, u16 mes_idx)` + optional `00 FF` 8 B trailer; 21×2-way + 2×3-way = **48 choices**) |
| `0x00 0xEA` / `0x00 0xE2` | 12 / 7 | 2 / 4 | Ending / script terminator |

### 3D Choreography Scripts (`3d_start_*.dat` + `ano3d_*.dat`, 59 / 59)
- **59/59** share a 20-byte header `(u32le total_size, u32le header_size=0x14, u32le tbl1_off, u32le tbl2_off, u32le tbl3_off)` with `total_size == file_len`.
- ASCII-opcode bytecode (`P, S, U, ^, T, c, d, g, i, k, l, p, t, [, \, a`) driving the 3D Menma `.gmo` scene (`3d_start_perform.dat` dispatches `3d_start_act00..04.dat`).
- **1,961 / 1,961 (100%)** voice cue strings extracted from `ano3d_*.dat` resolve in `VOICE.acb` (0 missing).

### Game-Specific Data Tables (`dat_*.dat` + `KEY.DAT`)
- **`ANO00_00_00_00_KEY.DAT`** (4,560 B = `95 × 48` B): 95 fixed-stride Shift-JIS keyword strings (`うんてい`, `あの頃の夏`, ..., `シール`).
- **`dat_key.dat`** (980 B) & **`dat_key_doc.dat`** (9,446 B): 95 NUL-delimited Shift-JIS keyword titles + descriptions (terminated by `0xFFFF`; `dat_key.dat` carries 1 leftover trailing `"二番"` entry + `0xFFFF`).
- **`dat_key_flag.dat`** (190 B = `95 × u16le`): exact bijection/permutation of **`0..94`** mapping keyword display order to flag IDs.
- **`dat_map.dat`** (3,492 B): Chichibu interactive map pin coordinate records (4-byte header + variable groups of 10-byte `(u16 slot, u16 x, u16 y, u16 loc_id, u16 icon_type)` pins).
- **`dat_uv.dat`** (1,260 B = `45 × 28` B): 45 character sprite overlay UV records of 14 × `u16le` (`tex_id`, `mouth_rect[4]`, `mouth_dst[2]`, `eye_rect[4]`, `eye_dst[2]`, `layout_flag ∈ {0, 1, 2}`), matching 246/246 `CHR*.PSP` portraits (3 atlas layouts: 256×288 body + 4×3 eye/mouth grids, 224×288 body + 4×3 eyes + 1×12 vertical mouth strip, and 224×288 body + 3×4 `[blink, expr]` eyes + 1×12 mouth strip).
- **Milestone 13–14 Verified Accuracy Quirks (534/534 All-Scripts Audit: 0E / 0H / 0M)**:
  - **`.PSP` Full-Screen Cropping**: `512×512` full-screen textures (`BG`, `EVE`, `SUB`, `END`, `LOG`, `MEM`, `OMA`, `TITLE_0`, `TODAY_BG`, `HOME`, `MAP_BG`, `EMOTION`) crop to their left-aligned `480×272` content rect to remove right/bottom `#00FF00` padding.
  - **`ANO` Jump & Label Resolution (100% across 534 scripts)**: `(0x00, 0xFF)` defines 6-byte label anchors referenced by `0x00F5` (48/48), `0x00F4` (198/198), `0x00F1` (154/154), and **intra-script `0x00F6`** unconditional jumps (checked against local `(0x00, 0xFF)` labels before falling back to cross-script `ANO{k0:02X}_{k1:02X}_{k2:02X}_{k3:02X}` stems, eliminating self-restart loops in `ANO00_02_09_42` and `ANO00_00_02_42`). `0x00E7`/`0x00F9`/`0x00DB`/`0x00DF`/`0x00D8`/`0x00E0`/`0x00E4`/`0x00F0` are fully lowered, `SE.CPK` routes via `find_by_id`, staged offscreen slide-in/slide-out sprite tweens (`x=728..752`) and unrecorded silence-only ellipsis voice cues (`ATM_1069`) are handled cleanly (0 errors, 0 high-confidence, and 0 medium-confidence findings across 534/534 scripts / 62,174 yields).

---

## Recommendations for OpenGuyzware

1. **Reclassify in `docs/engine-versions.md`**: Remove *Anohana* (`ULJM-06115`) from "Other Expected Gen 2.1 Titles" and note it as a distinct **5pb. `CPK`/`CRILAYLA` + `ANO` + `.PSP` + `.GMO`** engine (non-GPDA).
2. **Catalog/Detection (`ogw-vfs`)**: Do **not** force `ULJM-06115` into `EngineGeneration::Gen21`. Either add an explicit `EngineGeneration::Unsupported5pbCpk` / `Anohana` stub variant (detectable via `USRDIR/SCRIPT.cpk` + `USRDIR/GRAPH.CPK` + `USRDIR/SE.CPK` + `INSDIR/*.DNS`) so `scan-library` identifies the title cleanly instead of `Unknown`, or implement a dedicated backend milestone.
3. **If full playback support is planned later (separate milestone)**:
   - `ogw-vfs`: Add CRI `CPK ` reader (`Toc`/`Etoc`/`Gtoc`) + **`CRILAYLA`** decompressor + ignore `INSDIR/*.DNS` (`\x00PGD`).
   - `ogw-audio`: Already supports `AFS2` + unencrypted `HCA 0x0103`; add `@UTF` `.acb` cue-name table lookup (`BGM.acb`, `VOICE.acb`) and `SE.CPK` ID lookup (`0..222`).
   - `ogw-gfx`: Add `.PSP` texture decoder (`16` B header, `fmt ∈ {3: RGBA4444, 9: INDEX8+RGBA5551, 11: INDEX8+RGBA8888}`, PSP 16×8-byte unswizzle), `PGF0` font reader (`FONT00.PGF`), and linear `order=0` `.gim` support (already supported).
   - `ogw-script`: Add separate `ANO*_CMD.DAT` / `ANO*_MES.DAT` (`3×48` B CP932) VM + `dat_key*`/`dat_map`/`dat_uv` loaders.
   - 3D scene mode: Add Sony `OMG.00.1PSP` (`.gmo`) parser/renderer + `ano3d_*.dat` VM for the interactive 3D Menma segments.

---

## Verification Checklist

- [x] Verify ISO9660 tree (26 files), `PARAM.SFO`, `UMD_DATA.BIN`, icons/pics, zeroed `BOOT.BIN`, `~PSP` `EBOOT.BIN` (`anohana`), `LIBFONT.PRX`, and `FONT00.PGF` (`DFMinchoP-W5`).
- [x] Confirm `INSDIR/GRAPH.DNS` & `SE.DNS` are Sony `\x00PGD` mirrors of `USRDIR/GRAPH.CPK` & `SE.CPK`.
- [x] Confirm **0** GPDA, `seekmap`, `envpsp`, `.obj`, Live2D, MotionPortrait, `.funi`, or `AFS`/`ADX`/`AHX` files exist on disc.
- [x] Decompress and inspect **100%** of `SCRIPT.cpk` (`1,133/1,133`), `GRAPH.CPK` (`860/860`), and `SE.CPK` (`223/223`).
- [x] Verify **100%** of `.PSP` textures (`769/769`, swizzle & CLUT formats), `.GMO` models/clips (`73/73`), and `.GIM` face textures (`18/18`).
- [x] Verify **100%** of HCA audio (`25,007/25,007`: `BGM.AWB` 32, `SE.CPK` 223, `VOICE.AWB` 24,752; all `0x0103`, `22,050 Hz`, `ciph=0`), `BGM.acb`/`VOICE.acb`, and 3 `PSMF0015` `.pmf` cutscenes.
- [x] Parse **100%** of `ANO*_CMD.DAT` (`534/534`, `209,261` insns, `0` errors), `ANO*_MES.DAT` (`534/534`, `27,519` msgs, `0` CP932 errors), `3d_start_*`/`ano3d_*` headers (`59/59`), and cross-reference GFX (`533/533`), BGM (`32/32`), SE (`205/206`), Voice (`22,086/22,094` + `1,961/1,961` 3D), and `MES` (`27,471 + 48 = 27,519`).
- [x] Milestone 11 implementation & verification: `EngineGeneration::CpkAno` + `CpkArchive`/`CRILAYLA` (`ogw-vfs`), `AcbCueTable` (`ogw-audio`), `decode_psp_tex`/`PgfFontHeader` (`ogw-gfx`), `GmoFile` (`ogw-motionportrait`), `ano_vm` (`ogw-script`), playable runtime (`ogw-engine`/`ogw-desktop`/`ogw-android`), and `ogw-cli` `verify --deep` / `verify-scripts` / `verify-motionportrait` / `scene-smoke` / `dump-translations` + `verify-translations` (523/534 files, 27,900 entries, 0 errors).
