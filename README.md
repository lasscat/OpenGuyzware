# OpenGuyzware

**OpenGuyzware** is an open-source, clean-room cross-platform native reimplementation of the **Guyzware** visual novel & adventure game engine—originally used across PlayStation Portable (PSP), PS3, and PS Vita titles including *Oreimo Portable*, *Oreimo Portable ga Tsuzuku Wake ga Nai*, *Toradora! Portable!*, *Suzumiya Haruhi no Yakusoku*, *Suzumiya Haruhi no Tsuisou*, *Haganai Portable*, and more.

Target platforms: **Windows**, **macOS** (Apple Silicon & Intel), **Linux** (including Steam Deck), and **Android** (`arm64-v8a` Vulkan/GLES + AAudio + `GameActivity`).

> **Clean-Room & Legal Notice:** OpenGuyzware contains **zero copyrighted game assets, ROMs, ISOs, or proprietary binaries**. You must supply your own legally dumped game files (`.iso` or extracted UMD directory) to play or inspect a title. See [LEGAL.md](LEGAL.md).

---

## Project Goals

- **Native behavioral reimplementation** (like ScummVM / OpenMW / DevilutionX), not a 100% byte-matching MIPS decompilation.
- **Multi-version engine support** via clean `GameProfile` abstractions covering the evolution from Gen 1.0 (*Haruhi no Yakusoku*, 2007) through Gen 2.x (*Oreimo*, *Haganai*, *Anohana*, *Toaru*, *Henneko*, 2011–2013) and future Gen 3.0 PS3/Vita releases.
- **Dual clean-room portrait runtimes**:
  - **Live2D 1.x** (`.moc` / `.mtn` / `hit*.txt`) for Gen 2+ titles.
  - **MotionPortrait + 3D Rig** (`.fmdl` / `.fgeo2` / `.fskl` / `.fmot` / `.aim` / `MP_*.dat`) for Gen 1 titles.
- **Modern native quality-of-life**: HiDPI crisp font rendering, high-resolution Live2D/MotionPortrait mesh rendering, direct `.iso` mounting (no manual unpacking), seamless Disc 1 ↔ Disc 2 switching with shared `system.json` System Save, optional live `.pmf` cutscene playback, native touch/gamepad/mouse/keyboard controls, and loose-file override support for fan translations and mods.

---

## Engine Generations & Target Catalog

| Generation | Era | Notable Titles | Archive / Audio | Character Animation | Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Gen 1.0** | 2007 | *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`) | Pending dump verification | MotionPortrait (`S.O.S.`) | Documenting |
| **Gen 1.1** | 2009 | *Toradora! Portable!* (`ULJS-00186`) | `resource.dat` (GPDA) + CRI `AFS/ADX/AHX` | MotionPortrait 2.5D (`MP_*.dat`) & 3D Rig (`.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`) | Playable + `OP 803` topics, location/map HUD, inventory, VFS/GIM/Scripts verified |
| **Gen 2.0** | 2011 | *Oreimo Portable* (`ULJS-00358`) | `INSDIR/RES.DAT` (GPDA, trailing spaces) + CRI `AWB/HCA` | Live2D 1.x (`.moc`/`.mtn`/`hit*.txt`, `O.I.S.`) | Playable + Live2D `hit*.txt` O.I.S., `OP 1600`/`1700` UI, VFS/GIM/Scripts verified |
| **Gen 2.0b** | 2011 | *Suzumiya Haruhi no Tsuisou* (`NPJH-50401`, PSP/PS3) | Pending dump verification | `S.O.S. II` | Documenting |
| **Gen 2.1** | 2012 | *Oreimo Tsuzuku* (`NPJH-50568`/`50569`), *Haganai*, *Anohana* | `INSDIR/RES.DAT` (extension-less GPDA, un-suffixed gzip) + CRI `AWB/HCA` | Live2D 1.x (Multi-disc) | Playable + Multi-Disc hot-swap & shared `system.json`, Live2D/Scripts verified |
| **Gen 2.2** | 2013 | *Toaru Ensemble*, *Henneko* | Late PSP GPDA + CRI `AWB/HCA` | Live2D 1.x | Planned |
| **Gen 3.0** | 2013–2016 | *Oreimo Happy End* (PS3), *Oregairu* / *Saekano* (Vita) | `GPDA64BY` + HD / GXT | Live2D 1.x–2.x | Future (Phase 7+) |

See [docs/engine-versions.md](docs/engine-versions.md) for the full version matrix and [docs/games/](docs/games/) for per-title technical dossiers.

---

## Quick Start (Milestone 6 — Shared Player Core, Android Shell, Multi-Disc + System Save, Gameplay Subsystems, Gamepad, & PMF Bridge)

### Prerequisites
- Rust toolchain (`rustup` / `cargo`, stable 1.85+)
- Optional: `ffmpeg` on `PATH` for live `.pmf` H.264 + ATRAC3plus cutscene playback in `ogw-desktop` (gracefully falls back to a skippable handoff card when absent)

### Build & Test (No ROMs Required)
```bash
cargo build --workspace
cargo test --workspace --all-targets

# Cross-check all library crates + ogw-android for Android arm64-v8a
rustup target add aarch64-linux-android
cargo check --target aarch64-linux-android \
  -p ogw-vfs -p ogw-gfx -p ogw-audio -p ogw-video -p ogw-script \
  -p ogw-live2d -p ogw-motionportrait -p ogw-engine -p ogw-android
```

### Play a Local Game Dump (ISO or Extracted UMD Directory)
```bash
# Launch directly in Playable Visual Novel mode (HiDPI wgpu 480x272 scene + Live2D 1.x & MotionPortrait portraits + Japanese ruby text + CRI audio + live PMF cutscenes + Gamepad)
cargo run --release -p ogw-desktop -- /path/to/game.iso --play

# Launch a multi-disc title (Oreimo Tsuzuku Disc 1 + Disc 2) with seamless F8 / R2 Disc Switch & shared system.json
cargo run --release -p ogw-desktop -- /path/to/oreimo2_disc1.iso --disc2 /path/to/oreimo2_disc2.iso --play

# Launch directly into a Toradora MotionPortrait OP 803 topic script or Oreimo Live2D O.I.S. script
cargo run --release -p ogw-desktop -- /path/to/toradora.iso --play --script _MP_AMI1

# Launch in Asset Explorer mode (press F1 anytime to switch to Playable VN Mode)
cargo run --release -p ogw-desktop -- /path/to/game.iso
```

#### Playable Desktop Controls (Keyboard, Mouse, & Gamepad)
| Keyboard / Mouse | Gamepad | Action |
| :--- | :--- | :--- |
| `Space` / `Enter` / Left Click | `A` / `Cross` | Advance dialogue, confirm choice / `OP 803` topic, hit Tsukkomi / O.I.S. `hit*.txt`, or skip PMF cutscene |
| `1`–`9` / `Up` `Down` + `Enter` / Click | `D-Pad` / Left Stick | Navigate & select choices, O.I.S. choices, or Toradora `OP 803` topics & intensity |
| `A` | `Y` / `Triangle` | Toggle **Auto** advance mode |
| `S` / `Tab` | `R1` / `RB` | Toggle **Skip-Read** mode (backed by `zz3.tmp` read-text tracking in `system.json`) |
| `B` / `L` / Mouse Wheel Up | `L1` / `LB` | Open/scroll **Dialogue Backlog** (`Esc` or Click to close) |
| `H` / Right Click | `B` / `Circle` | Cancel submenu / close drawer / toggle **Hide UI** |
| `I` | `X` / `Square` | Toggle **Inventory Drawer** (Toradora `ItemList.csv.gz`) |
| `F5` / `F9` / `F6` | `Select` / `L2` / `Start` | **Quick Save** / **Quick Load** / **Save & Load Slots** modal (with shared `system.json`) |
| `F8` | `R2` / `RT` | **Switch Disc** (Disc 1 ↔ Disc 2 hot-swap preserving shared `system.json`) |
| `F2` / `F3` / `F1` | — | Jump to **Script #1** / **Chapter Select** / toggle **Asset Explorer** |

#### Android Touch Controls (`crates/ogw-android` & `android/`)
- **Single Tap**: Advance dialogue, pick choices / `OP 803` topics, tap O.I.S. Live2D `hit*.txt` zones, Tsukkomi, or slim top HUD buttons (`AUTO`, `SKIP`, `LOG`, `Q.SAVE`, `Q.LOAD`, `HIDE`, `DISC`).
- **Two-Finger Tap** or **Long-Press**: Toggle **Hide UI**.
- **Swipe Up / Down**: Open & scroll **Dialogue Backlog**.
- **Pause / Background**: Automatically pauses AAudio playback and writes an automatic quicksave + `system.json`.

### Inspect, Disassemble & Verify a Local Game Dump (`ogw-cli`)
```bash
# Verify seamless multi-disc mounting (envpsp.dat disc flags), Disc 1 <-> Disc 2 hot-swap, and shared system.json persistence
cargo run --release -p ogw-cli -- multi-disc-smoke /path/to/oreimo2_disc1.iso /path/to/oreimo2_disc2.iso

# Parse & evaluate 100% of MotionPortrait manifests, .fskl, .fmdl, .fgeo2, .fmot, .aim, MP_*.dat bundles, .gim textures, and OP 8xx script bindings
cargo run --release -p ogw-cli -- verify-motionportrait /path/to/toradora.iso

# Parse & evaluate 100% of Live2D .moc models, .mtn motions, hit*.txt masks, .gim texture atlases, and OP 1500 script bindings
cargo run --release -p ogw-cli -- verify-live2d /path/to/oreimo.iso

# Step SceneRuntime headlessly through entry script + Script #1 + Live2D OP 1500 / MotionPortrait OP 8xx scripts, verifying GIMs, evaluated meshes, CRI audio headers, VoicePack lip-sync, & Save/Load round-trip
cargo run --release -p ogw-cli -- scene-smoke /path/to/game.iso

# Deep-verify 100% of archive GIMs (CRC32), CRI audio banks, PSMF cutscenes, scripts/voicepacks, Live2D, and MotionPortrait/3D rig assets
cargo run --release -p ogw-cli -- verify --deep /path/to/game.iso

# Show Game ID, PARAM.SFO metadata, detected engine generation, and UMD file tree
cargo run -p ogw-cli -- info /path/to/game.iso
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
