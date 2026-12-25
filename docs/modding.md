# Modding & Fan-Translation Guide

OpenGuyzware makes fan translations, HD texture packs, and audio mods completely non-destructive—you **never need to repack `.obj.gz`, `RES.DAT`, `resource.dat`, `RESOURCE.DAT`, or `.iso` disc images**.

---

## 1. Loose-File Override Directory Layout

You can attach mod/translation folders without CLI flags in two ways:
- **Desktop Game Library Launcher (`ogw-desktop`)**: Click **"+ Add Mod / Translation Folder"** and **"Choose Custom Font"** on any game card; settings are saved per game in `library.json`.
- **Android (`MainActivity` SAF Picker)**: Select **"Game Library"** on the Title Screen (or on first launch) -> **"Select Mod / Translation Folder"** and **"Select Custom Font (.ttf / .otf)"**; staged paths persist across launches in `android_session.json`.
- **CLI Flag**: Pass one or more `--override-dir <path>` arguments and `--font <path>` to `ogw-desktop` (later override directories take higher priority).

OpenGuyzware resolves loose overrides per Game ID before falling back to the mounted disc:

```text
<override_dir>/
└── <GAME_ID>/                          # e.g. ULJS-00186, ULJS-00358, NPJH-50568, NPJH-50569, BLJS-10238
    ├── translations/                   # Runtime JSON script translation overrides
    │   ├── AKYO_0000A.json
    │   ├── _0000ESS1.json
    │   └── ...
    ├── image_bg/                       # Loose HD background / CG texture overrides (.gim / .gim.gz)
    │   └── BG00A.gim
    ├── image_event/
    │   └── CG001A.gim
    └── first.dat/                      # Resident first.dat overrides (UI, text tables, systemse)
        └── image_sharing/
            └── sg_megwin.gim
```

> **Note:** Both hyphenated (`NPJH-50568`) and compact (`NPJH50568`) Game ID directory names are recognized, as well as global `<override_dir>/translations/<script_stem>.json` when targeting a single title.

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
  "unlock_all_gallery": false
}
```
