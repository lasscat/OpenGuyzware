# Contributing to OpenGuyzware

Thank you for helping preserve and document Guyzware engine games!

## Golden Rules

1. **Never commit copyrighted files.** Keep all personal dumps in `roms/` (gitignored). The CI `Asset Leak Guard` workflow automatically rejects prohibited extensions, oversized files, and proprietary magic headers.
2. **Document engine version differences explicitly.** Whenever you discover a new file layout quirk, opcode delta, or header variation, update both the relevant `docs/formats/*.md` spec and `docs/engine-versions.md`.
3. **Keep game-specific logic out of core format crates.** `ogw-vfs`, `ogw-gfx`, `ogw-audio`, `ogw-video`, `ogw-script`, `ogw-live2d`, and `ogw-motionportrait` must stay generic and reusable across all titles. Game-specific behavior (e.g., Oreimo's O.I.S./Tsukkomi, Haruhi's S.O.S. tension, Toradora's clock/items) belongs inside `ogw-engine` profiles.
4. **Add synthetic unit tests** for every parser or decoder feature so CI verifies everything without retail ROMs.

## How to Contribute a New Game Fingerprint

If you own a Guyzware game not yet listed (or an alternate region / Limited Edition / fan-translated build):

1. Run:
   ```bash
   cargo run -p ogw-cli -- fingerprint /path/to/your-dump.iso
   ```
2. Review the JSON output to confirm it contains only structural metadata (Game ID, file tree structure, extension counts, `zz1/2/3` table dimensions).
3. Open a **Game Compatibility / Engine Fingerprint** issue using the GitHub issue template and paste the JSON output.

## Code Quality Checks

Before opening a pull request, run:

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Licensing

By contributing to OpenGuyzware, you agree that your contributions are dual-licensed under the MIT License and Apache License 2.0, as described in [README.md](README.md).
