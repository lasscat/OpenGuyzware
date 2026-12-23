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
| `ogw-vfs` | Active (M8) | ISO9660 reader, directory mount, `UmdRangeReader` streaming, `MountedVfs` seekmap random-access reads with CRC-32/MPEG-2 & loose-file override stacking, `MultiDiscMount` & `EnvPspDiscHeader` multi-disc hot-swapping, `UMD_DATA.BIN` / `PARAM.SFO` / `ICON0.PNG` / `PIC1.PNG` disc metadata extraction (`disc_meta`), recursive GPDA reader, magic-byte gzip sniffer, engine-generation detector |
| `ogw-gfx` | Active (M8) | Sony PSP GIM (`MIG.00.1PSP`) decoder (RGBA5650/5551/4444/8888, INDEX4/8/16/32, PSP swizzle, CLUT, PSP DXT1/3/5), PNG RGBA decode/encode + bilinear `160×90` thumbnail downscaler (`image_io`), HiDPI `wgpu` 2D & projected-3D scene compositor with **offscreen GPU transition & post-effect pass** (crossfade, wipe, iris/curtain, flash, camera shake, sepia/monochrome/tint) + GPU thumbnail readback (`capture_last_scene_thumbnail_rgba`), pure-Rust `ab_glyph` glyph atlas with **English/Latin word-boundary + CJK wrapping**, HiDPI in-game VN overlays (`vn_ui`), and native **Title / Save & Load Thumbnail Grid / Route Flowchart / Extras Gallery Hub / Toradora 3D Card Viewer & Clock / Settings** overlays (`hub_ui`) |
| `ogw-audio` | Active (M8) | Pure-Rust CRI `AFS` & `AWB` (`AFS2` + Gen 2.0 `CPK ` ITOC) container readers, clean-room `ADX`/`AHX`/`HCA` decoders with loop points, encryption flag detection, PCM RMS lip-sync envelope, `.wav.vol` parser, and WAV export |
| `ogw-video` | Active (M8) | 100% pure-Rust, Android-compatible Sony `PSMF` (`.pmf`) header parser, MPEG-PS H.264 + ATRAC3plus demuxer with 90 kHz PTS timestamps, and Sony PSP ATRAC3plus -> OpenMG `EA3` OMA framing helpers |
| `ogw-script` | Active (M8) | `zz1/2/3.tmp` tables, `envpsp.dat` & `first.dat/text/*` parsers (Shift-JIS/UTF-16LE/UTF-8), pure-Rust `.obj` bytecode parser/disassembler (96 opcodes, 0 unknown across 1,232 ROM scripts), companion GPDA `.wav.vol` voicepack parser, inline dialogue control-code parser, Unified Script IR, and deterministic headless `ScriptVm` (`VmHost` + save-state snapshots) |
| `ogw-live2d` | Active (M8) | 100% pure-Rust, Android-compatible clean-room Cybernoids Live2D 1.x parser & runtime: `.moc` v9 binary rig parser (48/48 models verified), `.mtn` ASCII motion curve parser & cross-fade player (1,271/1,271 motions verified), `hit*.txt` mask parser (63/63 masks verified), and real-time floating-point warp (`BDBoxGrid`) + rotation (`BDAffine`) deformer evaluator with auto-blink, breathing, and lip-sync (`PARAM_MOUTH_OPEN_Y`) |
| `ogw-motionportrait` | Active (M8) | 100% pure-Rust, Android-compatible clean-room MotionPortrait 2.5D & Guyzware 3D rig parser and real-time evaluator: `aim.res` / `amm.res` / `act.res` / `card.res` manifests, `mptable.dat.gz` emotion matrix, `.fskl` skeletons (340/340 verified), `.fmdl` 4-bone PSP skinned meshes (5,766/5,766 verified), `.fgeo2` 2D & projected-3D stage prop geometries (`build_stage_prop_mesh`, 471/471 verified), `.fmot` keyframe tracks (1,478/1,478 verified), `.aim` scene graphs (286/286 verified), and `MP_*.dat` 2.5D depth-displaced busts (25/25 verified) |
| `ogw-engine` | Active (M8) | `EngineProfile` & `GameProfile` registry, **`GameLibrary`** (`library.json`, recursive `.iso`/UMD scanning, cover art caching, auto multi-disc pairing, per-game mods/fonts), `VfsScriptHost`, real-time `SceneRuntime` / `SceneHost` (GPU transition & color-grading state, Live2D `OP 1500` + `hit*.txt` O.I.S. + `OP 1600`/`1700` popups, MotionPortrait `OP 800..823` with companion animated 3D `.fmdl`+`.fskl`+`.fmot` rigs & `.fgeo2` props + `OP 803`/`804` topic menus, Toradora location/map/inventory, multi-disc hot-swapping, runtime loose-file JSON translation overrides), **`FlowchartGraph`**, **`GalleryCatalog`** (interactive animated 3D Toradora Card Viewer with turntable yaw/zoom/motion/prop controls), atomic JSON `SaveManager` + `160×90` PNG thumbnails + `SystemSave` (`system.json`) + `UserSettings` (`settings.json`), and shared **`VnPlayerCore`** |
| `ogw-cli` | Active (M8) | Reverse-engineering, library inspection, validation & fan-translation CLI (`info`, `scan-library`, `seekmap`, `gpda-list`, `fingerprint`, `gim-to-png`, `audio-to-wav`, `pmf-info`, `disasm`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`, `scene-smoke`, `multi-disc-smoke`, `dump-translations`, `verify-translations`, `verify --deep`) |
| `ogw-desktop` | Active (M8) | Native Windows / macOS / Linux `wgpu` + `winit` shell built on `VnPlayerCore`: zero-CLI **Game Library Launcher** (`ICON0.PNG` card grid + `PIC1.PNG` hero banner + `rfd` OS file/folder pickers), seamless return-to-Library from Title Screen, `160×90` GPU save thumbnail capture, standard gamepad input (`gilrs`), A/V-synced `PmfVideoPlayer` with `UserSettings` volume scaling (`master * bgm`) and `P` pause/resume, multi-channel `rodio` mixer, and toggleable Asset Explorer (`F1`) |
| `ogw-android` & `android/` | Active (M8) | Native Android `cdylib` (`arm64-v8a`) + Kotlin `GameActivity` Gradle project (`cargo-ndk`) built on `VnPlayerCore`: `android-activity` lifecycle with audio pause & auto-quicksave (+ `160×90` PNG thumbnail), native `wgpu` Vulkan/GLES with GPU post-effects, NDK **AAudio** multi-channel PCM mixer, **SAF pickers** via JNI (`nativeSetOverrideDir`, `nativeSetCustomFont`, `nativeOpenLibraryPicker`) + persistent `android_session.json`, **native Android `MediaCodec` + `AudioTrack` `.pmf` cutscene player** (`PmfMediaCodecPlayer.kt`, no `ffmpeg`), full touch gestures & complete Android hardware gamepad mapping (analog stick scrolling, `L2`/`R2` Quick-Load/Disc Switch, `Back` navigation) |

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
