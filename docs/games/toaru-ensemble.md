# Toaru Majutsu to Kagaku no Ensemble (とある魔術と科学の群奏活劇)

- **Platform**: PlayStation Portable (PSP — Single UMD Disc)
- **Release Date**: February 21, 2013 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `NPJH-50700` (Retail UMD — **verified**; `DISC_VERSION = 1.00`, `APP_VER = 01.00`, `PSP_SYSTEM_VER = 6.60`, `UMD_DATA.BIN = NPJH-50700|52E86BF46629EA7D|0001|G`)
  - > **Catalog Discrepancy:** Both `docs/engine-versions.md` and `crates/ogw-engine/src/profile.rs` previously listed **`NPJH-50694`**; direct binary inspection of the retail ISO proves **`NPJH-50700`**.
- **EBOOT Module Name**: `toaru`
- **Engine Generation**: **`CpkSsb`** *(CRI `CPK ` + POSIX `.tar` + `.ssb` 32-bit stack VM + `.lbd` Live2D v9 + `.sup` TLV sprites + `TMK\0`/`TKM\0` — verified and implemented in Milestone 11!)*
- **Fingerprint Status**: **100% Verified** against retail PSP UMD dump (`NPJH-50700`, 20 UMD files, `structure_sha256 = 289cb96283aff633368d621a287728a8f0168462699287688c69c90e981f0459`).

> **Note:** Prior estimates in `docs/engine-versions.md` classified *Toaru Majutsu to Kagaku no Ensemble* as **Gen 2.2** ("expected to match Gen 2.1 with minor opcode/Live2D updates"). Direct binary inspection **refutes** that assumption: there is **no** `first.dat`, **no** `RES.DAT`, **no** `resource.dat`, **no** `seekmap`, **no** `envpsp.dat`, **no** `font.dat`/`font_location.dat`, **no** GPDA containers, and **no** `.obj` scripts anywhere on the disc. Instead, the game uses **CRI `CPK ` archives** (`DATA.cpk`, `STRM.cpk`), **POSIX `.tar` UI bundles**, **`.ssb` 32-bit stack-VM scripts**, **`.lbd` Live2D v9 bundles**, and **`.sup` TLV sprite containers**.

---

## `ogw-cli` Baseline Results (Current Build)

| Command | Result |
| :--- | :--- |
| `ogw-cli info` | Succeeds — lists 20 UMD files, `DISC_ID=NPJH-50700`, `EBOOT Module: toaru`, `Engine Generation: Unknown`, `Audio Middleware: Unknown`, `Portrait Backend: Unknown` |
| `ogw-cli fingerprint` | Succeeds — `known_catalog_title: null`, `pmf_count: 2`, `first_dat: null`, `seekmap: null`, `zz_tables: null`, `structure_sha256: 289cb96283aff633368d621a287728a8f0168462699287688c69c90e981f0459` |
| `ogw-cli seekmap` | Fails (`exit 1`): `entry not found: PSP_GAME/USRDIR/first.dat` |
| `ogw-cli gpda-list` | Fails (`exit 1`): `invalid GPDA archive: expected GPDA magic, got [00, 00, 00, 00]` |
| `ogw-cli verify --deep` | Fails (`exit 1`): `entry not found: PSP_GAME/USRDIR/first.dat` |
| `ogw-cli verify-scripts` | Fails (`exit 1`): `VFS error: entry not found: PSP_GAME/USRDIR/first.dat` |
| `ogw-cli verify-live2d` | Fails (`exit 1`): `disc has no seekmap` |
| `ogw-cli verify-motionportrait` | Fails (`exit 1`): `disc has no seekmap` |

---

## Verified UMD & Archive Layout

Total ISO size: **1,152,647,168 B** (`20` files total; no loose data/sound directories).

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `UMD_DATA.BIN` | 48 B | `NPJH-50700\|52E86BF46629EA7D\|0001\|G` (null-padded to 48 B) |
| `PSP_GAME/PARAM.SFO` | 560 B | `ver=0x0101`, `DISC_ID=NPJH50700`, `TITLE="とある魔術と科学の群奏活劇"`, `DISC_NUMBER=1`, `DISC_TOTAL=1`, `DISC_VERSION=1.00`, `APP_VER=01.00`, `PSP_SYSTEM_VER=6.60`, `CATEGORY=UG`, `BOOTABLE=1`, `REGION=32768`, `PARENTAL_LEVEL=5`, `HRKGMP_VER=19`, `USE_USB=0` |
| `PSP_GAME/ICON0.PNG`, `PIC1.PNG` | 10,269 B / 91,242 B | `144×80` & `480×272` 8-bit RGB (`ct=2`); sha256 prefixes `eb594b3abed62f2b` / `05325c550aa98f4e` |
| `PSP_GAME/INSDIR/ICON0.PNG`, `PIC1.PNG` | 10,512 B / 91,242 B | `144×80` (`6b25932f9ea32520`) & `480×272` (identical `PIC1.PNG`) |
| `PSP_GAME/SND0.AT3` | *(absent)* | No XMB background audio |
| `PSP_GAME/SYSDIR/` | 3 files + 6.60 `UPDATE/` | `BOOT.BIN` (2,162,744 B, **zero-filled**), `EBOOT.BIN` (2,163,088 B, `~PSP` encrypted, module `toaru`), `OPNSSMP.BIN` (880 B, `~PSP`), `UPDATE/{DATA.BIN,EBOOT.BIN,PARAM.SFO}` (PSP FW 6.60) |
| `PSP_GAME/INSDIR/INSDATA.DNS` | 201,232,272 B | `\x00PGD` (`u32[1]=1, u32[2]=1, u32[3]=0`) encrypted Media Install image; **+3,096,040 B** vs `DATA.cpk` |
| `PSP_GAME/INSDIR/INSSTRM.DNS` | 301,126,848 B | `\x00PGD` (`u32[1]=1, u32[2]=1, u32[3]=0`) encrypted Media Install image; **+4,632,872 B** vs `STRM.cpk` |
| `PSP_GAME/USRDIR/DATA.cpk` | 198,136,232 B | **Unencrypted CRI `CPK ` v7.1** (`CPKFBSTD1.30.07, DLL3.00.07`, align `2048`, `TocOffset=0x800`, `ContentOffset=0x12000`, `EtocOffset=0xbcf2000`), **1,574 flat root entries**, **0 compressed** (`FileSize == ExtractSize`), `DirName=""` |
| `PSP_GAME/USRDIR/STRM.cpk` | 296,493,976 B | **Unencrypted CRI `CPK ` v7.1** (`CPKFBSTD1.30.07, DLL3.00.07`, align `2048`, `TocOffset=0x800`, `ContentOffset=0x5b800`, `EtocOffset=0x11ab3000`), **7,780 flat root entries**, **0 compressed** |
| `PSP_GAME/USRDIR/ToaruOP.pmf` | 12,972,032 B | `PSMF0015`, `480×272`, `stream_off=0x800`, `stream_sz=0xc5e800`, video `0xE0`, audio `0xBD @0x92`, duration **92.55 s** (`0x7f1bf8` / 90 kHz) |
| `PSP_GAME/USRDIR/ToaruED.pmf` | 28,678,144 B | `PSMF0015`, `480×272`, `stream_off=0x800`, `stream_sz=0x1b59000`, video `0xE0`, audio `0xBD @0x92`, duration **203.57 s** (`0x1178f3d` / 90 kHz) |
| `PSP_GAME/USRDIR/*.prx` | 2 modules | `libpsmfplayer.prx` (26,560 B), `psmf.prx` (6,832 B); **no** `libfont.prx` |

---

## `DATA.cpk` Contents (1,574 Entries — 100% Accounted For)

Every entry sits flat at root (`DirName = ""`), uncompressed, and unencrypted.

| Extension | Count | Total Bytes | Format & Notes |
| :--- | ---: | ---: | :--- |
| `.sup` | 983 | 119,946,460 B | TLV stand-up sprite wrapper around 1 `MIG.00.1PSP` GIM + eye/mouth animations |
| `.gim` | 347 | 51,190,496 B | Raw `MIG.00.1PSP` (no gzip!): `BG` (194), `CG` (97), `common` (21), `RN` (15), `EF` (4), `logo` (4), `sns` (4), `SYS` (2), `status` (2), `CESA` (1), `map` (1), `monitoring` (1), `music` (1) |
| `.ssb` | 220 | 6,830,836 B | 32-bit stack-VM scenario scripts (`D1_*`..`D4_*`) |
| `.lbd` | 10 | 11,475,936 B | Live2D 1.x (`moc\x09`) character bundles (10 `.moc`, 180 `.mtn`, 22 `.gim`) |
| `.tar` | 8 | 3,778,560 B | Standard POSIX tar UI/font bundles (48 `.gim`, 2 `.fnt`, 3 `.PNG`) |
| `.dat` | 2 | 2,667,840 B | `MapData.dat` (`TMK\0`, 13,728 B) & `MAP_PARTS.dat` (`TKM\0`, 2,654,112 B, 119 `.gim`) |
| `.sbd` | 2 | 492,128 B | `sns_rn12.sbd` (261,424 B) & `sns_rn14.sbd` (230,704 B) — scrollable timeline strips |
| `.awb` | 1 | 726,650 B | `systemSE.awb` (`AFS2` v1, 25 tracks: 24 ADX v4 + 1 HCA `0x0200`) |
| `.bin` | 1 | 5,802 B | `albumData.bin` (99 gallery entries: OP, ED, 97 CGs) |

### Key Container & Config Formats

1. **POSIX `.tar` Bundles (8 archives, 53 members total)**:
   - `ALBUM_RESOURCE.TAR` (1,064,960 B, 4 `.gim`): `album_parts.gim`, `album_thumb_000..002.gim`
   - `COMMON_RESOURCE.TAR` (266,240 B, 6 `.gim`): `common_message.gim`, `common_select.gim`, `status_parts.gim`, `status_face_icon.gim`, `map_chara_name.gim`, `monitoring_info.gim`
   - `EXTRA_MENU_RESOURCE.TAR` (317,440 B, 6 `.gim`): `extra_icon.gim`, `extra_key_help.gim`, `extra_help.gim`, `extra_title.gim`, `pause_cloud.gim`, `pause_bar.gim`
   - `FONT.TAR` (624,640 B, 2 `.fnt`):
     - `DFHeiSeiGothicW5Font08.fnt` (46,672 B): 16-byte header `(u16 w=8, u16 h=8, u16 bpp=4, u16 stride=32, u16 hdr_sz=16, u16 pad=0, u32 data_sz=46672)` + `46,656 B` (`1,458` raw 4bpp glyph bitmaps)
     - `DFHeiSeiGothicW5Font16.fnt` (569,488 B): 16-byte header `(u16 w=16, u16 h=16, u16 bpp=2, u16 stride=64, u16 hdr_sz=16, u16 pad=0, u32 data_sz=569488)` + `569,472 B` (`8,898` raw 2bpp glyph bitmaps)
   - `MONITORING_RESOURCE.TAR` (593,920 B, 15 `.gim`): `monitoring_select.gim`, `monitoring_thumb_000.gim`, `common_tutorial.gim`, plus 12 thumbnail icons (`D1_1400_FUG`, `D1_2200_HBK`, `D1_2300_FUG`, `D2_1700_FUG`, `D2_1700_LAS`, `D2_1800_HBK`, `D2_2200_FUG`, `D2_2300_FUG`, `D3_1100_SIS`, `D3_1400_ACC`, `D3_1500_FUG`, `D3_1700_HBK`)
   - `PAUSE_MENU_RESOURCE.TAR` (440,320 B, 12 `.gim`): `pause_{icon,key_help,cloud,bar,help,title}.gim`, `option_{cursor_change,cursor_scroll,gauge,help,setting}.gim`, `backlog_parts.gim`
   - `RSROOT.TAR` (71,680 B, 3 `.gim` + 3 `.PNG`): `common_autosave_icon.gim`, `common_dialog.gim`, `loading_parts.gim`, `ICON0.PNG`, `ICON0_.PNG`, `ICON0P.PNG`
   - `TITLE_RESOURCE.TAR` (399,360 B, 2 `.gim`): `title_bg.gim`, `title_parts.gim`

2. **`albumData.bin` (5,802 B — CG & Movie Gallery Table)**:
   - **99 × 24-byte `type=0` records** (`0x0000..0x0948`): `(u32 type=0, u32 len=24, u32 unlock_flag, u32 id, u32 flag_b, u32 flag_c)`
   - **1 × `type=1` string table** (`0x0948..0x16aa`, `len=3,426 B`, exact EOF): `(u32 type=1, u32 len, u32 offsets[198])` + Shift-JIS null-terminated `(title, filename)` pairs:
     - `0`: `("オープニング", "ToaruOP.pmf")`
     - `1`: `("エンディング", "ToaruED.pmf")`
     - `2..98`: **97 CG entries** (`"CG01.gim"`..`"CG80.gim"`, exact 1:1 match with the 97 `CG*.gim` files in `DATA.cpk`)

3. **`MapData.dat` (`TMK\0`, 13,728 B — Scenario / Timeline Chart)**:
   - Header: `(b"TMK\x00", u32 count=148, u32 sizes_off=0x10, u32 offsets_off=0x260)`
   - Followed by `u32 sizes[148]` and `u32 offsets[148]`.
   - Each record: `(u32 tag=0x0f, char[28] ssb_filename, u32 idx, u32 hour, u32 flags, cstr sjis_title, cstr utf8_title)`.
   - All **148/148 `.ssb` filenames exist** in `DATA.cpk`: `D1` (56), `D2` (48), `D3` (44). Record `147` is `D1_0700_PAN.ssb` (`"デバッグ"`).

4. **`MAP_PARTS.dat` (`TKM\0`, 2,654,112 B — Map Icon/Texture Pack)**:
   - Header: `(b"TKM\x00", u32 count=119, u32 names_off=0x20, u32 sizes_off=0x970, u32 offsets_off=0xb50)`
   - Comma-separated ASCII filename list (`common_tutorial.gim,map_bg_icon_001.gim,...`), `u32 sizes[119]`, `u32 offsets[119]` (absolute byte offsets), and 119 `MIG.00.1PSP` textures.

5. **`.sbd` Scrollable Timeline Strips (2 files: `sns_rn12.sbd`, `sns_rn14.sbd`)**:
   - Header: `(u32=0, u32 gim_hdr_off=0x50, u32 count)` (`17` / `15`), `i32[count]` descending scroll anchor Y offsets, 16-byte texture header `(u32=1, u32 total, u32 gim_sz, u32=0)`, then a tall `INDEX8` `MIG.00.1PSP` (`256×1009` / `256×890`).

---

## Graphics Audit (1,521 GIM Textures — 100% Verified, 0 Errors)

**Zero un-suffixed gzip**, **zero `.tga`/`.pkg`/`.btd`/`.fmdl`/`.mpb`**. Every single texture in the ISO is raw `MIG.00.1PSP` with **hardware swizzling (`order=1`)**:

| Source | Count | Pixel Formats (`order=1`) | Common Dimensions | Errors |
| :--- | ---: | :--- | :--- | ---: |
| `DATA.cpk/*.gim` | 347 | `INDEX8`+`RGBA8888` (339), `RGBA8888` (5), `INDEX4`+`RGBA5650` (2), `INDEX4`+`RGBA8888` (1) | `512×304` (278), `256×256` (19), `480×272` (14), `64×64` (14) | 0 |
| `DATA.cpk/*.tar` | 48 | `INDEX8`+`RGBA8888` (27), `INDEX4`+`RGBA8888` (21) | UI sheets | 0 |
| `DATA.cpk/*.sup` | 983 | `INDEX8`+`RGBA8888` (983) | `256×512` (636), `128×512` (236), `512×512` (62), `256×256` (49) | 0 |
| `DATA.cpk/*.lbd` | 22 | `INDEX8`+`RGBA8888` (22) | `512×512` (22) | 0 |
| `MAP_PARTS.dat` (`TKM\0`) | 119 | `INDEX8` (112), `INDEX4` (7) | Map tiles & icons | 0 |
| `sns_rn*.sbd` | 2 | `INDEX8`+`RGBA8888` (2) | `256×1009` (1), `256×890` (1) | 0 |
| **Total** | **1,521** | **1,485 `INDEX8`, 31 `INDEX4`, 5 `RGBA8888`** | — | **0** |

### `.sup` Stand-Up Picture Container (983 Files)
Header (20 bytes before `MIG.00.1PSP`):
- `0x00`: `u32 type = 0`
- `0x04`: `u32 total_size` (`== file.len()` on all 983/983 files)
- `0x08`: `f32 scale = 1.0` (all 983/983)
- `0x0c`: `u32 tex_type = 1` (all 983/983)
- `0x10`: `u32 tex_chunk_size` (includes 8-byte tag+size + `MIG.00.1PSP`)
- After texture: TLV sub-chunks defining canvas/crop rect (`type=0`), sub-rects (`type=3`, 28 B), and named frame animations (`type=5` `"eye"`, `type=4` `"speak"`/`"close"`, using `0xfe`-padded 32-byte ASCII names + `type=6`/`7` frame entries).

---

## Audio & Video Audit (`STRM.cpk` + `systemSE.awb` + PMF)

**100% unencrypted (`ciph=0` on all 7,560 HCAs; non-encrypted ADX v4 flags=0).** Note the **major HCA version bump**: *Toaru Ensemble* uses **HCA `0x0200` (`comp`)**, whereas *Haganai* (`ULJS-00459`) used HCA `0x0103` (`dec\0`, plus `0x0101`/`0x0102` in `systemse.dat`).

| Bank / File | Container | Tracks | Codec / Version | Sample Rate / Channels | Loop Flags |
| :--- | :--- | ---: | :--- | :--- | :--- |
| `DATA.cpk/systemSE.awb` | **`AFS2` v1** (`off_sz=4, id_sz=2, align=32`) | 25 | 24× **ADX v4** (`enc=3`) + 1× **HCA `0x0200`** (`ciph=0`) | ADX: 16 kHz (21×2ch, 3×1ch); HCA: 22.05 kHz 1ch | 0/25 looped |
| `STRM.cpk` (`BGM01..18.adx`) | Flat **`CPK `** | 18 | **ADX v4** (`enc=3`) | 22,050 Hz, 2ch | **15/18 looped** (`BGM01`, `BGM02`, +1 unlooped) |
| `STRM.cpk` (`se*.adx`) | Flat **`CPK `** | 203 | **ADX v4** (`enc=3`) | 16,000 Hz (146×1ch, 57×2ch) | 3/203 looped (2×2ch, 1×1ch) |
| `STRM.cpk` (`V_*.hca`, `GAYA-01/02.hca`) | Flat **`CPK `** | 7,559 | **HCA `0x0200`** (`ciph=0`, unmasked) | 22,050 Hz, 1ch | 0/7,559 looped |
| `USRDIR/Toaru{OP,ED}.pmf` | `PSMF0015` | 2 | Video `0xE0` + Audio `0xBD @0x92` | `480×272` | OP 92.55 s, ED 203.57 s |

- **7,557** voice lines (`V_<scene>_<char>_<num>.hca`, 184 unique scene prefixes) + **2** ambience loops (`GAYA-01.hca`, `GAYA-02.hca`).
- `ogw-audio` already documents support for HCA `0x0200` (`comp`) and ADX v4 loop header offset `0x24..0x28` — **no cipher keys needed**.

---

## Live2D 1.x `.lbd` Bundles (10 Models, 180 Motions, 22 Atlases)

**Zero MotionPortrait / 3D assets** (confirmed 0 `.mpb`, `.fmdl`, `.funi`, `.fskl`, `.fmot`, `.fgeo2` anywhere on disc). All **10/10** Live2D character models live inside `.lbd` bundles in `DATA.cpk` (and **10/10** are referenced by `.ssb` scripts):

### `.lbd` Container Schema (10/10 Exact EOF Match)
- `0x00`: `u32 version = 8`, `u32 first_chunk_off`
- `0x08..first_chunk_off`: null-terminated ASCII motion name list (`mot01A`..`mot02G`, listed twice) + Live2D `PARAM_*` ID list (**31 unique `PARAM_*` IDs**, incl. `PARAM_GOHAN`, `PARAM_GUHEHE`, `PARAM_HUKOU`, `PARAM_NAKI2`, `PARAM_TERE`, `PARAM_WANSHO`)
- Chunk stream (`pos += chunk_len`, 16-byte header `(u32 type, u32 chunk_len, u32 param_a, u32 param_b)`):
  - `type = 0` (**10**): raw Live2D 1.x `.moc` (`moc\x09`, `ver_bytes = 81 08 81 09`, `param_a = exact_moc_len`, **10/10 end cleanly with `0x88888888`**)
  - `type = 1` (**22**): raw `512×512` `INDEX8` `RGBA8888` `MIG.00.1PSP` texture atlas (`param_a = exact_gim_len`)
  - `type = 2` (**180**): `# Live2D Animator Motion Data` (`.mtn`, **180/180 valid UTF-8**, 0 Shift-JIS errors; 120 declare `$fps=30`)
  - `type = 3` (**179**), `4` (**10**), `5` (**170**, `param_a = f32 1.0`), `6` (**10**, 16 B flag), `7` (**2**, 16 B variant flag on `*_no_wanshou_model.lbd` only)

| Bundle | Size | `.moc` Bytes | `.mtn` | `.gim` (512×512) | Notes |
| :--- | ---: | ---: | ---: | ---: | :--- |
| `index_model.lbd` | 1,054,704 B | 291,820 | 14 | 2 | Index (`PARAM_GOHAN`) |
| `kanzaki_model.lbd` | 1,451,072 B | 306,077 | 16 | 3 | Kaori Kanzaki |
| `kuroko_model.lbd` | 1,276,480 B | 459,133 | 27 | 2 | Kuroko Shirai (w/ armband) |
| `kuroko_no_wanshou_model.lbd` | 1,276,512 B | 459,133 | 27 | 2 | Same `.moc` size; chunk `type=7` |
| `mikoto_model.lbd` | 1,018,128 B | 236,532 | 24 | 2 | Mikoto Misaka |
| `saten_model.lbd` | 1,041,536 B | 268,051 | 16 | 2 | Ruiko Saten |
| `stl_model.lbd` | 1,270,672 B | 184,426 | 7 | 3 | Stiyl Magnus |
| `touma_model.lbd` | 1,052,128 B | 273,568 | 17 | 2 | Touma Kamijou |
| `uiharu_model.lbd` | 1,017,344 B | 232,832 | 16 | 2 | Kazari Uiharu (w/ armband) |
| `uiharu_no_wanshou_model.lbd` | 1,017,360 B | 232,832 | 16 | 2 | Same `.moc` size; chunk `type=7` |

*(Note: Full vertex/deformer structural validation via `ogw-live2d` should be run in Phase 2 once `.lbd` unpacking is added to `ogw-live2d`.)*

---

## Script Bytecode (`.ssb` — 220 Files, Completely Distinct Stack VM)

**`.ssb` shares zero binary layout with `.obj`.** All **220/220** scripts (`1,707,709` `u32le` words total) cover Days 1–4 across **17 route/character tags**:
- **By Day**: `D1` (**76**), `D2` (**70**), `D3` (**73**), `D4` (**1** — `D4_1100_KMJ.ssb`)
- **By Tag**: `FLG` (51 flag scripts), `KMJ` (44 Kamijou), `MSK` (29 Misaka), `TMK` (25), `STN` (15 Saten), `UHL` (15 Uiharu), `IND` (13 Index), `KRK` (9 Kuroko), `FUG` (6), `HBK` (3), `PAN` (2), `MIK` (2), `KNZ` (2 Kanzaki), `STL` (1 Stiyl), `LAS` (1 Last Order), `SIS` (1 Sister), `ACC` (1 Accelerator)

### Verified `.ssb` Binary Format
- **Header (16 bytes / 4 `u32le` words)**: `(0x0d, 0x00, entry_word, 0x00)` — **220/220 match** (`entry_word = 4` on `FLG` scripts, `311` on `D1_0600_KMJ.ssb`).
- **Instruction stream** (`u32le` words, variable 1–2 words):
  - Prefix 2-word: `(0x02, imm)` `PUSH_INT`, `(0x03, word_off)` `PUSH_STR` (Shift-JIS C-string at `word_off * 4`), `(0x04, idx)` `PUSH_LOCAL`, `(0x0d, argc)` `ARGC_D` (syscall or local sub target), `(0x0e, argc)` `ARGC_E`
  - Postfix 2-word: `(func_id, 0x06)` `SYSCALL`, `(func_id, 0x09)` `SYSFUNC` (returns value), `(target_word, 0x10)` `JZ`
  - 1-word ops: `0x0f` `RET`, `0x11` `END_BLOCK`, `0x08` `PUSH_FALSE`, `0x30..0x44` ALU/CMP (e.g. `0x33` = `DIV`, `0x40` = `STR_EQ`)
  - **127 unique `SYSCALL (0x06)` IDs** (`0..=386`) and **3 `SYSFUNC (0x09)` IDs** (`40`×229 `GET_FLAG`, `2`×3, `36`×1).
  - Key confirmed syscalls: `SYS 63` (**7,369** dialogue lines: `(str voice_hca, str text, int line_id)`), `SYS 64` (**7,369** show/commit), `SYS 66` (**7,333** speaker/box style), `SYS 92` (**16,442** top call), `SYS 201` (`SET_FLAG(id, val)`), `SYS 17` (`LOAD_BG`), `SYS 13` (`PLAY_BGM(file, fade_ms)`), `SYS 177` (layer/fade flag).
  - **Milestone 13 Verified `.ssb` VM Semantics**: `0x0d <argc> <target>` is `CallLocal` (intra-script helper subroutine) while `0x0e <argc> <id>` is `Syscall`, with `0x06` `Pop`, `0x12 <idx>` `StoreLocal`, `0x05 <idx>` `PushGlobal`, and `0x30..=0x45` ALU ops. Executing from `entry_word` with bounded call-frame/locals evaluation resolves wrapped `SYS 92` (BG), `SYS 71` (`.sup`), and `SYS 121` (`.lbd` Live2D actor mount + snapshot restore) calls cleanly without misreading local helpers as `SYS 17` (0 findings total across 25 audited scripts / 625 yields).
- **Dialogue Control Codes & Ruby** (Shift-JIS, across all 220 `.ssb`):
  - **Ruby** (**369** occurrences): `¶base《reading》` — Shift-JIS bytes `81 f7` (`¶`) + base + `81 73` (`《`) + reading + `81 74` (`》`), e.g. `¶空間移動《テレポート》`! (Distinct from Oreimo `《base：reading》` and Haganai `≪RUBY≫...≪RT COLOR=#FFFFFF≫...≪/RUBY≫`!)
  - **Wait-for-click**: `▼` (`0x81 0xa5`, **7,363** strings) and `◆` (`0x81 0x9f`, **123** strings).
- **Boilerplate Character/Expression/Position Lookup Table** (words `389..883` of story scripts):
  - **23 Speaker IDs** (`1..=22, 24`): `1=TOU`, `2=IND`, `3=STI`, `4=KAN`, `5=TSU`, `6=MAI`, `7=MKT`, `8=KUR`, `9=SAT`, `10=UIH`, `11=SOU`, `12=URE`, `13=HIB`, `14=HUG`, `15=MAS`, `16=PAN`, `17=SIS`, `18=ACC`, `19=LAS`, `20=KOM`, `21=ARE`, `22=HEA`, `24=KON`.
  - **22 Expression/Pose Labels**: `微笑み`, `笑い`, `不機嫌`, `怒り`, `悲しい`, `困惑`, `通常`, `悔しい`, `慌て`, `驚き`, `呆れ`, `真剣`, `照れ`, `照れ隠し`, `特殊１..３`, `左向き`, `正面`, `右向き`, `特別１..２`.
  - **3 Stage X-Anchors** (480px PSP width): `左 = 100`, `中 = 220`, `右 = 340`.

### Script Asset Cross-Reference (Independent Raw String Scan, All 220 `.ssb`)

| Asset Type | Unique Refs | Found in CPK | Missing | Notes |
| :--- | ---: | ---: | ---: | :--- |
| `.sup` | 664 | **664** | **0** | 100% resolved in `DATA.cpk` |
| `.lbd` | 10 | **10** | **0** | 100% of models used |
| `.gim` | 233 | **232** | 1 | Only `BG_STREET_D.gim` (in prototype/cut `D1_0600_KMJ.ssb`) |
| `.adx` | 186 | **185** | 1 | Only `BGM_normal.adx` (in prototype/cut `D1_0600_KMJ.ssb`) |
| `.hca` | 7,081 | **7,004** | 77 | Missing scenes: `N325K` (51), `M106P` (21, `D1_0600_KMJ`), `L319K` (5) |

---

## Recommended OpenGuyzware Changes

1. **Fix catalog Game ID**: Change `NPJH-50694` → **`NPJH-50700`** in `crates/ogw-engine/src/profile.rs` and `docs/engine-versions.md` (and note the distinct CPK/SSB/LBD architecture rather than "Gen 2.2 GPDA").
2. **Add `EngineGeneration::Gen2_5Toaru` (or `CpkSsb`)** with capability flags: no `first.dat`/`RES.DAT`/`seekmap`/`envpsp.dat`, CRI `CPK ` root archives (`DATA.cpk` + `STRM.cpk`), POSIX `.tar` UI bundles, `.fnt` bitmap fonts.
3. **`ogw-vfs`**: Add a standalone **CRI `CPK ` (`@UTF` TOC)** archive reader + POSIX `.tar` reader + `TKM\0` (`MAP_PARTS.dat`) reader.
4. **`ogw-live2d`**: Add **`.lbd` bundle extractor** (chunks `0=.moc`, `1=.gim`, `2=.mtn`, `3..7` metadata) feeding the existing Live2D v9 `moc\x09` parser and UTF-8 `.mtn` parser, and run structural validation on all 10 `.moc` files.
5. **`ogw-gfx`**: Add **`.sup` TLV sprite parser** (wrapping `MIG.00.1PSP` + `eye`/`speak`/`close` anim frames) and **`.sbd` strip parser**; GIM decoder already covers all formats (`INDEX8`, `INDEX4`, `RGBA8888`, `order=1`).
6. **`ogw-audio`**: Confirm end-to-end WAV decode on `STRM.cpk` HCA `0x0200` (`ciph=0`) and ADX v4 (`enc=3`) + `DATA.cpk/systemSE.awb` (`AFS2`).
7. **`ogw-script` / `ogw-engine`**: Implement a separate **`.ssb` stack-VM parser/runner** (completely distinct from `.obj`), `TMK\0` (`MapData.dat`) timeline loader, `albumData.bin` gallery loader, and `¶base《reading》` ruby parser.

---

## Verification Checklist

- [x] Verify retail ISO metadata (`NPJH-50700`, `DISC_VERSION=1.00`, `EBOOT` module `toaru`, 20 UMD files, `structure_sha256`).
- [x] Verify baseline `ogw-cli` command outputs and document why `seekmap`/`gpda-list`/`verify*` fail.
- [x] Parse 100% of `DATA.cpk` (1,574 entries) and `STRM.cpk` (7,780 entries) TOCs and inspect `INSDATA.DNS`/`INSSTRM.DNS` `\x00PGD` headers.
- [x] Verify all 8 `.tar` archives, `FONT.TAR` (`*.fnt`), `albumData.bin` (99 entries), `MapData.dat` (`TMK\0`, 148 entries), `MAP_PARTS.dat` (`TKM\0`, 119 GIMs), and 2 `.sbd` strips.
- [x] Parse 100% of all **1,521** `MIG.00.1PSP` GIM textures across the ISO (**0 errors**) and all **983** `.sup` sprite wrappers.
- [x] Verify **100%** of `systemSE.awb` (25 tracks), `STRM.cpk` (7,559 HCA `0x0200` `ciph=0` + 221 ADX v4), and both `PSMF0015` `.pmf` cutscenes.
- [x] Verify **10/10** `.lbd` bundles exact EOF (10 `moc\x09` v9 + `0x88888888`, 180 UTF-8 `.mtn`, 22 `512×512` `INDEX8` `.gim`).
- [x] Reverse-engineer `.ssb` stack-VM format, cross-reference all 220 scripts (7,369 dialogue lines, 127 syscalls, 23 speakers, `¶base《reading》` ruby, 100% `.sup`/`.lbd`, 232/233 `.gim`, 185/186 `.adx`, 7,004/7,081 `.hca`).
- [x] Milestone 11 implementation & verification: `EngineGeneration::CpkSsb` + `CpkArchive`/`TarArchive`/`TkmArchive` (`ogw-vfs`), `SupSprite`/`SbdStrip`/`ToaruBitmapFont` (`ogw-gfx`), `LbdBundle` (`ogw-live2d`, 10/10 `.moc` / 822 drawables / 723 eval meshes / 180 `.mtn` / 22 `.gim`), `ssb_vm` (`ogw-script`, 220/220 `.ssb` / 797,621 insns / 7,369 dialogues / 0 errors), playable runtime (`ogw-engine`/`ogw-desktop`/`ogw-android`), and `ogw-cli` `verify --deep` / `verify-scripts` / `verify-live2d` / `scene-smoke` / `dump-translations` + `verify-translations` (168/220 files, 7,369 entries, 369 ruby, 0 errors).
