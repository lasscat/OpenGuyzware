# Ore no Imouto ga Konnani Kawaii Wake ga Nai. Happy End (俺の妹がこんなに可愛いわけがない。ハッピーエンド)

- **Platform**: PlayStation 3 (PS3)
- **Release Date**: September 2013 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `BLJS-10238` (Retail Disc — verified), `NPJB-00412` (PSN Digital)
- **Engine Generation**: **Gen 3.0** *(first verified PS3 / PhyreEngine / `GPDA64BY` title)*
- **Fingerprint Status**: **Verified**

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
- **3D Models & Animation**:
  - `.dae.phyre` — 3D heroine models and stage geometry (PhyreEngine COLLADA-compiled assets).
  - `.ags.phyre` — animation assets.
  - **No Live2D (`.moc`/`.mtn`) and no MotionPortrait (`.mpb`/`.fmdl`) assets are present.**
- **2D Character & UI Sprites**:
  - `script_character.dat` — **280** 2D character sprites.
  - `script_window_face.dat` — **264** dialogue-window face icons.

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
- **Scene, Event & Gallery Tables**:
  - `scene_list.csv` — **192** scenes.
  - `EventList_01.csv`..`EventList_05.csv` — 5 event table CSVs.
  - `ENV/ENV_EXTRA_*.DAT` — binary gallery and extras tables.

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

### Video (CRI Sofdec2 `.USM`)
- **6 unencrypted `.USM` cutscenes** under `PS3_GAME/USRDIR/MOVIE/*.USM` using CRI Sofdec2 **`CRID`** containers:
  - Video (`@SFV`): `1280×720` MPEG-1.
  - Alpha mask (`@ALP`): optional alpha-channel plane present on ending cutscenes.
  - Audio (`@SFA`): CRI ADX v4.

---

## Game-Specific Subsystems & Observed Version Quirks

- **ISO9660 Level 3 Multi-Extent + Joliet**: First verified Guyzware disc requiring multi-extent ISO9660 Level 3 reading (`RESOURCE.DAT` split across 3 extents) alongside Joliet SVD enumeration (`free_photo_none_image_thumbnail.dat`).
- **64-bit `GPDA64BY`**: Replaces the 32-bit `GPDA` header/entry tables of Gen 1.x–2.x while keeping trailing ASCII spaces on container names and un-suffixed gzip compression (`flags = 1`).
- **PhyreEngine 3D Replacement**: Replaces PSP Live2D 1.x and MotionPortrait middleware with Sony PhyreEngine `.dae.phyre` / `.ags.phyre` 3D heroine rigs and stages plus `PHYR` `GCM\0` `PTexture2D` textures at `1280×720`.
- **Hybrid Bytecode Evolution**: Combines Gen 2.2-style `.obj` source-line/filename footers with `AssignOp::BitOr`, `《RUBY》...《RT》...《/RUBY》` tags, nested `GPDA64BY` script/voice/SE bundles, and 44 binary `ENV/ENV_*.DAT` config/gallery tables.
- **Sofdec2 `.USM` Cutscenes**: Replaces PSP `PSMF` (H.264 + ATRAC3plus) with CRI Sofdec2 `CRID` (`1280×720` MPEG-1 + optional `@ALP` + ADX v4).
