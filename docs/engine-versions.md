# Guyzware Engine Versions & Game Catalog

Guyzware (ガイズウェア, 2006–2019; later merged into Colorful Inc.) iterated on a shared visual novel / adventure engine family across more than a decade of PlayStation releases. While core visual/audio building blocks (**Sony GIM/PMF/PGF** media, **CRI ADX/AHX/HCA** audio, **MotionPortrait / `.fmdl` / Live2D** character rigs, and later **GPDA** nested archives, **seekmap** trees, and **`.obj`** bytecode) formed a continuous lineage, **packaging, script bytecode, and portrait middleware evolved significantly** between releases.

---

## Engine Generation Taxonomy

### Gen 1.0 — Loose-File UMD + MotionPortrait v1 Era (2007)
- **Verified Title**: *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`, PSP, Dec 2007; LE `ULJS-00123`)
- **Verified Structure**:
  - **No `first.dat`, `resource.dat`, `seekmap.dat`, or `envpsp.dat`**: all **18,709 assets** live as loose files under `PSP_GAME/USRDIR/{data,sound,save}/`.
  - Scripts: 640 compact **`OBJ\0`** files (`data/script/s_*.dat`, Shift-JIS text, 1-byte opcodes, 71 unique opcodes), entry script `s_0000ess0.dat`.
  - Character animation: **MotionPortrait v1** (`data/mp_*/` with `ITOM` v1 `.mpb`, 128×128 8-bit grayscale `.tga` depth maps, and loose `.gim` layers) + 2D bust-up sprites (`data/bu/*.gim` + `.pkg` sprite layouts).
  - Audio: loose CRI ADX v4 (`sound/bgm/*.adx`, `sound/se/**/*.adx`), loose `.ahx`, and 15,743 `sound/voice/*.dat` wrappers (lip-sync `i16` envelope + unencrypted 44.1 kHz mono CRI AHX).
  - Game-specific files: `data/mp/*.btd` (`BTD\0` `S.O.S.` topic tables), `data/map/map*.bin` (School Festival map event tables), 27 `PSMF0014` `.pmf` cutscenes.

### Gen 1.1 — Mature MotionPortrait + CRI AFS Era (2009)
- **Verified Title**: *Toradora! Portable!* (`ULJS-00186`, PSP, Apr 2009; LE `ULJS-00185`)
- **Verified Structure**:
  - Main resource archive at `PSP_GAME/USRDIR/resource.dat` (425 MB, nested GPDA).
  - Media install path maps in `USRDIR/1flist.dir` (`disc0:`) and `USRDIR/3flist.dir` (`ms0:/PSP/SAVEDATA/ULJS00186DAT/`).
  - `USRDIR/first.dat` contains 8 nested entries (`image_sharing.dat`, `logo.dat`, `save.dat`, `script.dat`, `seekmap.dat`, `systemse.dat`, `text.dat`, `voice.dat`), no trailing spaces.
  - `seekmap.dat` is directly gzip-compressed ASCII text.
  - Compressed files explicitly carry `.gz` suffixes (`*.gim.gz`, `*.obj.gz`, `*.dat.gz`, `*.txt.gz`).
  - Character animation: MotionPortrait v2 (`MP_*.dat` with `ITOM` v2 + `zmap.dat`) + 3D rig (`.fmdl` v1, `.fmot`, `.fgeo2`, `.fskl`, `.aim`, `.vol`, `mptable.dat.gz`, `aim.res.gz`, `amm.res.gz`).
  - Audio: CRI **AFS** (`bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`) + raw `.adx` & `.ahx` inside `first.dat` / `resource.dat`.
  - Scripts: 363 pairs (`<NAME>.obj.gz` + `<NAME>.dat.gz`), UTF-16LE `OP 100` without mode byte, entry script `STARTPOINT`.

### Gen 1.1b — Layered 2D Sprite + CRI AFS Era (Aug 2009)
- **Verified Title**: *Ookami Kakushi* (`ULJM-05413`, PSP, Aug 2009, Konami / Guyzware)
- **Verified Structure**:
  - Shares Gen 1.1 packaging: `USRDIR/first.dat` (7 containers; `text.dat` inner entries have 10/10 trailing spaces), `USRDIR/resource.dat` (284.9 MB, 7 containers, 0 trailing spaces), `USRDIR/1flist.dir` (5 AFS banks, no `3flist.dir`), direct gzip `seekmap.dat` (4,577 entries / 3,513 leaves), un-suffixed gzip on all 2,470 `.gim` files in `resource.dat`.
  - Character animation: **2D Layered Bust-Up Sprite Bundles** (855 gzipped **13-entry anonymous GPDAs** named `*.gim`: `[0]` canvas rect ASCII, `[1]` eye/mouth rect ASCII, `[2]` `512×512` linear `INDEX8` base body, `[3..12]` expression/eye/mouth patches; zero MotionPortrait/Live2D/3D).
  - Audio: CRI **AFS** (`bgm.afs`, `bgm2.afs`, `se.afs`, `comment.afs`, `voice.afs`) + `first.dat/systemse.dat` (13 ADX) + 691 preloaded SE copies; 44.1 kHz ADX v4 & **44.1 kHz AHX v6**, 100% unencrypted (`flags=0`). 4 `PSMF0015` `.pmf` cutscenes.
  - Scripts: 176 `.obj.gz` + `.dat.gz` voicepacks (76,071 insns, 59 opcodes, 10 new opcodes `101, 102, 207, 210, 217, 222, 224, 403, 708, 709`, `OP 100`/`104` trailing `u32 wait_flag`, `OP 700` trailing `(u16, u32)`, `OP 602` → `se.afs`, `《base：reading》` ruby). Real entry script: `A_AA01A` (`sid=0`); `StartPoint` (`sid=175`) is a debug menu. Actpedia encyclopedia tables (`ap.dat.gz`, `apmap.dat.gz`, `actpedia.txt.gz`, `actpedialinklist.txt.gz`).

### Gen 2.0 — First Live2D + CRI ADX2 Era (2011)
- **Verified Title**: *Ore no Imouto ga Konna ni Kawaii Wake ga Nai Portable* (`ULJS-00358`, PSP, Jan 2011)
- **Verified Structure**:
  - Main resource archive moved to `PSP_GAME/INSDIR/RES.DAT` (515 MB, PSP Media Install directory).
  - Added `USRDIR/envpsp.dat` (UTF-16LE game/environment configuration; replaces `1flist.dir` / `3flist.dir` + `utf8.txt`/`utf16.txt`).
  - **GPDA trailing-space quirk**: entry names in `first.dat` (and sub-archives) carry a trailing ASCII space (`"script.dat "`, `"image_bg.dat "`).
  - `seekmap.dat` remains a direct gzip blob inside `first.dat` (header still calls root `resource.dat`).
  - Character animation switched from MotionPortrait to **Cybernoids Live2D 1.x** (`live2d.dat` containing `.moc`, `.mtn`, `hit*.txt`, `.gim` atlases; `O.I.S.` system).
  - Audio migrated from CRI AFS/ADX/AHX to **CRI ADX2 / `CPK `-wrapped AWB + HCA** (`bgm.awb`, `comment.awb`, `music.awb`, `se.awb`, `voice.awb`, and `.hca` in `systemse.dat`/`voice.dat`).
  - Scripts: 300 pairs (`<NAME>.obj.gz` + `<NAME>.dat.gz`), entry script `AASTARTPOINT`.

### Gen 2.0b — Cross-Platform PSP/PS3 Bridge + `.funi` Union 3D Era (May 2011)
- **Verified Title**: *Suzumiya Haruhi no Tsuisou* (`ULJS-00371` PSP UMD / `ULJS-00370` LE / `NPJH-50401` PSN / `BLJS-10105` PS3, May 2011)
- **Verified Structure**:
  - Uses Gen 2.0 packaging: `INSDIR/RES.DAT` (519 MB, 18 GPDA containers with trailing spaces), `USRDIR/envpsp.dat`, and `USRDIR/first.dat` (7 containers with trailing spaces: `saveicon.dat ` instead of `save.dat`, and no `voice.dat`).
  - Character animation: **`S.O.S. II` `.funi` ("Union") 3D Skinned Rig Bundles** (171 `.funi` files across `union.dat` & `image_clock.dat`) containing **`FMDL` v2 (`01 45 D1 3E`)**, `FSKL`, `FMOT`, and `GIM` with `Actor.csv`/`Scene.csv` bindings (no Live2D `.moc`).
  - Audio: 6 CRI **`CPK `-wrapped `.awb`** banks (`bgm`, `efbgm`, `efvoice`, `music`, `se`, `voice`) + 967 embedded `.hca` files inside `RES.DAT`, 100% unencrypted (`ciph = 0`).
  - Scripts: 542 `.obj` scripts (65 unique opcodes; uses Gen 1.1 `OP 100`/`104` layout without `u8 mode`, plus 11 new `S.O.S. II` / Phase-Jump opcodes `107, 405, 408, 1200, 1701–1706, 2200`). Entry script: `A01_07AA0` (index `2`).

### Gen 2.0c — Mixed `CPK`/`AFS2` + Live2D v9 + Neighbor's Club `AAA` Era (Feb 2012)
- **Verified Title**: *Boku wa Tomodachi ga Sukunai Portable* (*Haganai Portable*, `ULJS-00459`, PSP, Feb 2012, v1.03)
- **Verified Structure**:
  - Retains **Gen 2.0 packaging**: `INSDIR/RES.DAT` (402 MB, 14 GPDA containers with `.dat` extensions & trailing spaces, incl. 158.6 MB zero-filled `dummy.dat`), `USRDIR/envpsp.dat`, and direct gzip `seekmap.dat` (root `resource.dat`, 15,698 entries).
  - `first.dat` expands to **9 containers** (all with trailing spaces): adds raw `font_location.dat` (3,713 × 8 B glyph coords paired with `USRDIR/font.dat`'s 6 `512×512` `INDEX4` atlases) and `text.dat/vl_flg.txt.gz` (133 `?L` + 52 `?G` flag defines); `loadscriptimage.csv.gz` is an uncleaned *Oreimo 1* leftover.
  - **Un-suffixed gzip quirk**: all **1,900 `.gim` files** inside `RES.DAT` begin with `1F 8B 08 00` despite lacking `.gz`.
  - **Mixed `.awb` containers**: `bgm.awb` (21) & `music.awb` (21) use **`CPK `**; `comment.awb` (79), `se.awb` (221) & `voice.awb` (17,010) use **`AFS2`** (`v1`, `ciph=0`, HCA `0x0103`). `first.dat/systemse.dat` includes HCA `0x0101`/`0x0102`/`0x0103`.
  - **Live2D 1.x (`moc\x09`)**: 57 models (4,278 deformers, 4,002 drawables, single orphan-vertex quirk in `CG067.moc` `D_MOUTH_UN`), 175 global + 6,453 script-local `.mtn`, 114 atlases; `OP 1500` adds subcmds `15, 19, 22, 24`. Zero MotionPortrait / 3D assets.
  - **Scripts**: 674 `.obj.gz` + voicepacks (99,708 insns, 58 opcodes, 17 new opcodes `226, 227, 229, 1004, 1005, 1007–1008, 1010–1017, 1019, 1026–1027, 1901`, new `≪RUBY≫...≪RT COLOR=#FFFFFF≫...≪/RUBY≫` inline ruby). Entry script: `_0011ess0` (index `1`; `_0000Index` is a debug menu).

### Gen 2.1 — Stripped Extensions + Multi-Disc Live2D Era (2012)
- **Verified Titles**: *Oreimo Portable ga Tsuzuku Wake ga Nai* (`NPJH-50568` Disc 1 & `NPJH-50569` Disc 2, PSP, May 2012)
- **Verified Structure**:
  - `first.dat` top-level GPDA entries **dropped `.dat`** (`image_sharing`, `logo`, `save`, `script`, `seekmap`, `systemse`, `text`, `voice`) and `RES.DAT` containers likewise dropped `.dat` (`image_bg`, `live2d`, `script`, etc.).
  - `seekmap` became a **nested GPDA** containing a single entry `res.map.gz` (root named `res.dat`).
  - **Un-suffixed gzip quirk**: files inside `first.dat` such as `ef_light.gim`, `tt_guyzware.gim`, and `scriptname.txt` have **no `.gz` extension** yet begin with gzip magic `1F 8B 08 00`!
  - Scripts renamed with numeric prefixes: Disc 1 uses `000scriptAASTARTPOINT.obj.gz` + `001voicepack.gz` (300 scripts); Disc 2 uses `000script_AASTARTPOINT.obj.gz` + `001voicepack.gz` (269 scripts).
  - Multi-disc architecture with shared save/install data and `INSDIR/DUMMY.DAT` padding.

### Gen 2.2 — Late PSP Hybrid 2D/Live2D + Overhauled `.obj` Era (Oct 2013)
- **Verified Title**: *Hentai Ouji to Warawanai Neko.* (*Henneko*, `ULJM-06305`, PSP, Oct 2013, Frontier Works / Guyzware; previously estimated as `NPJH-50811`)
- **Verified Structure**:
  - Retains **Gen 2.0 packaging** (`INSDIR/RES.DAT` 26 containers incl. `adummy.dat` and `save_icon.dat`, `USRDIR/envpsp.dat`, `first.dat` 7 entries with trailing spaces, direct gzip `seekmap.dat`, un-suffixed gzip on all 5,180 `.gim`s).
  - Adds **`USRDIR/Font.gf`** (`FONT` container: 5 uncompressed `512×512` `INDEX4` swizzled GIMs + 2,292×10-byte glyph table) and `USRDIR/thema/HENNEKO_01..08.ptf`.
  - Audio: 100% **`AFS2` v1** across all 5 `.awb` banks (15,900 tracks) + 15 `systemse.dat` + 1,307 `RES.DAT` `.hca` (`0x0103`/`0x0200`, 100% unencrypted `ciph=0`). 7 `PSMF0015` `.pmf` cutscenes.
  - Portraits: Hybrid **22-slot nameless GPDA 2D bust-up sprite bundles** (181 in `script_charactor.dat` + 3,439 faces + 19 `manpu` emoticons) + **Live2D 1.x** (`moc\x09`, 18 models, 78 UTF-8 `.mtn`, 26 `.gim` atlases) controlled by renumbered **`OP 1080`**.
  - Scripts: 322 `.obj.gz` + voicepacks (112,042 insns, 50 opcodes, entry `A_K00_prologue` `sid=0`), appending trailing `u32 source_line[icnt]` + UTF-16LE filename footer, 6-word `OP 0`, **UTF-16LE expression strings in `OP 1`**, 16-byte `OP 100`, renumbered `OP 101` choice, `OP 102` sync, `OP 1006` timed choice, `OP 1009` Manpu, `OP 1080` Live2D, `OP 1003` Map Select, `OP 1004/1005` Daihinmin minigame, `OP 1007/1008` Live2D interactive scene (`zz2=241` across `{101, 1006, 1008}`).

### CPK-5pb (`Gen 2.3` / `CpkAno`) — 5pb. `CRI CPK` + `ANO` + `.PSP`/`.GMO` Era (Aug 2012)
- **Verified Title**: *Anohana: Ano Hi Mita Hana no Namae o Bokutachi wa Mada Shiranai.* (`ULJM-06115`, PSP, Aug 2012, 5pb.)
- **Verified Structure**:
  - **Completely non-GPDA**: zero `first.dat`, `RES.DAT`, `seekmap`, `envpsp.dat`, `.obj`, Live2D, or MotionPortrait.
  - Archives: 3 unencrypted **CRI `CPK ` v7.1** containers (`USRDIR/SCRIPT.cpk` 1,133 `.dat` w/ `CRILAYLA`, `USRDIR/GRAPH.CPK` 860 files w/ `CRILAYLA`, `USRDIR/SE.CPK` 223 uncompressed `.hca` w/ `GTOC`); `INSDIR/{GRAPH,SE}.DNS` are Sony `\x00PGD` mirrors (ignored).
  - Audio & Video: `BGM.acb`+`BGM.AWB` (32), `VOICE.acb`+`VOICE.AWB` (24,752), `SE.CPK` (223) — 25,007 unencrypted HCA `0x0103` @ 22.05 kHz (`ciph=0`). 3 `PSMF0015` `.pmf` cutscenes. `FONT00.PGF` (`PGF0` DFMinchoP-W5).
  - Graphics & 3D: 769 custom **`.PSP`** swizzled textures (`16` B header, `fmt ∈ {3: RGBA4444, 9: INDEX8+RGBA5551, 11: INDEX8+RGBA8888}`), 18 linear `.gim`, 73 Sony **`OMG.00.1PSP` `.gmo`** 3D models/motions (`menma.gmo` 146 bones + 67 motion clips + 4 BGs + shadow).
  - Scripts: 534 **`ANO*_CMD.DAT`** / **`ANO*_MES.DAT`** pairs (209,261 insns, 35 `(u8 sub, u8 op)` opcodes, 27,519 × 144 B `3×48` B CP932 messages; entry `ANO00_00_00_00` → `ANO00_00_01_01`), plus 59 `3d_start_*`/`ano3d_*` 3D choreography scripts and `dat_key*`/`dat_map`/`dat_uv` tables.

### CPK-SSB (`Gen 2.4` / `CpkSsb`) — `CRI CPK` + `.ssb` Stack VM + `.lbd` Live2D Era (Feb 2013)
- **Verified Title**: *Toaru Majutsu to Kagaku no Ensemble* (`NPJH-50700`, PSP, Feb 2013, Bandai Namco / Guyzware; previously estimated as `NPJH-50694`)
- **Verified Structure**:
  - **Completely non-GPDA**: zero `first.dat`, `RES.DAT`, `seekmap`, `envpsp.dat`, or `.obj`.
  - Archives: 2 unencrypted, uncompressed **CRI `CPK ` v7.1** archives (`USRDIR/DATA.cpk` 1,574 flat entries; `USRDIR/STRM.cpk` 7,780 flat entries; `INSDIR/INS*.DNS` `\x00PGD` mirrors ignored) + 8 POSIX `.tar` UI/font bundles (`FONT.TAR` `.fnt`) + `MAP_PARTS.dat` (`TKM\0`, 119 `.gim`) + `MapData.dat` (`TMK\0`, 148 timeline nodes) + `albumData.bin` (99 gallery entries).
  - Graphics & Portraits: 983 `.sup` TLV stand-up sprites + **10 `.lbd` Live2D v9 bundles** (10 `moc\x09`, 180 UTF-8 `.mtn`, 22 `512×512` `.gim`) + 347 loose `.gim` + 48 `.tar` `.gim` + 119 `TKM\0` `.gim` + 2 `.sbd` strips = **1,521 raw `MIG.00.1PSP` GIMs** (0 errors, 0 gzip).
  - Audio & Video: `STRM.cpk` (7,559 unencrypted HCA `0x0200` + 221 ADX v4) + `DATA.cpk/systemSE.awb` (`AFS2` v1, 25 tracks: 24 ADX + 1 HCA `0x0200`) + 2 `PSMF0015` `.pmf` (`ToaruOP.pmf`, `ToaruED.pmf`).
  - Scripts: 220 **`.ssb` 32-bit stack-VM** scripts (1,707,709 words, 7,369 dialogue lines via `SYS 63`, 127 `SYSCALL` IDs, 3 `SYSFUNC` IDs, `¶base《reading》` ruby, `▼`/`◆` waits).

### Gen 3.0 — Post-PSP Era (PS3 / PS Vita / PS4 / Switch, 2013–2017)
- **Verified Title**: *Ore no Imouto ga Konnani Kawaii Wake ga Nai. Happy End* (`BLJS-10238` disc / `NPJB-00412` PSN, PS3, Sep 2013, Bandai Namco / Guyzware) — see [docs/games/oreimo-happy-end.md](games/oreimo-happy-end.md)
- **Verified Structure (PS3 — *Oreimo Happy End*)**:
  - **Disc & Archive Layout**: ISO9660 Level 3 multi-extent `PS3_GAME/USRDIR/RESOURCE.DAT` (3 extents, 2.2 GB), Joliet SVD (`free_photo_none_image_thumbnail.dat`), `FIRST.DAT` (8.79 MB), `INIT.DAT` (148 KB Phyre shaders), 44 binary `ENV/ENV_*.DAT` files (incl. `ENV_EXTRA_*` gallery tables), and a 9,102-line seekmap (CRC-32/MPEG-2 verified across extent boundaries).
  - **64-bit `GPDA64BY`**: Little-endian 24-byte header + 32-byte entries, `flags = 1` un-suffixed gzip payloads, and trailing ASCII spaces on container names.
  - **Graphics, Font & 3D (PhyreEngine)**: Native `1280×720`; `PHYR` `GCM\0` (`PTexture2D`, 2,984 textures across linear BGRA8 `0xa5`, Morton-swizzled `0x85`, BC1/DXT1 `0x86`, BC3/DXT5 `0x88`); `FONT.GF` (13 × `512×512` `PHYR` DXT5 pages + 3,770 glyphs); `.dae.phyre` 3D heroine models & stages + `.ags.phyre` animations; 2D `script_character.dat` (280 sprites) & `script_window_face.dat` (264 face icons). No Live2D or MotionPortrait.
  - **Scripts & VM**: 605 nested `GPDA64BY` script bundles (910,100 insns, 67 unique opcodes, LE `.obj` with Gen 2.2-style source-line/filename footer, `AssignOp::BitOr`, `《RUBY》...《RT》...《/RUBY》`, entry `APR_NONE0000`, `zz1..3.tmp` exact matches, `GPDA64BY` voicepacks + per-script SE `.dat` banks, `scene_list.csv` 192 scenes + `EventList_01..05.csv`).
  - **Audio & Video**: Unencrypted `AFS2` v1 + unencrypted `HCA\0` (`0x0200` + 27 `0x0103` stubs) across `BGM.AWB` (30), `COMMENT.AWB` (31), `MUSIC.AWB` (31), `SE.AWB` (201), `VOICE.AWB` (14,994) + `systemse.dat` (69) + `system_voices.dat` (205); 6 unencrypted CRI Sofdec2 `.USM` (`CRID`, `1280×720` MPEG-1 `@SFV`, optional `@ALP` alpha mask on endings, CRI ADX v4 `@SFA`).
- **Other Representative Titles (Pending)**: *Oregairu* (Vita, 2013), *Saekano: Blessing Flowers* (Vita, 2015), *Oregairu Zoku* (Vita, 2016) — Sony Vita `GXT` textures, higher native resolutions (544p / 720p / 1080p), and newer `.moc` revisions remain planned.

---

## Feature Flag Matrix

OpenGuyzware detects an engine profile from disc layout and file headers rather than hardcoding game titles everywhere:

| Capability Flag | Gen 1.0 (Yakusoku) | Gen 1.1 (Toradora) | Gen 1.1b (Ookami) | Gen 2.0 (Oreimo 1) | Gen 2.0b (Tsuisou) | Gen 2.0c (Haganai) | Gen 2.1 (Oreimo 2) | Gen 2.2 (Henneko) | CpkAno (Anohana) | CpkSsb (Toaru) | Gen 3.0 (Happy End) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: | :---: |
| `is_loose_filesystem` | **yes** | no | no | no | no | no | no | no | no | no | no |
| `resource_path` | *(loose)* | `resource.dat` | `resource.dat` | `RES.DAT` | `RES.DAT` | `RES.DAT` | `RES.DAT` | `RES.DAT` | `*.CPK` (3) | `DATA/STRM.cpk` | `RESOURCE.DAT` (3 ext.) |
| `archive_format` | *(loose)* | `GPDA` (32-bit) | `GPDA` (32-bit) | `GPDA` (32-bit) | `GPDA` (32-bit) | `GPDA` (32-bit) | `GPDA` (32-bit) | `GPDA` (32-bit) | `CPK ` v7.1 | `CPK ` v7.1 | **`GPDA64BY` (64-bit)** |
| `gpda_trim_trailing_spaces` | n/a | no | **inner `text.dat`** | **yes** | **yes** | **yes** | no | **yes** | n/a | n/a | **yes** |
| `gpda_extensionless_dirs` | n/a | no | no | no | no | no | **yes** | no | n/a | n/a | no |
| `seekmap_nested_in_gpda` | n/a | no | no | no | no | no | **yes** | no | n/a | n/a | no |
| `unsuffixed_gzip_members` | no | partial | **yes** (2,470 `.gim`) | partial | partial | **yes** (1,900 `.gim`) | **yes** | **yes** (5,180 `.gim`) | no (`CRILAYLA`) | no | **yes** (`flags=1`) |
| `script_format` | `OBJ\0` | `.obj` v1 | `.obj` v1b | `.obj` v2 | `.obj` v1+2.0b | `.obj` v2+2.0c | `.obj` v2.1 | `.obj` v2.2 | `ANO_CMD/MES` | `.ssb` stack VM | `.obj` v3 (Gen 2.2 footer + `BitOr`) |
| `audio_backend` | `CriLoose` | `CriAfs` | `CriAfs (44k AHX)` | `CriAwb/CPK` | `CriAwb/CPK` | `CPK+AFS2` | `AFS2` | `AFS2 (HCA 2.0)` | `AFS2+CPK (HCA)` | `CPK+AFS2 (HCA 2.0/ADX)` | `AFS2` (`HCA\0` 2.0/1.3) |
| `video_format` | `PSMF0014` | `PSMF` | `PSMF0015` | `PSMF` | `PSMF` | `PSMF` | `PSMF` | `PSMF0015` | `PSMF0015` | `PSMF0015` | **`USM` (`CRID` MPEG-1+`@ALP`+ADX)** |
| `portrait_backend` | `MP v1` | `MP v2 + FMDL` | `2D GPDA (13-slot)` | `Live2D v1` | `Union .funi` | `Live2D v1` | `Live2D v1` | `Live2D + 2D (22-slot)` | `2D .PSP + .GMO 3D` | `Live2D (.lbd) + .sup` | **Phyre `.dae.phyre` 3D + 2D sprites** |
| `texture_format` | `GIM` | `GIM` | `GIM` | `GIM` | `GIM` | `GIM` | `GIM` | `GIM` | `.PSP` + `GIM` | `GIM` | **`PHYR` `GCM\0` (`PTexture2D`)** |
| `config_file` | *(none)* | `1flist/utf*` | `1flist/utf*` | `envpsp.dat` | `envpsp.dat` | `envpsp.dat` | `envpsp.dat` | `envpsp.dat` + `Font.gf` | `FONT00.PGF` | `.tar` + `TMK`/`TKM` | `ENV/ENV_*.DAT` + `FONT.GF` |
| `multi_disc` | no | no | no | no | no | no | **yes (2 discs)** | no | no | no | no |
