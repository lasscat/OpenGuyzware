# OpenGuyzware

**OpenGuyzware** is an open-source, clean-room cross-platform native reimplementation of the **Guyzware** visual novel & adventure game engine—originally used across PlayStation Portable (PSP), PS3, and PS Vita titles including *Suzumiya Haruhi no Yakusoku*, *Toradora! Portable!*, *Ookami Kakushi*, *Oreimo Portable*, *Suzumiya Haruhi no Tsuisou*, *Haganai Portable*, *Oreimo Portable ga Tsuzuku Wake ga Nai*, *Anohana*, *Toaru Majutsu to Kagaku no Ensemble*, *Hentai Ouji to Warawanai Neko.* (*Henneko*), and *Oreimo Happy End* (PS3).

Target platforms: **Windows**, **macOS** (Apple Silicon & Intel), **Linux** (including Steam Deck), and **Android** (`arm64-v8a` Vulkan/GLES + AAudio + `GameActivity` + native `MediaCodec` `.pmf`/`.usm` cutscenes).

> **Clean-Room & Legal Notice:** OpenGuyzware contains **zero copyrighted game assets, ROMs, ISOs, or proprietary binaries**. You must supply your own legally dumped game files (`.iso` or extracted UMD directory) to play or inspect a title. See [LEGAL.md](LEGAL.md).

---

## Project Goals

- **Native behavioral reimplementation** (like ScummVM / OpenMW / DevilutionX), not a 100% byte-matching MIPS decompilation.
- **Zero-CLI Game Library Launcher & Drag-and-Drop Community Language Patches**: Launch `ogw-desktop` with no arguments (or use Android SAF pickers) to drag & drop or scan `.iso` images and extracted disc folders, display real `ICON0.PNG` / `PIC1.PNG` cover art and `PARAM.SFO` titles, auto-pair multi-disc titles under one logical card, and **drag & drop downloaded community language patches** (`.zip`, `.xdelta`/`.vcdiff`/`.patch`, `.ppf`, `.bps`, `.ups`, `.ips`, `.tar.gz`, Rinjinbu-style `data/` packs, or JSON translation packs) directly onto the app to install them non-destructively across any supported game—preserving verbatim translator credits/READMEs, never modifying your original ISO, never executing bundled `.bat`/`.exe` helpers, and letting you toggle Japanese ↔ English with one click.
- **Multi-version engine support** via clean `GameProfile` abstractions covering all 11 verified PSP discs plus verified PS3 *Oreimo Happy End* (`BLJS-10238`) across **11 engine variants**: Gen 1.0 (*Haruhi no Yakusoku*, 2007), Gen 1.1 (*Toradora!*, 2009), Gen 1.1b (*Ookami Kakushi*, 2009), Gen 2.0 (*Oreimo*, 2011), Gen 2.0b (*Haruhi no Tsuisou*, 2011), Gen 2.0c (*Haganai*, 2012), Gen 2.1 (*Oreimo Tsuzuku* D1/D2, 2012), Gen 2.2 (*Henneko*, 2013), CPK-era titles *Anohana* (`CpkAno`, 2012) and *Toaru Ensemble* (`CpkSsb`, 2013), and Gen 3.0 PS3 *Oreimo Happy End* (`BLJS-10238` / `NPJB-00412`, 2013), with future PS Vita releases planned.
- **Clean-room portrait & 3D runtimes**:
  - **Live2D 1.x** (`.moc` / `.mtn` / `hit*.txt` + `.lbd` bundles, `OP 1500` & `OP 1080`) for Gen 2.0 / 2.0c / 2.1 / 2.2 / `CpkSsb` titles.
  - **MotionPortrait v1/v2, Guyzware 3D Union Rigs & Sony `.GMO` 3D** (`ITOM` v1 `.mpb` + grayscale `.tga` depth maps, Gen 1.1 `MP_*.dat` / `.fmdl` v1 / `.fgeo2` / `.fskl` / `.fmot` / `.aim`, Gen 2.0b `.funi` 3D Union bundles, and `CpkAno` Sony `OMG.00.1PSP` `.gmo` models/motions).
  - **2D Layered Bust-Up & `.sup`/`.PSP` Sprites** (13-slot & 22-slot anonymous GPDA bust-up bundles in *Ookami Kakushi* & *Henneko*, `.sup` TLV sprites in *Toaru Ensemble*, swizzled `.PSP` textures in *Anohana*).
- **Complete native VN experience & modding**: GPU scene transitions & post-filters (crossfade, horizontal/vertical wipe, iris/curtain mask, flash, camera shake, sepia/monochrome/tint color grading), post-effect `160×90` PNG save slot thumbnails with timestamps, delete buttons, and rich metadata (`play_time_secs`, `chapter_title`, `disc_id`, `dialogue_preview`), HiDPI crisp font rendering with **kinsoku line-breaking**, per-line **ruby/furigana** rendering, hybrid **English word-boundary + CJK wrapping** & custom `.ttf`/`.otf` fonts, **interactive Backlog voice replay**, **confirmation dialogs** for destructive/session-switching actions, smooth **BGM fade-in/out/crossfade & SE fade-out**, native **Title Screen**, interactive **Route Flowchart** with drag-pan & search, **Extras / Gallery Hub**, expanded **Settings** (`settings.json`), seamless Disc 1 ↔ Disc 2 switching with shared `system.json`, A/V-synced `.pmf` cutscene playback on both Desktop & Android, full touch/gamepad/mouse/keyboard controls, and **loose-file JSON fan-translation overrides** with `ogw-cli dump-translations` / `verify-translations`.

---

## Engine Generations & Target Catalog

| Generation | Era | Notable Titles | Archive / Audio | Character Animation | Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Gen 1.0** | 2007 | *Suzumiya Haruhi no Yakusoku* (`ULJS-00124`) | Loose UMD files (`data/`, `sound/`, `.pkg`, `BTD\0`, `OBJ\0`) + loose CRI `ADX`/`AHX` & voice `.dat` lip-sync wrappers | MotionPortrait v1 (`ITOM` `.mpb` + grayscale `.tga` depth maps + `.gim` layers, `S.O.S.`) | Playable + Library, Save Thumbnails, GPU FX, Title, Flowchart, CG/BGM/Movie Gallery, `S.O.S.` `.btd` topics/mood/tension & `map*.bin`, 640/640 `OBJ\0` scripts & 90/90 rigs verified |
| **Gen 1.1** | 2009 | *Toradora! Portable!* (`ULJS-00186`) | `resource.dat` (GPDA) + CRI `AFS/ADX/AHX` | MotionPortrait 2.5D (`MP_*.dat`) & Animated 3D Rig (`.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`) | Playable + Library, Save Thumbnails, GPU FX, Title, Flowchart (`OP 900`–`902`), CG/BGM/Movie/3D Card Viewer/Voice/MP Clock, `OP 803` topics, map/inventory |
| **Gen 1.1b** | 2009 | *Ookami Kakushi* (`ULJM-05413`) | `resource.dat` (GPDA, un-suffixed gzip `.gim`, inner `text.dat` trailing spaces) + CRI `AFS/ADX` & 44.1 kHz `AHX` | 2D Layered Bust-Up GPDA Bundles (855 × 13-slot bundles) | Playable + Library, Save Thumbnails, GPU FX, Title, Flowchart (`apmap.dat.gz` + 175 nodes), Actpedia (`OP 709`, 79 entries), CG (`albumlist.txt.gz`, 81) + BGM + `comment.afs` (7) + 4 PMFs, 176/176 `.obj` scripts & 9,496/9,496 GIMs verified |
| **Gen 2.0** | 2011 | *Oreimo Portable* (`ULJS-00358`) | `INSDIR/RES.DAT` (GPDA, trailing spaces) + CRI `AWB/HCA` | Live2D 1.x (`.moc`/`.mtn`/`hit*.txt`, `O.I.S.`) | Playable + Library, Save Thumbnails, GPU FX, Title, Flowchart (`OP 1800`), CG (`AlbumList.txt`) + `comment.awb` + Movie Theater, Live2D `hit*.txt` O.I.S., `OP 1600`/`1700` UI |
| **Gen 2.0b** | 2011 | *Suzumiya Haruhi no Tsuisou* (`ULJS-00371` / `NPJH-50401`, PSP/PS3) | `INSDIR/RES.DAT` (GPDA, trailing spaces, `saveicon.dat`) + CRI `CPK `-AWB/HCA | MotionPortrait 3D Union (`.funi` bundles: `FMDL` v2 / `FSKL` / `FMOT` / `GIM`, `S.O.S. II`) | Playable + Library, Save Thumbnails, GPU FX, Title, Timeline / Phase-Jump Flowchart (`pamphlet.dat`, `stamp.csv`, `OP 1100`/`1400`), CG (`AlbumList.txt`) + BGM + Movie Gallery, `S.O.S. II` (`OP 1700`–`1706`), Mikuru Hint Mail (`OP 1600`), 542/542 `.obj` scripts & 171/171 `.funi` rigs verified |
| **Gen 2.0c** | 2012 | *Boku wa Tomodachi ga Sukunai Portable* (*Haganai*, `ULJS-00459`) | `INSDIR/RES.DAT` (GPDA, trailing spaces, un-suffixed gzip `.gim`, `font.dat`/`font_location.dat`, `vl_flg.txt`) + mixed CRI `CPK `+`AFS2`-AWB/HCA | Live2D 1.x (`.moc` v9 / `.mtn` / `hit*.txt`, `OP 1500` `sub=15/19/22/24` + RGB tint, Neighbor's Club `AAA`) | Playable + Library, Save Thumbnails, GPU FX, Title, `flowmap.dat` Route Flowchart (442 nodes / 552 edges, `OP 1800`), CG (`AlbumList.txt`) + `comment.awb` + Movie Theater, Neighbor's Club `AAA` (`OP 1007`–`1027`), Interactive Maps (`OP 1005`), Keyword Unlocks (`OP 1004`), `≪RUBY≫`, 674/674 `.obj` scripts & 57/57 `.moc` verified |
| **Gen 2.1** | 2012 | *Oreimo Tsuzuku* (`NPJH-50568`/`50569`) | `INSDIR/RES.DAT` (extension-less GPDA, nested `seekmap/res.map.gz`, un-suffixed gzip) + CRI `AFS2`-AWB/HCA | Live2D 1.x (Auto-Paired Multi-Disc) | Playable + Auto-Paired Library Card, Multi-Disc hot-swap & shared `system.json`, Save Thumbnails, GPU FX, Flowchart (`OP 1800` + `envpsp.dat`), CG + `comment.awb` + Movie Theater |
| **CpkAno** | 2012 | *Anohana* (`ULJM-06115`, 5pb.) | CRI `CPK ` (`SCRIPT.cpk`, `GRAPH.CPK`, `SE.CPK` w/ `CRILAYLA`) + `ACB`/`AFS2` HCA `0x0103` + `FONT00.PGF` | Custom Swizzled `.PSP` Sprites (769) + Sony `OMG.00.1PSP` `.gmo` 3D (73) | Playable + Library, Save Thumbnails, GPU FX, Title, 534-node Flowchart, CG (131) + BGM (32) + 3 PMFs, Keyword/Diary (`dat_key*`, 95) & Map (`dat_map.dat`, 348), 534/534 `ANO*_CMD/MES` & 73/73 `.gmo` verified |
| **CpkSsb** | 2013 | *Toaru Majutsu to Kagaku no Ensemble* (`NPJH-50700`) | CRI `CPK ` (`DATA.cpk`, `STRM.cpk`) + POSIX `.tar` + `TKM\0`/`TMK\0` + `AFS2` & HCA `0x0200`/`ADX` | `.sup` TLV Sprites (983) + `.lbd` Live2D v9 Bundles (10 `.moc`, 180 `.mtn`, 22 `.gim`) | Playable + Library, Save Thumbnails, GPU FX, Title, `MapData.dat` Timeline Flowchart (147 nodes), `albumData.bin` Gallery (97 CGs + 2 PMFs + 18 BGMs), `¶base《reading》` ruby, 220/220 `.ssb` & 1,521/1,521 GIMs verified |
| **Gen 2.2** | 2013 | *Hentai Ouji to Warawanai Neko.* (*Henneko*, `ULJM-06305`) | `INSDIR/RES.DAT` (GPDA, trailing spaces, `Font.gf`, un-suffixed gzip `.gim`) + 100% `AFS2` HCA `0x0103`/`0x0200` | Hybrid 22-slot GPDA Sprites (181) + Live2D 1.x (`OP 1080`, 18 `.moc`, 78 `.mtn`, 26 `.gim`) | Playable + Library, Save Thumbnails, GPU FX, Title, 7-CSV Route Flowchart (254 nodes), `AlbumList.txt` CG (80) + BGM (93) + `comment.awb` (32) + 7 PMFs, Timed Choice (`OP 1006`), Manpu (`OP 1009`), Map Select (`OP 1003`), Daihinmin (`OP 1004`/`1005`), 322/322 `.obj` scripts & `Font.gf` verified |
| **Gen 3.0** | 2013 | *Oreimo Happy End* (`BLJS-10238` / `NPJB-00412`, PS3) | ISO9660 Level 3 multi-extent `RESOURCE.DAT` (3 extents, 2.2 GB, `GPDA64BY`, `flags=1` un-suffixed gzip) + `FONT.GF` (13 DXT5 pages) + `ENV/ENV_*.DAT` (44) + unencrypted `AFS2` v1 `HCA\0` + 6 CRI Sofdec2 `.USM` (5 w/ `@ALP` matte) | Sony PhyreEngine `PHYR` `GCM\0` (`1280×720`), `.dae.phyre` skinned 3D heroines & 27 stages, `.ags.phyre` skeletal animation (1,023 files), multi-part bone attachment, cel/half-Lambert + rim shading, `OP 1705` telephoto camera, 2D Chat-ADV & 264 face icons | Playable Gen 3.0 PS3 (Milestones 16–19): `GPDA64BY`, 2,984 `PHYR` textures, `.ags.phyre` skeletal skinning w/ pose cross-fading, **Free Photo Studio v2** (46 costumes, 27 stages, 14 accessories, `PhyreLightingPreset`, **SNAP PHOTO** PNG capture), **SNS Timeline Browser** (real `tweeticon_00..19` expression avatars & `All`/`Choices`/`Events`/`Photos` filter pills), `@ALP` `.USM` + PTS-synced `ending1..5.csv` overlays, Android multi-touch & `.USM` parity, 3D stages (`OP 1009`), route confirm (`OP 721`); see [oreimo-happy-end.md](docs/games/oreimo-happy-end.md). PS Vita *Oregairu* / *Saekano* future |

See [docs/engine-versions.md](docs/engine-versions.md) for the full version matrix and [docs/games/](docs/games/) for per-title technical dossiers.

---

## Quick Start (`v0.2.0` / Milestone 17 — 12-Disc PSP & PS3 Support, Visual Polish & Release Prep)

> **`v0.2.0` + Milestones 18–19 Highlights (Milestones 14–19):**
> - **Gen 3.0 Polish, Shading & Multi-Touch (Milestone 19)**: **Free Photo Studio v2** (14 `free_view_acc.csv` accessories, smooth pose cross-fading, `PhyreLightingPreset` selection, **SNAP PHOTO** clean HUD-free PNG capture to `<save_dir>/photos/`), **SNS Timeline** real `tweeticon_00..19.dds.phyre` cropped `110×110` expression avatars & `All`/`Choices`/`Events`/`Photos` filter pills, NaN-safe 3D normals with anime half-Lambert + Fresnel rim character shading & albedo-preserving stage shading, compositor vertex-color sanitization, Android `PinchZoom`/`TwoFingerDrag` multi-touch orbit/pan/zoom/scroll, `ogw-cli` `free-photo-clean` (`UI_FREE_PHOTO_CLEAN`) capture target, and modularized `ogw-engine` (`audit/`, `script_host/`) and `ogw-gfx` (`hub_ui/`).
> - **Gen 3.0 Extras & Android `.USM` parity (Milestone 18)**: Interactive **Free Photo 3D Studio** (46 costumes, 27 `stage_allowed`-filtered stages, motions, expressions, orbit/zoom/pan camera, Hide HUD), **SNS Timeline Browser** (5 heroine routes, avatar icons, event tags, multi-input scroll), PTS-synced desktop **Ending Movie Overlays** (`ending1..5.csv`), Android hardware `MediaCodec` + decoded PCM `.wav` `AudioTrack` `.USM` playback with pause/resume/skip, modularized `ogw-script` (`vm/` and `obj/`), and `UI_FREE_PHOTO`/`UI_SNS` capture targets.
> - **100% `--all-scripts` 11-disc PSP audit verified** (`ULJS-00124`, `ULJS-00186`, `ULJM-05413`, `ULJS-00358`, `ULJS-00371`, `ULJS-00459`, `NPJH-50568`, `NPJH-50569`, `ULJM-06115`, `NPJH-50700`, `ULJM-06305`; **4,340/4,340 scripts**, **537,725 total yields**) with **0 errors, 0 high-confidence findings, and 0 spurious GitHub issues** (down from `1E / 24H / 13M` at baseline).
> - **Gen 3.0 PS3 foundation (*Oreimo Happy End*, `BLJS-10238`)**: ISO9660 Level 3 multi-extent `RESOURCE.DAT` (`GPDA64BY`), Sony PhyreEngine `PHYR` `GCM\0` textures, `.dae.phyre` skinned 3D meshes & `.ags.phyre` skeletal animations, CRI Sofdec2 `.USM` demuxing (with `@ALP` alpha-matte support), and fast 605-script automated auditing.
> - **VN UI/UX & engine polish**: refined compositor/overlay rendering, smooth BGM/SE fade-in/out/crossfade, expanded Desktop & Android controls, modularized `ogw-engine` (`scene/`, `player/`, `assets/`), `ogw-cli`, and `ogw-desktop` structure, and **strict workspace CI green** (`rust-version = "1.88"`, `GPL-3.0-only`, 0 `rustfmt` diffs, 0 `clippy -D warnings` warnings, and Android `aarch64-linux-android` cross-check).
> - Previous PSP accuracy fixes include `.funi` `UNITS`/`PARTS`/`MDL_REFS` default open-eye mesh visibility & `OP 1800` graphic title banner textures in *Haruhi no Tsuisou*, Shamisen `ITOM` v1 eye-socket compositing in *Haruhi no Yakusoku*, *Toradora!* `OP 1001` & BGM ch=1 SE routing, *Oreimo Tsuzuku* Disc 2 `OP 1900` & deduplicated companion voicepack lip-sync, *Anohana* intra-script `(0x00, 0xF6)` label jumps & slide-in/slide-out portrait tween hygiene, *Henneko* `ZZ_*` loop fixes, and Gen 1.0 tail opcode parity.

### Prerequisites
- Rust toolchain (`rustup` / `cargo`, stable 1.88+)
- Optional (Desktop): `ffmpeg` on `PATH` for live `.pmf` H.264 + ATRAC3plus cutscene playback in `ogw-desktop` (Android plays `.pmf` cutscenes natively via `MediaCodec` + `AudioTrack` without `ffmpeg`, and both fall back cleanly to a skippable handoff card if unavailable)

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

### Launch the Native Game Library or Play Directly
```bash
# Launch the native Game Library Launcher (add ISOs/UMD folders, scan ROM folders, pair Disc 2,
# attach mod/translation folders & custom fonts via native OS pickers — no CLI flags needed!)
cargo run --release -p ogw-desktop

# Or launch a specific game directly onto its native Title Screen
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
| `1`–`9` / `Arrows` + `Enter` / Click | `D-Pad` / Left Stick | Navigate Title Menu, Save/Load Thumbnail Grid, Route Flowchart, Gallery Hub, Toradora 3D Card Viewer turntable, Settings sliders, choices, or `OP 803` topics |
| `P` | — | Pause / Resume active `.pmf` cutscene playback (Desktop) |
| `A` | `Y` / `Triangle` | Toggle **Auto** advance mode |
| `S` / `Tab` | `R1` / `RB` | Toggle **Skip** mode (`Skip-Read` or `Skip-All` per `settings.json`) |
| `B` / `L` / Mouse Wheel | `L1` / `LB` | Open/scroll **Dialogue Backlog** (`Esc` or Click to close; click/tap voiced entries to replay voice); also scrolls Flowchart, Gallery lists, Save/Load pages, and Settings |
| Drag Left Mouse (Flowchart) | — | Smoothly pan the **Route Flowchart** canvas |
| `F` | — | Open **Route Flowchart** (with search & node jump confirmation) |
| `G` | — | Open **Gallery / Extras Hub** |
| `O` | — | Open **Settings (`settings.json`)** |
| `H` / Right Click | `B` / `Circle` / `Back` | Back / Cancel overlay / close drawer / toggle **Hide UI** |
| `I` | `X` / `Square` | Toggle **Inventory Drawer** (Toradora `ItemList.csv.gz`) |
| `F4` / `F7` | `Menu` | Open **Title / Main Menu** / **Settings (`settings.json`)** |
| `F5` / `F9` / `F6` | `Select` / `L2` / `Start` | **Quick Save** (with post-effect `160×90` PNG thumbnail) / **Quick Load** / **Save & Load Slots** thumbnail grid |
| `F8` | `R2` / `RT` | **Switch Disc** (Disc 1 ↔ Disc 2 hot-swap preserving shared `system.json`) |
| `F10` / `Shift+F10` | — | Toggle the live debug inspector / toggle live visual debug bounds (`480×272` wireframes & QA flags) |
| `F11` / `Shift+F11` | — | Save a diagnostic JSON + PNG snapshot / open the in-play **Flag Bug** modal (`clean.png`, `annotated.png`, `flag.json`) |
| `Alt+Enter` / `F12` | — | Toggle **Fullscreen** window mode |
| `F2` / `F3` / `F1` | — | Jump to **Script #1** / **Chapter Select** / toggle **Asset Explorer** |

#### Android Controls & Features (`crates/ogw-android` & `android/`)
- **Single Tap**: Navigate Title Screen (including **Game Library** SAF picker for `.iso` / UMD folders / Disc 2 / Mod Override folder / Custom Font), Save & Load Slot `160×90` thumbnail grid (with delete & overwrite confirmation), Route Flowchart, Gallery / Extras Hub, Settings, Backlog voiced-line replay, choices, `OP 803` topics, O.I.S. Live2D `hit*.txt` zones, Tsukkomi, or slim top HUD pills (`MENU`, `AUTO`, `SKIP`, `LOG`, `Q.SAVE`, `Q.LOAD`, `HIDE`, `DISC`) respecting display-cutout safe-area insets (`set_top_inset_px`).
- **Two-Finger Tap** or **Long-Press**: Toggle **Hide UI**.
- **Swipe Up / Down**: Open & scroll **Dialogue Backlog**.
- **Swipe Left / Right**: Turn **Save/Load** pages and step **Gallery** items/tabs.
- **Drag (Flowchart)** / **Pinch & Two-Finger Drag (Gen 3.0 Extras)**: Continuously pan the **Route Flowchart** canvas; `PinchZoom` and `TwoFingerDrag` drive Free Photo 3D orbit/pan/zoom and SNS timeline touch scrolling via `VnPlayerCore::handle_pointer_drag` / `handle_pinch_zoom`.
- **Audio Engine**: Linearly interpolated resampling with smooth **BGM fade-in/fade-out/crossfade**, **SE fade-out**, per-clip voice gain, and live RMS lip-sync tap over Android NDK **AAudio**.
- **Hardware Gamepad**: Full D-Pad + Left Analog Stick scrolling (with deadzone & repeat), `A` confirm, `B` / `Back` overlay navigation & Hide UI, `X` Inventory, `Y` Auto, `L1` Backlog, `R1` Skip, `L2` Quick-Load, `R2` Disc Switch, `Start` Save/Load Thumbnail Grid, `Select` Quick Save.
- **Native `.pmf` / `.usm` Cutscenes**: Pure-Rust `PsmfDemuxer` / `UsmDemuxer` -> `OGWV` framed elementary video (with codec metadata) -> Android hardware `MediaCodec` `SurfaceView` + `AudioTrack` (decoded PCM16 `.wav` for `.usm` ADX/HCA) with pause/resume/skip controls and clean fallback card when unsupported.
- **Pause / Background**: Automatically halts active cutscenes, pauses AAudio playback, and writes an automatic quicksave (+ `160×90` PNG thumbnail) & `system.json`.

### Find runtime issues

Run `ogw-cli diagnose` on an ISO or extracted UMD directory. The default run samples up to 16 entry yields and up to 120 story yields when a distinct story script is available. Use `--script` to focus on one script and `--steps` to set the yield limit. The summary groups issues by severity and category, with a script and PC for each example.

```bash
cargo run --release -p ogw-cli -- diagnose /path/to/game.iso
cargo run --release -p ogw-cli -- diagnose /path/to/game.iso --script A_AA02A --steps 200 \
  --trace-vm --log-file session.jsonl --json-out report.json
cargo run --release -p ogw-desktop -- /path/to/game.iso --play --debug-hud \
  --trace-vm --log-file session.jsonl
```

Both `diagnose` and `scene-smoke` accept `--log-file` for append-only JSON Lines and `--trace-vm` for instructions, writes and branches. On desktop, use a `.jsonl` suffix for structured events or `.log` for readable text. Set `--log-level` or `OGW_LOG` to `trace`, `debug`, `info`, `warn` or `error`. Both `debug` and `trace` enable VM detail. You can also set `OGW_LOG_FILE` and `OGW_TRACE_VM=1`.

Desktop snapshots go to `<user-data>/OpenGuyzware/diagnostics/`. Inspect the report and trace before sharing them. They can contain paths, script text and game state. Keep screenshots and captured logs out of source control. A warning can reflect an intentional scene transition or an optional resource. Use the surrounding trace to check it.

### Automated bug-finding audit & GitHub issue filing

Use `ogw-cli audit` to automatically crawl scripts, choice branches, save/load round-trips, flowcharts, and galleries across a single ISO, extracted UMD directory, or an entire folder of ROMs. It clusters anomalies into deduplicated findings, captures live `960×544` GPU screenshots when applicable, and writes a local triage report (`audit-report.json`, `audit-report.md`, and `screenshots/`) to `diagnostics/audit/` by default.

```bash
# Audit one game (saves local report + screenshots to diagnostics/audit/)
cargo run --release -p ogw-cli -- audit /path/to/game.iso

# Audit every .iso / extracted UMD inside a ROMs directory
cargo run --release -p ogw-cli -- audit ./roms

# Deep crawl of 100% of scripts on disc
cargo run --release -p ogw-cli -- audit /path/to/game.iso --all-scripts --steps 120

# Preview deduplicated GitHub issues (and screenshot uploads) without modifying GitHub
cargo run --release -p ogw-cli -- audit /path/to/game.iso --file-issues --dry-run

# Create deduplicated GitHub issues via `gh` CLI (with embedded screenshots uploaded to the `audit-screenshots` prerelease)
cargo run --release -p ogw-cli -- audit /path/to/game.iso --file-issues --max-issues 10

# Audit with pixel-level frame QA, UI geometry linting, and single-file offline review.html
cargo run --release -p ogw-cli -- audit /path/to/game.iso --pixel-qa --review-html --out-dir diagnostics/audit

# Compare candidate captures against a golden baseline (writes diff-report.json, strips, and review.html)
cargo run --release -p ogw-cli -- diff-frames diagnostics/baseline/capture diagnostics/candidate/capture --out-dir diagnostics/diff --threshold 0.005 --tolerance 4

# Build a unified offline review dashboard (audit + human flags + visual diffs + fix verification)
cargo run --release -p ogw-cli -- review --audit diagnostics/audit/audit-report.json --human-flags diagnostics/human-flags --diffs diagnostics/diff/diff-report.json --verify-fix diagnostics/verify-fix/verify-fix-report.json --out-dir diagnostics/review

# Replay flagged/confirmed states headlessly and generate Before/After 3-up strips + wipe-slider review.html
cargo run --release -p ogw-cli -- verify-fix /path/to/game.iso --flags diagnostics/human-flags --audit diagnostics/audit/audit-report.json --decisions diagnostics/review/triage-decisions.json --out-dir diagnostics/verify-fix

# Or inspect the local report first and file confirmed-only deduplicated GitHub issues afterward
cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json --decisions diagnostics/review/triage-decisions.json --confirmed-only --dry-run
cargo run --release -p ogw-cli -- file-issues diagnostics/audit/audit-report.json
```

See [docs/visual-qa-workflow.md](docs/visual-qa-workflow.md) for the full end-to-end visual QA and offline human review workflow (including hotkeys, `Shift+F10`/`Shift+F11`, and `fix-queue.md`).

Each finding receives a deterministic `bug_key` embedded as `<!-- ogw-bug-key: ... -->` inside created GitHub issues so re-running `audit --file-issues` skips bugs that already have an issue. Low-confidence heuristic warnings (such as `blank_dialogue`) are recorded in the local report and skipped on GitHub unless `--include-low-confidence` is passed. Pass `--no-screenshots` to skip image capture/uploads, or `--screenshot-release-tag <tag>` to customize the GitHub prerelease used to host issue images.

### Save Management, Portable Bundles & Emulator Save Interop

OpenGuyzware supports portable `.ogwsave.zip` save bundles (with SHA-256 manifest verification and automatic timestamped pre-import backups under `<save_dir>/backups/`) as well as native **PPSSPP (PSP)**, **RPCS3 (PS3)**, and **Vita3K (PS Vita)** save-folder inspection, vaulting, and push-back:

- **Desktop Game Library**: Select any title and use the **Saves & Backups** section (`Export .ogwsave.zip…`, `Import Save…`, `Import Folder…`, `Emulator Saves…`) or drag & drop a `.ogwsave.zip` bundle or `SAVEDATA` folder directly onto the library window to import safely in `Merge` mode.
- **Emulator Save Manager**: Auto-scans standard emulator paths plus `OGW_PPSSPP_MEMSTICK`, `OGW_RPCS3_DATA`, and `OGW_VITA3K_FS`, displays `ICON0.PNG` previews alongside encryption status badges (`Decrypted`, `PSP Encrypted`, `PS3 Protected`, `Vita Encrypted`) with remediation hints and conversion fidelity (`Full`, `System Only`, `Metadata & Raw Archive`), archives native folders verbatim in `<save_dir>/native_imports/<platform>/<folder>/`, and provides two-step confirmed push-back with automatic backups.
- **CLI (`ogw-cli save`)**:
  ```bash
  cargo run --release -p ogw-cli -- save list
  cargo run --release -p ogw-cli -- save inspect /path/to/save-or-bundle
  cargo run --release -p ogw-cli -- save export <SERIES_ID> ./backup.ogwsave.zip
  cargo run --release -p ogw-cli -- save import /path/to/bundle-or-savedata
  cargo run --release -p ogw-cli -- save push-emulator <SERIES_ID> --platform psp
  ```

### Fan-Translation, Community Patch, Library, Inspection & Verification CLI (`ogw-cli`)
```bash
# Inspect any downloaded community language patch (.zip, .xdelta, .patch, .ppf, .bps, .ups, .ips, .tar.gz, JSON, or folder)
cargo run --release -p ogw-cli -- inspect-patch /path/to/community-patch.zip

# Non-destructively install a community language patch into your Game Library (or against explicit --disc ISO(s))
cargo run --release -p ogw-cli -- install-patch /path/to/community-patch.zip
cargo run --release -p ogw-cli -- install-patch /path/to/community-patch.zip --disc /path/to/game.iso --out-dir ./patches

# Scan a directory of .iso / extracted UMD dumps, extract ICON0.PNG/PIC1.PNG covers, and verify auto multi-disc pairing
cargo run --release -p ogw-cli -- scan-library /path/to/roms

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

# Capture headless 960x544 GPU PNG frames for Title Screen and/or selected scripts for visual QA
cargo run --release -p ogw-cli -- capture-frames /path/to/game.iso --title --scripts APR_NONE0000,BST_KIRI0000 --steps 40 --out-dir diagnostics/captures

# Capture the full UI QA overlay suite (Title, Dialogue, Choice, Backlog, Save/Load w/ live GPU thumbnail, Flowchart, Gallery/Music, Settings, Confirm) + labeled contact sheet
cargo run --release -p ogw-cli -- capture-frames /path/to/game.iso --ui-screens --touch-hud --contact-sheet --out-dir diagnostics/captures

# Capture a specific subset of UI overlays with a persistent save directory and custom font (incl. Gen 3.0 free-photo,free-photo-clean,sns -> UI_FREE_PHOTO, UI_FREE_PHOTO_CLEAN, UI_SNS)
cargo run --release -p ogw-cli -- capture-frames /path/to/game.iso --overlays title,saveload,flowchart,confirm,free-photo,free-photo-clean,sns --save-dir diagnostics/saves --font /path/to/font.otf --out-dir diagnostics/captures

# Deep-verify 100% of archive GIMs (CRC32), CRI audio banks, PSMF cutscenes, scripts/voicepacks, Live2D, and MotionPortrait/3D rig assets
cargo run --release -p ogw-cli -- verify --deep /path/to/game.iso
```

---

## Documentation Map

- [Architecture Overview](docs/architecture.md)
- [Visual QA & Human Review Workflow](docs/visual-qa-workflow.md)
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
  - [CRI CPK Archives & Non-GPDA Formats (*Anohana* & *Toaru Ensemble*)](docs/formats/cpk-ano-ssb.md)
  - [Environment Config & Text Tables (`envpsp.dat`, `Font.gf`, CSVs, Encodings)](docs/formats/envpsp-and-text.md)

---

## License

Licensed under the **GNU General Public License v3.0** (`GPL-3.0-only`). See [LICENSE](LICENSE) for full details.
