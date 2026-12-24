# CRI CPK Archives & Non-GPDA Script/Asset Formats (*Anohana* & *Toaru Ensemble*)

Two Milestone 11 titles depart completely from Guyzware's classic `GPDA`/`seekmap`/`.obj` container lineage and instead package assets inside unencrypted **CRI `CPK ` v7.1** archives (`@UTF` TOC/ETOC/GTOC tables), while ignoring Sony `\x00PGD`-encrypted `INSDIR/*.DNS` media-install mirrors:

- **Anohana** (`ULJM-06115`, Aug 2012, 5pb.): `USRDIR/SCRIPT.cpk` (`CpkMode=1`, `CRILAYLA`), `USRDIR/GRAPH.CPK` (`CpkMode=1`, `CRILAYLA`), `USRDIR/SE.CPK` (`CpkMode=3`, `GTOC`, uncompressed `.hca`).
- **Toaru Majutsu to Kagaku no Ensemble** (`NPJH-50700`, Feb 2013, Bandai Namco / Guyzware): `USRDIR/DATA.cpk` (1,574 flat uncompressed entries), `USRDIR/STRM.cpk` (7,780 flat uncompressed entries).

---

## 1. CRI `CPK ` v7.1 & `CRILAYLA` Compression

- Top-level `CPK ` chunk (16-byte header: `b"CPK "`, `u32le unk`, `u64le size`) wraps an unencrypted `@UTF` table (`CpkHeader`) providing `TocOffset`, `EtocOffset`, `GtocOffset`, `ContentOffset`, `Align` (`2048`), `Files`, and `CpkMode` (`1` = TOC by filename, `3` = GTOC + IDs).
- `TOC ` chunk wraps a `@UTF` table with `DirName`, `FileName`, `FileSize`, `ExtractSize`, `FileOffset` (relative to `min(TocOffset, ContentOffset)`), and `ID`.
- **`CRILAYLA`** (`b"CRILAYLA"`, `u32le uncompressed_size`, `u32le compressed_size`): backward MSB-first bit-stream LZ77 (`1` bit = back-reference `(13-bit offset + 3, variable length + 3)`; `0` bit = raw byte) writing into `out[0x100 .. 0x100 + uncompressed_size]`, followed by `0x100` raw uncompressed prefix bytes appended at `0x10 + compressed_size` copied into `out[0..0x100]`.

---

## 2. *Anohana* Formats (`ULJM-06115`)

- **`.PSP` Textures (769/769)**: 16-byte header `(u16le fmt, u16le width, u16le height, u16le id_or_hash, u32le 0xCDCDCDCD, u32le 0xCDCDCDCD)` + CLUT + PSP 16×8-byte hardware-swizzled pixels:
  - `fmt = 3`: direct 16-bit `RGBA4444` (33 files).
  - `fmt = 9`: `INDEX8` + 512 B `RGBA5551` CLUT (431 files).
  - `fmt = 11`: `INDEX8` + 1,024 B `RGBA8888` CLUT (305 files).
- **`.GMO` (`OMG.00.1PSP`, 73/73)**: Standard Sony PSP 3D format (`menma.gmo` 146 bones / 63 meshes / 12 embedded GIMs / 2 motions; `bg3d_000..003.gmo`; `shadow.gmo`; 67 motion-only `menma01..68.gmo`).
- **`ANO*_MES.DAT` (534/534)**: Fixed `144`-byte records = `3 × 48` B NUL-padded CP932 strings (27,519 total records = 27,471 dialogue + 48 choices).
- **`ANO*_CMD.DAT` (534/534)**: 2-byte-aligned `(u8 sub, u8 op)` stream (35 pairs, 209,261 insns, 0 errors; see `docs/games/anohana.md`).
- **Tables**: `ANO00_00_00_00_KEY.DAT` (`95 × 48` B CP932), `dat_key.dat` / `dat_key_doc.dat` (95 NUL-delimited Shift-JIS entries), `dat_key_flag.dat` (`95 × u16le` bijection `0..94`), `dat_map.dat` (Chichibu map pins), `dat_uv.dat` (`45 × 28` B sprite eye/mouth UV rects), `BGM.acb`/`VOICE.acb` (`@UTF` cue-name tables).

---

## 3. *Toaru Ensemble* Formats (`NPJH-50700`)

- **POSIX `.tar` (8 bundles)**: Standard 512-byte ustar headers packing UI `.gim`, `.PNG`, and `FONT.TAR` (`*.fnt` 16-byte header + raw 4bpp/2bpp bitmap glyphs).
- **`.sup` Stand-Up Sprites (983/983)**: 20-byte header `(u32=0, u32 total_size, f32 scale=1.0, u32=1, u32 tex_chunk_size)` + raw `MIG.00.1PSP` (`INDEX8` swizzled) + TLV canvas/rect/`eye`/`speak`/`close` animation chunks.
- **`.sbd` Timeline Strips (2/2)**: `(u32=0, u32 gim_hdr_off=0x50, u32 count)` + `i32[count]` Y anchors + 16-byte header + tall `MIG.00.1PSP`.
- **`MapData.dat` (`TMK\0`)**: `148` scenario timeline records (`u32 tag=0x0f, char[28] ssb_name, u32 idx, u32 hour, u32 flags, cstr sjis, cstr utf8`).
- **`MAP_PARTS.dat` (`TKM\0`)**: `119` `MIG.00.1PSP` map icons/tiles with comma-separated ASCII filename table, `u32 sizes[119]`, and `u32 offsets[119]` (`offsets_off` at `0x10`).
- **`albumData.bin`**: 99 × 24-byte `type=0` records + `type=1` Shift-JIS string table (`ToaruOP.pmf`, `ToaruED.pmf`, 97 `CG*.gim`).
- **`.ssb` Stack VM (220/220)**: 16-byte header `(0x0d, 0, entry_word, 0)` + `u32le` word stream (`0x02 PUSH_INT`, `0x03 PUSH_STR`, `0x04 PUSH_LOCAL`, `0x06 SYSCALL` 127 IDs incl. `SYS 63` dialogue, `0x09 SYSFUNC`/`JMP_IF_FALSE`, `0x0d/0x0e ARGC`, `0x0f RET`, `0x10 JZ`, `0x11 END_BLOCK`, `0x30..0x44` ALU/CMP; `¶base《reading》` Shift-JIS ruby).
