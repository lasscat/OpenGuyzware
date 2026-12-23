# OpenGuyzware Architecture

OpenGuyzware is structured as a layered Rust workspace designed to isolate **format parsing**, **engine-version differences**, **portrait animation backends**, **game-specific gameplay modules**, **shared VN presentation/input core**, and **platform shells** (Windows, macOS, Linux, Android).

## Design Principles

1. **Direct Disc / Folder Mounting & Multi-Disc Sessions**: End users point OpenGuyzware at a `.iso` file or extracted UMD directory—no manual archive unpacking required. Multi-disc titles (e.g., *Oreimo Tsuzuku* Disc 1 `NPJH-50568` + Disc 2 `NPJH-50569`) mount via `MultiDiscMount` under a single logical library session with seamless Disc 1 ↔ Disc 2 hot-swapping and a shared `system.json` System Save.
2. **Content-Sniffed VFS**: Never trust file extensions alone. Guyzware builds vary in whether they append `.dat` or `.gz`, and some builds add trailing spaces to GPDA names. `ogw-vfs` normalizes entry names and detects compression/container types by magic bytes (`1F 8B`, `GPDA`, `MIG.00.1PSP`, `HCA\0`, etc.).
3. **Virtual 480×272 Coordinate Space + Native HiDPI Rendering**: All script coordinates, UI anchors, pointer/touch hit-testing, and camera moves operate in the original PSP `480×272` logical space, while vector/mesh elements (Live2D `.moc`, MotionPortrait `.fmdl`, TrueType fonts) rasterize at native display resolution (1080p/4K/mobile retina).
4. **Shared `VnPlayerCore` Across Desktop & Android**: Rendering (`SceneCompositor` command builder), HiDPI `GlyphAtlas` management, virtual `480×272` pointer/touch hit-testing, `AudioOutputBackend` cue dispatching, save slots, and shared cross-disc `SystemSave` live in `ogw-engine::player` so `ogw-desktop` and `ogw-android` share one pipeline with zero duplication.
5. **Unified `PortraitActor` Abstraction**: The scene graph and script VM interact with characters through a single `PortraitActor` interface, allowing Live2D 1.x, MotionPortrait, and static fallback sprites to coexist cleanly.
6. **Versioned `GameProfile` Layer**: Per-release differences—archive paths (`USRDIR/resource.dat` vs `INSDIR/RES.DAT`), script opcode tables, text encodings, save layouts, and special mechanics (Oreimo's O.I.S./`hit*.txt`/Tsukkomi/`OP 1600`/`1700` documents, Toradora's `OP 803` MotionPortrait topic menus, `placename.txt.gz` locations, and `ItemList.csv.gz` inventory)—live in isolated profiles inside `ogw-engine`.

## Crate Layout

| Crate | Status | Responsibility |
| :--- | :--- | :--- |
| `ogw-vfs` | Active (M6) | ISO9660 reader, directory mount, `UmdRangeReader` streaming, `MountedVfs` seekmap random-access reads with CRC-32/MPEG-2 & loose-file override stacking, **`MultiDiscMount` & `EnvPspDiscHeader` multi-disc session hot-swapping**, `UMD_DATA.BIN` & `PARAM.SFO` parser, recursive GPDA reader, magic-byte gzip sniffer, engine-generation detector |
| `ogw-gfx` | Active (M6) | Sony PSP GIM (`MIG.00.1PSP`) decoder (RGBA5650/5551/4444/8888, INDEX4/8/16/32, PSP swizzle, CLUT, PSP DXT1/3/5), HiDPI `wgpu` 2D & projected-3D scene compositor in virtual `480×272` space (`Depth32Float`, interleaved quads & indexed meshes, Alpha/Additive/Multiply blend pipelines, in-place dynamic texture updates for live PMF video frames), pure-Rust `ab_glyph` Japanese/ruby glyph atlas, and HiDPI VN UI overlays (dialogue, choices, O.I.S., Tsukkomi, Toradora `OP 803` topic menu + date/location/inventory/map HUD, Oreimo `OP 1600`/`1700` document popups, and slim mobile touch HUD bar) |
| `ogw-audio` | Active (M1) | Pure-Rust CRI `AFS` & `AWB` (`AFS2` + Gen 2.0 `CPK ` ITOC) container readers, clean-room `ADX`/`AHX`/`HCA` decoders with loop points, encryption flag detection, PCM RMS lip-sync envelope, `.wav.vol` parser, and WAV export |
| `ogw-video` | Active (M6) | 100% pure-Rust, Android-compatible Sony `PSMF` (`.pmf`) header parser, MPEG-PS H.264 + ATRAC3plus demuxer with 90 kHz PTS timestamps, and Sony PSP ATRAC3plus -> OpenMG `EA3` OMA framing helpers |
| `ogw-script` | Active (M6) | `zz1/2/3.tmp` tables, `envpsp.dat` & `first.dat/text/*` parsers (Shift-JIS/UTF-16LE/UTF-8), pure-Rust `.obj` bytecode parser/disassembler (96 opcodes including `OP 713` place display, 0 unknown across 1,232 ROM scripts), companion GPDA `.wav.vol` voicepack parser, inline dialogue control-code parser, Unified Script IR, and deterministic headless `ScriptVm` (`VmHost` + save-state snapshots) |
| `ogw-live2d` | Active (M4) | 100% pure-Rust, Android-compatible clean-room Cybernoids Live2D 1.x parser & runtime: `.moc` v9 binary rig parser (48/48 models verified), `.mtn` ASCII motion curve parser & cross-fade player (1,271/1,271 motions verified), `hit*.txt` mask parser (63/63 masks verified), and real-time floating-point warp (`BDBoxGrid`) + rotation (`BDAffine`) deformer evaluator with auto-blink, breathing, and lip-sync (`PARAM_MOUTH_OPEN_Y`) |
| `ogw-motionportrait` | Active (M5) | 100% pure-Rust, Android-compatible clean-room MotionPortrait 2.5D & Guyzware 3D rig parser and real-time evaluator: `aim.res` / `amm.res` / `act.res` / `card.res` manifests, `mptable.dat.gz` emotion matrix, `.fskl` skeletons (340/340 verified), `.fmdl` 4-bone PSP skinned meshes (5,766/5,766 verified), `.fgeo2` 2D stage geometries (471/471 verified), `.fmot` keyframe tracks (1,478/1,478 verified), `.aim` scene graphs (286/286 verified), and `MP_*.dat` 2.5D depth-displaced busts (`ITOM` `face.dat` + `zmap.dat` + `changelist.dat`, 25/25 verified) |
| `ogw-engine` | Active (M6) | `EngineProfile` & `GameProfile` registry, `VfsScriptHost`, clean-room fingerprinting, real-time `SceneRuntime` / `SceneHost` (Live2D `OP 1500` + `hit*.txt` O.I.S. hit-testing + `OP 1600`/`1700` document popups, MotionPortrait `OP 800..823` + interactive `OP 803`/`804` `mptable.dat` topic menus, Toradora location/map/inventory tracking, multi-disc hot-swapping), atomic JSON `SaveManager` + shared cross-disc **`SystemSave` (`system.json`)**, and shared **`VnPlayerCore` / `AudioOutputBackend` / `PlayerAction`** reusable player module |
| `ogw-cli` | Active (M6) | Reverse-engineering & validation CLI (`info`, `seekmap`, `gpda-list`, `fingerprint`, `gim-to-png`, `audio-to-wav`, `pmf-info`, `disasm`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`, `scene-smoke`, `multi-disc-smoke`, `verify --deep`) |
| `ogw-desktop` | Active (M6) | Native Windows / macOS / Linux `wgpu` + `winit` shell built on `VnPlayerCore`, adding `--disc2` multi-disc switching (`F8`), standard gamepad input (`gilrs`), optional runtime-detected `ffmpeg` `.pmf` H.264 + ATRAC3plus cutscene playback bridge (with graceful fallback handoff card), multi-channel `rodio` audio, and toggleable Asset Explorer (`F1`) |
| `ogw-android` & `android/` | Active (M6) | Native Android `cdylib` (`arm64-v8a`) + Kotlin `GameActivity` Gradle project (`cargo-ndk`) built on `VnPlayerCore`: `android-activity` lifecycle with audio pause & auto-quicksave, native `wgpu` Vulkan (with GLES fallback), NDK **AAudio** multi-channel PCM mixer with live voice RMS lip-sync, mobile touch gestures (tap, two-finger tap/long-press Hide UI, swipe Backlog, slim touch HUD bar), and Android Storage Access Framework `.iso`/folder picker |

## Loose-File Mod & Translation Override Layer

To make fan translations and HD texture packs effortless without repacking ISOs, `ogw-vfs` supports stacking optional host override directories on top of the mounted UMD/GPDA tree:

```text
Lookup order:
  1. <user-mods>/<GAME_ID>/<virtual_path>   (loose override file)
  2. Disc / INSDIR GPDA archive             (via seekmap or GPDA table)
  3. UMD root filesystem                    (ISO9660 / extracted folder)
```

## Shared Multi-Disc Save Architecture

Story save slots (`slot_00.json`..`slot_XX.json`, `quicksave.json`) are stored separately from the shared cross-disc **System Save** (`system.json`):

```text
<user-data>/OpenGuyzware/saves/<SERIES_ID>/
├── system.json        # Shared global flags (G[*]), per-disc zz2 visited choices, per-disc zz3 read messages, unlocked CGs/BGMs, cleared endings
├── quicksave.json     # Quick-save slot (also written automatically on Android Pause)
├── slot_00.json       # Story Save Slot 1 (records disc_id so loading auto-switches disc if mounted)
└── ...
```
