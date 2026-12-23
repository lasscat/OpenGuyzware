# Environment Config (`envpsp.dat`), File Lists, & Text Encodings

Guyzware PSP games use **three different text encodings** simultaneously across configuration files, tables, and scripts.

## Gen 1.1 (*Toradora! Portable!*)

- **`USRDIR/1flist.dir`**: CRLF ASCII list of streaming audio banks on UMD (`disc0:/PSP_GAME/USRDIR/bgm.afs`, etc.).
- **`USRDIR/3flist.dir`**: CRLF ASCII list of Media Install files on Memory Stick (`ms0:/PSP/SAVEDATA/ULJS00186DAT/0000`–`0003`).
- **`first.dat/text/`**:
  - `utf8.txt.gz` (**UTF-8**): Savegame title, IDs (`ULJS00185`, `ULJS00186`), and XMB save description strings.
  - `utf16.txt.gz` (**UTF-16LE**): System/UI strings and glyph lookup entries.
  - `ItemList.csv.gz`, `charaname.txt.gz`, `placename.txt.gz` (**Shift-JIS**): Game tables (note `charaname.txt` & `placename.txt` also encode sprite atlas rectangles `x,y,w,h`!).
  - `scriptlist.txt.gz` (**ASCII**): Ordered list of all 363 scenario script names (`STARTPOINT`, `0000ESS1`, ...).
  - `albumlist.txt.gz` (**ASCII**): CG gallery grouping definitions.

## Gen 2.0 / 2.1 (*Oreimo Portable* & *Oreimo Tsuzuku*)

- **`USRDIR/envpsp.dat`**: Replaces `utf8.txt` / `utf16.txt` with a binary length-prefixed **UTF-16LE** configuration table starting with:
  ```text
  0x00: u16 version / header flag (0x0001)
  0x02: u32 char_count            (e.g. 9 -> "ULJS00358")
  0x06: [u16; char_count]         UTF-16LE string
  ... followed by length-prefixed UTF-16LE title, save metadata, and UI strings
  ```
- **`first.dat/text/`**:
  - `scriptname.txt` (gzipped ASCII): Ordered list of `.txt` source names corresponding to `.obj.gz` scripts (`AASTARTPOINT.txt`, `AKYO_0000A.txt`, ...).
  - `loadscriptimage.csv` (gzipped ASCII): Per-script asset preload flags (`AASTARTPOINT.txt,0,0,0,1`).
  - `selist.txt` (gzipped ASCII): Resident sound-effect filename table (`SAY_003.hca`, `SE000.hca`, ...).

## Encoding Policy in OpenGuyzware

`ogw-vfs` and `ogw-script` normalize all decoded strings internally to Rust UTF-8 (`String`), converting Shift-JIS (via `encoding_rs` or clean table) and UTF-16LE at parse boundaries while preserving optional raw bytes for translation patching/re-export tools.
