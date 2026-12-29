# Modding & Fan-Translation Guide

OpenGuyzware makes community fan translations, HD texture packs, and audio mods completely **non-destructive**—you **never overwrite your clean `.iso` or extracted disc dump**, and you never need to run platform-specific `.bat` / `.exe` / `mkisofs` repacking scripts.

---

## 0. Drag-and-Drop Community Language Patches (All Supported Games)

OpenGuyzware includes a native, cross-game **Community Language Patch** installer designed to be effortless while strictly respecting community translation project rules:

### How to Use (One Step)
1. Download the official community translation patch directly from the fan-translation project's release page (never pre-patched ISOs).
2. **Drag and drop** the downloaded file (or `.zip` archive / extracted folder) straight onto the OpenGuyzware desktop window—either in the **Game Library** or **while playing a game**—or click **`+ Install Community Language Patch...`** in the game's inspector panel.
3. OpenGuyzware automatically inspects the patch, matches it to the right game and disc in your library (including multi-disc titles like *Oreimo Tsuzuku* Disc 1 + Disc 2), installs it non-destructively in the background, and activates it.
4. Toggle any installed patch **On / Off** with one click to switch between **English (or any installed language)** and **original Japanese** anytime.

### Supported Community Patch Formats
- **Binary Delta Patches** (standalone or inside `.zip` / `.tar.gz` / `.7z` / folders, auto-detected by magic bytes):
  - **xdelta3 / VCDIFF** (`.xdelta`, `.xdelta3`, `.vcdiff`, `.delta`, `.patch`) — pure-Rust streaming RFC 3284 + `VCD_ADLER32` checksum verification (supports whole-ISO patches like *Toradora! Portable!* as well as per-file `first.dat.xdelta` / `RES.DAT.xdelta` patches).
  - **PPF v1 / v2 / v3** (`.ppf`) — with file-size check, 1024-byte blockcheck, and `FILE_ID.DIZ` credits preservation.
  - **BPS** (`.bps`) & **UPS** (`.ups`) — with source/target/patch CRC-32 verification and metadata preservation.
  - **IPS / IPS32** (`.ips`).
- **UMD / Repacker File Packs** (e.g. Rinjinbu-style `data/first.dat` + `RES.DAT` packs, `PSP_GAME/...`, `PS3_GAME/...`, patched `.cpk` archives) — mounted directly as non-destructive UMD overlays without running bundled `.bat` / `.exe` / `mkisofs` scripts.
- **OpenGuyzware JSON Translation Packs** (`<GAME_ID>/translations/*.json`, `translations/*.json`, or single `.json`).
- **Loose Asset / Texture Override Packs** (`.gim`, `.obj`, `.obj.gz`, CSVs).

### Respecting Community Patch Rules
- **Zero bundled translations or copyrighted assets**: OpenGuyzware never ships fan translations or copyrighted game files; users always obtain community patches directly from the translators' official releases and supply their own legally dumped Japanese disc.
- **Verbatim attribution & rules preserved**: Bundled `README`, `CREDITS`, `LICENSE`, `CHANGELOG`, PPF `FILE_ID.DIZ`, BPS metadata, and VCDIFF headers are saved alongside each installed patch and readable anytime via the **Credits** button (both in the Library and via the in-game `🌐` badge).
- **Non-destructive & space-efficient**: Original clean `.iso` dumps are never modified. For whole-ISO binary patches, OpenGuyzware extracts only the changed game data files into `<user-data>/OpenGuyzware/patches/<SERIES_ID>/<patch_id>/overlay/` (streaming untouched audio/video straight from your original ISO and saving 80%–98% disk space).
- **Safe execution**: Bundled third-party `.exe`, `.bat`, `.sh`, `.dll`, and `mkisofs` helper binaries inside patch archives are safely ignored and never executed.

### CLI Parity (`ogw-cli`)
```bash
# Inspect any downloaded community patch (format, target game, credits/README, skipped helpers)
cargo run --release -p ogw-cli -- inspect-patch /path/to/community-patch.zip

# Install non-destructively into your OpenGuyzware library (auto-matches target game & disc)
cargo run --release -p ogw-cli -- install-patch /path/to/community-patch.zip

# Or install standalone against explicit disc ISO(s) for headless QA / CLI workflows
cargo run --release -p ogw-cli -- install-patch /path/to/community-patch.zip \
  --disc /path/to/game.iso --out-dir ./installed-patches
```

---

## 1. Loose-File Override Directory Layout

You can attach mod/translation folders without CLI flags in two ways:
- **Desktop Game Library Launcher (`ogw-desktop`)**: Click **"+ Add Mod / Translation Folder"** and **"Choose Custom Font"** on any game card; settings are saved per game in `library.json`.
- **Android (`MainActivity` SAF Picker)**: Select **"Game Library"** on the Title Screen (or on first launch) -> **"Select Mod / Translation Folder"** and **"Select Custom Font (.ttf / .otf)"**; staged paths persist across launches in `android_session.json`.
- **CLI Flag**: Pass one or more `--override-dir <path>` arguments and `--font <path>` to `ogw-desktop` (or `--override-dir <path>` to `ogw-cli capture-frames` / `ogw-cli audit`); later override directories take higher priority.

OpenGuyzware resolves loose overrides per Game ID before falling back to the mounted disc:

```text
<override_dir>/
└── <GAME_ID>/                          # e.g. ULJS-00186, ULJS-00358, NPJH-50568, NPJH-50569, BLJS-10238
    ├── translations/                   # Runtime JSON script translation overrides
    │   ├── AKYO_0000A.json
    │   ├── _0000ESS1.json
    │   └── ...
    ├── ui_hd/                          # Loose HD UI texture packs (.png / .gim / .gim.gz; ui_skin/ alias supported)
    │   ├── dialogue_window.png
    │   ├── choice_selected.png
    │   └── title_select.png
    ├── image_bg/                       # Loose HD background overrides (.png / .gim / .gim.gz)
    │   └── BG00A.png
    ├── image_event/                    # Loose HD event CG overrides (.png / .gim / .gim.gz)
    │   └── CG001A.png
    ├── image_charactor/                # Multi-layer GPDA / BustUp sprite bundles
    │   └── <stem>/
    │       ├── layer_00.png
    │       └── layer_01.png
    ├── first.dat/                      # Resident first.dat overrides (UI, text tables, systemse)
    │   └── image_sharing/
    │       └── sg_megwin.png
    └── model/                          # Gen 3.0 Phyre bundle overrides (stage/<bundle>/<tex>.png too)
        └── <bundle>/
            └── <tex>.png
```

> **Note:** Both hyphenated (`NPJH-50568`) and compact (`NPJH50568`) Game ID directory names are recognized, as well as global `<override_dir>/translations/<script_stem>.json` when targeting a single title.

### Legacy UI Texture Upscaling & Loose HD UI Packs

In **Legacy** UI mode (the default native-texture UI), OpenGuyzware can optionally upscale low-resolution PSP UI assets at load time and/or substitute pre-authored loose HD UI packs. Already-HD source plates (`>= 1024px` wide or tall) skip algorithmic upscaling automatically, and both algorithmic outputs and loose HD packs are capped at `4096×4096`.

#### Resolution Priority (Loose HD UI Packs)
Override directories are searched from **highest priority (last passed)** to lowest. Within each override directory, OpenGuyzware checks folders in this order:
1. `<override_dir>/<GAME_ID>/ui_hd/`
2. `<override_dir>/<COMPACT_GAME_ID>/ui_hd/` (e.g. `NPJH50568`, skipped if identical to `<GAME_ID>`)
3. `<override_dir>/<GAME_ID>/ui_skin/`
4. `<override_dir>/<COMPACT_GAME_ID>/ui_skin/`
5. `<override_dir>/ui_hd/`
6. `<override_dir>/ui_skin/`

Within each candidate folder, files are probed as **`<slot_id>.png` → `<slot_id>.gim` → `<slot_id>.gim.gz`**; the first match wins.

#### Common UI Skin Slot IDs
Name replacement files after the engine's resolved slot ID (for example `dialogue_window.png`):
- **Core Dialogue & Choices**: `dialogue_window`, `dialogue_wait_cursor`, `status_ribbons`, `choice_selected`, `choice_normal`, `choice_compact_selected`, `choice_compact_normal`
- **Menus & Overlay Backgrounds**: `save_bg`, `load_bg`, `backlog_bg`, `settings_bg`, `flowchart_bg`, `gallery_bg`, `gallery_cg_bg`, `gallery_music_bg`, `confirm_dialog_bg`
- **Title & Widgets**: `title_select`, `title_copyright`, `ois_icons`, `ois_focus`, `backlog_voice_on`, `backlog_voice_off`, `backlog_row_frame`, `settings_slider_knob`, `scrollbar_track`, `scrollbar_thumb`, `gallery_thumb_frame`, `gallery_thumb_cursor`, `cursor_sprite`
- **Title- / Generation-Specific Slots**: Gen 1.1 (`toradora_item_window`, `cursor_01`), Gen 3.0 (`a001common_std`, `a001common_notice`, `title_1`, `plate_1`, `backlog_1`, `save_1`, `omake_bg_1`)

#### Upscaling Methods & Scale Factors

| Method (UI Label) | CLI (`--ui-upscale`) | `settings.json` | Behavior |
| --- | --- | --- | --- |
| **Auto (HD Pack / Lanczos)** | `auto` | `"auto"` | Prefers loose HD UI packs (when allowed), falling back to `Lanczos-3 + Sharpen`. |
| **Lanczos-3 + Sharpen** | `lanczos` | `"lanczos_sharpen"` | Premultiplied-alpha separable Lanczos-3 resampling with gentle edge-preserving sharpening. |
| **Crisp Anime (Edge-Aware)** | `crisp-anime` | `"crisp_anime"` | Pure-Rust directional edge-preserving upscaler tuned for clean diagonal/curved UI art. |
| **External HD Pack Only** | `hd-pack` | `"external_hd_pack"` | Loads loose HD UI packs only with no algorithmic fallback. |
| **Off (Native 1x)** | `off` | `"none"` | Uploads native decoded UI textures untouched at 1× scale. |

- **Scale Factors**: `2x`, `3x`, or `4x` for algorithmic upscaling (default `2x`; `1x` disables algorithmic scaling). Values in `settings.json` and `--ui-upscale-scale` are clamped to `1..=4`.

#### How to Configure
- **In-Game Settings**: Select the Legacy UI Texture Upscale method, scale factor, and Loose HD UI Packs toggle (changes reload the active UI skin immediately and persist to `settings.json`).
- **Desktop HUD**: Cycle or toggle Legacy UI texture upscaling directly from the desktop HUD controls.
- **CLI (`ogw-cli capture-frames` & `ogw-cli audit`)**:
  ```bash
  cargo run --release -p ogw-cli -- capture-frames /path/to/game.iso \
    --ui-screens \
    --override-dir ./my-hd-ui-pack \
    --ui-upscale auto \
    --ui-upscale-scale 2

  # Disable loose HD packs while testing pure algorithmic upscaling
  cargo run --release -p ogw-cli -- audit /path/to/game.iso \
    --override-dir ./my-hd-ui-pack \
    --ui-upscale crisp-anime \
    --ui-upscale-scale 3 \
    --no-loose-hd-packs
  ```

### `ogw-cli dump-textures` Workflow (Drop-In HD Texture Packs)

Export native Legacy UI skin slots and game scene textures as ready-to-edit PNG files with a matching `_textures_manifest.json`, upscale them with any external tool, and drop them right back in via `--override-dir`:

1. **Dump textures** from your legally dumped `.iso` or extracted game directory:
   ```bash
   # Export UI skin slots + all scene textures (with optional filter / limit / skip-bundles)
   cargo run --release -p ogw-cli -- dump-textures /path/to/game.iso ./my-hd-pack

   # Export only Legacy UI skin slots (<out_dir>/<DISC_ID>/ui_hd/<slot_id>.png)
   cargo run --release -p ogw-cli -- dump-textures /path/to/game.iso ./my-hd-pack --ui-only

   # Export a targeted subset (e.g. backgrounds only, capped at 50 entries)
   cargo run --release -p ogw-cli -- dump-textures /path/to/game.iso ./my-hd-pack \
     --filter image_bg --limit 50 --skip-bundles
   ```
   This writes `<out_dir>/<DISC_ID>/` with the exact directory layout OpenGuyzware probes at runtime (`ui_hd/<slot_id>.png`, `image_bg/<stem>.png`, multi-layer `image_charactor/<stem>/layer_00.png`, `first.dat/<container>/<stem>.png`, Gen 3.0 `model/<bundle>/<tex>.png` / `stage/<bundle>/<tex>.png`, Gen 2.0b `funi/<bundle>/layer_00.png`, `graph/<stem>.png`, `data_cpk/<stem>.png`) plus `_textures_manifest.json`.
2. **Upscale externally** using tools like Real-ESRGAN, Waifu2x, or your own image editor while preserving filenames, alpha channels, and aspect ratios (2×–4× recommended; keep under `4096×4096`).
3. **Attach the pack** via `--override-dir ./my-hd-pack` or **"+ Add Mod / Translation Folder"** in the Desktop Game Library launcher (or Android SAF picker). OpenGuyzware automatically applies proportional crop, UV, and portrait layer scaling so HD replacements align pixel-for-pixel with native scene geometry, and generates linear GPU mipmaps to avoid shimmer when downsampling.

### Real-Time GPU Scene Sharpening

Even without an external HD texture pack, OpenGuyzware provides a real-time GPU post-filter with automatic linear GPU mipmaps for crisp 2D/3D backgrounds, CGs, and character portraits at high window resolutions:

| Filter (UI Label) | CLI (`--scene-sharpen`) | `settings.json` | Behavior |
| --- | --- | --- | --- |
| **Off** | `off` | `"off"` | Native bilinear filtering with automatic linear GPU mipmaps. |
| **CAS Sharpen** | `cas` | `"cas"` | Contrast-Adaptive Sharpening tuned for upscaled 2D/3D VN scenes. |
| **Anime Crisp** | `anime-crisp` | `"anime_crisp"` | Edge-guided anime linework and color-boundary crispness enhancement. |

- **Strength**: `0%–100%` (`0.0..=1.0`, default `0.5`).
- **In-Game Settings**: Toggle the Scene GPU Sharpen filter and adjust Strength live (persists immediately to `settings.json`).
- **Desktop HUD**: Cycle the active GPU scene filter and strength directly from the `Tex:` HUD menu.
- **CLI (`ogw-cli capture-frames` & `ogw-cli audit`)**:
  ```bash
  cargo run --release -p ogw-cli -- capture-frames /path/to/game.iso \
    --ui-screens \
    --scene-sharpen anime-crisp \
    --scene-sharpen-strength 0.65

  cargo run --release -p ogw-cli -- audit /path/to/game.iso \
    --scene-sharpen cas \
    --scene-sharpen-strength 0.5
  ```

---

## 2. Fan-Translation Workflow (`ogw-cli`)

### Step A — Export Clean JSON Translation Templates

Run `ogw-cli dump-translations` against your legally dumped `.iso` or extracted UMD folder:

```bash
cargo run --release -p ogw-cli -- dump-translations /path/to/game.iso ./my-translation-mod
```

This writes:
- `./my-translation-mod/<GAME_ID>/translations/<script_stem>.json` for every scenario script on the disc.
- `./my-translation-mod/<GAME_ID>/translations/_manifest.json` summarizing total scripts, translatable entries, and ruby-tagged lines.

Each exported script JSON preserves exact 0-based `.obj` instruction indices and inline control/ruby tags:

```json
{
  "schema_version": 1,
  "disc_id": "NPJH-50568",
  "script_id": 1,
  "script_stem": "AKYO_0000A",
  "entries": {
    "12": {
      "kind": "dialogue",
      "speaker": "桐乃",
      "original": "桐乃「《人生相談：じんせいそうだん》があるの」",
      "translation": "Kirino「I have a 《life consultation：jinsei soudan》 for you.」",
      "ruby_tags": ["《人生相談：じんせいそうだん》"]
    },
    "45": {
      "kind": "choice",
      "original_options": ["話を聞く", "断る"],
      "options": ["Listen to her", "Refuse"]
    }
  }
}
```

#### Compact Flat Format (Optional)
For quick prototyping or automated patch converters, `SceneHost` also accepts a minimal flat JSON map from instruction index to translated string or choice array:

```json
{
  "12": "Kirino「I have a 《life consultation：jinsei soudan》 for you.」",
  "45": ["Listen to her", "Refuse"]
}
```

Empty `""` entries are ignored automatically so partially translated scripts fall back cleanly to original Japanese lines.

### Step B — Preserve Inline Formatting & Ruby Tags

`ogw-script::DialogueLine` and `ogw-gfx::GlyphAtlas` understand the following inline syntax in both original and translated strings:

| Syntax | Meaning |
| :--- | :--- |
| `Speaker「...」` / `Speaker『...』` | Splits `Speaker` into the speaker nameplate pill above the dialogue box |
| `《base：reading》` or `《base:reading》` | Renders centered furigana/ruby above `base` without splitting across line breaks |
| `≪text≫` | Renders highlighted/emphasis text |
| `\n` or `＿` | Explicit line break |
| `<color=#RRGGBB>` | Switches inline text color (`#FF88AA`, `#FFFFFF`, etc.) |
| `<w=250>` | Inline wait/pause marker (milliseconds) |

### Step C — Validate Coverage & Syntax

Before distributing or testing a patch, run `ogw-cli verify-translations`:

```bash
cargo run --release -p ogw-cli -- verify-translations /path/to/game.iso ./my-translation-mod
```

`verify-translations` verifies:
1. Every `.json` file parses cleanly and maps to a real script stem on the disc.
2. Every instruction index exists in that script and matches the expected instruction kind (`dialogue`, `notice`, `choice`, `jump_menu`, `chapter_title`, `banner`, `topic_menu`) and choice option count.
3. All inline ruby (`《base：reading》`), emphasis (`≪...≫`), and `<color=#RRGGBB>` / `<w=N>` tags are syntactically balanced and well-formed.
4. Prints exact translation coverage percentage and ruby preservation count (exiting non-zero on any error).

---

## 3. English Word-Boundary Wrapping & Custom Fonts

`ogw-gfx::GlyphAtlas` implements hybrid **Latin/English word-boundary wrapping** alongside **CJK character wrapping** and **kinsoku line-breaking** (preventing opening/closing punctuation from stranding on line edges):
- Western/Latin words wrap cleanly on whitespace boundaries without mid-word breaks or leading spaces on wrapped lines, while keeping typewriter character reveal non-reflowing.
- Japanese / CJK characters wrap cleanly on character boundaries, and per-line ruby/furigana annotations (`《base：reading》`) stay atomic and centered directly over each wrapped line segment.

### Loading a Custom `.ttf` / `.otf` / `.ttc` Font

Pick a font directly in the Desktop Game Library Launcher, Android SAF picker, `settings.json`, or via `--font`:

```bash
cargo run --release -p ogw-desktop -- /path/to/game.iso \
  --play \
  --override-dir ./my-translation-mod \
  --font /path/to/NotoSansCJKjp-Regular.otf
```

For mixed English + Japanese fan translations (or titles preserving Japanese speaker names/ruby), choose a font containing both Latin and Japanese glyphs (such as **Noto Sans CJK JP**, **M+**, **Hiragino Sans**, or **Yu Gothic**).

---

## 4. Persistent `library.json`, Save Thumbnails, `settings.json`, & `system.json`

Library entries, cached PSP cover art, save slots + `160×90` PNG thumbnails, settings, and shared cross-disc progress live outside the game ISO in the platform user data folder (or `--save-dir`):

```text
<user-data>/OpenGuyzware/
├── library.json                           # Scanned/added titles, auto-paired multi-disc cards, per-game override_dirs & custom_font_path
├── covers/
│   ├── <SERIES_ID>_icon0.png              # Extracted PSP_GAME/ICON0.PNG
│   └── <SERIES_ID>_pic1.png               # Extracted PSP_GAME/PIC1.PNG
└── saves/<SERIES_ID>/
    ├── settings.json                      # UserSettings: Master/BGM/SE/Voice volumes, typewriter speed, Auto delay, Skip-Unread, custom font, Gallery Unlock-All
    ├── system.json                        # Shared cross-disc SystemSave: G[*] globals, per-disc zz2/zz3 read tracking, unlocked CGs/BGMs, endings, visited Flowchart nodes
    ├── quicksave.json + quicksave.png     # Quick-save slot + 160x90 PNG thumbnail
    └── slot_00.json + slot_00.png ...     # Story save slots with play_time_secs, chapter_title, disc_id, dialogue_preview & 160x90 PNG thumbnail
```

### Example `settings.json`
```json
{
  "schema_version": 1,
  "master_volume": 0.85,
  "bgm_volume": 0.8,
  "se_volume": 0.9,
  "voice_volume": 1.0,
  "typewriter_chars_per_sec": 48.0,
  "auto_advance_delay_secs": 1.2,
  "skip_unread": false,
  "custom_font_path": null,
  "unlock_all_gallery": false,
  "show_ruby": true,
  "font_scale": 1.0,
  "dialogue_box_opacity": 1.0,
  "confirm_destructive_actions": true,
  "fullscreen": false,
  "modern_ui": false,
  "font_style": "vn_rounded",
  "recomp_ui_upscale": true,
  "ui_upscale_method": "auto",
  "ui_upscale_scale": 2,
  "allow_loose_hd_packs": true,
  "scene_upscale_filter": "off",
  "scene_upscale_strength": 0.5
}
```
> **Compatibility:** `ui_upscale_method` is optional; when omitted in older `settings.json` files, OpenGuyzware derives `"auto"` when `recomp_ui_upscale` is `true` and `"none"` when `false`.
