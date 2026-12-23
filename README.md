# OpenGuyzware

**OpenGuyzware** is an open-source, clean-room cross-platform native reimplementation of the **Guyzware** visual novel & adventure game engine—originally used across PlayStation Portable (PSP), PS3, and PS Vita titles including *Oreimo Portable*, *Oreimo Portable ga Tsuzuku Wake ga Nai*, *Toradora! Portable!*, *Suzumiya Haruhi no Yakusoku*, *Suzumiya Haruhi no Tsuisou*, *Haganai Portable*, and more.

Target platforms: **Windows**, **macOS** (Apple Silicon & Intel), **Linux** (including Steam Deck), and **Android**.

> **Clean-Room & Legal Notice:** OpenGuyzware contains **zero copyrighted game assets, ROMs, ISOs, or proprietary binaries**. You must supply your own legally dumped game files (`.iso` or extracted UMD directory) to play or inspect a title. See [LEGAL.md](LEGAL.md).

---

## Project Goals

- **Native behavioral reimplementation** (like ScummVM / OpenMW / DevilutionX), not a 100% byte-matching MIPS decompilation.
- **Multi-version engine support** via clean `GameProfile` abstractions covering the evolution from Gen 1.0 (*Haruhi no Yakusoku*, 2007) through Gen 2.x (*Oreimo*, *Haganai*, *Anohana*, *Toaru*, *Henneko*, 2011–2013) and future Gen 3.0 PS3/Vita releases.
- **Dual clean-room portrait runtimes**:
  - **Live2D 1.x** (`.moc` / `.mtn` / `hit*.txt`) for Gen 2+ titles.
  - **MotionPortrait + 3D Rig** (`.fmdl` / `.fgeo2` / `.fskl` / `.fmot` / `.aim`) for Gen 1 titles.
- **Modern native quality-of-life**: HiDPI crisp font rendering, high-resolution Live2D/MotionPortrait mesh rendering, direct `.iso` mounting (no manual unpacking), seamless multi-disc switching, native touch/gamepad/mouse controls, and loose-file override support for fan translations and mods.

---

## Engine Generations & Target Catalog

| Generation | Era | Notable Titles | Archive / Audio | Character Animation | Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Gen 1.0** | 2007 | *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`) | Pending dump verification | MotionPortrait (`S.O.S.`) | Documenting |
| **Gen 1.1** | 2009 | *Toradora! Portable!* (`ULJS-00186`) | `resource.dat` (GPDA) + CRI `AFS/ADX/AHX` | MotionPortrait 2.5D (`MP_*.dat`) & 3D Rig (`.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`) | MotionPortrait (`ogw-motionportrait`) / Scripts / VFS / GIM verified |
| **Gen 2.0** | 2011 | *Oreimo Portable* (`ULJS-00358`) | `INSDIR/RES.DAT` (GPDA, trailing spaces) + CRI `AWB/HCA` | Live2D 1.x (`.moc`/`.mtn`, `O.I.S.`) | Live2D (`ogw-live2d`) / Scripts / VFS / GIM verified |
| **Gen 2.0b** | 2011 | *Suzumiya Haruhi no Tsuisou* (`NPJH-50401`, PSP/PS3) | Pending dump verification | `S.O.S. II` | Documenting |
| **Gen 2.1** | 2012 | *Oreimo Tsuzuku* (`NPJH-50568`/`50569`), *Haganai*, *Anohana* | `INSDIR/RES.DAT` (extension-less GPDA, un-suffixed gzip) + CRI `AWB/HCA` | Live2D 1.x (Multi-disc) | Live2D (`ogw-live2d`) / Scripts / VFS / GIM verified |
| **Gen 2.2** | 2013 | *Toaru Ensemble*, *Henneko* | Late PSP GPDA + CRI `AWB/HCA` | Live2D 1.x | Planned |
| **Gen 3.0** | 2013–2016 | *Oreimo Happy End* (PS3), *Oregairu* / *Saekano* (Vita) | `GPDA64BY` + HD / GXT | Live2D 1.x–2.x | Future (Phase 7+) |

See [docs/engine-versions.md](docs/engine-versions.md) for the full version matrix and [docs/games/](docs/games/) for per-title technical dossiers.

---

## Quick Start (Milestone 5 — Clean-Room MotionPortrait & 3D Rig `ogw-motionportrait`, Depth-Buffered HiDPI Compositor, & Playable VN Mode)

### Prerequisites
- Rust toolchain (`rustup` / `cargo`, stable 1.85+)

### Build & Test (No ROMs Required)
```bash
cargo build --workspace
cargo test --workspace
```

### Play a Local Game Dump (ISO or Extracted UMD Directory)
```bash
# Launch directly in Playable Visual Novel mode (HiDPI wgpu 480x272 scene + Live2D 1.x & MotionPortrait portraits + Japanese ruby text + multi-channel CRI audio)
cargo run --release -p ogw-desktop -- /path/to/game.iso --play

# Launch directly into a Live2D O.I.S. script (Oreimo) or MotionPortrait OP 8xx script (Toradora: e.g. _MP_AMI1 / _MP_TIG1)
cargo run --release -p ogw-desktop -- /path/to/game.iso --play --script _MP_AMI1

# Launch in Asset Explorer mode (includes Live2D .moc/.mtn AND MP / 3D Rig .fmdl/.fskl/.fmot/.aim/MP_*.dat previewers; press F1 anytime to switch to Playable VN Mode)
cargo run --release -p ogw-desktop -- /path/to/game.iso
```

#### Playable Desktop Controls
| Input | Action |
| :--- | :--- |
| `Space` / `Enter` / Left Click | Advance dialogue (completes typewriter first), confirm choice, hit Tsukkomi, or continue past PMF handoff |
| `1`–`9` / `Up` `Down` + `Enter` / Click | Select choice or O.I.S. choice option (`[済]` marks `zz2.tmp` visited choices) |
| `A` | Toggle **Auto** advance mode |
| `S` / `Tab` | Toggle **Skip-Read** mode (backed by `zz3.tmp` read-text tracking) |
| `B` / `L` / Mouse Wheel Up | Open/scroll **Dialogue Backlog** (`Esc` or Click to close) |
| `H` / Right Click | Toggle **Hide UI** |
| `F5` / `F9` / `F6` | **Quick Save** / **Quick Load** / **Save & Load Slots** modal (JSON in local user data dir) |
| `F2` / `F3` | Jump to **Script #1** / open **Chapter & Script Select** |
| `F1` | Toggle **Playable VN Mode** ↔ **Asset Explorer** |

### Inspect, Disassemble & Verify a Local Game Dump (`ogw-cli`)
```bash
# Parse & evaluate 100% of MotionPortrait manifests, .fskl, .fmdl, .fgeo2, .fmot, .aim, MP_*.dat bundles, .gim textures, and OP 8xx script bindings
cargo run --release -p ogw-cli -- verify-motionportrait /path/to/toradora.iso

# Parse & evaluate 100% of Live2D .moc models, .mtn motions, hit*.txt masks, .gim texture atlases, and OP 1500 script bindings
cargo run --release -p ogw-cli -- verify-live2d /path/to/oreimo.iso

# Step SceneRuntime headlessly through STARTPOINT/AASTARTPOINT + Script #1 + Live2D OP 1500 / MotionPortrait OP 8xx scripts, verifying real GIMs, evaluated meshes, CRI audio headers, VoicePack lip-sync, & Save/Load round-trip
cargo run --release -p ogw-cli -- scene-smoke /path/to/game.iso

# Show Game ID, PARAM.SFO metadata, detected engine generation, and UMD file tree
cargo run -p ogw-cli -- info /path/to/game.iso

# Parse seekmap.dat / seekmap/res.map.gz and print container tree + extension histogram
cargo run -p ogw-cli -- seekmap /path/to/game.iso

# Disassemble a scenario .obj script (with decoded dialogue text & companion voicepack info)
cargo run -p ogw-cli -- disasm /path/to/game.iso --script AASTARTPOINT --limit 40

# Verify 100% of text tables, .obj.gz bytecode (0 unknown opcodes), voicepacks, zz1-3, & headless VM smoke test
cargo run --release -p ogw-cli -- verify-scripts /path/to/game.iso

# Deep-verify 100% of archive GIMs (CRC32), CRI audio banks, PSMF cutscenes, scripts/voicepacks, Live2D models/motions/hit masks, and MotionPortrait/3D rig assets
cargo run --release -p ogw-cli -- verify --deep /path/to/game.iso

# Export a CRI ADX / AHX / HCA track (standalone or inside an AFS/AWB bank) to WAV
cargo run -p ogw-cli -- audio-to-wav /path/to/game.iso out.wav --bank PSP_GAME/USRDIR/bgm.awb --index 0

# Inspect and demux a Sony PSP .pmf cutscene
cargo run -p ogw-cli -- pmf-info /path/to/game.iso --file PSP_GAME/USRDIR/OIP_OP.pmf

# Generate a clean, copyright-free JSON fingerprint for compatibility tracking
cargo run -p ogw-cli -- fingerprint /path/to/game.iso

# Decode a GIM image (raw or gzipped) to PNG
cargo run -p ogw-cli -- gim-to-png input.gim output.png
```

---

## Documentation Map

- [Architecture Overview](docs/architecture.md)
- [Engine Version Taxonomy & Quirks](docs/engine-versions.md)
- [Building for Windows, macOS, Linux & Android](docs/building.md)
- [Reverse-Engineering & Fingerprinting Guide](docs/re-guide.md)
- [Binary Format Specifications](docs/formats/)
  - [ISO9660 & UMD Layout](docs/formats/iso-umd.md)
  - [GPDA Archive Container](docs/formats/gpda.md)
  - [Seekmap Tree (`seekmap.dat` / `res.map.gz`)](docs/formats/seekmap.md)
  - [Sony PSP GIM Textures](docs/formats/gim.md)
  - [Script Bytecode (`.obj`) & VM](docs/formats/obj-vm.md)
  - [Global Script Tables (`zz1/2/3.tmp`)](docs/formats/zz-tables.md)
  - [CRI Audio (`AFS`/`ADX`/`AHX` & `AWB`/`HCA`)](docs/formats/audio-cri.md)
  - [Sony PMF Cutscenes](docs/formats/pmf-video.md)
  - [Live2D 1.x (`.moc` / `.mtn`)](docs/formats/live2d-moc-mtn.md)
  - [MotionPortrait & 3D Rig (`.fmdl` / `.fgeo2` / `.fskl` / `.fmot`)](docs/formats/motionportrait-fmdl.md)
  - [Environment Config & Text Tables (`envpsp.dat`, CSVs, Encodings)](docs/formats/envpsp-and-text.md)

---

## License

Dual-licensed under either:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
