# Changelog

All notable changes to OpenGuyzware are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

**Milestone 21**: Closed-loop Before/After fix verification (`ogw-engine::audit::verify_fix`, `ogw-cli verify-fix`), contact-sheet & 3-up strip compositors (`ogw-gfx::frame_qa`, `capture-frames --contact-sheet`), interactive Before/After wipe slider & final human sign-off (`verified_fixed` / `confirmed_fix`) in `review.html`, and `ogw-gfx` / `ogw-engine` module splits (`vn_ui/`, `flowchart/`, `player/gen3_extras/`).

### Added
- **3-Up Strip & Contact Sheet Compositors (`ogw-gfx::frame_qa`)**:
  - Added `compose_before_after_strip_rgba(before, after, diff, width, height)` emitting `[Before | After | Diff]` RGBA8 strips with 2 px dark-cyan divider borders.
  - Added `compose_contact_sheet_rgba(tiles, cols, tile_w, tile_h)` and `ContactSheetTile` grid compositor with dark slate background, subtle borders, bilinear tile scaling, and built-in 5×7 ASCII label header strips.
- **Deterministic Fix Verification Engine (`ogw-engine::audit::verify_fix`, `ogw-cli/src/verify_fix_cmd.rs`)**:
  - Added `FixVerificationTarget`, `FixVerificationConfig`, `FixVerificationRecord`, `FixVerificationStatus::{Fixed, StillFailing, ChangedNeedsHumanSignOff}`, `VerifyFixBatchReport`, `replay_target_state`, `verify_fix_target`, `load_verification_targets`, and `classify_fix_verification_status`.
  - Added `ogw-cli verify-fix <rom_path> [--flags <dir>] [--audit <json>] [--decisions <json>] [--out-dir <dir>] [--steps 200] [--threshold 0.005] [--tolerance 4] [--min-visual-change 0.001] [--width 960] [--height 544] [--no-pixel-qa]` replaying `(script_stem, pc, choice_path)` from `flag.json` bundles and/or `confirmed_fix` triage entries, re-running runtime diagnostics and `analyze_rendered_frame` pixel-QA, emitting `frames/before/*.png`, `frames/after/*.png`, `diffs/*_diff.png`, `diffs/*_strip.png`, `verify-fix-report.json`, and offline `review.html`, and exiting non-zero on any `StillFailing` target.
- **Contact Sheet Sweeps & Unified Review Merge (`ogw-cli`)**:
  - Extended `ogw-cli capture-frames` with `--contact-sheet`, `--contact-sheet-cols` (default `4`), `--contact-sheet-tile-width` (default `320`), and `--contact-sheet-tile-height` (default `180`), writing `<DISC_ID>_CONTACT_SHEET.png`.
  - Extended `ogw-cli review` with `--verify-fix <verify-fix-report.json>` to merge verification records into the unified offline `review.html` dashboard.
- **Interactive Before/After Wipe Slider & Final Sign-Off (`review.html`)**:
  - Added an interactive Before/After wipe comparator (range slider + pointer drag) on `verify-fix` and `visual_diff` cards alongside `3-Up Strip`, `Before`, `After`, and `Diff` view toggles (`Space` cycles modes).
  - Added `Sign Off Fixed` (`verified_fixed`) and `Reopen` (`confirmed_fix`) controls persisted in `triage-decisions.json` and honored by `file-issues` and `fix-queue.md`.

### Changed
- **`ogw-gfx` & `ogw-engine` modularization**:
  - Split `vn_ui.rs` into `crates/ogw-gfx/src/vn_ui/{mod.rs,dialogue.rs,overlays.rs,debug.rs,tests.rs}` with preserved `pub use` re-exports.
  - Split `flowchart.rs` into `crates/ogw-engine/src/flowchart/{mod.rs,extract.rs,layout.rs,tests.rs}` with preserved `pub use` re-exports.
  - Split `player/gen3_extras.rs` into `crates/ogw-engine/src/player/gen3_extras/{mod.rs,free_photo.rs,sns.rs,render.rs}` with preserved visibility and behavior.
- **Documentation**: updated [docs/visual-qa-workflow.md](docs/visual-qa-workflow.md), [docs/architecture.md](docs/architecture.md), `README.md`, and `CHANGELOG.md` for Milestone 21.

---

**Milestone 20**: Visual QA & human-in-the-loop review pipeline — live visual debug bounds (`Shift+F10`), one-click in-play bug flagger (`Shift+F11`), pixel-level frame QA & golden-frame diffing (`ogw-gfx::frame_qa`, `ogw-cli diff-frames`, `audit --pixel-qa`), offline human review dashboard & triage pipeline (`ogw-engine::audit::review`, `ogw-cli review`, `file-issues --decisions --confirmed-only`), and `ogw-gfx` core modularization (`compositor/` and `phyre_mesh/`).

### Added
- **Visual Debugging Overlays (`ogw-gfx::vn_ui`, `ogw-desktop`)**:
  - Added `push_visual_debug_bounds_ui`, toggled via `Shift+F10`, the top HUD `Bounds` button, or `PlayerAction::ToggleVisualDebugBounds`, rendering color-coded virtual `480×272` wireframes: green safe-area & dialogue-box guides, amber active 2D/Live2D/MotionPortrait/3D actor bounds, cyan interactive `UiHitRect`s/`TouchHudHitRect`s, and red live `VisualQaFlag` geometry violations.
- **One-Click In-Play Human Bug Flagger (`ogw-engine::player::human_flag`, `ogw-desktop`)**:
  - Added `HumanBugFlag` and `write_human_flag_bundle`, triggered via `Shift+F11` or the top HUD `Flag Bug` button.
  - Non-blocking modal captures defect category (`Portrait Alignment`, `Text/Ruby Clipping`, `Missing Layer/BG`, `3D Rig/Shading`, `UI Overlap`, `Audio/LipSync`, `Other`), severity (`Low`/`Medium`/`High`), and note, writing clean-room paired bundles (`clean.png`, `annotated.png`, `flag.json`) to `diagnostics/human-flags/<disc_id>_<script>_pc<pc>_<timestamp>/`.
- **Pixel-Level Frame QA & Golden-Frame Baseline Diffing (`ogw-gfx::frame_qa`, `ogw-cli`)**:
  - Added `analyze_rendered_frame` (solid/black/blank frames outside deep fades, asymmetric padded-edge black-bar bleed such as uncropped `512×512` textures, hot-magenta/corrupt or flat-clipping artifacts) and `lint_ui_layout` (virtual `480×272` out-of-bounds UI quads & hit-rects, unexpected hit-rect overlaps excluding intentional delete-in-card pairs, degenerate zero-area targets).
  - Added `ogw-cli diff-frames <baseline_dir> <candidate_dir> --out-dir <dir> [--threshold 0.005] [--tolerance 4]` computing RMSE, max channel delta, mean abs delta, and `changed_ratio`, emitting red-highlight diff PNGs, side-by-side `[Baseline | Candidate | Diff]` strips, `diff-report.json`, and `review.html`, exiting non-zero on threshold breach or dimension mismatch.
  - Extended `ogw-cli audit` with `--pixel-qa`, `--review-html`, and `--ignore-decisions <triage-decisions.json>`.
- **Offline Human Review Dashboard & Triage Pipeline (`ogw-engine::audit::review`, `ogw-cli`)**:
  - Added `TriageDecisionSet`, single-file 100% offline `review.html` generation (zero external CDN requests), and clean-room `fix-queue.md` export.
  - Added `ogw-cli review --audit <audit-report.json> [--human-flags diagnostics/human-flags] [--diffs <diff-report.json>] [--decisions <triage-decisions.json>] --out-dir <dir>` unifying audit findings, pixel-QA flags, visual diffs, and human flags with filters, Clean/Annotated/Diff toggles, reviewer notes, keyboard hotkeys (`F`/`A`/`D`/`J`/`K`/`Space`), and one-click exports.
  - Extended `ogw-cli file-issues` with `--decisions <triage-decisions.json>` and `--confirmed-only` to suppress `approved_false_positive` entries and optionally file only `confirmed_fix` issues.
- **Documentation**: added [docs/visual-qa-workflow.md](docs/visual-qa-workflow.md) and synced `docs/architecture.md`, `README.md`, `CHANGELOG.md`, and `AGENTS.md`.

### Changed
- **`ogw-gfx` core modularization**:
  - Split compositor into `crates/ogw-gfx/src/compositor/{mod.rs,shaders.rs,pipelines.rs,draw.rs,post_effects.rs,tests.rs}`.
  - Split PhyreEngine mesh module into `crates/ogw-gfx/src/phyre_mesh/{mod.rs,decode.rs,skinning.rs,shading.rs,synthetic.rs,tests.rs}`.

---

**Milestones 18–19**: Gen 3.0 Free Photo Studio v2, real SNS avatars & filter pills, 3D cel/half-Lambert shading, Android multi-touch & `.USM` parity, ending movie overlays, modularized crate layouts, visual QA targets, and Asset Leak Guard hardening.

### Added
- **Gen 3.0 Free Photo Studio v2 (`ogw-engine::player::gen3_extras`, `ogw-gfx::hub_ui`)**:
  - Wired all **14 `free_view_acc.csv` accessories** (`model.dat/acc_*.dat` `+<bone>` meshes) into an interactive **ACCESSORY** row.
  - Added smooth **pose cross-fading** (`begin_pose_crossfade` / `prev_body_pose` / `prev_hair_pose` / `blend_duration_secs`) when switching `.ags.phyre` motion clips.
  - Added **SNAP PHOTO** (`HIT_ACTION_P` / `P` key) clean HUD-free PNG capture saved to `<save_dir>/photos/<disc_id>_<timestamp>.png` with toast feedback.
  - Added interactive **`PhyreLightingPreset`** selection (`Studio`, `WarmSunset`, `CoolNight`, `Flat`).
- **Real SNS Portrait Avatars & Filter Pills (`ogw-engine::player::gen3_extras`, `ogw-gfx::hub_ui`)**:
  - Decodes real `character_icon.dat/tweeticon_00..19.dds.phyre` 5-column expression sprite sheets, cropping `110×110` cells per `icon_expr_id` (with GPDA and colored monogram fallbacks).
  - Added interactive `All` / `Choices` / `Events` / `Photos` filter pills (`HIT_ACTION_C..=F`).
- **3D Character & Stage Cel/Half-Lambert Shading (`ogw-gfx::phyre_mesh`, `compositor`)**:
  - Propagated NaN-safe cofactor/inverse-transpose vertex normals, added anime half-Lambert diffuse + grazing Fresnel rim highlight for character meshes (`PhyreRenderOptions::character()`), preserved natural stage albedo (`stage_opaque()`), added `PhyreLightingPreset`, and sanitized compositor vertex colors.
- **Android Multi-Touch Parity (`ogw-android::gesture`, `android_shell`)**:
  - Added `TouchGesture::PinchZoom(f32)` and `TouchGesture::TwoFingerDrag { dx, dy }` with multi-pointer forwarding directly to `VnPlayerCore::handle_pointer_drag` / `handle_pinch_zoom` for Free Photo 3D orbit/pan/zoom and SNS timeline touch scrolling.
- **Gen 3.0 Extras Hub (Milestone 18)**:
  - Interactive **Free Photo 3D Studio** (`GalleryTab::FreePhoto`): 46 costumes, 27 stages with `stage_allowed` filtering, `.ags.phyre` skeletal motion clips, facial expression presets, orbit/zoom/pan camera controls (mouse drag, wheel, pinch-zoom, keyboard, gamepad), auto-turntable, and Hide HUD photo mode.
  - Interactive **SNS Timeline Browser** (`GalleryTab::Sns`): 5 heroine routes (`csv01_kirino`..`csv05_manami`), speaker avatar icons, schedule/event badges, and multi-input scrolling.
- **Desktop Gen 3.0 Ending Movie Overlays**: synchronized `ending_movie_script.dat/ending1..5.csv` keyframed Event CG overlay script playback locked to `.USM` playback PTS on `ogw-desktop`.
- **Android `.USM` Cutscene Playback Parity (`ogw-android::movie`, `PmfMediaCodecPlayer.kt`)**:
  - Pure-Rust `UsmDemuxer` staging into the 24-byte `OGWV` container with `codec_id` metadata at bytes `[22..24]` (H.264, MPEG-2, MPEG-1, VP9) plus optional decoded PCM16 RIFF `.wav` audio (`active_movie.wav`).
  - Hardware `MediaCodec` video rendering on `SurfaceView` synchronized with `AudioTrack` PCM `.wav` playback and interactive pause/resume/skip controls.
- **Visual QA Targets (`ogw-cli capture-frames`)**: added `UI_FREE_PHOTO` (`free-photo`), `UI_FREE_PHOTO_CLEAN` (`free-photo-clean`, Hide HUD photo mode with active lighting & accessory), and `UI_SNS` (`sns`) overlay capture targets.

### Changed
- **Modularized crate layouts**:
  - `ogw-engine`: `crates/ogw-engine/src/audit/{mod.rs,crawler.rs,rules.rs,report.rs,github.rs,tests.rs}` and `crates/ogw-engine/src/script_host/{mod.rs,tables.rs,resolve.rs,smoke.rs,tests.rs}`.
  - `ogw-gfx`: `crates/ogw-gfx/src/hub_ui/{mod.rs,title.rs,save_load.rs,flowchart.rs,gallery.rs,gen3_extras.rs,settings.rs,tests.rs}`.
  - `ogw-script` (Milestone 18): `crates/ogw-script/src/vm/{mod.rs,dispatch.rs,gen3.rs,expr.rs,tests.rs}` and `crates/ogw-script/src/obj/{mod.rs,parser.rs,disasm.rs,tests.rs}`.
- **Synced documentation**: updated `README.md`, `docs/architecture.md`, and `docs/games/oreimo-happy-end.md` for Milestones 18–19 features, shading, multi-touch parity, modularized crate layouts, and visual QA capture targets.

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
