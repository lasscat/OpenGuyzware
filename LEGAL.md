# Legal & Clean-Room Policy

OpenGuyzware is an independent, non-commercial, open-source engine reimplementation project developed for game preservation and interoperability.

## Affiliation & Trademarks

OpenGuyzware is **not** affiliated with, endorsed by, or sponsored by Guyzware Inc., Colorful Inc., Bandai Namco Entertainment, 5pb./MAGES., Marvelous, Sony Interactive Entertainment, CRI Middleware, Live2D Inc. (formerly Cybernoids), MotionPortrait Inc., or any anime/light novel rights holders. All trademarks and game titles belong to their respective owners.

## Strict Zero-Copyrighted-Assets Rule

This repository must **never** contain:
- Retail or prototype ROMs, UMD ISOs, CSOs, or `.7z`/`.zip` dumps.
- Decrypted game executables (`EBOOT.BIN`, `BOOT.BIN`, PRX modules) or raw disassembly dumps copied verbatim from proprietary binaries.
- Extracted game assets: `.gim` textures, `.obj` scripts, dialogue text, `.adx`/`.ahx`/`.hca`/`.awb`/`.afs` audio, `.pmf` videos, `.moc`/`.mtn` Live2D models, `.fmdl`/`.fmot`/`.fgeo2`/`.fskl` MotionPortrait data, Sony `PGF` system fonts, or `PARAM.SFO` / `ICON0.PNG` / `PIC1.PNG` files.
- Proprietary SDK headers, libraries, or source code (e.g., Sony PSP SDK, CRI ADX/ADX2 SDK, Live2D Cubism SDK, MotionPortrait SDK).

## What Is Allowed in This Repository

1. **Original clean-room source code** implementing file parsers, decoders, script VM execution, rendering, audio mixing, and gameplay logic.
2. **Interoperability specifications** in `docs/formats/` describing binary container structures, magic bytes, offsets, field layouts, and state-machine behavior observed for compatibility.
3. **Structural metadata & cryptographic fingerprints** (Game IDs, file counts, extension histograms, and SHA-256 digests produced by `ogw-cli fingerprint`) containing no copyrighted content.
4. **Synthetic test fixtures** generated programmatically inside unit tests to verify parsers and decoders without relying on retail game files.

## End-User Responsibility

Users must supply their own legally obtained copies of supported games (e.g., personal UMD dumps from hardware they own). OpenGuyzware does not distribute, link to, or assist in obtaining pirated game images.
