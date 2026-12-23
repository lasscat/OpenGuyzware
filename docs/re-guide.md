# Reverse-Engineering & Fingerprinting Guide

This guide describes the clean-room reverse-engineering workflow used to document Guyzware formats and engine revisions locally without leaking copyrighted material.

## 1. Preparing Your Local Workspace

Keep all personal game dumps inside the gitignored `roms/` directory:

```text
OpenGuyzware/
├── roms/           # Personal UMD ISO dumps (gitignored)
├── work/           # Temporary extracted files for local analysis (gitignored)
└── decrypted/      # Locally decrypted EBOOT.BIN ELF files for Ghidra (gitignored)
```

Verify that Git ignores everything inside `roms/`, `work/`, and `decrypted/` with `git status`.

## 2. Fingerprinting a New Dump (`ogw-cli`)

To catalog a newly dumped Guyzware game (e.g., *Haruhi no Yakusoku*, *Haruhi no Tsuisou*, *Haganai*, *Anohana*):

```bash
# Quick overview of Game ID, engine gen detection, and UMD file list
cargo run -p ogw-cli -- info roms/my_game.iso

# Dump the seekmap tree & file-extension histogram
cargo run -p ogw-cli -- seekmap roms/my_game.iso

# Emit a clean, shareable JSON fingerprint (zero copyrighted bytes)
cargo run -p ogw-cli -- fingerprint roms/my_game.iso
```

## 3. Static Analysis of `EBOOT.BIN` (Local Only)

Retail PSP UMDs store the executable in `/PSP_GAME/SYSDIR/EBOOT.BIN` encrypted with Sony's `~PSP` wrapper, while `BOOT.BIN` is typically zero-filled.

To reverse-engineer script opcodes or MotionPortrait/Live2D math cleanly:

1. **Decrypt locally** using PPSSPP (**Settings → Tools → Developer Tools → Dump decrypted EBOOT.BIN on game boot**) or on a homebrew-enabled PSP.
2. Load the locally decrypted ELF (`decrypted/<GAME_ID>_EBOOT.elf`) into **Ghidra** (using the MIPS Allegrex PSP loader plugin) to analyze:
   - The `.obj` bytecode dispatch switch table (opcode IDs, operand counts, argument types).
   - Native game-profile callbacks (O.I.S., Tsukkomi, S.O.S. tension, minigames).
   - MotionPortrait `.fmdl`/`.fgeo2`/`.fskl`/`.fmot` loader routines.
   - Live2D `.moc`/`.mtn` binary reader & deformer math.
3. **Record only behavioral specifications** in `docs/formats/` (field layouts, opcode semantics, formulas). Never paste decompiled C output or copyrighted strings into the repository.

## 4. Dynamic Visual Verification via PPSSPP GE Debugger

For complex rendering pipelines—especially **MotionPortrait** (`.fmdl`) and **Live2D** (`.moc`)—PPSSPP's built-in **GE Debugger** is invaluable:

1. Pause on a dialogue frame displaying an animated portrait.
2. Open **Debug → GE Debugger** and step through draw calls.
3. Observe exact texture bindings (CLUT, swizzle, alpha blend modes), vertex formats, UV coordinates, transform matrices, and draw order.
4. Capture reference screenshots (kept locally in `work/`) to compare against OpenGuyzware's native renderer.
