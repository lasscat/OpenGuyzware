# Guyzware Engine Versions & Game Catalog

Guyzware (ガイズウェア, 2006–2019; later merged into Colorful Inc.) iterated on a shared visual novel / adventure engine family across more than a decade of PlayStation releases. While core building blocks (**GPDA** nested archives, **seekmap** trees, **`.obj`** script bytecode, **`zz1/2/3.tmp`** script tables, and **Sony GIM/PMF/PGF** media) remained remarkably consistent, **middleware and packing conventions evolved significantly** between releases.

---

## Engine Generation Taxonomy

### Gen 1.0 — MotionPortrait Prototype Era (2007)
- **Representative Title**: *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`, PSP, Dec 2007)
- **Highlights**: First commercial PSP game using **MotionPortrait** via the `S.O.S.` (Seamless Operation System).
- **Status**: Awaiting local fingerprint verification to confirm archive names, GPDA version, and whether `.fmdl`/`.fgeo2` already existed in this exact form.

### Gen 1.1 — Mature MotionPortrait + CRI AFS Era (2009)
- **Verified Title**: *Toradora! Portable!* (`ULJS-00186`, PSP, Apr 2009; LE `ULJS-00185`)
- **Verified Structure**:
  - Main resource archive at `PSP_GAME/USRDIR/resource.dat` (425 MB, nested GPDA).
  - Media install path maps in `USRDIR/1flist.dir` (`disc0:`) and `USRDIR/3flist.dir` (`ms0:/PSP/SAVEDATA/ULJS00186DAT/`).
  - `USRDIR/first.dat` contains 8 nested entries (`image_sharing.dat`, `logo.dat`, `save.dat`, `script.dat`, `seekmap.dat`, `systemse.dat`, `text.dat`, `voice.dat`), no trailing spaces.
  - `seekmap.dat` is directly gzip-compressed ASCII text.
  - Compressed files explicitly carry `.gz` suffixes (`*.gim.gz`, `*.obj.gz`, `*.dat.gz`, `*.txt.gz`).
  - Character animation: MotionPortrait + 3D rig (`.fmdl`, `.fmot`, `.fgeo2`, `.fskl`, `.aim`, `.vol`, `mptable.dat.gz`, `aim.res.gz`, `amm.res.gz`).
  - Audio: CRI **AFS** (`bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`) + raw `.adx` & `.ahx` inside `first.dat` / `resource.dat`.
  - Scripts: 363 pairs (`<NAME>.obj.gz` + `<NAME>.dat.gz`), entry script `STARTPOINT`.

### Gen 2.0 — First Live2D + CRI ADX2 Era (2011)
- **Verified Title**: *Ore no Imouto ga Konna ni Kawaii Wake ga Nai Portable* (`ULJS-00358`, PSP, Jan 2011)
- **Verified Structure**:
  - Main resource archive moved to `PSP_GAME/INSDIR/RES.DAT` (515 MB, PSP Media Install directory).
  - Added `USRDIR/envpsp.dat` (UTF-16LE game/environment configuration; replaces `1flist.dir` / `3flist.dir` + `utf8.txt`/`utf16.txt`).
  - **GPDA trailing-space quirk**: entry names in `first.dat` (and sub-archives) carry a trailing ASCII space (`"script.dat "`, `"image_bg.dat "`).
  - `seekmap.dat` remains a direct gzip blob inside `first.dat` (header still calls root `resource.dat`).
  - Character animation switched from MotionPortrait to **Cybernoids Live2D 1.x** (`live2d.dat` containing `.moc`, `.mtn`, `hit*.txt`, `.gim` atlases; `O.I.S.` system).
  - Audio migrated from CRI AFS/ADX/AHX to **CRI ADX2 / AWB (AFS2) + HCA** (`bgm.awb`, `comment.awb`, `music.awb`, `se.awb`, `voice.awb`, and `.hca` in `systemse.dat`/`voice.dat`).
  - Scripts: 300 pairs (`<NAME>.obj.gz` + `<NAME>.dat.gz`), entry script `AASTARTPOINT`.

### Gen 2.0b — Cross-Platform PSP/PS3 Bridge (May 2011)
- **Representative Title**: *Suzumiya Haruhi no Tsuisou* (`NPJH-50401` PSP / `BLJS-10105` PS3, May 2011)
- **Highlights**: `S.O.S. II` system, timeline/phase-jump flowchart, PSP↔PS3 cross-save.
- **Status**: Awaiting local fingerprint to confirm MotionPortrait vs Live2D and AFS vs AWB/HCA.

### Gen 2.1 — Stripped Extensions + Multi-Disc Live2D Era (2012)
- **Verified Titles**: *Oreimo Portable ga Tsuzuku Wake ga Nai* (`NPJH-50568` Disc 1 & `NPJH-50569` Disc 2, PSP, May 2012)
- **Other Expected Gen 2.1 Titles**: *Boku wa Tomodachi ga Sukunai Portable* (*Haganai*, Feb 2012), *Anohana* (Aug 2012, 5pb.)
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
- **Known Changes**: 64-bit `GPDA64BY` containers on PS3, Sony Vita `GXT` textures instead of PSP `GIM`, higher native resolutions (544p / 720p / 1080p), newer `.moc` revisions. Out of scope until PSP milestones (M0–M6) are complete.

---

## Feature Flag Matrix

OpenGuyzware detects an engine profile from UMD layout and file headers rather than hardcoding game titles everywhere:

| Capability Flag | Gen 1.1 (Toradora) | Gen 2.0 (Oreimo 1) | Gen 2.1 (Oreimo 2) |
| :--- | :---: | :---: | :---: |
| `resource_path` | `USRDIR/resource.dat` | `INSDIR/RES.DAT` | `INSDIR/RES.DAT` |
| `gpda_trim_trailing_spaces` | safe (none) | **required** | safe (none) |
| `gpda_extensionless_dirs` | no | no | **yes** |
| `seekmap_nested_in_gpda` | no (`seekmap.dat`) | no (`seekmap.dat`) | **yes** (`seekmap/res.map.gz`) |
| `unsuffixed_gzip_members` | no | partial | **yes** |
| `audio_backend` | `CriAfs (ADX/AHX)` | `CriAwb (HCA)` | `CriAwb (HCA)` |
| `portrait_backend` | `MotionPortrait` | `Live2D_v1` | `Live2D_v1` |
| `config_file` | `1flist.dir` + `text/utf*.txt` | `USRDIR/envpsp.dat` | `USRDIR/envpsp.dat` |
| `multi_disc` | no | no | **yes (2 discs)** |
