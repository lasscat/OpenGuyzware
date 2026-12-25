# Visual QA & Human Review Workflow

OpenGuyzware pairs deterministic automated pixel-QA and golden-frame diffing with low-friction live debugging overlays and a 100% offline human review dashboard. Everything runs locally and writes strictly inside `diagnostics/` (gitignored) so copyrighted captures, flags, and logs never enter source control.

> **Clean-Room & Privacy Rule:** Keep all screenshots, `audit-report.json`, `diff-report.json`, `human-flags/`, `triage-decisions.json`, `fix-queue.md`, and `review.html` outputs under `diagnostics/` (gitignored). Never commit raw screenshots, local filesystem paths, or copyrighted dialogue strings to git or paste them unredacted into issues.

---

## End-to-End Pipeline

```text
1. capture-frames       ──►  Baseline & candidate 960×544 GPU PNGs (+ optional --contact-sheet)
2. audit --pixel-qa     ──►  audit-report.json + pixel/UI QA flags + screenshots
3. diff-frames          ──►  diff-report.json + red-highlight diffs + side-by-side strips
4. ogw-desktop          ──►  Shift+F10 bounds overlay + Shift+F11 human flag bundles
5. ogw-cli review       ──►  Single-file offline review.html (triage & wipe slider)
6. Fix & verify-fix     ──►  Replay (script, pc, choice_path), Before/After diff & 3-up strips
7. Sign Off & Filing    ──►  verified_fixed / confirmed_fix in triage-decisions.json + file-issues
```

The closed loop from discovery to verified closure is: **Flag / Audit → Triage (`review.html`) → Fix → `ogw-cli verify-fix` → Sign Off Fixed (`verified_fixed`)**.

---

## Step 1 — Capture Reference & Candidate Frames (`ogw-cli capture-frames`)

Capture deterministic headless `960×544` GPU frames across Title, dialogue scripts, and UI overlays into a run directory under `diagnostics/`:

```bash
# Capture the full UI QA overlay suite (plus optional touch HUD)
cargo run --release -p ogw-cli -- capture-frames "roms/<game>.iso" \
  --ui-screens --touch-hud --out-dir diagnostics/<run>/capture

# Capture targeted overlays (including Gen 3.0 Free Photo Studio & SNS Timeline)
cargo run --release -p ogw-cli -- capture-frames "roms/<game>.iso" \
  --overlays title,dialogue,free-photo,free-photo-clean,sns \
  --save-dir diagnostics/saves --font /path/to/font.otf \
  --out-dir diagnostics/<run>/capture

# Capture specific scripts alongside the Title Screen
cargo run --release -p ogw-cli -- capture-frames "roms/<game>.iso" \
  --title --scripts <SCRIPT_A>,<SCRIPT_B> --steps 40 \
  --out-dir diagnostics/<run>/capture
```

Save one clean reference directory (for example `diagnostics/baseline/capture`) before making rendering or layout changes so you can compare candidate builds in Step 3.

### Contact Sheet Sweeps (`--contact-sheet`)

Pass `--contact-sheet` to stitch captured script or overlay PNGs into a single `<DISC_ID>_CONTACT_SHEET.png` grid (backed by `ogw-gfx::frame_qa::compose_contact_sheet_rgba` and `ContactSheetTile`) so you can scan dozens of scenes or overlays at a glance:

```bash
cargo run --release -p ogw-cli -- capture-frames "roms/<game>.iso" \
  --ui-screens --touch-hud \
  --contact-sheet \
  --contact-sheet-cols 4 \
  --contact-sheet-tile-width 320 \
  --contact-sheet-tile-height 180 \
  --out-dir diagnostics/<run>/capture
```

Each tile is bilinearly scaled onto a dark slate background with subtle borders and a built-in 5×7 ASCII label header strip. Defaults: `--contact-sheet-cols 4`, `--contact-sheet-tile-width 320`, `--contact-sheet-tile-height 180`.

---

## Step 2 — Automated Pixel-QA & UI Geometry Audit (`ogw-cli audit --pixel-qa --review-html`)

Run the headless crawler with pixel-level frame analysis, virtual `480×272` UI geometry linting, and an integrated offline review page:

```bash
# Single disc with pixel-QA, UI layout linting, and offline review.html
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" \
  --pixel-qa --review-html --out-dir diagnostics/audit

# Full ROMs folder or 100% script sweep
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" \
  --all-scripts --steps 120 --pixel-qa --review-html --out-dir diagnostics/audit

# Suppress previously approved false positives across re-runs
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" \
  --pixel-qa --review-html \
  --ignore-decisions diagnostics/review/triage-decisions.json \
  --out-dir diagnostics/audit
```

### What `--pixel-qa` Checks (`ogw-gfx::frame_qa`)

- **`analyze_rendered_frame`** — inspects rendered RGBA frames alongside `FrameQaContext`:
  - **`SolidBlackFrame`**: detects unexpected solid, black, or blank frames when visible content is expected (ignoring intentional deep fades where `fade_alpha >= 0.85`).
  - **`PaddedEdgeBleed`**: detects asymmetric black strips along active content edges (for example, uncropped `512×512` textures leaving empty right/bottom gutters).
  - **`CorruptFlatArtifact`**: detects elevated hot-magenta/corrupt pixel ratios or suspicious uniform-flat clipping regions.
- **`lint_ui_layout`** — validates UI quads and hit targets in logical virtual `480×272` coordinates:
  - **`UiQuadOutOfBounds` / `HitRectOutOfBounds`**: flags quads or interactive `UiHitRect`s extending beyond `480×272` past the 1 px tolerance.
  - **`HitRectOverlap`**: flags unexpected overlaps between interactive hit targets while excluding intentional delete-button-inside-save-card pairs.
  - **`HitRectDegenerate`**: flags zero-area or negative-sized interactive hit targets.

Passing `--ignore-decisions <triage-decisions.json>` filters out `bug_key` entries previously marked `approved_false_positive` so re-audits stay focused on new or unresolved defects.

---

## Step 3 — Golden-Frame Baseline Visual Diffing (`ogw-cli diff-frames`)

Compare a candidate capture directory against a reference baseline directory:

```bash
cargo run --release -p ogw-cli -- diff-frames \
  diagnostics/baseline/capture \
  diagnostics/candidate/capture \
  --out-dir diagnostics/diff \
  --threshold 0.005 \
  --tolerance 4
```

Options:
- `--threshold <ratio>` (default `0.005`): maximum allowed `changed_ratio` (`0.0..=1.0`) per frame before flagging a regression.
- `--tolerance <0..=255>` (default `4`): per-channel absolute delta required for a pixel to count as changed.

Outputs written to `--out-dir`:
- `diff-report.json` — per-frame `FrameDiffMetrics`: `rmse`, `max_channel_delta`, `mean_abs_delta`, `changed_ratio`, `changed_pixels`, `total_pixels`, and dimension match status.
- Red-highlight diff PNGs isolating changed pixels.
- Side-by-side `[Baseline | Candidate | Diff]` comparison strip PNGs.
- `review.html` — standalone offline visual diff review page.

**Exit status**: exits **non-zero** if any frame exceeds `--threshold` or has mismatched dimensions, making it suitable for local regression gates.

---

## Step 4 — Live Visual Debug Overlays & In-Play Human Bug Flagging (`ogw-desktop`)

During interactive playtesting in `ogw-desktop`, two complementary shortcuts speed up spotting and recording visual defects:

### Visual Debug Bounds Overlay (`Shift+F10` / HUD `Bounds`)

Toggle via **`Shift+F10`**, the top HUD **`Bounds`** button, or `PlayerAction::ToggleVisualDebugBounds`. `ogw-gfx::vn_ui::push_visual_debug_bounds_ui` draws color-coded virtual `480×272` wireframes directly over the live frame:

| Color | Meaning |
| :--- | :--- |
| **Green** | Safe-area & dialogue-box layout guides |
| **Amber** | Active 2D / Live2D / MotionPortrait / 3D actor bounding boxes |
| **Cyan** | Interactive `UiHitRect`s & `TouchHudHitRect`s |
| **Red** | Live `VisualQaFlag` geometry violations |

### One-Click In-Play Human Bug Flagger (`Shift+F11` / HUD `Flag Bug`)

Press **`Shift+F11`** (or click the top HUD **`Flag Bug`** button) to open a non-blocking modal without losing your place in the scene:

1. Select a **Defect Category**:
   - `Portrait Alignment`
   - `Text/Ruby Clipping`
   - `Missing Layer/BG`
   - `3D Rig/Shading`
   - `UI Overlap`
   - `Audio/LipSync`
   - `Other`
2. Select a **Severity**: `Low`, `Medium`, or `High`.
3. Add a short human note describing what looks wrong.
4. Submit to write a clean-room paired bundle under:
   ```text
   diagnostics/human-flags/<disc_id>_<script>_pc<pc>_<timestamp>/
   ├── clean.png       # Unannotated rendered frame
   ├── annotated.png   # Frame with live visual debug bounds overlaid
   └── flag.json       # HumanBugFlag metadata (deterministic bug_key, counts, repro command, sanitized trace tail)
   ```

> `F10` continues to toggle the VM/scene live debug inspector and `F11` continues to dump a full diagnostic JSON + PNG snapshot.

---

## Step 5 — Offline Human Review Dashboard (`ogw-cli review` & `review.html`)

Combine automated audit findings, pixel-QA flags, golden-frame visual diffs, live human bug flags, and fix-verification runs into one unified review queue:

```bash
cargo run --release -p ogw-cli -- review \
  --audit diagnostics/audit/audit-report.json \
  --human-flags diagnostics/human-flags \
  --diffs diagnostics/diff/diff-report.json \
  --verify-fix diagnostics/verify-fix/verify-fix-report.json \
  --decisions diagnostics/review/triage-decisions.json \
  --out-dir diagnostics/review
```

Open `diagnostics/review/review.html` directly in any browser. It is a **100% offline, single-file HTML dashboard** with **zero external CDN requests** and no background server required.

### Controls & Keyboard Hotkeys

- **Filters**: filter items by **Status**, **Severity**, **Disc ID**, **Category**, and **Visual Diff Only**.
- **Interactive Before / After Wipe Slider**: on both `verify-fix` and `visual_diff` cards, drag the wipe comparator (via the range slider or direct pointer drag across the image) to scrub seamlessly between the Before and After frames.
- **Image Views**: switch between **3-Up Strip** (`[Before | After | Diff]`), **Before**, **After**, and **Diff** views (plus Clean / Annotated on human flag cards), and record reviewer notes per item.
- **Final Human Sign-Off**:
  - **Sign Off Fixed** → sets status to `verified_fixed`
  - **Reopen** → returns status to `confirmed_fix`
  Both verdicts persist in `triage-decisions.json` and are honored by `file-issues` and `fix-queue.md`.
- **Keyboard Hotkeys**:

| Key | Action |
| :--- | :--- |
| `F` | Mark **Confirm Fix** (`confirmed_fix`) |
| `A` | Mark **Approve / False Positive** (`approved_false_positive`) |
| `D` | Mark **Defer** (`deferred`) |
| `J` / `K` | Move to **Next / Previous** item |
| `Space` | Cycle view modes (**3-Up Strip / Before / After / Diff**) |

- **Export Buttons**:
  - **Export `triage-decisions.json`** — saves reviewer verdicts (`confirmed_fix`, `verified_fixed`, `approved_false_positive`, `deferred`) and notes keyed by deterministic `bug_key`.
  - **Copy `fix-queue.md`** — copies a clean-room prioritized Markdown checklist of confirmed bugs ready for implementation tracking (excluding items already signed off as `verified_fixed`).

---

## Step 6 — Automated Before/After Fix Verification (`ogw-cli verify-fix`)

After implementing a fix, deterministically replay the exact `(script_stem, pc, choice_path)` state captured in human `flag.json` bundles and/or `confirmed_fix` entries in `triage-decisions.json`:

```bash
cargo run --release -p ogw-cli -- verify-fix "roms/<game>.iso" \
  --flags diagnostics/human-flags \
  --audit diagnostics/audit/audit-report.json \
  --decisions diagnostics/review/triage-decisions.json \
  --out-dir diagnostics/verify-fix \
  --steps 200 \
  --threshold 0.005 \
  --tolerance 4 \
  --min-visual-change 0.001 \
  --width 960 \
  --height 544
```

Pass `--no-pixel-qa` to skip `analyze_rendered_frame` during replay if you only want runtime diagnostics and image diffs.

### How Verification Works (`ogw-engine::audit::verify_fix`)

- Loads targets with `load_verification_targets` from `flag.json` bundles and/or `confirmed_fix` entries in `triage-decisions.json` (matched against `audit-report.json`).
- Replays each target's `(script_stem, pc, choice_path)` headlessly via `replay_target_state` and `verify_fix_target`.
- Re-runs runtime diagnostics and pixel-QA (`analyze_rendered_frame`), captures the post-fix frame, computes Before/After diff metrics, and classifies each result via `classify_fix_verification_status`:
  - **`Fixed`** — defect no longer triggers and visual change meets expectations.
  - **`StillFailing`** — the original defect or matching pixel-QA failure still reproduces.
  - **`ChangedNeedsHumanSignOff`** — output changed or cleared ambiguity in a way that requires visual review with the wipe slider.
- Emits 3-up `[Before | After | Diff]` RGBA8 comparison strips with 2 px dark-cyan divider borders (`ogw-gfx::frame_qa::compose_before_after_strip_rgba`).

Outputs written to `--out-dir`:
- `frames/before/*.png` — original pre-fix reference frames
- `frames/after/*.png` — newly captured post-fix frames
- `diffs/*_diff.png` — red-highlight changed-pixel diff images
- `diffs/*_strip.png` — 3-up `[Before | After | Diff]` comparison strips
- `verify-fix-report.json` — structured `VerifyFixBatchReport` with per-target `FixVerificationRecord` entries
- `review.html` — standalone offline dashboard with the interactive Before/After wipe slider

**Exit status**: exits **non-zero** whenever any target reports `StillFailing`.

To inspect verification results alongside existing audit findings, diffs, and human flags, merge them into your main dashboard with `ogw-cli review --verify-fix diagnostics/verify-fix/verify-fix-report.json`.

---

## Step 7 — Final Sign-Off & Confirmed-Only GitHub Issue Filing

Use the exported `triage-decisions.json` to close verified fixes and drive clean GitHub issue tracking:

1. **Sign off verified fixes**: open `diagnostics/verify-fix/review.html` (or the unified `diagnostics/review/review.html`), scrub the Before/After wipe slider on each `Fixed` or `ChangedNeedsHumanSignOff` card, and click **Sign Off Fixed** (`verified_fixed`) — or **Reopen** (`confirmed_fix`) if anything still looks wrong. Export the updated `triage-decisions.json`.
2. **Prioritize remaining local fixes**: review the generated `fix-queue.md` checklist (ordered by severity/disc/category; `verified_fixed` items are omitted) and re-run `ogw-cli diagnose` or `ogw-cli verify-fix` as you fix each item.
3. **Preview confirmed-only GitHub issues**:
   ```bash
   cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json \
     --decisions diagnostics/review/triage-decisions.json \
     --confirmed-only \
     --dry-run
   ```
   - Entries marked `approved_false_positive` or `verified_fixed` in `triage-decisions.json` are suppressed.
   - Passing `--confirmed-only` limits filing strictly to items marked `confirmed_fix` during human review.
   - Omit `--dry-run` only after reviewing the sanitized issue preview (remember: never include raw copyrighted dialogue strings or local filesystem paths).
4. **Confirm no regressions**:
   - Re-run `ogw-cli audit --pixel-qa --ignore-decisions diagnostics/review/triage-decisions.json` and `ogw-cli diff-frames` against your baseline to verify no unintended visual regressions were introduced.
   - Keep all generated artifacts strictly inside `diagnostics/` (gitignored).
