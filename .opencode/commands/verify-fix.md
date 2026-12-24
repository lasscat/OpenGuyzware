---
description: Verify a bug fix with formatting, workspace tests, Android cross-check, and a targeted ogw-cli audit re-run
---

Verify the current OpenGuyzware changes and confirm the target bug is resolved.

Optional target (`<iso-path> [--script <stem>]` or issue number): `$ARGUMENTS`

Follow these steps:
1. Run workspace verification checks:
   ```bash
   cargo fmt --all -- --check
   cargo test --workspace --all-targets
   cargo check --target aarch64-linux-android \
     -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script \
     -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android
   ```
2. If a ROM path or script was supplied in `$ARGUMENTS` (or if an open `[Audit]` issue is referenced via `gh issue view`), re-run `ogw-cli audit` on that ROM/script into `diagnostics/verify-fix/` and verify:
   - The target `bug_key` / diagnostic code no longer triggers.
   - Any newly captured screenshots in `diagnostics/verify-fix/screenshots/` look visually correct.
   - Clean up `diagnostics/verify-fix/` afterward.
3. Verify `git status` contains zero copyrighted game assets or diagnostic output files.
4. Report pass/fail results concisely.
