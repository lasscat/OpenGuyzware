# OpenGuyzware Architecture

OpenGuyzware is structured as a layered Rust workspace designed to isolate **format parsing**, **engine-version differences**, **portrait animation backends**, **game-specific gameplay modules**, and **platform shells** (Windows, macOS, Linux, Android).

## Design Principles

1. **Direct Disc / Folder Mounting**: End users point OpenGuyzware at a `.iso` file or extracted UMD directory—no manual archive unpacking required. Multi-disc titles (e.g., *Oreimo Tsuzuku*) mount Disc 1 and Disc 2 under a single logical library entry.
2. **Content-Sniffed VFS**: Never trust file extensions alone. Guyzware builds vary in whether they append `.dat` or `.gz`, and some builds add trailing spaces to GPDA names. `ogw-vfs` normalizes entry names and detects compression/container types by magic bytes (`1F 8B`, `GPDA`, `MIG.00.1PSP`, `HCA\0`, etc.).
3. **Virtual 480×272 Coordinate Space + Native HiDPI Rendering**: All script coordinates, UI anchors, and camera moves operate in the original PSP `480×272` logical space, while vector/mesh elements (Live2D `.moc`, MotionPortrait `.fmdl`, TrueType fonts) rasterize at native display resolution (1080p/4K/mobile retina).
4. **Unified `PortraitActor` Abstraction**: The scene graph and script VM interact with characters through a single `PortraitActor` interface, allowing Live2D 1.x, MotionPortrait, and static fallback sprites to coexist cleanly.
5. **Versioned `GameProfile` Layer**: Per-release differences—archive paths (`USRDIR/resource.dat` vs `INSDIR/RES.DAT`), script opcode tables, text encodings, save layouts, and special mechanics (Oreimo's O.I.S./Tsukkomi, Haruhi's S.O.S. tension, Toradora's items/clock)—live in isolated profiles inside `ogw-engine`.

## Crate Layout

| Crate | Status | Responsibility |
| :--- | :--- | :--- |
| `ogw-vfs` | Active (M1) | ISO9660 reader, directory mount, `UmdRangeReader` streaming, `MountedVfs` seekmap random-access reads with CRC-32/MPEG-2 & loose-file override stacking, `UMD_DATA.BIN` & `PARAM.SFO` parser, recursive GPDA reader (including anonymous sprite bundles), magic-byte gzip sniffer, engine-generation detector |
| `ogw-gfx` | Active (M5) | Sony PSP GIM (`MIG.00.1PSP`) decoder (RGBA5650/5551/4444/8888, INDEX4/8/16/32, PSP swizzle, CLUT, PSP DXT1/3/5), HiDPI `wgpu` 2D & projected-3D scene compositor in virtual `480×272` space (aspect-preserving letterboxing/pillarboxing, `Depth32Float` depth buffer with depth-tested & backface-culled 3D pipelines, interleaved quads and indexed textured triangle meshes `MeshCommand` with Alpha/Additive/Multiply blend pipelines, per-model transforms/tints, screen fade/flash quads, camera transforms), and pure-Rust `ab_glyph` Japanese TrueType/TTC glyph atlas with ruby/furigana (`《base：reading》`), emphasis tags, typewriter reveal, and VN UI overlays |
| `ogw-audio` | Active (M1) | Pure-Rust CRI `AFS` & `AWB` (`AFS2` + Gen 2.0 `CPK ` ITOC) container readers, clean-room `ADX`/`AHX`/`HCA` decoders with loop points, encryption flag detection, PCM RMS lip-sync envelope, `.wav.vol` parser, and WAV export |
| `ogw-video` | Active (M1) | Pure-Rust Sony `PSMF` (`.pmf`) header parser & MPEG-PS stream demuxer (H.264 video + ATRAC3plus audio elementary packets with 90 kHz PTS timestamps) |
| `ogw-script` | Active (M2) | `zz1/2/3.tmp` tables, `envpsp.dat` & `first.dat/text/*` parsers (Shift-JIS/UTF-16LE/UTF-8), pure-Rust `.obj` bytecode parser/disassembler (95 opcodes, 0 unknown across 1,232 scripts), companion GPDA `.wav.vol` voicepack parser, inline dialogue control-code parser, Unified Script IR, and deterministic headless `ScriptVm` (`VmHost` + save-state snapshots) |
| `ogw-live2d` | Active (M4) | 100% pure-Rust, Android-compatible clean-room Cybernoids Live2D 1.x parser & runtime: `.moc` v9 binary rig parser (48/48 models verified), `.mtn` ASCII motion curve parser & cross-fade player (1,271/1,271 motions verified), `hit*.txt` mask parser (63/63 masks verified), and real-time floating-point warp (`BDBoxGrid`) + rotation (`BDAffine`) deformer evaluator with auto-blink, breathing, and lip-sync (`PARAM_MOUTH_OPEN_Y`) |
| `ogw-motionportrait` | Active (M5) | 100% pure-Rust, Android-compatible clean-room MotionPortrait 2.5D & Guyzware 3D rig parser and real-time evaluator: `aim.res` / `amm.res` / `act.res` / `card.res` manifests, `mptable.dat.gz` emotion matrix, `.fskl` skeletons (340/340 verified), `.fmdl` 4-bone PSP skinned meshes (5,766/5,766 verified), `.fgeo2` 2D stage geometries (471/471 verified), `.fmot` keyframe tracks (1,478/1,478 verified), `.aim` scene graphs (286/286 verified), and `MP_*.dat` 2.5D depth-displaced busts (`ITOM` `face.dat` + `zmap.dat` + `changelist.dat`, 25/25 verified) with head orientation, eye gaze tracking, auto-blink, and lip-sync |
| `ogw-engine` | Active (M5) | `EngineProfile` & `GameProfile` registry, `VfsScriptHost`, clean-room fingerprinting, real-time `SceneRuntime` / `SceneHost` (`VmHost` driver with visual layer interpolation, screen fades/flashes, camera pan/shake, `Live2dPortraitActor` wired to `OP 1500` subcommands `2..21` + `MotionPortraitActor` wired to `OP 800..823` + `StaticSpritePortrait` `5xx` fallback with `VoicePack` + PCM RMS lip-sync, live BGM/SE/Voice asset resolution, typewriter/Auto/Skip-Read/Backlog/Choice/O.I.S./Tsukkomi/PMF handoff), and atomic JSON `SaveManager` |
| `ogw-cli` | Active (M5) | Reverse-engineering & validation CLI (`info`, `seekmap`, `gpda-list`, `fingerprint`, `gim-to-png`, `audio-to-wav`, `pmf-info`, `disasm`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`, `scene-smoke`, `verify --deep`) |
| `ogw-desktop` | Active (M5) | Native Windows / macOS / Linux `wgpu` + `winit` shell featuring both a **Playable Visual Novel Mode** (`--play`, live `SceneRuntime`, HiDPI `SceneCompositor` with live Live2D 1.x & MotionPortrait/3D rig portraits + Japanese/ruby UI, multi-channel `rodio` BGM/SE/Voice playback, Save/Load slots, Chapter Select) and the **Asset Explorer** (toggleable live via `F1`, including HiDPI **Live2D** `.moc`/`.mtn` and **MP / 3D Rig** `.fmdl`/`.fskl`/`.fgeo2`/`.fmot`/`.aim`/`MP_*.dat` interactive previewer tabs) |
| `android/` | Planned (M6) | Kotlin `GameActivity` + Gradle + `cargo-ndk` shell for Android (`arm64-v8a`) |

## Loose-File Mod & Translation Override Layer

To make fan translations and HD texture packs effortless without repacking ISOs, `ogw-vfs` will support stacking an optional host override directory on top of the mounted UMD/GPDA tree:

```text
Lookup order:
  1. <user-mods>/<GAME_ID>/<virtual_path>   (loose override file)
  2. Disc / INSDIR GPDA archive             (via seekmap or GPDA table)
  3. UMD root filesystem                    (ISO9660 / extracted folder)
```
