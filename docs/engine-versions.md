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
- **Other Expected Gen 2.1 Titles**: *Anohana* (Aug 2012, 5pb.)
- **Verified Structure**:
  - `first.dat` top-level GPDA entries **dropped `.dat`** (`image_sharing`, `logo`, `save`, `script`, `seekmap`, `systemse`, `text`, `voice`) and `RES.DAT` containers likewise dropped `.dat` (`image_bg`, `live2d`, `script`, etc.).
  - `seekmap` became a **nested GPDA** containing a single entry `res.map.gz` (root named `res.dat`).
  - **Un-suffixed gzip quirk**: files inside `first.dat` such as `ef_light.gim`, `tt_guyzware.gim`, and `scriptname.txt` have **no `.gz` extension** yet begin with gzip magic `1F 8B 08 00`!
  - Scripts renamed with numeric prefixes: Disc 1 uses `000scriptAASTARTPOINT.obj.gz` + `001voicepack.gz` (300 scripts); Disc 2 uses `000script_AASTARTPOINT.obj.gz` + `001voicepack.gz` (269 scripts).
  - Multi-disc architecture with shared save/install data and `INSDIR/DUMMY.DAT` padding.

### Gen 2.2 — Late PSP Live2D Era (2013)
- **Representative Titles**: *Toaru Majutsu to Kagaku no Ensemble* (`NPJH-50694`, Feb 2013), *Hentai Ouji to Warawanai Neko.* (*Henneko*, `NPJH-50811`, Oct 2013).
- **Status**: Planned; expected to match Gen 2.1 with minor opcode/Live2D updates.

### Gen 3.0 — Post-PSP Era (PS3 / PS Vita / PS4 / Switch, 2013–2017)
- **Representative Titles**: *Oreimo Happy End* (PS3, 2013), *Oregairu* (Vita, 2013), *Saekano: Blessing Flowers* (Vita, 2015), *Oregairu Zoku* (Vita, 2016).
- **Known Changes**: 64-bit `GPDA64BY` containers on PS3, Sony Vita `GXT` textures instead of PSP `GIM`, higher native resolutions (544p / 720p / 1080p), newer `.moc` revisions. Out of scope until PSP milestones are complete.

---

## Feature Flag Matrix

OpenGuyzware detects an engine profile from UMD layout and file headers rather than hardcoding game titles everywhere:

| Capability Flag | Gen 1.0 (Yakusoku) | Gen 1.1 (Toradora) | Gen 2.0 (Oreimo 1) | Gen 2.0b (Tsuisou) | Gen 2.0c (Haganai) | Gen 2.1 (Oreimo 2) |
| :--- | :---: | :---: | :---: | :---: | :---: | :---: |
| `is_loose_filesystem` | **yes** (`USRDIR/data/`) | no | no | no | no | no |
| `resource_path` | *(none — loose files)* | `USRDIR/resource.dat` | `INSDIR/RES.DAT` | `INSDIR/RES.DAT` | `INSDIR/RES.DAT` | `INSDIR/RES.DAT` |
| `gpda_trim_trailing_spaces` | n/a | safe (none) | **required** | **required** | **required** | safe (none) |
| `gpda_extensionless_dirs` | n/a | no | no | no | no | **yes** |
| `seekmap_nested_in_gpda` | n/a | no (`seekmap.dat`) | no (`seekmap.dat`) | no (`seekmap.dat`) | no (`seekmap.dat`) | **yes** (`seekmap/res.map.gz`) |
| `unsuffixed_gzip_members` | no | partial (`.fmdl`/`.fskl`) | partial | partial | **yes** (1,900 `.gim`) | **yes** |
| `script_format` | `OBJ\0` (Shift-JIS) | `.obj` v1 (UTF-16LE) | `.obj` v2 (UTF-16LE) | `.obj` v1+2.0b (UTF-16LE) | `.obj` v2+2.0c (UTF-16LE) | `.obj` v2.1 (UTF-16LE) |
| `audio_backend` | `CriLoose (ADX/AHX)` | `CriAfs (ADX/AHX)` | `CriAwb/CPK (HCA)` | `CriAwb/CPK (HCA)` | `CriAwb/CPK+AFS2 (HCA)` | `CriAwb/AFS2 (HCA)` |
| `portrait_backend` | `MotionPortrait v1` | `MotionPortrait v2 + FMDL v1` | `Live2D v1` | `MotionPortrait Union (.funi + FMDL v2)` | `Live2D v1 (v9)` | `Live2D v1` |
| `config_file` | *(none)* | `1flist.dir` + `text/utf*.txt` | `USRDIR/envpsp.dat` | `USRDIR/envpsp.dat` | `USRDIR/envpsp.dat` | `USRDIR/envpsp.dat` |
| `multi_disc` | no | no | no | no | no | **yes (2 discs)** |
