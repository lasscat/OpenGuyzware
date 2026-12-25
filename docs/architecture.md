# OpenGuyzware Architecture

OpenGuyzware is structured as a layered Rust workspace designed to isolate **format parsing**, **engine-version differences**, **portrait animation backends**, **game-specific gameplay modules**, **shared VN presentation/input/hub/library core**, and **platform shells** (Windows, macOS, Linux, Android).

## Design Principles

1. **Zero-CLI Game Library & Auto Multi-Disc Pairing**: End users can launch `ogw-desktop` with no arguments (or use Android SAF pickers) to scan/add `.iso` files or extracted UMD directories. `GameLibrary` reads real PSP `PSP_GAME/ICON0.PNG`, `PSP_GAME/PIC1.PNG`, and `PARAM.SFO` titles directly from the disc, pairs multi-disc titles (e.g., *Oreimo Tsuzuku* `NPJH-50568` + `NPJH-50569`) automatically under one logical card via `logical_series_id`, and persists per-game mod/translation override folders, custom `.ttf`/`.otf` fonts, and last-played timestamps in `library.json`.
2. **Content-Sniffed VFS**: Never trust file extensions alone. Guyzware builds vary in whether they append `.dat` or `.gz`, and some builds add trailing spaces to GPDA names. `ogw-vfs` normalizes entry names and detects compression/container types by magic bytes (`1F 8B`, `GPDA`, `MIG.00.1PSP`, `HCA\0`, etc.).
3. **Virtual 480×272 Coordinate Space + Native HiDPI GPU Post-Processing**: All script coordinates, UI anchors, pointer/touch hit-testing, and camera moves operate in the original PSP `480×272` logical space, while vector/mesh elements (Live2D `.moc`, MotionPortrait `.fmdl`, TrueType/OpenType fonts) rasterize at native display resolution (1080p/4K/mobile retina). `SceneCompositor` renders the world pass into an offscreen render target (`scene_rt` + `prev_scene_rt`) and applies GPU transition & post-effect shaders (crossfade, horizontal/vertical wipe, iris/curtain mask, full-screen flash, camera shake, sepia/monochrome/tint color grading) before compositing crisp HiDPI UI overlays on top.
4. **Shared `VnPlayerCore` Across Desktop & Android**: Rendering (`SceneCompositor` command builder), HiDPI `GlyphAtlas` management (with kinsoku line-breaking and per-line ruby/furigana rendering), native **Title Screen & Main Menu**, **`160×90` PNG Save/Load Slot Thumbnail Grid** (post-effect GPU thumbnails, timestamps, delete buttons, and confirmation dialogs), interactive **Backlog voice replay**, interactive **Route Flowchart** (drag-pan & search), **Extras / Gallery Hub** (CG Gallery, Music & Cast Commentary Player, Movie Theater, Toradora animated 3D Card Viewer / Voice / MotionPortrait Clock extras), expanded **`settings.json`** (`UserSettings`), virtual `480×272` pointer/touch hit-testing (with display-cutout safe-area insets via `touch_hud_top_inset_px`), `AudioOutputBackend` cue dispatching (with BGM/SE fades & crossfades), save slots, and shared cross-disc `SystemSave` live in `ogw-engine::player` so `ogw-desktop` and `ogw-android` share one pipeline with zero duplication.
5. **Unified `PortraitActor` Abstraction**: The scene graph and script VM interact with characters through a single `PortraitActor` interface, allowing Live2D 1.x, MotionPortrait 2.5D busts, companion animated 3D `.fmdl`+`.fskl`+`.fmot` rigs + `.fgeo2` stage props, and static fallback sprites to coexist cleanly.
6. **Versioned `GameProfile` Layer**: Per-release differences—archive paths (`USRDIR/resource.dat` vs `INSDIR/RES.DAT`), script opcode tables, text encodings, save layouts, flowchart schemas (`OP 900`–`902` vs `OP 1800` + `envpsp.dat`), gallery album tables (`albumlist.txt.gz` vs `omake/omake_cg/AlbumList.txt`), and special mechanics—live in isolated profiles inside `ogw-engine`.

## Crate Layout

| Crate | Status | Responsibility |
| :--- | :--- | :--- |
| `ogw-vfs` | Active (M11) | ISO9660 reader, directory mount, `UmdRangeReader` streaming, `MountedVfs` seekmap + loose Gen 1.0 + CRI `CPK ` (`CpkMode=1/3`, `TOC`/`ETOC`/`GTOC`, `CRILAYLA`) + POSIX `.tar` + `TKM\0` + `Font.gf` (`FONT`) container readers, CRC-32/MPEG-2 & loose-file override stacking, `MultiDiscMount` & `EnvPspDiscHeader` multi-disc hot-swapping, `UMD_DATA.BIN`/`PARAM.SFO`/`ICON0.PNG`/`PIC1.PNG` metadata extraction, recursive GPDA & magic-byte gzip sniffer, auto feature-flag engine-generation detector (`Gen1_0`, `Gen1_1`, `Gen1_1b`, `Gen2_0`, `Gen2_0b`, `Gen2_0c`, `Gen2_1`, `Gen2_2`, `CpkAno`, `CpkSsb`) |
| `ogw-gfx` | Active (M11) | Sony PSP GIM (`MIG.00.1PSP`) decoder (RGBA5650/5551/4444/8888, INDEX4/8/16/32, PSP swizzle, CLUT, PSP DXT1/3/5), 13/22-slot nameless-GPDA bust-up sprite bundle compositor (`bustup`), *Anohana* swizzled `.PSP` texture decoder (`psp_tex`), *Toaru* `.sup` TLV sprite & `.sbd` strip parsers (`sup`), `Font.gf`/`PGF0`/`ToaruBitmapFont` helpers (`bitmap_font`), Gen 1.0 `.tga` & `.pkg` decoders, PNG decode/encode + `160×90` thumbnail downscaler (`image_io`), HiDPI `wgpu` 2D & projected-3D scene compositor with offscreen GPU transition & post-effect pass + GPU thumbnail readback, `ab_glyph` glyph atlas with English + CJK wrapping, and HiDPI VN & Hub overlays (`vn_ui`, `hub_ui`) |
| `ogw-audio` | Active (M11) | Pure-Rust CRI `AFS`, `AWB` (`AFS2` + Gen 2.0/2.0b `CPK ` ITOC + Gen 2.0c mixed `CPK `+`AFS2`), and `@UTF` `ACB` cue-name table (`acb`) container readers; clean-room `ADX`/`AHX` (22.05 kHz & 44.1 kHz MPEG-2 Layer II LSF) + Gen 1.0 voice `.dat` (`YakusokuVoiceDat`) + `HCA` (`0x0101`–`0x0200`, 22.05/44.1/48 kHz) decoders with loop points, encryption flag detection, PCM RMS lip-sync envelope, `.wav.vol` parser, and WAV export |
| `ogw-video` | Active (M11) | 100% pure-Rust, Android-compatible Sony `PSMF` (`.pmf`, `PSMF0014` & `PSMF0015`) header parser, MPEG-PS H.264 + ATRAC3plus demuxer with 90 kHz PTS timestamps, and Sony PSP ATRAC3plus -> OpenMG `EA3` OMA framing helpers (verified 100% across all 74 `.pmf` cutscenes in the 11-ROM catalog) |
| `ogw-script` | Active (M11) | `zz1/2/3.tmp` tables, `envpsp.dat` & `first.dat/text/*` parsers (incl. *Ookami Kakushi* Actpedia/album tables & *Henneko* CSV/flowchart/Nekogami tables), Gen 1.0 compact `OBJ\0` + `BTD\0` + `map*.bin` (71 opcodes, 640/640), Gen 1.1–2.2 `.obj` parser/disassembler (`143` unique opcodes, 0 unknown across 2,946 `.obj` scripts incl. 176 Gen 1.1b Ookami & 322 Gen 2.2 Henneko with trailing footers & UTF-16LE `OP 1` expression evaluator), *Anohana* `ANO*_CMD/MES` + `ano3d` + `dat_key/map/uv` (`ano_vm`, 534/534), *Toaru Ensemble* `.ssb` 32-bit stack VM + `TMK\0` `MapData.dat` + `albumData.bin` (`ssb_vm`, 220/220), companion `.wav.vol` voicepacks, inline dialogue/ruby parser (`《base：reading》`, `≪RUBY≫...≪/RUBY≫`, `¶base《reading》`), Unified Script IR, and deterministic headless `ScriptVm` |
| `ogw-live2d` | Active (M11) | 100% pure-Rust, Android-compatible clean-room Cybernoids Live2D 1.x parser & runtime: `.moc` v9 binary rig parser with authored orphan-vertex tolerance (133/133 models verified across Gen 2.0/2.0c/2.1/2.2/`CpkSsb`), `.lbd` v8 bundle extractor (`lbd`, 10/10 Toaru bundles), `.mtn` ASCII/Shift-JIS motion curve parser & cross-fade player (8,157/8,157 motions verified), `hit*.txt` mask parser (84/84 masks verified), and real-time warp/rotation deformer evaluator with auto-blink, breathing, lip-sync, multi-texture support, and `OP 1500`/`OP 1080` dispatch |
| `ogw-motionportrait` | Active (M11) | 100% pure-Rust, Android-compatible clean-room MotionPortrait v1/v2, Guyzware 3D Union, & Sony `.GMO` 3D parser/evaluator: Gen 1.0 `ITOM` v1 `.mpb` + `.tga` (90/90), Gen 1.1 `.fskl`/`.fmdl` v1/`.fgeo2`/`.fmot`/`.aim`/`MP_*.dat`, Gen 2.0b `.funi` 3D Union bundles (171/171), and *Anohana* Sony `OMG.00.1PSP` `.gmo` 3D model/motion parser (`gmo`, 73/73 verified incl. 16 embedded GIMs) |
| `ogw-engine` | Active (M11) | `EngineProfile` & `GameProfile` registry covering all 11 verified PSP discs (`Gen1_0` through `Gen2_2` + `CpkAno` + `CpkSsb`), `GameLibrary`, `VfsScriptHost`, real-time `SceneRuntime` / `SceneHost` with isolated `#[serde(default)]` subsystem states (`Sos`, `Sos2`, `Haganai`, `Ookami`, `Henneko`, `Anohana`, `Toaru`), `FlowchartGraph`, `GalleryCatalog`, runtime loose-file JSON translation overrides, atomic JSON `SaveManager` + `160×90` PNG thumbnails + `SystemSave` + `UserSettings`, and shared `VnPlayerCore` |
| `ogw-cli` | Active (M16) | Reverse-engineering, library inspection, validation, automated audit & visual QA CLI (`info`, `scan-library`, `seekmap`, `gpda-list`, `fingerprint`, `gim-to-png`, `audio-to-wav`, `pmf-info`, `disasm`, `verify-scripts`, `verify-live2d`, `verify-motionportrait`, `scene-smoke`, `diagnose`, `audit`, `file-issues`, `capture-frames` incl. `--ui-screens`/`--overlays`/`--touch-hud`/`--save-dir`/`--font`, `multi-disc-smoke`, `dump-translations`, `verify-translations`, `verify --deep`) |
| `ogw-desktop` | Active (M16) | Native Windows / macOS / Linux `wgpu` + `winit` shell built on `VnPlayerCore`: zero-CLI Game Library Launcher, post-effect `160×90` GPU save thumbnails, fullscreen (`Alt+Enter`/`F12`), Flowchart/Gallery/Settings shortcuts (`F`/`G`/`O`), mouse-wheel & drag-pan navigation, gamepad input (`gilrs`), A/V-synced `PmfVideoPlayer`, multi-channel `rodio` mixer with BGM/SE fades, and toggleable Asset Explorer (`F1`) supporting GPDA, loose UMD, and CRI CPK archives |
| `ogw-android` & `android/` | Active (M16) | Native Android `cdylib` (`arm64-v8a`) + Kotlin `GameActivity` Gradle project built on `VnPlayerCore`: `android-activity` lifecycle with audio pause & auto-quicksave (+ `160×90` PNG thumbnail), native `wgpu` Vulkan/GLES, linearly interpolated NDK AAudio mixer with BGM/SE fades & crossfades, SAF pickers, native Android `MediaCodec` + `AudioTrack` `.pmf` playback, safe-area inset support, and touch (`Tap`, `DragMove`, `TwoFingerTap`, `LongPress`, 4-way swipes) + hardware gamepad input |

## Loose-File Mod & Fan-Translation Override Layer

To make fan translations and HD texture packs effortless without repacking ISOs, `ogw-vfs` and `ogw-engine::translation` stack optional host override directories on top of the mounted UMD/GPDA tree (see [docs/modding.md](modding.md)):

```text
Lookup order:
  1. <user-mods>/<GAME_ID>/translations/<script_stem>.json  (runtime script text/choice overrides)
  2. <user-mods>/<GAME_ID>/<virtual_path>                   (loose texture/audio/table override file)
  3. Disc / INSDIR GPDA archive                             (via seekmap or GPDA table)
  4. UMD root filesystem                                    (ISO9660 / extracted folder)
```

## Runtime diagnostics

`ogw-engine::diagnostics` attaches a `RuntimeDiagnostics` instance to `SceneHost`. The VM reports the instruction before dispatch, then variable writes, branch outcomes, invalid destinations and commands the host did not handle. The last 128 instructions retain numeric locations and outcomes. Full instruction strings are built on demand from cached IR or during tracing. The inspector builds its text and quads only when visible.

Resolution failures enter the diagnostic stream at the lookup site. The audio dispatcher also reports decoder and playback failures. Scene checks count dialogue frames without a visible background or CG and flag empty text, invalid transforms and offscreen actors. Persistent anomalies can span multiple frames, so frame counts and warning counts can differ.

Events carry a session sequence number, elapsed milliseconds, script ID, stem, PC, severity, category, code and message. `DiagnosticConfig` defaults to a 512-event ring. A separate warning and error history keeps verbose traces from displacing issues. Interactive history is bounded. The finite `diagnose` run retains all issues and uses a silent audio backend to exercise decoding. Log files append across sessions, while sequence numbers restart per session.

`SceneRuntime::diagnostic_report` snapshots disc metadata, VM variables, subsystem state, layers, actors, audio, resolution stats, counters, recent instructions and issues. F11 requests a dump after the desktop compositor and UI finish rendering. The renderer reads the surface directly when possible and otherwise uses a readable render target. `dump_report_to_dir` writes `ogw_diag_<disc_id>_<timestamp>.json` and an optional matching PNG. On Android, `AndroidSession::dump_diagnostic_snapshot` writes JSON under the private save directory. Warnings and errors appear in logcat under `OpenGuyzware`.

## Library, Save Thumbnails, & Shared Multi-Disc Storage Layout

```text
<user-data>/OpenGuyzware/
├── library.json                           # Persistent GameLibrary catalog (paired discs, per-game mods, custom fonts, last-played timestamps)
├── diagnostics/                          # F11 JSON reports and matching PNG screenshots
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
