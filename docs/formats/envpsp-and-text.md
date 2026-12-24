# Environment Config (`envpsp.dat`), File Lists, & Text Encodings

Guyzware PSP games use **three different text encodings** simultaneously across configuration files, tables, and scripts. All parsers live in `ogw-script::text` and normalize Shift-JIS (CP932 via `encoding_rs`), UTF-16LE, and UTF-8 cleanly into Rust UTF-8 `String`s.

---

## Gen 1.1 (*Toradora! Portable!*)

- **`USRDIR/1flist.dir`** (`FlistDir`): CRLF ASCII list of streaming CRI AFS audio banks on UMD (`disc0:/PSP_GAME/USRDIR/bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`).
- **`USRDIR/3flist.dir`** (`FlistDir`): CRLF ASCII list of Media Install files on Memory Stick (`ms0:/PSP/SAVEDATA/ULJS00186DAT/0000`–`0003`).
- **`first.dat/text/`** (all gzip-compressed):
  - `utf8.txt.gz` (**UTF-8**, `Utf8Table`): Savegame disc IDs (`ULJS00185`, `ULJS00186`), title, and XMB save/install descriptions (7 lines).
  - `utf16.txt.gz` (**UTF-16LE**, `Utf16Table`): CRLF-delimited system/UI strings, copyright text, and menu labels (315 lines).
  - `charaname.txt.gz` (**Shift-JIS**, `CharaNameTable`, 57 entries): CSV `name,x,y,w,h,` encoding speaker display name and sprite-atlas bounding box in pixels.
  - `placename.txt.gz` (**Shift-JIS**, `PlaceNameTable`, 49 entries): CSV `bg_id,name,x,y,w,h,` mapping background IDs (e.g. `BG007`) to Shift-JIS location labels and atlas rects.
  - `ItemList.csv.gz` (**Shift-JIS**, `ItemListTable`, 58 entries): CSV `name,description` (using `＿` U+FF3F as inline line breaks).
  - `scriptlist.txt.gz` (**ASCII**, `ScriptList`, 363 lines): Scenario stems without leading underscores (`STARTPOINT`, `0000ESS1`, ...).
  - `scriptname.txt.gz` (**ASCII**, `ScriptList`, 363 lines): Exact `.txt` source filenames matching `.obj.gz` stems (`STARTPOINT.txt`, `_0000ESS1.txt`, ...). **0-based line order matches `zz1.tmp`, `zz2.tmp`, `zz3.tmp`, and `OP 703` (`JMP_SCRIPT`) IDs 100% identically.**
  - `loadscriptimage.csv.gz` (**ASCII**, `LoadScriptImageTable`, 363 lines): Per-script asset preload flags (`_0000ESS1.txt,1,1,1,1`).
  - `selist.txt.gz` (**ASCII**, `SeList`, 197 lines): Resident/bank sound effect filenames (`se000.adx`, ...).
  - `albumlist.txt.gz`, `searchitem.csv.gz`, `customtheme.txt.gz`, plus MotionPortrait/3D binary tables (`mptable.dat.gz`, `aimtable.dat.gz`, `aimscript.dat.gz`, `act.res.gz`, `aim.res.gz`, `amm.res.gz`, `card.res.gz`).

---

## Gen 2.0 / 2.1 (*Oreimo Portable* & *Oreimo Tsuzuku*)

### `USRDIR/envpsp.dat` (`EnvPspConfig`)

Replaces `1flist.dir`/`3flist.dir` and `utf8.txt`/`utf16.txt` with a binary configuration and UI layout table using length-prefixed UTF-16LE strings (`u32 char_count` + `[u16; char_count]`, no NUL terminator).

#### Gen 2.0 Header Layout (*Oreimo Portable*, `ULJS00358`, 85,887 bytes)
```text
Offset  Type            Field
0x0000  u16             version              (0x0001)
0x0002  u32 + [u16]     disc_id              ("ULJS00358")
...     u32 + [u16]     title                (Game title)
...     u32 + [u16]     save_title           ("セーブデータ")
...     u32 + [u16]     save_detail          (XMB save description)
0x009E  u32             prompt_section_tag   (5)
0x00A2  3x (u32+[u16])  install_messages     (No media / corrupt install / press button prompts)
0x0216  [u8; ...]       ui_body              (Binary UI widget rects, RGBA colors, f32 scales, and ~1,690 embedded length-prefixed UTF-16LE UI labels)
```

#### Gen 2.1 Multi-Disc Header Layout (*Oreimo Tsuzuku* Disc 1 `NPJH50568` / Disc 2 `NPJH50569`, ~104 KiB)
```text
Offset  Type            Field
0x0000  u16             version              (0x0001)
0x0002  u8              is_disc1             (1 on Disc 1, 0 on Disc 2)
0x0003  u8              is_disc2             (0 on Disc 1, 1 on Disc 2)
0x0004  4x (u32+[u16])  prequel_save         (Oreimo 1 ULJS00358 carry-over save metadata)
0x00A0  u32             section_tag          (5)
0x00A4  u32 + [u16]     disc1_id             ("NPJH50568")
...     u32 + [u16]     disc2_id             ("NPJH50569")
...     u32 + [u16]     active_disc_id       ("NPJH50568" on D1, "NPJH50569" on D2)
...     3x (u32+[u16])  active_save_strings  (title, save_title, save_detail for current disc)
0x01AA  u32             prompt_section_tag   (7)
0x01AE  3x (u32+[u16])  install_messages     (Media/install fallback prompts)
0x032C  [u8; ...]       ui_body              (Binary UI layout + flowchart script table, ~2,375–2,438 embedded UTF-16LE strings)
```

### Gen 2.x `first.dat/text/` Tables

Note: In Gen 2.1 (*Oreimo Tsuzuku*), entries drop the `.gz` filename extension (`scriptname.txt`, `loadscriptimage.csv`, `selist.txt`) yet remain gzip-compressed (`1F 8B`); all parsers transparently gunzip by magic bytes.

| File | Oreimo 1 (Gen 2.0) | Haganai (Gen 2.0c) | Oreimo 2 D1 (Gen 2.1) | Oreimo 2 D2 (Gen 2.1) | Format |
| :--- | :---: | :---: | :---: | :---: | :--- |
| `scriptname.txt(.gz)` | 300 lines | 674 lines | 300 lines | 269 lines | Ordered `.txt` scenario stems matching `zz1` / `OP 703` IDs |
| `loadscriptimage.csv(.gz)` | 300 lines | 300 lines *(Oreimo 1 leftover!)* | 300 lines | 269 lines | `stem.txt,f0,f1,f2,f3` preload flags |
| `selist.txt(.gz)` | 164 lines | 221 lines | 166 lines | 276 lines | Indexed `.hca` sound effect filenames (`SAY_003.hca`, `SE000.hca`, ...) |
| `vl_flg.txt.gz` | — | 225 lines | — | — | Shift-JIS `#define` mapping 133 `?L` + 52 `?G` keyword/event flags |

### Gen 2.0c Bitmap Font Table (`USRDIR/font.dat` + `first.dat/font_location.dat`)
- **`USRDIR/font.dat`** (`477,184` B GPDA): 6 gzipped `512×512` `INDEX4` swizzled glyph atlases (`01.gim.gz`..`06.gim.gz`, `131,312` B each).
- **`first.dat/font_location.dat`** (`29,704` B raw): `3,713` × 8-byte `(u16 utf16_code, u16 x, u16 y, u16 page)` records (`page 0..4`: 625 cells each, `page 5`: 588 cells).

### Gen 2.2 Font Container (`USRDIR/Font.gf` — *Henneko*, `ULJM-06305`)
- Replaces `font.dat` + `font_location.dat` with a single `884,504`-byte `FONT`-magic container:
  - Header: `b"FONT"`, `total_size: u32le`, `section_count: u32le (6)`, `reserved: u32le (0)`, followed by `6 × (offset: u32le, size: u32le)`.
  - Sections `0..4`: 5 uncompressed `512×512` `INDEX4` swizzled `MIG.00.1PSP` glyph atlases (`172,304` B each).
  - Section `5`: `2,292 × 10`-byte sorted unique records `(u16 utf16_code, u16 page, u16 x, u16 y, u8 width [10/20], u8 height [20])`.
- `first.dat/text.dat/` holds 16 un-suffixed gzip Shift-JIS tables (`scriptname.txt` 322, `selist.txt` 384, `Name.csv` 89, `chara_face.txt` 181, `CharaLinqData.txt`, `ManpMap.csv` 100, `flowchart_data_c00..c06.csv` 254 rows, `voice_list_dst.txt`), with `AlbumList.txt` (80 entries) in `cginfo.dat` / `omake.dat`.

### Gen 1.1b Tables (*Ookami Kakushi*, `ULJM-05413`)
- `USRDIR/1flist.dir` lists 5 AFS banks (no `3flist.dir`).
- `first.dat/text.dat/` (10 inner trailing-space `.gz` files): `utf8.txt.gz`, `utf16.txt.gz` (397 strings), `scriptname.txt.gz` (176), `selist.txt.gz` (194), `albumlist.txt.gz` (81 slots), `loadscriptimage.csv.gz` (**6 columns**, `col[5]` matches `OP 708` 28/28), plus Actpedia tables (`ap.dat.gz` 79-entry Shift-JIS GPDA, `apmap.dat.gz` 11-entry flowchart GPDA, `actpedia.txt.gz`, `actpedialinklist.txt.gz`).
