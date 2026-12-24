# GPDA Archive Container (`GPDA` / `GPDA64BY`)

**GPDA** (*Guyzware Packed Data Archive*) is Guyzware's core container format used for `first.dat`, `resource.dat`, `INSDIR/RES.DAT`, `mptable.dat`, and nested sub-archives up to 3–4 levels deep.

All multi-byte integers in PSP GPDA files are **little-endian**.

---

## 32-Bit PSP Header (`GPDA`)

```text
Offset  Size  Type      Field
0x00    4     [u8; 4]   magic        = "GPDA" (47 50 44 41)
0x04    4     u32       total_size   = Total byte length of this GPDA archive
0x08    4     u32       reserved     = 0 (padding / high 32 bits in 64-bit variants)
0x0C    4     u32       entry_count  = Number of entries in the file table
```

## Entry Table (`entry_count` × 16 bytes, starting at `0x10`)

```text
Offset  Size  Type  Field
+0x00   4     u32   data_offset   Offset from start of THIS GPDA archive (usually 2048-byte aligned for nested GPDAs)
+0x04   4     u32   flags         Observed as 0x00000000 in PSP builds (upper offset bits on 64-bit)
+0x08   4     u32   data_size     Byte length of entry payload
+0x0C   4     u32   name_offset   Offset from start of THIS GPDA archive to length-prefixed filename
```

## Filename Table (at each entry's `name_offset`)

```text
Offset  Size  Type       Field
+0x00   4     u32        name_len   Byte length of filename string (not null-terminated)
+0x04   len   [u8; len]  name       ASCII or Shift-JIS filename bytes
```

> **Note:** In Toradora's `first.dat/voice.dat`, filenames contain Shift-JIS Japanese bytes (e.g., `B\x83m01.ahx`). Decoders must handle Shift-JIS fallback cleanly when non-ASCII bytes appear.

---

## Verified Version Quirks

1. **Trailing Spaces (Gen 2.0 — *Oreimo Portable*)**:
   - Entry names in `first.dat` and `RES.DAT` frequently end with a trailing ASCII space (`0x20`), e.g. `"image_sharing.dat "`, `"script.dat "`, `"image_bg.dat "`.
   - **Rule**: Always trim trailing spaces (`trim_end_matches(' ')`) when normalizing lookup keys, while preserving the raw string for diagnostics.
2. **Dropped `.dat` Suffixes (Gen 2.1 — *Oreimo Tsuzuku*)**:
   - Nested container names dropped `.dat` entirely: `image_sharing`, `logo`, `save`, `script`, `seekmap`, `systemse`, `text`, `voice`, `image_bg`, `live2d`, etc.
   - **Rule**: Lookup helpers should resolve logical container names both with and without `.dat` (e.g., `"script"` matches `"script"` or `"script.dat"`).
3. **Un-Suffixed Gzip Payloads (Gen 2.0c / Gen 2.1)**:
   - Payloads named `BG01A.gim` (*Haganai*, **all 1,900 `.gim` files in `RES.DAT`**), or `ef_light.gim`, `tt_guyzware.gim`, `scriptname.txt` (*Oreimo 2*), begin with gzip magic `1F 8B 08 00` despite lacking a `.gz` suffix.
   - **Rule**: Always inspect the first 2 bytes (`[0x1F, 0x8B]`) to transparently gunzip payload streams.
4. **Zero-Filled Padding Entries (Gen 2.0c & Gen 2.2)**:
   - *Haganai Portable* (`RES.DAT/dummy.dat`, 166,295,488 B) and *Henneko* (`RES.DAT/adummy.dat`, 36,800,076 B) contain raw zero-filled alignment entries (`magic = 00 00 00 00`).
5. **Inner Trailing Spaces (Gen 1.1b — *Ookami Kakushi*)**:
   - `first.dat` and `resource.dat` top-level entries carry **0** trailing spaces, while all 10 inner entries of `first.dat/text.dat` carry trailing ASCII spaces (`"utf8.txt.gz "`, `"scriptname.txt.gz "`, ...).
6. **Recursive Nesting**:
   - Entries whose payload starts with `GPDA` are nested child archives (offsets inside a nested GPDA are **relative to the start of that nested GPDA**, whereas offsets in `seekmap` are **absolute from the start of the root `resource.dat`/`RES.DAT`**).
7. **Anonymous Index-Only GPDAs (`name_offset == 0`) — Layered 2D Bust-Up Sprite Bundles**:
   - Character sprite bundles stored under `image_charactor/*.gim` (*Ookami Kakushi*, 855 × **13-slot** bundles, gzip `1F 8B 08 08`) and `script_charactor.dat/*.gim` (*Henneko*, 181 × **22-slot** bundles, gzip `1F 8B 08 00`) decompress to anonymous `GPDA` containers (`name_offset == 0`):
     - Slot `0`: ASCII canvas/crop rect (`"x,y,w,h,"`)
     - Slot `1`: ASCII two-line eye/face and mouth/lip-sync patch rects
     - Slot `2`: `512×512` `INDEX8` linear (`order=0`) base body `MIG.00.1PSP`
     - Slots `3..N-1`: optional linear `INDEX8` expression/blink/mouth patch GIMs (0 bytes when unused).

---

## 64-Bit Variant (`GPDA64BY` — Gen 3.0 PS3, Future)

Later PS3 releases use a `GPDA64BY` magic header with 64-bit offsets/sizes and big-endian field conventions. Full verification is deferred to Phase 7.
