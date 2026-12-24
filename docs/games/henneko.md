# Hentai Ouji to Warawanai Neko. (変態王子と笑わない猫。)

- **Platform**: PlayStation Portable (PSP — Single UMD Disc)
- **Release Date**: October 31, 2013 (Japan)
- **Publisher / Developer**: Frontier Works / Guyzware
- **Known Game IDs**: `ULJM-06305` (Retail UMD — verified; `DISC_VERSION = 1.01`, `APP_VER = 01.00`, `PSP_SYSTEM_VER = 6.60`, `UMD_DATA.BIN = ULJM-06305|3C1B37FB4554665B|0001|G`)
- **EBOOT Module Name**: `hentai_psp` (`EBOOT.BIN` `~PSP` encrypted; `BOOT.BIN` zero-wiped)
- **Engine Generation**: **Gen 2.2** *(late-2013 PSP build: retains Gen 2.0 `RES.DAT`/`seekmap.dat`/trailing-space GPDA packaging, migrates 100% to `AFS2` v1 + HCA `0x0200`, introduces `USRDIR/Font.gf`, hybrid 22-slot nameless-GPDA 2D sprites + Live2D 1.x, and a **major `.obj` bytecode overhaul** — UTF-16LE expression strings in `OP 1`, 16-byte `i32` `OP 100` header, trailing line-map/filename section, and renumbered `OP 101`/`1080`)*
- **Fingerprint Status**: **100% Verified** against retail PSP UMD dump (`ULJM-06305`, 41 UMD files, `1,474,396,160` B / `719,920` sectors, `structure_sha256 = 4cc84e02087488160bb6c619d1c3be85bd988ff96248bac8919a18d52a2242aa`).

> **Note:** Previous estimates listed `NPJH-50811` and expected Henneko to match Gen 2.1 (`res.map.gz`, extensionless GPDA containers); direct binary inspection proves the retail UMD is **`ULJM-06305`**, retains **Gen 2.0** packaging (`.dat` extensions, trailing spaces, direct gzip `seekmap.dat`, root name `resource.dat`), and introduces a **distinct Gen 2.2 bytecode/font/audio/sprite dialect**. `ogw-cli scan-library` currently misclassifies it as `Gen2_0`.

---

## Verified `ogw-cli` Baseline Results

| Subcommand | Exit | Result |
| :--- | :---: | :--- |
| `info` | `0` | Parses disc metadata, 41 UMD files, `hentai_psp`, quirks (`trailing_spaces=true, extensionless_gpda=false, nested_seekmap=false, unsuffixed_gzip=true`), misclassifies as `Gen2_0` |
| `fingerprint` | `0` | Emits complete JSON (`structure_sha256 = 4cc84e02…242aa`) |
| `seekmap` | `0` | Parses `resource.dat` (`8,413` entries, `7,247` leaves, 26 top-level containers) |
| `gpda-list --first-dat` | `0` | Lists all 7 trailing-space entries in `first.dat` *(without `--first-dat`, reads sector 0 of ISO and fails with `[00,00,00,00]`)* |
| `verify --deep` | `1` | Passes `first.dat`, `seekmap`, `zz1–3`, **13/13** resident GIMs, **8,230/8,230** archive GIMs, **5/5** `.wav.vol`, **15,915/15,915** CRI audio headers, **7/7** `.pmf`, `envpsp.dat`, `text.dat`; **aborts on script #0 (`A_K00_prologue`) with `unknown opcode 0x0066 (102) at instruction 10 (offset 0x1a0)`** |
| `verify-scripts` | `1` | Passes `envpsp.dat` and `text.dat`; aborts on script #0 `OP 102` |
| `verify-live2d` | `1` | Aborts on script #0 `OP 102` before reaching Live2D assets |
| `verify-motionportrait` | `1` | Expected: `no MotionPortrait / 3D rig manifests (aim.res / amm.res / act.res) found` |

---

## Verified UMD & Archive Layout

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `PSP_GAME/PARAM.SFO` | 560 B | `DISC_ID=ULJM06305`, `TITLE="変態王子と笑わない猫。"`, `DISC_NUMBER=1`, `DISC_TOTAL=1`, `DISC_VERSION=1.01`, `APP_VER=01.00`, `CATEGORY=UG`, `REGION=32768`, `PARENTAL_LEVEL=5`, `PSP_SYSTEM_VER=6.60`, `HRKGMP_VER=19`, `USE_USB=0` |
| `PSP_GAME/ICON0.PNG`, `PIC1.PNG` | 18,657 B / 138,502 B | `144×80` and `480×272` 8-bit RGB (`ct=2`); `INSDIR/ICON0.PNG` = 21,755 B, `INSDIR/PIC1.PNG` = 138,502 B |
| `PSP_GAME/SND0.AT3` | 240,128 B | `RIFF`/`WAVE` ATRAC3plus (`44.1 kHz`, 2ch) XMB loop |
| `PSP_GAME/SYSDIR/` | 3 files + `UPDATE/` | `BOOT.BIN` (5,645,837 B, zero-wiped), `EBOOT.BIN` (5,646,176 B, `~PSP`, module `hentai_psp`), `OPNSSMP.BIN` (880 B), 6.60 `UPDATE/` |
| `PSP_GAME/USRDIR/Font.gf` | 884,504 B | **New `FONT` container** (6 sections: 5 × `172,304` B `512×512` `INDEX4` swizzled `MIG.00.1PSP` atlases + `22,920` B glyph table; replaces `font.dat` + `font_location.dat`) |
| `PSP_GAME/USRDIR/envpsp.dat` | 69,098 B | Gen 2.0 UTF-16LE header (`ver=1`, `active_id=ULJM06305`, `disc_flags=None`, `install_msgs=0`, `ui_strings=830`) |
| `PSP_GAME/USRDIR/first.dat` | 612,352 B | **7 GPDA entries, ALL with trailing space**: `cginfo.dat ` (`AlbumList.txt`, 4,297 B), `image_sharing.dat ` (10 un-suffixed gzip `.gim`), `logo.dat ` (3 un-suffixed gzip `.gim`), `script.dat ` (`zz1/2/3.tmp`), `seekmap.dat ` (direct gzip, 122,655 B → 392,764 B), `systemse.dat ` (15 `.hca`, all `0x0200`), `text.dat ` (16 un-suffixed gzip text/CSV files). **No `save.dat`, `voice.dat`, or `font_location.dat`.** |
| `PSP_GAME/INSDIR/RES.DAT` | 166,598,656 B | **26 top-level GPDA containers (`.dat` extensions kept)**: `adummy.dat` (36,800,076 B zero-fill padding), `daihinmin.dat` (672 files: 358 `.gim`, 313 `.hca`, `story_data.csv`), `effect.dat` (8 files: 5 `.csv`, 3 `.gim`), `install_scene.dat` (17 files: 7 `.gim`, 5 `.hca`, 5 `.wav.vol`), `live2d.dat` (122 files: 18 `.moc`, 78 `.mtn`, 26 `.gim`), `logo_chara.dat` (10 `.gim`), `log_board.dat` (21 `.gim`), `main_image.dat` (88 `.gim`), `map_select.dat` (76 files: 75 `.gim`, `sharing_data.csv`), `omake.dat` (124 files: 120 `.gim`, 3 `.csv`, `AlbumList.txt`), `option_data.dat` (11 `.gim`), `save_icon.dat` (`ICON0.PNG` 21,016 B + `PIC1.PNG` 138,502 B), `script.dat` (322 `.obj.gz` + 322 `.dat.gz` + 548 `.hca`), `script_bg.dat` (222 `.gim`), `script_charactor.dat` (181 sprite-bundle `.gim`), `script_charactor_face.dat` (3,439 `.gim`), `script_charactor_item.dat` (90 `.gim`), `script_charactor_name.dat` (89 `.gim`), `script_event.dat` (185 `.gim`), `script_eye_catch.dat` (70 files: 48 `.gim`, 22 `.hca`), `script_first.dat` (`CharaLinqData.txt`, 27 B stub), `script_free.dat` (15 `.gim`), `script_manpu.dat` (19 `.gim`), `system_image.dat` (85 `.gim`), `system_voices.dat` (15 sub-GPDAs, 419 `.hca`), `title_image.dat` (88 `.gim`) |
| `PSP_GAME/USRDIR/*.awb` | 5 banks (15,900 tracks) | **100% `AFS2` v1 (`id=2B, off=4B, align=32, ciph=0`):** `bgm.awb` (38, `0x0200`, 44.1 kHz 2ch, 38/38 looped), `comment.awb` (32, `0x0103`, 22.05 kHz 1ch), `music.awb` (55, `0x0200`, 50×44.1 kHz / 5×22.05 kHz 2ch), `se.awb` (384, mixed `193×0x0103` + `191×0x0200`, 185×44.1 kHz / 191×22.05 kHz / **8×48 kHz**, 151×2ch / 233×1ch, 47 looped), `voice.awb` (15,391, `0x0200`, 22.05 kHz 1ch) |
| `PSP_GAME/USRDIR/*.pmf` | 7 cutscenes | All `PSMF0015`, `480×272`, video `0xE0`, audio `0xBD @0x92`: `OP1_HEN.pmf`, `ED1_TUKI.pmf`, `ED2_AZU.pmf`, `ED3_TUKU.pmf`, `ED4_EMI.pmf`, `ED5_HUKU.pmf`, `ED6_MORI.pmf` |
| `PSP_GAME/USRDIR/ScreenShot/` | 2 PNGs | `ICON0.PNG` (`144×80`, `ct=6`, 16,155 B), `PIC1.PNG` (`480×272`, `ct=6`, 4,888 B) |
| `PSP_GAME/USRDIR/thema/` | 8 PSP themes | `HENNEKO_01.ptf`..`HENNEKO_08.ptf` (`\0PTF`, 237,772..518,968 B; titles `"変態王子と笑わない猫。　壁紙01"`..`"08"`) |
| `PSP_GAME/USRDIR/*.prx` | 2 modules | `libpsmfplayer.prx` (26,560 B), `psmf.prx` (6,832 B) *(no `libfont.prx`)* |

### `USRDIR/Font.gf` Binary Format (New)
- **Header (`0x00..0x40`)**: `magic = b"FONT"`, `total_size = u32le (884,504)`, `section_count = u32le (6)`, `reserved = u32le (0)`, followed by 6 × `(u32le offset, u32le size)` descriptors:
  - Sections `0..4`: 5 × `172,304` B uncompressed `MIG.00.1PSP` `512×512` `INDEX4` swizzled (`order=1`, `bpp=4`, `pitch_align=16`, `height_align=8`, 16-color `RGBA8888` palette chunk `144` B; pixel chunk `0x0004` `next=172,112`, `total_pixel_bytes=172,096`).
  - Section `5` (`@0x0d2590`, `22,920` B): **`2,292 × 10`-byte** sorted, unique glyph records `(u16le utf16_code, u16le page, u16le x, u16le y, u8 width, u8 height)` (`pages`: `0=571, 1=529, 2=529, 3=529, 4=134`; `width`: `10` for 155 half-width / `20` for 2,137 full-width; `height`: `20` for all).

### Seekmap, GPDA & Graphics Quirks
- `seekmap.dat` maps root **`resource.dat`** (`166,598,656` B, `nested_gpda=false`), **8,413 total entries** (`1,166` dirs, `7,247` leaves): `gim=5,180`, `hca=1,307`, `dat=1,166`, `dat.gz=322`, `obj.gz=322`, `mtn=78`, `moc=18`, `csv=10`, `vol=5`, `png=2`, `txt=2`.
- **Trailing spaces**: `1,488` seekmap entries carry trailing spaces; `6,925` do not. All 7 `first.dat` top entries carry trailing spaces.
- **Zero-filled padding**: `RES.DAT/adummy.dat` is a `36,800,076`-byte (~35.1 MB) all-zero entry (`magic = 00 00 00 00`), prefixed with `a` to sort first.
- **Un-suffixed gzip**: **100% of all 5,180 `.gim` entries in `RES.DAT`** and all **13 `.gim`** + **16 text/CSV files** in `first.dat` begin with `1F 8B 08 00` despite having **no `.gz` suffix**.
- **Disguised 22-slot nameless GPDA sprite bundles**: **ALL 181 `RES.DAT/script_charactor.dat/*.gim` files** decompress to **22-slot nameless GPDA containers** (`name_off = 0` on all 22 slots; `3,982` total slots = `3,231` GIMs + `362` ASCII CSVs + `389` empty):
  - Slot `0`: crop/canvas rect CSV (e.g. `"0,0,256,512,"`)
  - Slot `1`: eye/blink & mouth/lip-sync rect CSV (e.g. `"94,47,80,60,\r\n121,107,28,20,\r\n"`)
  - Slot `2`: base bust-up GIM (e.g. `512×512` `INDEX8` unswizzled `order=0`)
  - Slots `3..21`: optional blink/mouth/accessory overlay GIMs (e.g. `128×240` `INDEX8` `order=0`, `size=0` if unused)
- **Graphics decode summary**: **100% pass** in `ogw-cli verify --deep` (**13/13** resident + **8,230/8,230** archive GIMs). Standalone `RES.DAT` GIM pixel formats (`4,999` non-bundle entries): `INDEX8 = 4,942`, `INDEX4 = 56`, `INDEX16 = 1` (`effect.dat/EffectTexture.dat/___a_ring01.gim`, `64×64` `order=1`); `order=1` (swizzled) = `4,984`, `order=0` (unswizzled) = `15` (all in `live2d.dat/live2d_texture.dat/`).

### `first.dat/text.dat/` & `cginfo.dat/` Tables (All Shift-JIS)
- `scriptname.txt` (322 lines): exact 0-based script order matching `zz1–3.tmp` and `OP 703`.
- `selist.txt` (384 lines): matches `se.awb`'s 384 tracks (`SE000.hca`..).
- `Name.csv` (90 lines, 89 `ON` rows): maps `0..88` → `CN_00..CN_88` character nameplates (`0=横寺, 1=月子, 2=梓, 3=つくし, 4=エミ, 5=副部長, 6=モリイ, 7=モリヤ, 8=ポン太, 9=梓母, 10=横寺母, 11=猫神, ...`).
- `chara_face.txt` (181 lines): maps the 181 `script_charactor.dat` body bundles to face slice counts & starting offsets in `script_charactor_face.dat` (`3,439` GIMs; e.g. `0,AZUM_2C,19,0`).
- `CharaLinqData.txt` (19,542 B): accessory overlay coordinates (`0=耳` cat ears, `1=メガネ` glasses, `2=ペイント` face paint) used by Stony Cat wishes!
- `ManpMap.csv` (100 lines): `(X, Y)` anchor offsets for all 19 anime emoticons (`manpu_00..18.gim`) per character/pose/side.
- `pose_linq.txt` (31 lines) & `pose_linq_all.txt` (35 lines): pose-group linkage tables.
- `flowchart_data_c00.csv`..`c06.csv` (7 files, **254 `ON` rows** total: `c00=107, c01=34, c02=33, c03=6, c04=37, c05=12, c06=25`).
- `voice_list_dst.txt` (13 lines): maps character IDs `0..9` to `voice.awb` index ranges (`0=8714..15390`, `1=5248..7112`, `2=101..1485`, `3=7113..8704`, `4=1607..2851`, `5=2900..4063`, `6=4271..4451`, `7=4452..4635`, `8=4715..4978`, `9=4..100`, `mobu=737`).
- `first.dat/cginfo.dat/AlbumList.txt` (4,297 B, byte-identical to `RES.DAT/omake.dat/omake_cg.dat/data.dat/AlbumList.txt`): `#line`-prefixed Shift-JIS list with **80 CG entries** (`"イベント０１"`..`"イベント８０"`, referencing event indices `0..184`; `comment.awb` holds 32 commentary tracks).
- **No `vl_flg.txt` and no `loadscriptimage.csv`.**

### Embedded `.hca` & `.wav.vol` Audio Quirks
- **`first.dat/systemse.dat`**: 15 `.hca`, all `0x0200`, `22.05 kHz`, 13×2ch / 2×1ch, `ciph=0`.
- **`RES.DAT`**: **1,307 `.hca`** (all `22.05 kHz`, `ciph=0`, `1,294×0x0200` + `13×0x0103`): `daihinmin.dat` (313: 302×`0x0200`, 11×`0x0103`), `install_scene.dat` (5), `script.dat` (548, 29 looped), `script_eye_catch.dat` (22), `system_voices.dat` (419: 417×`0x0200`, 2×`0x0103`).
- **`install_scene.dat/voicelist.dat/install_01..05.wav.vol`**: plain ASCII `<sample_count>,<0/1 binary lip-sync string>` (verified 5/5 by `ogw-cli`).

---

## Verified Portrait, Script & Game-Specific Subsystems

- **Zero MotionPortrait / 3D Assets**: Confirmed **0** `.mpb`, `.fmdl`, `.funi`, `.fskl`, `.fmot`, `.fgeo2`, `.btd`, `.tga`, `.pkg`, or `.aim` files anywhere in the ISO.
- **Hybrid Portrait Architecture — 2D Bust-Up Sprites + Live2D 1.x (`moc\x09`)**:
  - **2D sprites**: `181` 22-slot bundles (`script_charactor.dat`) + `3,439` facial overlays (`script_charactor_face.dat`) + `90` items + `89` nameplates + `19` manpu emoticons.
  - **Live2D 1.x (`live2d.dat`, 122 files)**: **18 `.moc`** (all `moc\x09`, valid EOF `0x88888888`: Azusa ×5, Emi ×1, Hukubutyo ×2, Tukiko ×3, Tukushi ×3, Yokodera ×4), **78 `.mtn`** (100% uncompressed UTF-8, `$fps=30`), **26 `.gim` atlases** (`512×512` `INDEX8`: `11` swizzled `order=1` + `15` unswizzled `order=0`), **0 `hit*.txt` masks**.
  - **Renumbered `OP 1080` (`LIVE2D_CMD`, 5,050 calls across 47 scripts; 0 calls to `OP 1500`)**: uses subcmds `2` (47 loads, all 15 unique combos bind 2 models in `0..17` and tex IDs in `0..25`, incl. 3-texture `azusa_wedding.moc` = model `4`), `3` (94), `4` (1,038), `6` (2,632), `7` (94), `12` (94), `13` (669), `14` (94), `15` (100), `16` (94), `20` (94).
- **Script Bytecode (`.obj.gz`, 322/322 scripts, 112,042 instructions, 50 unique opcodes, compiled `2013/06/27`–`2013/07/10`)**:
  - **Header**: standard 48-byte (`0x30`) `(u32 insn_count, u32 header_size, utf16 timestamp)`.
  - **New Trailing Section (322/322 exact!)**: after the last instruction record, every `.obj` appends `u32le source_line[insn_count]` + `u32le fn_char_len` + `utf16le[fn_char_len]` (original `"<stem>.txt"` filename). Existing parsers expecting `pos == raw.len()` will fail unless they read or skip this footer.
  - **Exact `zz` Cross-References (100% match)**: `zz1.tmp` = `322` (0 mismatches), **`zz2.tmp` = `241` (`OP 101`: 159 + `OP 1006`: 52 + `OP 1008`: 30)**, `zz3.tmp` = `20,566` (`OP 100`: 20,566).
  - **Companion Voicepacks**: `322/322` `<stem>.dat.gz` (`34` empty, `15,290` `.wav.vol` lip-sync entries).
  - **Real Entry Script**: **`A_K00_prologue`** (index `0`, title `"宿命の始まり"`); no master debug jump menu at index `0` (`ZZ_L2D` has 5 `OP 703` calls; `ZZ_0000..0005`, `ZZ_1000`, `ZZ_CERO`, `ZZ_MOVIE` are utility/test scripts; 301 total `OP 703` calls targeting `1..304`).
  - **Speaker IDs in `OP 100`**: `-1`=narration (`5,237`), `0`=横寺 (`6,741`), `1`=月子/shared (`2,810`), `2`=梓 (`987`), `3`=つくし (`1,357`), `4`=エミ (`1,013`), `5`=副部長 (`1,000`), `6`=モリイ (`177`), `7`=モリヤ (`170`), `8`=ポン太 (`270`), `9`=梓母 (`93`), `11`=猫神 (`66`), `12`=mobs (`645`). Inline control tags: only 2 occurrences of `《SP FACE=N》` in `Z000` (no ruby tags).
  - **Breaking Dialect Changes (4 core opcodes)**:
    - **`OP 0` (`VAR_SET`, 15,131)**: 6-word payload `(u32 scope, u32 var_id, u32 op, u32 rhs_type=2, i32 rhs_value, u32 0)`.
    - **`OP 1` (`IF_GUARD`, 10,133)**: **replaced with UTF-16LE expression string!** `(u32 char_len, utf16le[char_len], u32 then_target, i32 else_or_mid_target, u32 end_target)` (e.g. `"?L310==1"`, `"?G9==0"`, `"?L10>=3"`; 21 `?L*` + 7 `?G*` vars; ops `==, >=, <=, >, <, &&, ||`; 0 parse errors).
    - **`OP 100` (`MSG`, 20,566)**: **new 16-byte header** `(u32 flags=0, i32 voice_id, i32 speaker_id, u32 char_len, utf16le[char_len])` (`15,291` voiced `0..15390`, `5,275` unvoiced, 0 nonzero tails).
    - **`OP 101` (`CHOICE`, 159)**: renumbered replacement for `OP 103` (2..9 options, `(u32 target_insn, utf16le label, u32 cond_count)`).
  - **11 New Opcodes** (not in `ogw-script::ALL_OPCODES`):
    - `OP 101` (159): `CHOICE` (replaces `OP 103`).
    - `OP 102` (2,510): 0-arg message/wait sync (all 10 payload bytes zero).
    - `OP 450` (53, 10 scripts): screen/blur/distortion effect (`(enable, mode, param, a, b, 0...)`).
    - `OP 512` (52, 31 scripts): 2D portrait lighting tint (`(r, g, b)` as 3 × `u16le` + padding; e.g. `(255, 229, 178)`, `(255, 255, 255)`).
    - `OP 513` (10,078, 228 scripts): portrait slot hide/clear trigger (`(slot, 0)`, paired with `OP 506`).
    - `OP 515` (4,993, 226 scripts): portrait state/accessory/layer param (`(0, slot, val, -1, -1, -1)`).
    - `OP 516` (24, 4 scripts): special portrait mode toggle (`(slot, enable, param, ...)`).
    - `OP 714` (53, 22 scripts): screen offset/zoom/fade (`(a, b, duration_ms, ...)`).
    - `OP 1006` (52, 49 scripts): **timed choice prompt** (`(u32 count, i32 -1, u32 timeout_ms=6000, [u32 target, i32 flag, utf16le label]; count)`; e.g. `"選択なし"` timeout vs `"見に行く"` / `"脱がして欲しい！"`).
    - `OP 1009` (1,284, 129 scripts): **Manpu anime emoticon overlay** (`(i32 manpu_id 0..18, i32 slot, i32 ox, i32 oy, i32 flag, 0)` → `script_manpu.dat/manpu_00..18.gim`).
    - `OP 1080` (5,050, 47 scripts): **renumbered `LIVE2D_CMD`** (replaces `OP 1500`).
  - **Repurposed `1003`–`1011` Opcodes** (Gen 2.2 game-specific mechanics):
    - `OP 1003` (19): **Map Select** (`count` × `(script_id, place_id, char_icon_id)` → `map_select.dat/sharing_data.csv`'s 58 places).
    - `OP 1004` (18) & `OP 1005` (18): **Daihinmin** minigame match launch `(match_id, 0)` & exit/return `(next_script_id, 0, -1, 1, match_id, 0)` in `H_DAI_*`.
    - `OP 1007` (97): **Live2D Interactive Scene** begin `(1, mode, char_id, ...)` / end `(0, -1, -1, -1, -1, 0)`.
    - `OP 1008` (30): **Live2D / Branch Target** `(2, target_a, target_b, ...)` (indexed in `zz2.tmp`).
    - `OP 1010` (49) & `OP 1011` (8): event/bonus checkpoint `(1..49, 0)` & special transition `(id, enable, duration_ms, ...)`.
- **Game-Specific Subsystems & Data Tables**:
  - **Daihinmin Card Minigame**: `daihinmin.dat/` (672 files: 10 character packs `C01_yokodera..C10_ex`, 358 `.gim`, 313 `.hca`, `story_data.csv`).
  - **Stony Cat (Neko-gami) Wish Shop**: `omake.dat/omake_nekogami.dat/data.dat/nekogami_data.csv` (34 wishes: cat ears, glasses, paint, swimsuits, bonus scenarios, free-talk tracks, Daihinmin BGM unlock).
  - **Scene Replay & Bonus Scenarios**: `omake.dat/omake_scene.dat/scene_data.csv` (274 `ON` rows tracking `月子, 梓, つくし, エミ, 副部長, 変態度`), `omake_scenario.dat/data.dat/scenario_data.csv` (5 bonus scenarios `I_OMA_*`).
  - **Map Select**: `map_select.dat/map_select_sharing.dat/map_select_sharing_data.dat/sharing_data.csv` (58 places).
  - **System Voices**: `system_voices.dat/` (15 sub-GPDAs: `CHARA_00..10`, `ZLOGO`, `ZOPT_SYSTEM/VOICE/VOLUME`, 419 `.hca`).

---

- **Milestone 13 Verified Runtime Quirks**:
  - `OP 1003` Map Select jumps across scripts by `target_script_id` (not intra-script PC) with place labels from `sharing_data.csv`.
  - `OP 602` (`BGM2_PLAY`, ch=1) routes to `se.awb` (384 tracks, covering ambient loops and cues such as `#101`).
  - `OP 900` (`FLOW_LINK`), `OP 516` (`CHARA_MODE_516` accessories), `OP 1007`/`1008` (`LIVE2D_INTERACTIVE`/`LIVE2D_BRANCH`), and `OP 1010` checkpoints are wired in `ogw-engine` (0 errors, 0 high-confidence audit findings across 25 scripts / 5,029 yields).

## Recommended Engine & Crate Changes

1. **`ogw-vfs`**: Add **`EngineGeneration::Gen2_2`** and detect via `USRDIR/Font.gf` + `hentai_psp` / `script_charactor.dat` / `OP 1` UTF-16LE signature (do **not** rely on `res.map.gz` or extensionless containers). Handle `USRDIR/Font.gf` (`FONT` magic, 5 `INDEX4` atlases + 10-byte glyph table) and `save_icon.dat` inside `RES.DAT`.
2. **`ogw-script`**: Add a `Gen2_2` `.obj` parser path supporting:
   - Trailing footer (`u32 line[icnt]` + UTF-16LE source filename).
   - `OP 0` (6-word with `rhs_type=2`), `OP 1` (UTF-16LE expression string + 3 jump targets), `OP 100` (16-byte `i32` header), `OP 101` (`CHOICE`), `OP 102` (sync), `OP 1080` (`LIVE2D_CMD` alias of `OP 1500`).
   - New/repurposed opcodes: `450, 512, 513, 515, 516, 714, 1003–1011`.
   - `zz2.tmp` cross-reference allowing `OP 101`, `OP 1006`, and `OP 1008`.
3. **`ogw-live2d` / `ogw-gfx` / `ogw-audio`**: Bind `OP 1080` (with 2-model `sub=2` header) to Live2D runtime; support 22-slot nameless-GPDA 2D bust-up bundles (`script_charactor.dat/*.gim`), `CharaLinqData.txt` accessory overlays, and `ManpMap.csv` emoticons. Audio (`AFS2` v1 + HCA `0x0200`) and video (`PSMF0015`) already verify 100% cleanly!
4. **Docs**: Update `docs/engine-versions.md` to correct `NPJH-50811` → `ULJM-06305` and record Henneko's Gen 2.2 packaging & bytecode delta.

---

## Verification Checklist

- [x] Run `ogw-cli` baseline (`info`, `fingerprint`, `seekmap`, `gpda-list --first-dat`, `verify --deep`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`).
- [x] Verify `PARAM.SFO`, `UMD_DATA.BIN`, `SND0.AT3`, `envpsp.dat`, `Font.gf`, `thema/*.ptf`, `ScreenShot/*.PNG`, `first.dat` (7 entries), `RES.DAT` (26 containers incl. `adummy.dat`), and `seekmap.dat` (`8,413` entries).
- [x] Verify 100% of graphics (`13` resident + `8,230` archive GIMs, un-suffixed gzip, 181 22-slot sprite bundles, 1 `INDEX16`, 15 unswizzled Live2D atlases).
- [x] Verify 100% of audio (`5` `AFS2` v1 `.awb` banks = `15,900` tracks + `15` `systemse.dat` + `1,307` `RES.DAT` `.hca` + `5` `.wav.vol`; `ciph=0`, HCA `0x0200`/`0x0103`) and `7/7` `PSMF0015` `.pmf` cutscenes.
- [x] Verify all `18/18` Live2D `.moc` (`moc\x09`, EOF `0x88888888`), `78/78` `.mtn` (UTF-8, `$fps=30`), `26/26` `.gim` atlases, and `0` MotionPortrait/3D files.
- [x] Disassemble and cross-reference all `322/322` `.obj.gz` scripts (`112,042` insns, `50` opcodes, `322/322` trailing line-map/filename sections, `zz1`/`zz2`/`zz3` 100% exact, `322/322` voicepacks, `OP 1080` all 15 `sub=2` load combos).
- [x] Milestone 11 implementation & verification: `EngineGeneration::Gen2_2` + `FontGfArchive` (`ogw-vfs`), 22-slot `BustUpBundle` + `FontGfAtlasSet` (`ogw-gfx`), `OP 1080` + Gen 2.2 `.obj` parser & UTF-16LE `OP 1` expression evaluator + 8 Henneko tables (`ogw-script`), playable runtime (`ogw-engine`/`ogw-desktop`/`ogw-android`), and `ogw-cli` `verify --deep` / `verify-scripts` / `verify-live2d` (18/18 `.moc` / 1,514 deformers / 1,106 drawables / 3,134 eval meshes, 78/78 `.mtn`, 26/26 `.gim`, `OP 1080` 47 loads / 1,132 motions / 0 errs) / `scene-smoke` / `dump-translations` + `verify-translations` (321/322 files, 21,098 entries, 0 errors).
