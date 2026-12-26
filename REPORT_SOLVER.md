# OpenGuyzware Report Solver Guide (Harness-Agnostic)

This document is a self-contained operating manual for **any** AI coding agent or human contributor tasked with investigating, fixing, verifying, committing, and pushing fixes for OpenGuyzware bug reports (live human flags, PPSSPP/emulator comparison reports, automated audit findings, or GitHub issues).

---

## 1. Strict Clean-Room & Legal Rules (Mandatory — Zero Exceptions)

Read [AGENTS.md](AGENTS.md) and [LEGAL.md](LEGAL.md) before modifying anything. You **MUST** follow these rules at all times:

1. **Never commit copyrighted game files or captures**:
   - Never stage or commit `.iso`, `.gim`, `.obj`, `.adx`, `.ahx`, `.hca`, `.awb`, `.afs`, `.pmf`, `.usm`, `.moc`, `.mtn`, `.fmdl`, `.dat`, `.ppst`, `PARAM.SFO`, or rendered game PNGs.
   - Keep personal game dumps strictly in `roms/` (gitignored).
   - Keep all audit outputs, human flags, bookmarks, screenshots, and review HTML strictly inside `diagnostics/` or `audit-reports/` (gitignored).
2. **Never leak copyrighted text or local filesystem paths**:
   - Never copy raw copyrighted game dialogue strings into code, tests, comments, commit messages, PR descriptions, or GitHub issues.
   - Never include local machine paths (e.g. `/Users/...`, `/home/...`, `C:\...`) in commits, code, serialized reports, or GitHub issues.
3. **Preserve crate architecture boundaries**:
   - Keep game-specific profiles, heuristics, opcode quirks, and script workarounds in `crates/ogw-engine` (never in format crates: `ogw-vfs`, `ogw-gfx`, `ogw-audio`, `ogw-video`, `ogw-script`, `ogw-live2d`, `ogw-motionportrait`).
   - All unit/regression tests must be **100% ROM-free** (use synthetic data builders so CI runs without copyrighted files).

---

## 2. How to Locate & Select the Target Report

Check these local sources first (unless the user already named a specific `bug_key`, bundle folder, or GitHub issue):

1. **Live Human / PPSSPP Comparison Reports** (`diagnostics/human-flags/<bundle>/flag.json`):
   Each bundle folder may contain:
   - `flag.json` — structured `HumanBugFlag` metadata:
     - `bug_key`: deterministic 16-hex-char fingerprint
     - `disc_id`, `generation`, `overlay_mode`, `script_id`, `script_stem`, `pc`
     - `category` (`portrait_alignment`, `text_ruby_clipping`, `missing_layer_bg`, `rig3d_shading`, `ui_overlap`, `audio_lip_sync`, `other`)
     - `severity` (`high`, `medium`, `low`)
     - `status` (`pending`, `confirmed_fix`, `approved_false_positive`, `deferred`, `verified_fixed`)
     - `title` (optional), `note`, `visible_layers`, `visible_portraits`, `visible_3d_actors`
     - `qa_flag_codes`, `vm_trace_tail`, `repro_command`
     - `clean_screenshot` (`clean.png`), `annotated_screenshot` (`annotated.png`)
     - `ppsspp_screenshot` (optional `ppsspp.png` reference capture from PPSSPP)
     - `compare_screenshot` (optional `compare.png` labeled 2-up `[OPENGUYZWARE | PPSSPP]` strip)
     - `github_issue_url` (optional link if already raised on GitHub)
   - `engine_state.json` (optional exact `SaveSnapshot` at the flagged frame)
   - `ppsspp_state.ppst` (optional paired PPSSPP save state)
2. **Triage Decisions** (`diagnostics/review/triage-decisions.json`):
   - Persists human verdicts keyed by `bug_key` (`confirmed_fix`, `verified_fixed`, `approved_false_positive`, `deferred`).
   - **Skip** anything marked `approved_false_positive` or `verified_fixed` unless explicitly requested.
3. **Automated Audit / Visual Diff Reports** (if present):
   - `diagnostics/audit/audit-report.json` & `diagnostics/audit/audit-report.md`
   - `diagnostics/diff/diff-report.json`
   - `diagnostics/verify-fix/verify-fix-report.json`
4. **GitHub Issues** (if solving by issue number/URL):
   - Fetch metadata via `gh issue view <number> --json number,title,body,labels,state`.
   - Extract the `<!-- ogw-bug-key: <key> -->` marker to correlate with local bundles in `diagnostics/human-flags/` or `diagnostics/audit/`.

### Selection Priority (when no specific report is specified)
1. Reports marked `confirmed_fix` (ordered High → Medium → Low severity, newest first).
2. Unresolved `pending` human flags (ordered High → Medium → Low severity, newest first).
3. Group sibling flags that share the same `(disc_id, category)` or obvious root cause so one clean systemic fix resolves all of them together.

---

## 3. Gathering Context & Reproducing the Bug

### Step A — Inspect Report Metadata & Visuals
1. Read `flag.json` in full (check `disc_id`, `generation`, `script_id`, `script_stem`, `pc`, `category`, `note`, `qa_flag_codes`, `vm_trace_tail`).
2. If your harness supports image viewing, inspect:
   - `clean.png` (exact OpenGuyzware output)
   - `annotated.png` (live virtual `480×272` debug bounds: green safe-area/dialogue, amber actors, cyan hit-rects, red QA violations)
   - `ppsspp.png` and `compare.png` (if present — shows the exact 1:1 visual difference against PPSSPP!)
3. Check `git log -n 15 --oneline` to verify the bug wasn't already fixed in a newer commit than `created_at_unix_secs`.

### Step B — Locate Matching Local ROM (Optional, Read-Only)
If `roms/` contains dumps locally, identify which ISO/directory matches `flag.disc_id`:
```bash
for p in roms/*; do
  echo "=== $p ==="
  cargo run --release -p ogw-cli -- info "$p" 2>/dev/null | head -n 12
done
```
*(Never print or copy raw dialogue out of the ROM into commits/issues.)*

### Step C — Reproduce & Trace Headlessly
Use the `repro_command` from `flag.json` (or target the exact script):
```bash
# Trace VM instructions, variable writes, branches, and warnings around the flagged PC
cargo run --release -p ogw-cli -- diagnose "roms/<matching-rom>" \
  --script <SCRIPT_STEM> --steps 200 --trace-vm

# Disassemble the exact script around the flagged PC
cargo run --release -p ogw-cli -- disasm "roms/<matching-rom>" \
  --script <SCRIPT_STEM>

# Capture headless frames for targeted inspection (written under gitignored diagnostics/)
cargo run --release -p ogw-cli -- capture-frames "roms/<matching-rom>" \
  --scripts <SCRIPT_STEM> --steps 200 --out-dir diagnostics/repro
```

### Step D — Subsystem Lookup Map (Where to Look in Code)

| Defect Area / Category | Primary Files to Inspect |
| :--- | :--- |
| **Scene VM / Opcodes / State / Halts** | `crates/ogw-script/src/vm/`, `crates/ogw-engine/src/scene/{runtime.rs,host.rs,host_vm.rs,host_games.rs,runtime_save.rs}` |
| **Gen 3.0 3D Actors / Animations / Shading (PS3)** | `crates/ogw-engine/src/scene/{gen3.rs,host_gen3.rs}`, `crates/ogw-engine/src/assets/phyre3d.rs`, `crates/ogw-gfx/src/{phyre_anim.rs,phyre_mesh/,phyre_tex.rs}` |
| **2D / Live2D / MotionPortrait Portraits** | `crates/ogw-engine/src/scene/host_portraits.rs`, `crates/ogw-engine/src/portrait.rs`, `crates/ogw-live2d/`, `crates/ogw-motionportrait/` |
| **Missing Layer / BG / CG / Fade / Camera** | `crates/ogw-engine/src/scene/{presentation.rs,camera_fx.rs,toradora_map.rs}`, `crates/ogw-engine/src/assets/textures.rs` |
| **UI Overlap / Legacy Skins / Scaling / Hit Rects** | `crates/ogw-engine/src/ui_skin/`, `crates/ogw-gfx/src/{ui_skin.rs,ui_upscale.rs,vn_ui/}`, `crates/ogw-engine/src/player/{render.rs,overlays.rs}` |
| **Text / Ruby / Font / Wrapping** | `crates/ogw-gfx/src/{text.rs,bitmap_font.rs}`, `crates/ogw-script/src/text.rs` |
| **Audio / BGM / Voice / Lip-Sync** | `crates/ogw-audio/`, `crates/ogw-engine/src/assets/audio_tables.rs`, `crates/ogw-desktop/src/audio_player.rs` |
| **Cutscenes (`.pmf` / `.usm`)** | `crates/ogw-video/`, `crates/ogw-desktop/src/pmf_player.rs`, `crates/ogw-android/src/movie.rs` |
| **Save / Load / Multi-Disc / Flowcharts** | `crates/ogw-engine/src/{save.rs,flowchart/,gallery.rs}`, `crates/ogw-vfs/src/multidisc.rs` |
| **Desktop UI / Input / PPSSPP Sync / Reports** | `crates/ogw-desktop/src/{app.rs,vn_mode.rs,input.rs,ppsspp.rs,reports_ui.rs,library_ui.rs}` |

---

## 4. Implementing the Fix

1. **Fix the root cause, not a single-PC symptom**:
   - Check whether the same bug affects other scripts, costumes, characters, or engine generations.
   - Preserve authentic 1:1 game behavior while keeping crisp PC-recomp rendering quality (legacy native UI default, HiDPI text, clean aspect/framing).
   - Check save/load round-trips (`runtime_save.rs`) whenever you add or change runtime state so restored snapshots don't lose visual/animation state.
2. **Respect crate boundaries**:
   - Game-specific IDs, tables, or heuristics belong in `crates/ogw-engine`.
   - Format parsers and generic render/layout primitives belong in `ogw-vfs`, `ogw-gfx`, `ogw-script`, etc.
3. **Add ROM-free regression tests**:
   - Every fix **must** include at least one focused unit/regression test using synthetic fixtures (no ROMs required) that fails before the fix and passes after.
4. **Keep changes minimal and clean**:
   - Do not make unrelated refactors or touch files outside the scope of the report.

---

## 5. Verification Gate (Mandatory Before Committing)

### Step A — Visual / Replay Verification (When Matching ROM Exists Locally)
Replay the exact reported `(script_stem, pc)` and inspect the before/after visual diff:
```bash
cargo run --release -p ogw-cli -- verify-fix "roms/<matching-rom>" \
  --flags diagnostics/human-flags \
  --out-dir diagnostics/verify-fix \
  --steps 200
```
- Confirm the target's status is `Fixed` (or `ChangedNeedsHumanSignOff` with clean post-fix render) and **not** `StillFailing`.
- Inspect `diagnostics/verify-fix/frames/after/*.png` and `diagnostics/verify-fix/diffs/*_strip.png` (and re-run `ogw-cli audit --pixel-qa` on the affected script) to confirm no visual regressions were introduced.

### Step B — Full Workspace CI Parity Checks (All 4 Must Pass)
Run **all four** commands and fix every warning or failure before committing:
```bash
cargo fmt --all -- --check
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target aarch64-linux-android \
  -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script \
  -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android
```
*(macOS note: if your harness sandbox blocks `xcrun` from reading `/var/db/xcode_select_link`, prefix `cargo test` with `DEVELOPER_DIR=/Library/Developer/CommandLineTools`. The single loopback WebSocket test `ppsspp::tests::loopback_mock_ppsspp_ws_round_trip` requires loopback TCP permissions.)*

---

## 6. Updating Local Report State (Gitignored)

After verification succeeds, update the local report metadata (never commit files in `diagnostics/`):
- In `diagnostics/human-flags/<bundle>/flag.json`:
  - If visually verified against the ROM with clean `after.png`, set `"status": "verified_fixed"` (or keep `"confirmed_fix"` if only synthetic tests could run and human visual sign-off is still needed) and update `"updated_at_unix_secs"`.
- If `diagnostics/review/triage-decisions.json` exists, keep its status for `bug_key` consistent (or regenerate `review.html` via `ogw-cli review`).

---

## 7. Pre-Commit Clean-Room Audit, Commit & Push

Before running `git commit`, perform this mandatory safety check:

```bash
git status --short
git diff --stat
```

Verify **every** item in this checklist:
- [ ] Zero files under `roms/`, `diagnostics/`, or `audit-reports/` are staged.
- [ ] Zero binary game assets (`.iso`, `.gim`, `.obj`, `.pmf`, `.usm`, `.adx`, `.ahx`, `.hca`, `.ppst`, etc.) or game screenshots are staged.
- [ ] `git diff` contains **zero** local filesystem paths (`/Users/`, `/home/`, `C:\`) and **zero** raw copyrighted game dialogue strings.
- [ ] All 4 CI parity commands in Section 5 passed cleanly on the final staged tree.

### Commit & Push
1. Stage only the intended source/test/doc files (`git add <files>` — avoid blind `git add -A`).
2. Write a concise, clean-room commit message describing the root cause and fix (do **not** paste raw dialogue or local paths):
   - Format: `Fix <disc_id / subsystem> <concise summary of root cause>`
   - If the report has a `github_issue_url` (e.g. `https://github.com/lasscat/OpenGuyzware/issues/42`), include `Fixes #42` in the commit body (or `Refs #42` if awaiting human visual sign-off).
   - Never use `--no-verify`.
3. Push cleanly to the active remote branch (`git push` — never force-push unless explicitly instructed by the user).
4. If the report linked a GitHub issue and you didn't auto-close it via `Fixes #N`, optionally post a concise, clean-room status comment via `gh issue comment` referencing the commit SHA and verification summary (zero copyrighted text or local paths).

### Final Report to the User
Always summarize:
1. **Report(s) solved**: `bug_key`, `disc_id`, script/PC, and linked GitHub issue (if any).
2. **Root cause**: concise technical explanation with file & line references.
3. **Fix & tests added**: files modified and synthetic regression tests added.
4. **Verification**: exact results of `verify-fix` (if ROM available) and all 4 CI parity commands.
5. **Git**: commit hash, branch, and push status.

---

## 8. Quick Copy-Paste Prompt for Any Agent Harness

> Copy and paste this into any coding agent (Antigravity, Claude Code, Codex, OpenCode, Cursor, etc.):

```text
Read REPORT_SOLVER.md and AGENTS.md in full, then solve the next open bug report in diagnostics/human-flags/ (or specify: <bug_key / bundle name / GitHub issue #>).

Follow REPORT_SOLVER.md end to end:
1. Inspect flag.json, screenshots (including clean.png / annotated.png / ppsspp.png / compare.png if present), and reproduce headlessly with ogw-cli if the matching ROM is available in roms/.
2. Identify the systemic root cause and implement a clean fix in the appropriate crate (respecting clean-room & crate-boundary rules).
3. Add ROM-free synthetic regression tests covering the fix.
4. Run ogw-cli verify-fix (if the matching ROM is present) and all 4 CI parity checks (cargo fmt, cargo test --workspace --all-targets, cargo clippy --workspace --all-targets -- -D warnings, and aarch64-linux-android cargo check).
5. Update local flag.json status (gitignored), audit git status/diff for clean-room compliance, commit with a clean message, and push.
```
