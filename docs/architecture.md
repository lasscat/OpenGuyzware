# OpenGuyzware Architecture

OpenGuyzware is structured as a layered Rust workspace designed to isolate **format parsing**, **engine-version differences**, **portrait animation backends**, **game-specific gameplay modules**, **shared VN presentation/input/hub/library core**, and **platform shells** (Windows, macOS, Linux, Android).

## Design Principles

1. **Zero-CLI Game Library & Auto Multi-Disc Pairing**: End users can launch `ogw-desktop` with no arguments (or use Android SAF pickers) to scan/add `.iso` files or extracted UMD directories. `GameLibrary` reads real PSP `PSP_GAME/ICON0.PNG`, `PSP_GAME/PIC1.PNG`, and `PARAM.SFO` titles directly from the disc, pairs multi-disc titles (e.g., *Oreimo Tsuzuku* `NPJH-50568` + `NPJH-50569`) automatically under one logical card via `logical_series_id`, and persists per-game mod/translation override folders, custom `.ttf`/`.otf` fonts, and last-played timestamps in `library.json`.
2. **Content-Sniffed VFS**: Never trust file extensions alone. Guyzware builds vary in whether they append `.dat` or `.gz`, and some builds add trailing spaces to GPDA names. `ogw-vfs` normalizes entry names and detects compression/container types by magic bytes (`1F 8B`, `GPDA`, `MIG.00.1PSP`, `HCA\0`, etc.).
3. **Virtual 480×272 Coordinate Space + Native HiDPI GPU Post-Processing**: All script coordinates, UI anchors, pointer/touch hit-testing, and camera moves operate in the original PSP `480×272` logical space, while vector/mesh elements (Live2D `.moc`, MotionPortrait `.fmdl`, TrueType/OpenType fonts) rasterize at native display resolution (1080p/4K/mobile retina). `SceneCompositor` renders the world pass into an offscreen render target (`scene_rt` + `prev_scene_rt`) and applies GPU transition & post-effect shaders (crossfade, horizontal/vertical wipe, iris/curtain mask, full-screen flash, camera shake, sepia/monochrome/tint color grading) before compositing crisp HiDPI UI overlays on top.
4. **Shared `VnPlayerCore` Across Desktop & Android**: Rendering (`SceneCompositor` command builder), HiDPI `GlyphAtlas` management, native **Title Screen & Main Menu**, **`160×90` PNG Save/Load Slot Thumbnail Grid**, interactive **Route Flowchart**, **Extras / Gallery Hub** (CG Gallery, Music & Cast Commentary Player, Movie Theater, Toradora animated 3D Card Viewer / Voice / MotionPortrait Clock extras), persistent **`settings.json`** (`UserSettings`), virtual `480×272` pointer/touch hit-testing, `AudioOutputBackend` cue dispatching, save slots, and shared cross-disc `SystemSave` live in `ogw-engine::player` so `ogw-desktop` and `ogw-android` share one pipeline with zero duplication.
5. **Unified `PortraitActor` Abstraction**: The scene graph and script VM interact with characters through a single `PortraitActor` interface, allowing Live2D 1.x, MotionPortrait 2.5D busts, companion animated 3D `.fmdl`+`.fskl`+`.fmot` rigs + `.fgeo2` stage props, and static fallback sprites to coexist cleanly.
6. **Versioned `GameProfile` Layer**: Per-release differences—archive paths (`USRDIR/resource.dat` vs `INSDIR/RES.DAT`), script opcode tables, text encodings, save layouts, flowchart schemas (`OP 900`–`902` vs `OP 1800` + `envpsp.dat`), gallery album tables (`albumlist.txt.gz` vs `omake/omake_cg/AlbumList.txt`), and special mechanics—live in isolated profiles inside `ogw-engine`.

## Crate Layout

| Crate | Status | Responsibility |
| :--- | :--- | :--- |
| `ogw-vfs` | Active (M9) | ISO9660 reader, directory mount, `UmdRangeReader` streaming, `MountedVfs` seekmap + loose Gen 1.0 UMD file listing/reads (`list_usrdir_files`, `read_virtual`) with CRC-32/MPEG-2 & loose-file override stacking, `MultiDiscMount` & `EnvPspDiscHeader` multi-disc hot-swapping, `UMD_DATA.BIN` / `PARAM.SFO` / `ICON0.PNG` / `PIC1.PNG` metadata extraction, recursive GPDA reader, magic-byte gzip sniffer, auto engine-generation detector (`Gen1_0` through `Gen2_1`) |
| `ogw-gfx` | Active (M9) | Sony PSP GIM (`MIG.00.1PSP`) decoder (RGBA5650/5551/4444/8888, INDEX4/8/16/32, PSP swizzle, CLUT, PSP DXT1/3/5), Gen 1.0 8-bit grayscale TGA depth-map decoder (`tga`) & `.pkg` UI sprite sheet parser (`pkg`), PNG RGBA decode/encode + bilinear `160×90` thumbnail downscaler (`image_io`), HiDPI `wgpu` 2D & projected-3D scene compositor with **offscreen GPU transition & post-effect pass** + GPU thumbnail readback, pure-Rust `ab_glyph` glyph atlas with **English/Latin word-boundary + CJK wrapping**, and HiDPI VN & Hub overlays (`vn_ui`, `hub_ui`) |
| `ogw-audio` | Active (M9) | Pure-Rust CRI `AFS` & `AWB` (`AFS2` + Gen 2.0/2.0b `CPK ` ITOC) container readers, clean-room `ADX`/`AHX` (22.05 kHz & 44.1 kHz MPEG-2 Layer II LSF) + Gen 1.0 voice `.dat` (`YakusokuVoiceDat` 60 Hz lip-sync + AHX wrapper) + `HCA` decoders with loop points, encryption flag detection, PCM RMS lip-sync envelope, `.wav.vol` parser, and WAV export |
| `ogw-video` | Active (M9) | 100% pure-Rust, Android-compatible Sony `PSMF` (`.pmf`, `PSMF0014` & `PSMF0015`) header parser, MPEG-PS H.264 + ATRAC3plus demuxer with 90 kHz PTS timestamps, and Sony PSP ATRAC3plus -> OpenMG `EA3` OMA framing helpers |
| `ogw-script` | Active (M9) | `zz1/2/3.tmp` tables, `envpsp.dat` & `first.dat/text/*` parsers (Shift-JIS/UTF-16LE/UTF-8), Gen 1.0 compact `OBJ\0` parser/disassembler + `BTD\0` S.O.S. topic & `map*.bin` parsers (71 opcodes, 640/640 Yakusoku scripts verified), Gen 1.1–2.1 `.obj` parser/disassembler (107 opcodes, 0 unknown across 1,774 `.obj` scripts including 542 Gen 2.0b Tsuisou scripts), companion GPDA `.wav.vol` voicepack parser, inline dialogue control-code parser, Unified Script IR, and deterministic headless `ScriptVm` (`VmHost` + save-state snapshots) |
| `ogw-live2d` | Active (M9) | 100% pure-Rust, Android-compatible clean-room Cybernoids Live2D 1.x parser & runtime: `.moc` v9 binary rig parser (48/48 models verified), `.mtn` ASCII motion curve parser & cross-fade player (1,271/1,271 motions verified), `hit*.txt` mask parser (63/63 masks verified), and real-time floating-point warp (`BDBoxGrid`) + rotation (`BDAffine`) deformer evaluator with auto-blink, breathing, and lip-sync (`PARAM_MOUTH_OPEN_Y`) |
| `ogw-motionportrait` | Active (M9) | 100% pure-Rust, Android-compatible clean-room MotionPortrait v1/v2 & Guyzware 3D Union rig parser and real-time evaluator: Gen 1.0 `ITOM` v1 `.mpb` + grayscale `.tga` depth maps (90/90 Yakusoku rigs verified), Gen 1.1 `aim.res`/`amm.res`/`act.res`/`card.res`/`mptable.dat.gz` + `.fskl` (340/340) + `.fmdl` v1 (5,766/5,766) + `.fgeo2` (471/471) + `.fmot` (1,478/1,478) + `.aim` (286/286) + `MP_*.dat` (25/25), and Gen 2.0b `.funi` 3D Union bundles + `Actor.csv`/`Scene.csv` (171/171 `.funi`, 168 `FSKL`, 1,608 `FMDL` v2, 29,494 `FMOT`, 4,666 `GIM`, 127 evaluated 3D rigs verified) |
| `ogw-engine` | Active (M9) | `EngineProfile` & `GameProfile` registry (`Gen1_0` through `Gen2_1`), `GameLibrary` (`library.json`, cover art caching, auto multi-disc pairing), `VfsScriptHost` + Gen 2.0b `RES.DAT` CSV loaders (`Charactersname.csv`, `itemlist.csv`, `hintmail.csv`, `pamphlet.dat/*.csv`, `stamp.csv`), real-time `SceneRuntime` / `SceneHost` (Gen 1.0 loose assets + `S.O.S.` `.btd` mood/tension/map + MP v1; Gen 1.1 Toradora MP + 3D rigs + `OP 803`; Gen 2.0/2.1 Live2D + O.I.S.; Gen 2.0b `S.O.S. II` `OP 1700`–`1706` + `.funi` 3D Union rigs + Timeline/Phase-Jump `OP 1100`/`1400` + Mikuru Hint Mail `OP 1600`; runtime loose-file JSON translation overrides), `FlowchartGraph`, `GalleryCatalog`, atomic JSON `SaveManager` + `160×90` PNG thumbnails + `SystemSave` + `UserSettings`, and shared `VnPlayerCore` |
| `ogw-cli` | Active (M9) | Reverse-engineering, library inspection, validation & fan-translation CLI (`info`, `scan-library`, `seekmap`, `gpda-list`, `fingerprint`, `gim-to-png`, `audio-to-wav`, `pmf-info`, `disasm`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`, `scene-smoke`, `multi-disc-smoke`, `dump-translations`, `verify-translations`, `verify --deep` across Gen 1.0, 1.1, 2.0, 2.0b, and 2.1) |
| `ogw-desktop` | Active (M9) | Native Windows / macOS / Linux `wgpu` + `winit` shell built on `VnPlayerCore`: zero-CLI Game Library Launcher, `160×90` GPU save thumbnails, gamepad input (`gilrs`), A/V-synced `PmfVideoPlayer`, multi-channel `rodio` mixer (including Gen 1.0 loose ADX/AHX & voice `.dat`), and toggleable Asset Explorer (`F1`, including loose Gen 1.0 UMD browsing and `.mpb`/`.funi` 3D rig inspection) |
| `ogw-android` & `android/` | Active (M9) | Native Android `cdylib` (`arm64-v8a`) + Kotlin `GameActivity` Gradle project built on `VnPlayerCore` with full Gen 1.0 / 1.1 / 2.0 / 2.0b / 2.1 parity: `android-activity` lifecycle with audio pause & auto-quicksave (+ `160×90` PNG thumbnail), native `wgpu` Vulkan/GLES, NDK AAudio mixer, SAF pickers, native Android `MediaCodec` + `AudioTrack` `.pmf` playback, and touch + hardware gamepad input |

## Loose-File Mod & Fan-Translation Override Layer

To make fan translations and HD texture packs effortless without repacking ISOs, `ogw-vfs` and `ogw-engine::translation` stack optional host override directories on top of the mounted UMD/GPDA tree (see [docs/modding.md](modding.md)):

```text
Lookup order:
  1. <user-mods>/<GAME_ID>/translations/<script_stem>.json  (runtime script text/choice overrides)
  2. <user-mods>/<GAME_ID>/<virtual_path>                   (loose texture/audio/table override file)
  3. Disc / INSDIR GPDA archive                             (via seekmap or GPDA table)
  4. UMD root filesystem                                    (ISO9660 / extracted folder)
```

## Library, Save Thumbnails, & Shared Multi-Disc Storage Layout

```text
<user-data>/OpenGuyzware/
├── library.json                           # Persistent GameLibrary catalog (paired discs, per-game mods, custom fonts, last-played timestamps)
├── covers/
│   ├── <SERIES_ID>_icon0.png              # Extracted PSP_GAME/ICON0.PNG cover art
│   └── <SERIES_ID>_pic1.png               # Extracted PSP_GAME/PIC1.PNG background banner
└── saves/
    └── <SERIES_ID>/
        ├── settings.json                  # UserSettings (volumes, text speed, Auto delay, Skip-Unread, custom font, Gallery Unlock-All)
        ├── system.json                    # Shared cross-disc SystemSave (G[*], zz2/zz3 read flags, unlocked CGs/BGMs, endings, Flowchart nodes)
        ├── quicksave.json + quicksave.png # Quick-save snapshot + 160x90 PNG thumbnail
        ├── slot_00.json + slot_00.png     # Save Slot 1 (play_time_secs, chapter_title, disc_id, dialogue_preview + 160x90 PNG thumbnail)
        └── ...
```
