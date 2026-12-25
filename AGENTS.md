# OpenGuyzware Agent Instructions

OpenGuyzware is a clean-room cross-platform Rust reimplementation of the Guyzware PSP/PS3/Vita visual novel engine.

## Clean-Room & Legal Rules (Strict)

- **Never commit copyrighted game files** (`.iso`, `.gim`, `.obj`, `.adx`, `.ahx`, `.hca`, `.awb`, `.afs`, `.pmf`, `.moc`, `.mtn`, `.fmdl`, `.dat`, `PARAM.SFO`, etc.). Keep personal dumps in `roms/` (gitignored).
- Keep local audit reports and screenshots inside `diagnostics/` or `audit-reports/` (gitignored).
- Never copy raw copyrighted dialogue strings or local filesystem paths into GitHub issues or commits.
- Keep game-specific behavior in `crates/ogw-engine` profiles, not in format crates (`ogw-vfs`, `ogw-gfx`, `ogw-audio`, `ogw-video`, `ogw-script`, `ogw-live2d`, `ogw-motionportrait`).

## Automated Bug Audit & Verification Workflow

Use `ogw-cli audit` to automatically crawl games headlessly, capture live `960×544` GPU screenshots of flagged issues, verify findings, and file deduplicated GitHub issues. For the full end-to-end local QA and offline human review workflow (including `Shift+F10`/`Shift+F11` live tools and `review.html` hotkeys), see [docs/visual-qa-workflow.md](docs/visual-qa-workflow.md).

### 1. Run an Automated Audit
```bash
# Single ISO or extracted UMD directory
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" --out-dir diagnostics/audit

# With pixel-level frame QA, UI geometry linting, and single-file offline review.html
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" --pixel-qa --review-html --out-dir diagnostics/audit

# Entire ROMs folder (scans all .iso and extracted UMD directories)
cargo run --release -p ogw-cli -- audit ./roms --out-dir diagnostics/audit

# Deep sweep of 100% of scripts on a disc (optionally suppressing approved false positives)
cargo run --release -p ogw-cli -- audit "roms/<game>.iso" --all-scripts --steps 120 --pixel-qa \
  --ignore-decisions diagnostics/review/triage-decisions.json --out-dir diagnostics/audit

# Compare candidate capture frames against a golden baseline
cargo run --release -p ogw-cli -- diff-frames diagnostics/baseline/capture diagnostics/candidate/capture \
  --out-dir diagnostics/diff --threshold 0.005 --tolerance 4
```

Outputs in `diagnostics/audit/`:
- `audit-report.json` — structured report with deterministic `bug_key` fingerprints
- `audit-report.md` — human-readable triage summary with inline screenshot links
- `screenshots/<DISC_ID>_<bug_key>.png` — live rendered frame captured when each scene-applicable finding first fired
- `review.html` — standalone offline review dashboard (when `--review-html` is passed)

In-play human bug flag bundles written by `ogw-desktop` (`Shift+F11` / HUD `Flag Bug`) live under `diagnostics/human-flags/` (`clean.png`, `annotated.png`, `flag.json`).

### 2. Verify Findings Before Filing Issues
When triaging or verifying bugs found by `ogw-cli audit`:
1. Generate a unified offline review dashboard combining audit findings, pixel-QA flags, visual diffs, and live human flags:
   ```bash
   cargo run --release -p ogw-cli -- review \
     --audit diagnostics/audit/audit-report.json \
     --human-flags diagnostics/human-flags \
     --diffs diagnostics/diff/diff-report.json \
     --out-dir diagnostics/review
   ```
   Open `diagnostics/review/review.html` offline, verify visual defects, and export `triage-decisions.json` (and copy `fix-queue.md` for confirmed fixes).
2. Read `diagnostics/audit/audit-report.md` and inspect the captured PNGs in `diagnostics/audit/screenshots/` to verify visual defects (missing layers, offscreen/broken portraits, black screens, stuck choice prompts, etc.).
3. Re-run targeted traces for any suspicious finding:
   ```bash
   cargo run --release -p ogw-cli -- diagnose "roms/<game>.iso" --script <SCRIPT_STEM> --steps 200 --trace-vm
   ```
4. Preview deduplicated GitHub issues (checks existing issues via `<!-- ogw-bug-key: ... -->` markers; suppress `approved_false_positive` entries and restrict to `confirmed_fix` with `--confirmed-only`):
   ```bash
   cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json \
     --decisions diagnostics/review/triage-decisions.json --confirmed-only --dry-run
   ```
5. Once verified, create deduplicated GitHub issues with embedded screenshots (uploaded to the `audit-screenshots` prerelease):
   ```bash
   cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json \
     --decisions diagnostics/review/triage-decisions.json --confirmed-only --max-issues 10
   ```

### 3. Verify Code Changes & Fixes (CI Parity)
Before committing any fix, run:
```bash
cargo fmt --all -- --check
cargo test --workspace --all-targets
cargo clippy --workspace --all-targets -- -D warnings
cargo check --target aarch64-linux-android \
  -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script \
  -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android
```
Then re-run `ogw-cli audit` on the affected ROM/script and confirm the fixed `bug_key` no longer appears and its screenshot looks clean.
