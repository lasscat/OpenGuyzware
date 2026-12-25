# Changelog

All notable changes to OpenGuyzware are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

**Milestone 18**: Gen 3.0 Extras hub, desktop ending movie overlays, Android `.USM` cutscene playback parity, `ogw-script` modularization, visual QA targets, and Asset Leak Guard hardening.

### Added
- **Gen 3.0 Extras Hub (`ogw-engine::player::gen3_extras`, `ogw-gfx::hub_ui`)**:
  - Interactive **Free Photo 3D Studio** (`GalleryTab::FreePhoto`): 46 costumes, 27 stages with `stage_allowed` filtering, `.ags.phyre` skeletal motion clips, facial expression presets, orbit/zoom/pan camera controls (mouse drag, wheel, pinch-zoom, keyboard, gamepad), auto-turntable, and Hide HUD photo mode.
  - Interactive **SNS Timeline Browser** (`GalleryTab::Sns`): 5 heroine routes (`csv01_kirino`..`csv05_manami`), speaker avatar icons, schedule/event badges, and multi-input scrolling.
- **Desktop Gen 3.0 Ending Movie Overlays**: synchronized `ending_movie_script.dat/ending1..5.csv` keyframed Event CG overlay script playback locked to `.USM` playback PTS on `ogw-desktop`.
- **Android `.USM` Cutscene Playback Parity (`ogw-android::movie`, `PmfMediaCodecPlayer.kt`)**:
  - Pure-Rust `UsmDemuxer` staging into the 24-byte `OGWV` container with `codec_id` metadata at bytes `[22..24]` (H.264, MPEG-2, MPEG-1, VP9) plus optional decoded PCM16 RIFF `.wav` audio (`active_movie.wav`).
  - Hardware `MediaCodec` video rendering on `SurfaceView` synchronized with `AudioTrack` PCM `.wav` playback and interactive pause/resume/skip controls.
- **Visual QA Targets (`ogw-cli capture-frames`)**: added `UI_FREE_PHOTO` (`free-photo`) and `UI_SNS` (`sns`) overlay capture targets.

### Changed
- **Modularized `ogw-script` internals**: split monolithic `vm.rs` and `obj.rs` into `crates/ogw-script/src/vm/{mod.rs,dispatch.rs,gen3.rs,expr.rs,tests.rs}` and `crates/ogw-script/src/obj/{mod.rs,parser.rs,disasm.rs,tests.rs}`.
- **Synced documentation**: updated `README.md`, `docs/architecture.md`, and `docs/games/oreimo-happy-end.md` for Milestone 18 Gen 3.0 Extras, Android `.USM` parity, `ogw-script` layout, and new capture targets.

### Security
- **Asset Leak Guard hardening (`.github/workflows/asset-guard.yml`)**: added proprietary extensions (`.usm`, `.phyre`, `.gmo`, `.lbd`, `.ssb`, `.funi`, `.psp`) and magic headers (`CRID`, `PHYR`) to CI scanning.

## [0.2.0] - 2026-12-25

First tagged release covering **Milestones 0–17**: a clean-room cross-platform Rust reimplementation of the Guyzware visual novel engine supporting 11 verified PSP discs and Gen 3.0 PS3 *Oreimo Happy End* (`BLJS-10238`).

### Added
- **Gen 3.0 PS3 support (Milestones 15–16)**:
  - ISO9660 Level 3 multi-extent disc reading and `GPDA64BY` 64-bit archive container parsing (`ogw-vfs`).
  - Sony PhyreEngine `PHYR` `GCM\0` texture decoding, `.dae.phyre` skinned 3D mesh loading, and `.ags.phyre` skeletal animation playback (`ogw-gfx`).
  - CRI Sofdec2 `.USM` (`CRID`) demuxing with `@ALP` alpha-matte support (`ogw-video`).
  - Gen 3.0 script tables (`ENV/ENV_*.DAT`, `ending1..5.csv`), unencrypted `AFS2` v1 `HCA\0` audio support, 3D stage/camera handling, `gen3_catalog`, and fast 605-script automated auditing.
- **UI QA & automated auditing (Milestones 12–16)**:
  - Runtime diagnostics (`ogw-engine::diagnostics`), VM tracing, F10 live debug inspector, F11 diagnostic report/screenshot dumps, and `ogw-cli diagnose`.
  - Automated headless bug crawler (`ogw-cli audit`) with deterministic `bug_key` fingerprinting, `960×544` GPU screenshot capture, and deduplicated GitHub issue sync (`ogw-cli file-issues`).
  - `ogw-cli capture-frames` for headless Title Screen, script, and UI overlay suite visual QA (`--ui-screens`, `--overlays`, `--touch-hud`, `--save-dir`, `--font`).
- **Complete 11-disc PSP lineage (Milestones 0–11)**:
  - **VFS & container readers (`ogw-vfs`)**: ISO9660/UMD streaming, seekmap trees, recursive `GPDA`, gzip magic-byte sniffing, CRI `CPK ` (`CRILAYLA`), POSIX `.tar`, `TKM\0`, `Font.gf`, `PARAM.SFO`/`ICON0.PNG`/`PIC1.PNG` metadata, multi-disc hot-swapping, and loose-file override stacking.
  - **Graphics & UI (`ogw-gfx`)**: Sony PSP `GIM`, 13/22-slot bust-up bundles, swizzled `.PSP` textures, `.sup` TLV sprites, `Font.gf`/`PGF0`/bitmap fonts, `.tga`/`.pkg`, `wgpu` 2D/3D compositor with GPU transitions and post-effects, HiDPI `ab_glyph` text rendering with English word wrapping, CJK wrapping, kinsoku, and ruby/furigana, plus VN & Hub overlays (`vn_ui`, `hub_ui`).
  - **Audio & video (`ogw-audio`, `ogw-video`)**: pure-Rust `AFS`/`AWB`/`ACB` readers, `ADX`/`AHX`/`HCA` and Gen 1.0 voice `.dat` decoders with loop points and RMS lip-sync envelopes, and Sony `PSMF` (`.pmf`) demuxer.
  - **Script & portrait runtimes (`ogw-script`, `ogw-live2d`, `ogw-motionportrait`)**: Gen 1.0 `OBJ\0`/`BTD\0`, Gen 1.1–3.0 `.obj` bytecode, *Anohana* `ANO*_CMD/MES`, *Toaru Ensemble* `.ssb` stack VM, clean-room Live2D 1.x (`.moc`, `.mtn`, `.lbd`, `hit*.txt`), MotionPortrait v1/v2 (`ITOM`, `.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`, `.funi`), and Sony `.GMO` 3D rigs.
  - **Shared core & platform shells (`ogw-engine`, `ogw-desktop`, `ogw-android`, `ogw-cli`)**: Game Library Launcher with auto multi-disc pairing, `160×90` PNG save thumbnails, shared cross-disc `system.json`, Route Flowchart, Extras/Gallery Hub, Settings (`settings.json`), loose-file JSON fan-translation workflow (`dump-translations`/`verify-translations`), Desktop (`wgpu`/`winit`/`rodio`/`gilrs`), and Android (`arm64-v8a` `GameActivity`, Vulkan/GLES, AAudio, SAF pickers, native `MediaCodec` video).

### Changed
- **Release & packaging (Milestone 17)**:
  - Bumped workspace version and Android `versionName` to `0.2.0` (`versionCode = 2`).
  - Fixed Android release workflow packaging in `.github/workflows/release.yml` to copy `LICENSE` (`GPL-3.0-only`) instead of the former dual MIT/Apache license files.
  - Switched repository license to GNU GPL v3.0 (`GPL-3.0-only`) and aligned workspace MSRV to Rust `1.88`.
- **Modularity & polish (Milestones 16–17)**:
  - Decomposed `ogw-engine` internals into focused `assets/`, `scene/`, and `player/` module trees and modularized `ogw-cli` / `ogw-desktop` subsystems.
  - Polished VN UI rendering, compositor/engine state hygiene, BGM/SE fade-in/out/crossfade, backlog voice replay, confirmation dialogs, and multi-platform desktop/Android UX.
  - Updated documentation (`README.md`, `docs/architecture.md`, `docs/building.md`, `docs/modding.md`) to reflect `v0.2.0`, Gen 3.0 PS3 formats, and current module layout.

### Fixed
- **11-disc PSP all-scripts audit (Milestones 13–14)**: resolved opcode, jump-table, audio routing, lip-sync, and visual defects across all 4,340 verified PSP scripts (537,725 yields, 0 errors / 0 high-confidence findings / 0 spurious issues), including `.funi` default open-eye mesh visibility, `OP 1800` graphic banners, Shamisen `ITOM` eye-socket compositing, *Toradora!* layered portrait seams/alpha and overlay z-order, *Oreimo Tsuzuku* flashback/CG mapping and Disc 2 `OP 1900`, *Anohana* intra-script label jumps and portrait tween hygiene, *Toaru Ensemble* `.ssb` local call frames, and *Henneko* map select & `ZZ_*` loops.
- Fixed click deadlock/hang during `.pmf` cutscene playback and reset compositor transition targets when clearing caches.
