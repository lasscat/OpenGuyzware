# Visual QA & Human Review Workflow

OpenGuyzware pairs deterministic automated pixel-QA and golden-frame diffing with low-friction live debugging overlays and a 100% offline human review dashboard. Everything runs locally and writes strictly inside `diagnostics/` (gitignored) so copyrighted captures, flags, and logs never enter source control.

> **Clean-Room & Privacy Rule:** Keep all screenshots, `audit-report.json`, `diff-report.json`, `human-flags/`, `triage-decisions.json`, `fix-queue.md`, and `review.html` outputs under `diagnostics/` (gitignored). Never commit raw screenshots, local filesystem paths, or copyrighted dialogue strings to git or paste them unredacted into issues.

---

## End-to-End Pipeline

```text
1. capture-frames   ──►  Baseline & candidate 960×544 GPU PNGs
2. audit --pixel-qa ──►  audit-report.json + pixel/UI QA flags + screenshots
3. diff-frames      ──►  diff-report.json + red-highlight diffs + side-by-side strips
4. ogw-desktop      ──►  Shift+F10 bounds overlay + Shift+F11 human flag bundles
5. ogw-cli review   ──►  Single-file offline review.html dashboard
6. Triage & Filing  ──►  triage-decisions.json + fix-queue.md + confirmed-only file-issues
```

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

Combine automated audit findings, pixel-QA flags, golden-frame visual diffs, and live human bug flags into one unified review queue:

```bash
cargo run --release -p ogw-cli -- review \
  --audit diagnostics/audit/audit-report.json \
  --human-flags diagnostics/human-flags \
  --diffs diagnostics/diff/diff-report.json \
  --decisions diagnostics/review/triage-decisions.json \
  --out-dir diagnostics/review
```

Open `diagnostics/review/review.html` directly in any browser. It is a **100% offline, single-file HTML dashboard** with **zero external CDN requests** and no background server required.

### Controls & Keyboard Hotkeys

- **Filters**: filter items by **Status**, **Severity**, **Disc ID**, **Category**, and **Visual Diff Only**.
- **Image Views**: switch between **Clean**, **Annotated**, and **Diff** images (when present) and record reviewer notes per item.
- **Keyboard Hotkeys**:

| Key | Action |
| :--- | :--- |
| `F` | Mark **Confirm Fix** (`confirmed_fix`) |
| `A` | Mark **Approve / False Positive** (`approved_false_positive`) |
| `D` | Mark **Defer** (`deferred`) |
| `J` / `K` | Move to **Next / Previous** item |
| `Space` | Toggle **Clean / Annotated / Diff** image |

- **Export Buttons**:
  - **Export `triage-decisions.json`** — saves reviewer verdicts (`confirmed_fix`, `approved_false_positive`, `deferred`) and notes keyed by deterministic `bug_key`.
  - **Copy `fix-queue.md`** — copies a clean-room prioritized Markdown checklist of confirmed bugs ready for implementation tracking.

---

## Step 6 — Fix Queue & Confirmed-Only GitHub Issue Filing

Use the exported `triage-decisions.json` to drive both local remediation and clean GitHub issue tracking:

1. **Prioritize local fixes**: review the generated `fix-queue.md` checklist (ordered by severity/disc/category) and re-run `ogw-cli diagnose` or `ogw-cli capture-frames` as you fix each item.
2. **Preview confirmed-only GitHub issues**:
   ```bash
   cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json \
     --decisions diagnostics/review/triage-decisions.json \
     --confirmed-only \
     --dry-run
   ```
   - Entries marked `approved_false_positive` in `triage-decisions.json` are always suppressed.
   - Passing `--confirmed-only` limits filing strictly to items explicitly marked `confirmed_fix` during human review.
   - Omit `--dry-run` only after reviewing the sanitized issue preview (remember: never include raw copyrighted dialogue strings or local filesystem paths).
3. **Verify the fix**:
   - Re-run `ogw-cli audit --pixel-qa --ignore-decisions diagnostics/review/triage-decisions.json` and `ogw-cli diff-frames` against your baseline to confirm the `bug_key` is resolved and no unintended visual regressions were introduced.
   - Keep all generated artifacts strictly inside `diagnostics/` (gitignored).
