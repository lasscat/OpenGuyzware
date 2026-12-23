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
- **Complete native VN experience & modding**: HiDPI crisp font rendering with hybrid **English word-boundary + CJK wrapping** & custom `.ttf`/`.otf` font loading, native **Title Screen**, interactive **Route Flowchart**, **Extras / Gallery Hub** (CG Gallery, Music & Cast Commentary Player, Movie Theater, Toradora Card/Voice/MotionPortrait Clock extras), persistent **`settings.json`**, seamless Disc 1 ↔ Disc 2 switching with shared `system.json`, live `.pmf` cutscene playback, native touch/gamepad/mouse/keyboard controls, and **loose-file JSON fan-translation overrides** with `ogw-cli dump-translations` / `verify-translations`.

---

## Engine Generations & Target Catalog

| Generation | Era | Notable Titles | Archive / Audio | Character Animation | Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Gen 1.0** | 2007 | *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`) | Pending dump verification | MotionPortrait (`S.O.S.`) | Documenting |
| **Gen 1.1** | 2009 | *Toradora! Portable!* (`ULJS-00186`) | `resource.dat` (GPDA) + CRI `AFS/ADX/AHX` | MotionPortrait 2.5D (`MP_*.dat`) & 3D Rig (`.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`) | Playable + Title, Flowchart (`OP 900`–`902`), CG/BGM/Movie/Card/Voice/MP Clock Extras, `OP 803` topics, map/inventory |
| **Gen 2.0** | 2011 | *Oreimo Portable* (`ULJS-00358`) | `INSDIR/RES.DAT` (GPDA, trailing spaces) + CRI `AWB/HCA` | Live2D 1.x (`.moc`/`.mtn`/`hit*.txt`, `O.I.S.`) | Playable + Title, Flowchart (`OP 1800`), CG (`AlbumList.txt`) + `comment.awb` + Movie Theater, Live2D `hit*.txt` O.I.S., `OP 1600`/`1700` UI |
| **Gen 2.0b** | 2011 | *Suzumiya Haruhi no Tsuisou* (`NPJH-50401`, PSP/PS3) | Pending dump verification | `S.O.S. II` | Documenting |
| **Gen 2.1** | 2012 | *Oreimo Tsuzuku* (`NPJH-50568`/`50569`), *Haganai*, *Anohana* | `INSDIR/RES.DAT` (extension-less GPDA, un-suffixed gzip) + CRI `AWB/HCA` | Live2D 1.x (Multi-disc) | Playable + Multi-Disc hot-swap & shared `system.json`, Flowchart (`OP 1800` + `envpsp.dat`), CG + `comment.awb` + Movie Theater, Live2D/Scripts verified |
| **Gen 2.2** | 2013 | *Toaru Ensemble*, *Henneko* | Late PSP GPDA + CRI `AWB/HCA` | Live2D 1.x | Planned |
| **Gen 3.0** | 2013–2016 | *Oreimo Happy End* (PS3), *Oregairu* / *Saekano* (Vita) | `GPDA64BY` + HD / GXT | Live2D 1.x–2.x | Future (Phase 7+) |

See [docs/engine-versions.md](docs/engine-versions.md) for the full version matrix and [docs/games/](docs/games/) for per-title technical dossiers.

---

## Quick Start (Milestone 7 — Title Screen, Route Flowchart, Extras / Gallery Hub, Fan-Translation Pipeline, Settings, & Release CI)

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
# Launch directly onto the native Title Screen (New Game, Continue, Load Slot, Flowchart, Gallery/Extras, Settings, Disc Switch)
cargo run --release -p ogw-desktop -- /path/to/game.iso --play

# Launch a multi-disc title (Oreimo Tsuzuku Disc 1 + Disc 2) with seamless F8 / R2 Disc Switch & shared system.json
cargo run --release -p ogw-desktop -- /path/to/oreimo2_disc1.iso --disc2 /path/to/oreimo2_disc2.iso --play

# Launch with a fan-translation mod directory and a custom .ttf/.otf font (English word-boundary wrapping enabled automatically)
cargo run --release -p ogw-desktop -- /path/to/game.iso --play --override-dir ./my-patch --font /path/to/font.otf

# Launch directly into a specific script (bypassing Title Screen)
cargo run --release -p ogw-desktop -- /path/to/toradora.iso --play --script _MP_AMI1

# Launch in Asset Explorer mode (press F1 anytime to switch to Playable VN Mode)
cargo run --release -p ogw-desktop -- /path/to/game.iso
```

#### Playable Desktop Controls (Keyboard, Mouse, & Gamepad)
| Keyboard / Mouse | Gamepad | Action |
| :--- | :--- | :--- |
| `Space` / `Enter` / Left Click | `A` / `Cross` | Advance dialogue, confirm menu / choice / Flowchart jump / `OP 803` topic, hit Tsukkomi / O.I.S. `hit*.txt`, or skip PMF cutscene |
| `1`–`9` / `Arrows` + `Enter` / Click | `D-Pad` / Left Stick | Navigate Title Menu, Route Flowchart, Gallery Hub, Settings sliders, choices, O.I.S. choices, or Toradora `OP 803` topics |
| `A` | `Y` / `Triangle` | Toggle **Auto** advance mode |
| `S` / `Tab` | `R1` / `RB` | Toggle **Skip** mode (`Skip-Read` or `Skip-All` per `settings.json`) |
| `B` / `L` / Mouse Wheel Up | `L1` / `LB` | Open/scroll **Dialogue Backlog** (`Esc` or Click to close) |
| `H` / Right Click | `B` / `Circle` | Back / Cancel overlay / close drawer / toggle **Hide UI** |
| `I` | `X` / `Square` | Toggle **Inventory Drawer** (Toradora `ItemList.csv.gz`) |
| `F4` / `F7` | — | Open **Title / Main Menu** / **Settings (`settings.json`)** |
| `F5` / `F9` / `F6` | `Select` / `L2` / `Start` | **Quick Save** / **Quick Load** / **Save & Load Slots** modal (with shared `system.json`) |
| `F8` | `R2` / `RT` | **Switch Disc** (Disc 1 ↔ Disc 2 hot-swap preserving shared `system.json`) |
| `F2` / `F3` / `F1` | — | Jump to **Script #1** / **Chapter Select** / toggle **Asset Explorer** |

#### Android Touch Controls (`crates/ogw-android` & `android/`)
- **Single Tap**: Navigate Title Screen, Route Flowchart, Gallery / Extras Hub, Settings, choices, `OP 803` topics, O.I.S. Live2D `hit*.txt` zones, Tsukkomi, or slim top HUD pills (`MENU`, `AUTO`, `SKIP`, `LOG`, `Q.SAVE`, `Q.LOAD`, `HIDE`, `DISC`).
- **Two-Finger Tap** or **Long-Press**: Toggle **Hide UI**.
- **Swipe Up / Down**: Open & scroll **Dialogue Backlog**.
- **Pause / Background**: Automatically pauses AAudio playback and writes an automatic quicksave + `system.json`.

### Fan-Translation, Inspection & Verification CLI (`ogw-cli`)
```bash
# Export clean structured JSON translation templates (preserving ruby tags & instruction indices)
cargo run --release -p ogw-cli -- dump-translations /path/to/game.iso ./my-patch

# Validate a translation directory for coverage, instruction indices, choice counts, and inline tag syntax
cargo run --release -p ogw-cli -- verify-translations /path/to/game.iso ./my-patch

# Verify seamless multi-disc mounting (envpsp.dat disc flags), Disc 1 <-> Disc 2 hot-swap, and shared system.json persistence
cargo run --release -p ogw-cli -- multi-disc-smoke /path/to/oreimo2_disc1.iso /path/to/oreimo2_disc2.iso

# Parse & evaluate 100% of MotionPortrait manifests, .fskl, .fmdl, .fgeo2, .fmot, .aim, MP_*.dat bundles, .gim textures, and OP 8xx script bindings
cargo run --release -p ogw-cli -- verify-motionportrait /path/to/toradora.iso

# Parse & evaluate 100% of Live2D .moc models, .mtn motions, hit*.txt masks, .gim texture atlases, and OP 1500 script bindings
cargo run --release -p ogw-cli -- verify-live2d /path/to/oreimo.iso

# Step SceneRuntime headlessly through entry script + Script #1 + Live2D / MotionPortrait + verify Title, Flowchart, & Gallery indexing
cargo run --release -p ogw-cli -- scene-smoke /path/to/game.iso

# Deep-verify 100% of archive GIMs (CRC32), CRI audio banks, PSMF cutscenes, scripts/voicepacks, Live2D, and MotionPortrait/3D rig assets
cargo run --release -p ogw-cli -- verify --deep /path/to/game.iso
```

---

## Documentation Map

- [Architecture Overview](docs/architecture.md)
- [Modding & Fan-Translation Guide](docs/modding.md)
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
