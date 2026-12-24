# Oreimo Portable ga Tsuzuku Wake ga Nai (俺の妹がこんなに可愛いわけがない ポータブルが続くわけがない)

- **Platform**: PlayStation Portable (PSP — 2 UMD Discs)
- **Release Date**: May 17, 2012 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `NPJH-50568` (Disc 1 — verified), `NPJH-50569` (Disc 2 — verified)
- **EBOOT Module Name**: `mysis`
- **Engine Generation**: **Gen 2.1 (Multi-Disc)**
- **Fingerprint Status**: **Verified (Both Discs)**

## Verified Archive & Asset Layout

- **Multi-Disc Structure**:
  - **Disc 1 (`NPJH-50568`)**: Revised edition of *Oreimo Portable* routes (`RES.DAT` = 203,726,848 bytes, `first.dat` = 1,742,848 bytes, 300 scripts, 13 `.moc`, 689 `.mtn`). `envpsp.dat` header flags `(is_disc1=1, is_disc2=0)`.
  - **Disc 2 (`NPJH-50569`)**: Sequel routes (`RES.DAT` = 205,637,632 bytes, `first.dat` = 2,058,240 bytes, 269 scripts, 24 `.moc`, 381 `.mtn`). `envpsp.dat` header flags `(is_disc1=0, is_disc2=1)`.
- **Gen 2.1 Visual Layer Indexing Quirk (Both Discs)**:
  - `OP 204/205/206` (`BG_SET`/`BG_OVERLAY_SET`/`BG_SUB_SET`) and `OP 208/209` (`EVENT_CG_SET`/`EVENT_CG_DIFF`) index `image_bg` (75 entries). `EVENT_CG_*` drives the sepia/greyed flashback backgrounds used in the prologue recap and memoir scenes, applying a desaturated warm-tone post-filter to the scene (UI stays unfiltered).
  - `OP 212/213` (`CUTIN_SET`/`CUTIN_ALT_SET`) index `image_event` (211 full-screen event CGs) directly; `image_cutin` holds 69 cut-in ornament strips unused by story scripts.
- **Gen 2.1 Format Changes (Both Discs)**:
  - Dropped `.dat` suffix on GPDA container names (`image_bg`, `live2d`, `script`, etc., 13 top-level containers).
  - `first.dat/seekmap` is now a nested GPDA wrapping `res.map.gz` (root named `res.dat`).
  - Un-suffixed gzipped payloads inside `first.dat` (e.g., `tt_guyzware.gim` starts with `1F 8B 08`).
  - Script entries use numeric prefixes:
    - Disc 1: `000scriptAASTARTPOINT.obj.gz` + `001voicepack.gz` (`zz1`=300, `zz2`=147, `zz3`=18,556).
    - Disc 2: `000script_AASTARTPOINT.obj.gz` + `001voicepack.gz` (`zz1`=269, `zz2`=63, `zz3`=18,663).
  - Audio: CRI ADX2 / AWB (`bgm.awb`, `comment.awb`, `music.awb`, `se.awb`, `voice.awb`) + `.hca` (`v1.02` & `v1.03`).
  - Video: Disc 1 has `OIP_OP/ED/GEB01/GEB02.pmf`; Disc 2 has `OIP_OP.pmf`, `OreImo_BS_ED2.pmf`, `OreImo_BS_ED_KA.pmf`.

## Implemented Gameplay & Multi-Disc Subsystems (Milestone 6)

- **Seamless Multi-Disc Mounting & Shared System Save**:
  - `ogw-vfs::MultiDiscMount` inspects `envpsp.dat` disc flags (`(1, 0)` vs `(0, 1)`) and unifies Disc 1 (`NPJH-50568`) and Disc 2 (`NPJH-50569`) under logical series ID `NPJH-50568`.
  - Shared `system.json` (`ogw-engine::SystemSave`) stores global script flags (`G[*]`), per-disc `zz2.tmp` visited choices, per-disc `zz3.tmp` read messages, unlocked CGs/BGMs, and cleared endings separately from per-slot story saves (`slot_XX.json`).
  - Launch both discs together in `ogw-desktop` via `--play --disc2 <disc2.iso>` and hot-swap anytime with `F8` / HUD button / Gamepad `R2` (or `DISC` touch HUD button on Android).
  - Verify cross-disc hot-swapping & shared `system.json` persistence headlessly via `ogw-cli multi-disc-smoke <disc1.iso> <disc2.iso>`.
- **Live2D O.I.S. `hit*.txt` Interaction Mask Hit-Testing**:
  - Pointer clicks and touch taps during active O.I.S. (`OP 1300`/`1301`) scenes map virtual `480×272` coordinates back into `.moc` canvas UV space and hit-test the character's `hit*.txt` binary masks (`hit00.txt`..`hit62.txt`), triggering Live2D O.I.S. reactions and visual feedback.
- **In-Game Clue/Chat & Email/BBS Popups (`OP 1600` & `OP 1700`)**:
  - `OreimoDocumentUi` (`OP 1600` clue/chat memos and `OP 1700` mail/BBS articles) renders via `ogw-gfx::push_oreimo_document_ui` with title/author/date headers and wrapped Japanese body text.
- **Live `.pmf` Cutscene Playback Bridge**:
  - `ogw-desktop` streams `PsmfDemuxer`'s H.264 + ATRAC3plus (`EA3` OMA) packets through runtime-detected `ffmpeg` into a live `wgpu` video quad + synced `rodio` audio, falling back cleanly to the skippable handoff card when `ffmpeg` is absent.
- **Milestone 14 Verified 100% All-Scripts Audit (Both Discs — 0E / 0H / 0M)**:
  - **Disc 1 (`NPJH-50568`, `300/300` scripts, `59,790` yields)** and **Disc 2 (`NPJH-50569`, `269/269` scripts, `42,114` yields)** both pass with **0 errors, 0 high-confidence, and 0 medium-confidence findings**.
  - Wired Gen 2.1 `OP 1900` (`OREIMO2_EXT`) local variable write and fixed companion voicepack ordinal indexing (companion voicepacks deduplicate repeated `voice_id` entries by first appearance, eliminating all 3,204 Disc 2 `missing_lip_sync` warnings).
