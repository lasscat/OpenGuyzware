# OpenGuyzware TODO & Future Prompts

## Companion Emulator Side-by-Side Sync (RPCS3 & Vita3K)

- [x] Generalize the desktop emulator sync bridge (`crates/ogw-desktop/src/ppsspp.rs`) into a pluggable companion-emulator backend trait supporting **PPSSPP** (PSP), **RPCS3** (PS3 / Gen 3.0), and **Vita3K** (PS Vita).
- [x] Add RPCS3 side-by-side co-advance, screenshot capture, paired save-state teleports, and reference attachment into `HumanBugFlag` / `ReportsUiState`.
- [x] Add Vita3K side-by-side co-advance, screenshot capture, paired state/bookmark teleports, and reference attachment into `HumanBugFlag` / `ReportsUiState`.
- [x] Extend `HumanBugFlag`, `ogw-desktop` Reports Viewer/Editor, and `ogw-cli review` (`review.html`) to label reference frames by emulator (`PPSSPP`, `RPCS3`, `Vita3K`) while staying 100% backward-compatible with existing `flag.json` bundles.

> **Completed:** Implemented under `crates/ogw-desktop/src/companion/` (`mod.rs`, `transport.rs`, `ppsspp.rs`, `rpcs3.rs`, `vita3k.rs`) with CLI flags (`--ppsspp*`, `--rpcs3`, `--launch-rpcs3`, `--rpcs3-bin`, `--vita3k`, `--launch-vita3k`, `--vita3k-bin`), `OGW_PPSSPP_BIN` / `OGW_RPCS3_BIN` / `OGW_VITA3K_BIN` overrides, paired bookmarks under `diagnostics/companion-bookmarks/<disc_id>/` (reading legacy `diagnostics/ppsspp-bookmarks/<disc_id>/`), `HumanBugFlag::reference_emulator` with emulator-labeled `compare.png` headers, multi-emulator filtering/editing in `crates/ogw-desktop/src/reports_ui.rs`, and dynamic emulator filter chips/wipe labels in `review.html`.

---

### Ready-to-Use Implementation Prompt (RPCS3 & Vita3K Side-by-Side Sync)

> Copy and paste this prompt when ready to implement RPCS3 and Vita3K companion support:

```text
Add side-by-side companion emulator support for RPCS3 (PS3 / Gen 3.0 titles like BLJS-10238) and Vita3K (PS Vita titles) in OpenGuyzware, matching the UX and architecture of the existing PPSSPP sync bridge (`crates/ogw-desktop/src/ppsspp.rs`) and in-app Bug Reports Viewer/Editor (`crates/ogw-desktop/src/reports_ui.rs`).

Goals:
1. Shared Companion Emulator Abstraction (`crates/ogw-desktop/src/companion.rs` or `emulator_sync/`):
   - Refactor `crates/ogw-desktop/src/ppsspp.rs` into a clean multi-backend companion controller supporting:
     - `Ppsspp` (existing WebSocket `/debugger` backend for PSP)
     - `Rpcs3` (PS3 / Gen 3.0)
     - `Vita3k` (PS Vita)
   - Auto-select the default backend based on the active game's platform/generation (PS3 Gen 3.0 -> RPCS3, PS Vita -> Vita3K, PSP -> PPSSPP), while letting the user switch backends manually in the side-by-side panel or via CLI flags (`--rpcs3`, `--launch-rpcs3`, `--rpcs3-bin`, `--vita3k`, `--launch-vita3k`, `--vita3k-bin`).

2. RPCS3 Backend:
   - Auto-detect the RPCS3 executable on macOS (`/Applications/RPCS3.app/Contents/MacOS/rpcs3`), Linux (`rpcs3`, Flatpak/AppImage), and Windows (`rpcs3.exe`), plus `OGW_RPCS3_BIN`.
   - Launch RPCS3 directly against the current PS3 `EBOOT.BIN` / disc folder (`--no-gui` optional) alongside OpenGuyzware.
   - Co-advance / input mirroring (Circle/Cross confirm toggle, D-Pad, Cancel, L1/R1, Start/Select, hold-frame duration):
     - Research and use RPCS3's cleanest supported remote/IPC/virtual-pad/input-bridge mechanism (e.g., RPCS3 evdev/DSU/UDP virtual controller / IPC / window-targeted input fallback per OS) so OpenGuyzware can advance both engines simultaneously without stealing focus whenever possible.
   - Live reference frame capture:
     - Capture RPCS3's rendered frame cleanly (via RPCS3 screenshot/RPC/window-capture helper or monitored RPCS3 screenshot output folder) into PNG bytes for the live preview panel and bug report bundles.
   - Paired Teleports & Save States:
     - Integrate RPCS3 save states (`.savestate` / `savestates/<TITLE_ID>/` or quick-save slot trigger) with `diagnostics/companion-bookmarks/<disc_id>/` so Quick Save (`F5`), Quick Load (`F9`), Chapter Jump (`F3`), Flowchart jumps (`F`), "Pin Current Scene Teleport", and Reports -> "Jump to Script" teleport both OpenGuyzware and RPCS3 together.

3. Vita3K Backend:
   - Auto-detect the Vita3K executable on macOS (`/Applications/Vita3K.app/Contents/MacOS/Vita3K`), Linux (`Vita3K`), and Windows (`Vita3K.exe`), plus `OGW_VITA3K_BIN`.
   - Launch Vita3K directly against the current title ID (`-r <TITLE_ID>`) alongside OpenGuyzware.
   - Co-advance / input mirroring (Circle/Cross confirm toggle, D-Pad, Cancel, L/R, Start/Select) using Vita3K's cleanest cross-platform virtual controller / input bridge.
   - Live reference frame capture into PNG bytes for the side-by-side preview panel and bug report bundles.
   - Paired Teleports & Bookmarks:
     - Support Vita3K state/bookmark sync (or save-data snapshot sync when native savestates are unavailable) so Chapter Jump, Flowchart, and Bug Reports keep both sides easy to re-align and re-enter.

4. Clean-Room Bug Reports, Editing & Review Dashboard (`crates/ogw-engine` + `crates/ogw-desktop` + `crates/ogw-cli`):
   - Extend `HumanBugFlag` in `crates/ogw-engine/src/player/human_flag.rs` with an optional `#[serde(default, skip_serializing_if = "Option::is_none")] pub reference_emulator: Option<String>` (e.g. `"PPSSPP"`, `"RPCS3"`, `"Vita3K"`, defaulting to `"PPSSPP"` when `ppsspp_screenshot` is present for full backwards compatibility).
   - Update `compose_side_by_side_comparison_png` (or add a labeled variant) so the right tile header shows `"RPCS3"` or `"VITA3K"` instead of hardcoding `"PPSSPP"`.
   - Update `crates/ogw-desktop/src/reports_ui.rs` and `crates/ogw-engine/src/audit/review.rs` (`review.html`) so side-by-side tabs, wipe-slider labels, filter chips, and clean-room GitHub issue Markdown display the active reference emulator cleanly.
   - Follow all AGENTS.md clean-room rules: never commit ROMs, screenshots, saves, or local paths; keep all bookmarks/reports under `diagnostics/` (gitignored).

5. Verification (CI Parity):
   - Add unit tests for backend detection, CLI arg parsing, bookmark persistence, comparison strip labeling, and mock transport/protocol round-trips.
   - Run:
     - `cargo fmt --all -- --check`
     - `cargo test --workspace --all-targets`
     - `cargo clippy --workspace --all-targets -- -D warnings`
     - `cargo check --target aarch64-linux-android -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android`
```
