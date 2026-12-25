# Ore no Imouto ga Konnani Kawaii Wake ga Nai. Happy End (俺の妹がこんなに可愛いわけがない。ハッピーエンド)

- **Platform**: PlayStation 3 (PS3)
- **Release Date**: September 2013 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `BLJS-10238` (Retail Disc — verified), `NPJB-00412` (PSN Digital)
- **Engine Generation**: **Gen 3.0** *(first verified PS3 / PhyreEngine / `GPDA64BY` title)*
- **Fingerprint Status**: **Verified**
- **Implementation Status**: **Playable + Milestones 18–19 Extras, Shading & Mobile Parity** *(Free Photo Studio v2 w/ accessories, pose cross-fading, lighting & SNAP PHOTO; SNS real `tweeticon` avatars & filter pills; cel/half-Lambert 3D shading; Ending Movie Overlays; Android multi-touch & `.USM` playback parity; `UI_FREE_PHOTO`/`UI_FREE_PHOTO_CLEAN`/`UI_SNS` QA targets)*

> **Clean-Room Scope:** This dossier records structural technical specifications, container formats, asset counts, and bytecode observations only. No copyrighted dialogue strings, media assets, or local filesystem paths are included.

---

## Verified Disc & Archive Layout

| Location | Size / Count | Notes |
| :--- | :--- | :--- |
| `PS3_GAME/USRDIR/RESOURCE.DAT` | 2.2 GB (3 extents) | **ISO9660 Level 3 multi-extent** file containing the main 64-bit `GPDA64BY` archive |
| Joliet SVD entry | 1 file | `free_photo_none_image_thumbnail.dat` (exposed via Joliet supplementary volume descriptor) |
| `PS3_GAME/USRDIR/FIRST.DAT` | 8.79 MB | Resident `GPDA64BY` archive (trailing spaces on container names) |
| `PS3_GAME/USRDIR/INIT.DAT` | 148 KB | Sony PhyreEngine shader package |
| `PS3_GAME/USRDIR/FONT.GF` | 13 pages + 3,770 glyphs | `13 × 512×512` `PHYR` BC3/DXT5 font atlas pages paired with a 3,770-entry glyph metric table |
| `PS3_GAME/USRDIR/ENV/ENV_*.DAT` | 44 files | Binary environment and game configuration tables (including `ENV_EXTRA_*` gallery tables) |
| `PS3_GAME/USRDIR/*.AWB` | 5 banks (15,287 tracks) | Unencrypted CRI `AFS2` v1 banks: `BGM.AWB` (30), `COMMENT.AWB` (31), `MUSIC.AWB` (31), `SE.AWB` (201), `VOICE.AWB` (14,994) |
| `PS3_GAME/USRDIR/MOVIE/*.USM` | 6 cutscenes | Unencrypted CRI Sofdec2 `.USM` (`CRID`) streams |

---

## Archive Format (`GPDA64BY`) & Seekmap

- **64-bit Little-Endian `GPDA64BY`**:
  - **24-byte header** (64-bit layout replacing the 32-bit `GPDA` header used on PSP).
  - **32-byte entry descriptors** supporting archives exceeding 4 GB / large offsets.
  - **Un-suffixed gzip payloads**: entries with `flags = 1` store gzip-compressed data without a `.gz` filename suffix.
  - **Trailing spaces**: container names carry trailing ASCII spaces, matching the Gen 2.0/2.2 naming quirk.
- **Seekmap**:
  - **9,102 lines** mapping the multi-extent archive layout.
  - **CRC-32/MPEG-2 verified** across ISO9660 Level 3 extent boundaries of `RESOURCE.DAT`.

---

## Graphics, Fonts & 3D (`PhyreEngine`)

- **Native Resolution**: `1280×720` (720p).
- **Texture Container**: Sony PhyreEngine `PHYR` `GCM\0` (`PTexture2D`), replacing PSP `MIG.00.1PSP` GIM textures.
- **Texture Inventory**: **2,984 `PTexture2D` textures** spanning four RSX/GCM pixel formats:
  - `0xa5` — linear `BGRA8`
  - `0x85` — Morton-swizzled `BGRA8`
  - `0x86` — BC1 / DXT1
  - `0x88` — BC3 / DXT5
- **Shaders**: `INIT.DAT` (148 KB) provides PhyreEngine shader binaries.
- **Font Atlas (`FONT.GF`)**: **13 × `512×512` `PHYR` DXT5** pages with **3,770** glyph entries.
- **3D Models & Skeletal Animation**:
  - `.dae.phyre` — 3D heroine rigs and **27** stage geometry archives (`RESOURCE.DAT/stage.dat/*.dae.phyre`, `238.6 MB` total; `W9GCM`, `a¨GCM`, and `[!GCM` class-table revisions). Decodes `PNode` scene graphs, `PMesh` skeletons (`m_skeletonMatrices` IBMs, `m_defaultPose`, `m_currentPose`, `m_matrixParents`, `m_matrixNames` ordered via `PString` `array_fixups`), `PMeshSegment` material indices, `PSkinBoneRemap`, `SkinWeights` (`4×f32`), and `SkinIndices` (`4×u8`) for row-vector linear blend skinning (`skin[b] = ibm[skel] * world[hier]`, `v' = v * M_v`).
  - **Multi-part heroine rigging**: `model.dat/*.dat` bundles may contain fallback costumes; assets resolve strictly to `<bundle>_body`, `<bundle>_hair`, and `<prefix>_base_face`, attaching `hair` and `face` to `body::world[head]` and `+<bone>` accessories (`+head_top`, `+head`, `+palm_r`) to their corresponding parent bone (case-insensitive lookup).
  - **Materials, UVs & Alpha-Mask Rendering**: Character DXT5 textures (`fmt=0x88`) encode a cel-shade/outline lighting mask in the alpha channel rather than opacity, so character meshes render opaque (`AlphaMode::Opaque`) with `flip_v = false` (`v = 0` at top of texture), `AddressMode::Repeat` UV wrapping, and per-segment texture disambiguation via `PAssetReferenceImport` subpath matching.
  - `.ags.phyre` — **1,023** skeletal motion files (`PAnimationSet` / `PAnimationClip` / `PAnimationChannel` / `PAnimationConstantChannel` / `PAnimationChannelTimes`), with clip names ordered strictly via `array_fixups`, LSB-first `m_keyType` bitmap decoding (`pointer_fixups`), `+4` float SIMD padding stripped from `3K+4` (T/S linear) and `4K+4` (R `xyzw` slerp) buffers, and `motion_list.dat` / `motion_complement.dat` blending (`150/400/500 ms` easing curves).
  - **Telephoto VN Camera (`OP 1705`)**: `subcmd=0` positions the eye/target `(x, y, z)` with `dur_ms` tweening (`z ∈ {5.0, 8.0}`, `y ∈ [1.15, 1.28]`), `subcmd=4` applies relative camera shake impulses, and `subcmd=8` sets `fov_y_deg` (`6.5°–9.0°` telephoto bust-up/two-shot framing); `subcmd=2` provides an initial preset without overriding `subcmd=8`.
  - **No Live2D (`.moc`/`.mtn`) and no MotionPortrait (`.mpb`/`.fmdl`) assets are present.**
- **2D Chat-ADV & UI Sprites**:
  - `script_chat_bg.dat` — 2D Chat-ADV backgrounds paired with character & window face layers.
  - `script_character.dat` — **280** 2D character sprites.
  - `script_window_face.dat` — **264** dialogue-window face icons (`ADV_<PREFIX>_<NN>.dds.phyre`, 24 prefixes).

---

## Scripts, VM & Data Tables

- **Script Bundles**: **605 nested `GPDA64BY` script bundles** totaling **910,100 instructions** across **67 unique opcodes**.
- **Bytecode Dialect**:
  - Little-endian `.obj` format with a **Gen 2.2-style source-line and filename footer**.
  - Adds bitwise-OR assignment operator **`AssignOp::BitOr`**.
  - Inline ruby markup uses **`《RUBY》...《RT》...《/RUBY》`**.
  - **Entry script**: `APR_NONE0000`.
- **Global Index Tables**: `zz1.tmp`, `zz2.tmp`, and `zz3.tmp` match the 605 script bundles exactly.
- **Per-Script Audio Bundles**: Nested `GPDA64BY` voicepacks paired with per-script SE `.dat` banks.
- **Scene, Event, Route & Subsystem Tables**:
  - `scene_list.csv` — **192** scenes.
  - `EventList_01.csv`..`EventList_05.csv` — 5 event table CSVs.
  - `OP 1009` — loads 3D stages from the **27** `stage.dat/*.dae.phyre` archives (with explicit filename mapping for `stage004_city_n_w`, `stage005_sea_e_w`, `Stage007_maunten`, and renumbered stages `Stage14..17` → `stage012..016`).
  - `OP 721` — route confirmation dialog (`VL_DLOG` / `?L41`), appearing 5 times in `APR_NONE0000` (once per heroine route, `0..=4`).
  - `ENV/ENV_EXTRA_*.DAT` — binary gallery and extras tables.
  - **SNS Subsystem (`sns.dat` & `ENV/ENV_SNS.DAT`)**: 5 route CSV folders (`SELECT`, `GOOD`, `STICK`, `THROUGH`, `TABLE`, `CHAT`, `C_TABLE`, `PHOTO`, `BAD`), 20 speaker codes matching `character_icon.dat/tweeticon_00..19.dds.phyre`, 60 status-frame thumbnails, and `ENV_SNS.DAT` (`25,980` B; 27 accounts, 11 level/multiplier tiers `1.0..=3.0`, 251 UTF-16LE UI template strings).
  - **Free Photo Session (`ENV/ENV_FREE_PHOTO_SESSION.DAT` & `free_photo_csv.dat`)**: `4,470` B config defining 5 heroine defaults (`y_off` & BG thumbnails), 27 stage entries, and `[9,9,9,10,9]` = **46** costume labels paired with `free_photo_costume.csv` (46×27 stage allow matrix), `free_photo_stage.csv` (27), `photo_data.dat` (`costume_data.csv` 22 / `stage_data.csv` 28), `free_view_chara.csv` (46), and `free_view_acc.csv` (14).

---

## Audio & Video

### Audio (`AFS2` v1 + `HCA\0`)
- All banks and embedded sound containers are **unencrypted** `AFS2` v1 wrapping unencrypted **`HCA\0`** streams (`0x0200` primary format plus **27 `0x0103` stubs**):

| Bank / Container | Track Count | Notes |
| :--- | :---: | :--- |
| `BGM.AWB` | 30 | Background music (`AFS2` v1, `HCA\0`) |
| `COMMENT.AWB` | 31 | Cast audio commentary (`AFS2` v1, `HCA\0`) |
| `MUSIC.AWB` | 31 | Music player / vocal tracks (`AFS2` v1, `HCA\0`) |
| `SE.AWB` | 201 | Sound effects (`AFS2` v1, `HCA\0`) |
| `VOICE.AWB` | 14,994 | Character voice lines (`AFS2` v1, `HCA\0`) |
| `systemse.dat` | 69 | Resident/system sound effects (`HCA\0`) |
| `system_voices.dat` | 205 | System voice clips (`HCA\0`) |

### Video (CRI Sofdec2 `.USM` + `@ALP` Alpha Matte)
- **6 unencrypted `.USM` cutscenes** under `PS3_GAME/USRDIR/MOVIE/*.USM` using CRI Sofdec2 **`CRID`** containers:
  - Video (`@SFV`): `1280×720` @ `29.97` fps MPEG-1 (`2,698` frames on `OP.USM`; `7,898` frames on `ENDING00..04.USM`).
  - Alpha matte (`@ALP`): separate `1280×720` MPEG-1 luma stream (`alpha_type = 1`, `color_space = 0`, 1:1 timestamp-locked with `@SFV`) present on all 5 ending movies (`ENDING00..04.USM`), absent on `OP.USM`.
  - Audio (`@SFA`): CRI ADX v4 (`44.1 kHz`, 2 ch).
  - **Ending Slideshow Overlay (`ending_movie_script.dat/ending1..5.csv`)**: keyframed `LAYER`, `ALPHA`, `POSITION` (3×3 anchor grid in `1280×720`), `SCALE`, `ROTATE` (tenths of a degree), and `ADD_*` commands compositing 10–15 Event CGs (`ending_event_cg.dat/00..14.dds.phyre`) behind/with the `@ALP`-masked ending movie (`102,069 ms` .. `249,584 ms`).

---

## Implemented Gen 3.0 Features & Platform Parity (Milestones 18–19)

- **Free Photo Studio v2 (`GalleryTab::FreePhoto`)**:
  - Interactive PhyreEngine 3D studio exposing all **46** costumes and **27** stages with per-costume `stage_allowed` filtering.
  - Interactive **ACCESSORY** row wiring all **14 `free_view_acc.csv` accessories** (`model.dat/acc_*.dat` `+<bone>` meshes).
  - Live `.ags.phyre` skeletal **motion clip** switching with smooth **pose cross-fading** (`begin_pose_crossfade` / `prev_body_pose` / `prev_hair_pose` / `blend_duration_secs`) and **facial expression** presets (mapped through `gen3_face_expr_alias`).
  - **`PhyreLightingPreset`** selector (`Studio`, `WarmSunset`, `CoolNight`, `Flat`) and **SNAP PHOTO** (`HIT_ACTION_P` / `P` key) clean HUD-free PNG capture saved to `<save_dir>/photos/<disc_id>_<timestamp>.png` with toast feedback.
  - Smooth **orbit / zoom / pan** camera controls (left-drag orbit, middle/right-drag pan, wheel/pinch zoom, optional auto-turntable, keyboard & gamepad controls) and a **Hide HUD** photo mode.
- **SNS Timeline Browser (`GalleryTab::Sns`)**:
  - Browses all **5** heroine routes (`csv01_kirino`..`csv05_manami`) sourced from `sns.dat` and `ENV/ENV_SNS.DAT`.
  - Renders real decoded `character_icon.dat/tweeticon_00..19.dds.phyre` 5-column expression sprite-sheet portraits (cropped `110×110` cells per `icon_expr_id`, with GPDA and colored monogram fallbacks).
  - Interactive **`All` / `Choices` / `Events` / `Photos` filter pills** (`HIT_ACTION_C..=F`), **schedule/event tags** (`CHAT`, `PHOTO`, `BAD`, `TABLE`, `EVENT`), and **multi-input scrolling** (mouse wheel, drag, keyboard, touch, and gamepad).
- **3D Character & Stage Cel/Half-Lambert Shading**:
  - Propagates NaN-safe cofactor/inverse-transpose vertex normals, applies anime half-Lambert diffuse + grazing Fresnel rim highlight for character meshes (`PhyreRenderOptions::character()`), keeps stage shading natural and albedo-preserving (`stage_opaque()`), supports `PhyreLightingPreset` (`Studio`, `WarmSunset`, `CoolNight`, `Flat`), and sanitizes compositor vertex colors.
- **Ending Movie Overlays (`ending1..5.csv`)**:
  - Desktop `.USM` ending movie playback synchronizes keyframed `ending_movie_script.dat/ending1..5.csv` Event CG overlays (`LAYER`, `ALPHA`, `POSITION`, `SCALE`, `ROTATE`) directly to `.USM` playback PTS.
- **Android Multi-Touch & `.USM` Cutscene Playback Parity**:
  - `ogw-android::gesture` adds `TouchGesture::PinchZoom(f32)` and `TouchGesture::TwoFingerDrag { dx, dy }`, forwarded through `android_shell.rs` to `VnPlayerCore::handle_pointer_drag` / `handle_pinch_zoom` for Free Photo 3D orbit/pan/zoom and SNS timeline touch scrolling.
  - `ogw-android::movie` demuxes CRI Sofdec2 `.USM` streams into framed `OGWV` video packets (carrying `codec_id` metadata at bytes `[22..24]` for H.264/MPEG-2/MPEG-1/VP9) plus decoded PCM16 `.wav` audio (`active_movie.wav`).
  - Native Kotlin `PmfMediaCodecPlayer` drives hardware `MediaCodec` video on `SurfaceView` synchronized with `AudioTrack` PCM `.wav` playback, including **pause / resume / skip** controls and graceful fallback card handling.
- **Visual QA Capture Targets (`ogw-cli capture-frames`)**:
  - Supports `ogw-cli capture-frames <iso> --overlays free-photo,free-photo-clean,sns` to capture headless `UI_FREE_PHOTO`, `UI_FREE_PHOTO_CLEAN` (Hide HUD photo mode with active lighting & accessory), and `UI_SNS` verification frames.

---

## Game-Specific Subsystems & Observed Version Quirks

- **ISO9660 Level 3 Multi-Extent + Joliet**: First verified Guyzware disc requiring multi-extent ISO9660 Level 3 reading (`RESOURCE.DAT` split across 3 extents) alongside Joliet SVD enumeration (`free_photo_none_image_thumbnail.dat`).
- **64-bit `GPDA64BY`**: Replaces the 32-bit `GPDA` header/entry tables of Gen 1.x–2.x while keeping trailing ASCII spaces on container names and un-suffixed gzip compression (`flags = 1`).
- **PhyreEngine 3D Replacement**: Replaces PSP Live2D 1.x and MotionPortrait middleware with Sony PhyreEngine `.dae.phyre` / `.ags.phyre` 3D heroine rigs and stages plus `PHYR` `GCM\0` `PTexture2D` textures at `1280×720`.
- **Hybrid Bytecode Evolution**: Combines Gen 2.2-style `.obj` source-line/filename footers with `AssignOp::BitOr`, `《RUBY》...《RT》...《/RUBY》` tags, nested `GPDA64BY` script/voice/SE bundles, and 44 binary `ENV/ENV_*.DAT` config/gallery tables.
- **Sofdec2 `.USM` Cutscenes**: Replaces PSP `PSMF` (H.264 + ATRAC3plus) with CRI Sofdec2 `CRID` (`1280×720` MPEG-1 + optional `@ALP` + ADX v4).
