---
description: Run OpenGuyzware automated bug audit, visually verify captured screenshots, and preview/file deduplicated GitHub issues
---

Run an automated bug-finding audit on OpenGuyzware and verify every flagged issue before filing.

Target input: `$ARGUMENTS` (if empty, default to `roms`).

Follow these steps:
1. Run the headless audit crawler with live screenshot capture:
   ```bash
   cargo run --release -p ogw-cli -- audit "${ARGUMENTS:-roms}" --out-dir diagnostics/audit
   ```
2. Read `diagnostics/audit/audit-report.md` and `diagnostics/audit/audit-report.json`.
3. **Verification step:**
   - For each high/medium-confidence finding that has a screenshot in `diagnostics/audit/screenshots/`, inspect the PNG image to verify what is actually rendered on screen (e.g., stuck choice prompt, missing background/portrait, clipped/offscreen sprite, broken transition, or normal frame for a VM/audio/opcode warning).
   - For any error (`stuck_loop`, `scene_error`, `missing_asset`, `save_roundtrip_mismatch`, etc.), confirm reproducibility by running the finding's `ogw-cli diagnose` command (substituting the local ROM path) if helpful to distinguish a genuine engine bug from an intentional script quirk.
4. Run a dry-run GitHub issue sync to check deduplication against existing issues:
   ```bash
   cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json --dry-run
   ```
5. Present a concise verified triage summary to the user listing:
   - Confirmed bugs (with `disc_id`, `code`, `bug_key`, visual verification notes from the screenshot, and whether it is new or already tracked on GitHub).
   - Likely false positives / intentional VN behaviors that should be skipped.
   - Ask the user whether to file the verified issues now via:
     ```bash
     cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json --max-issues 10
     ```
   (Only run the non-dry-run `file-issues` command automatically if `$ARGUMENTS` explicitly includes `--file-issues`.)
