# Global Script Tables (`zz1.tmp`, `zz2.tmp`, `zz3.tmp`)

Every verified Guyzware PSP game stores three binary index files inside `first.dat/script` (or `first.dat/script.dat`): **`zz1.tmp`**, **`zz2.tmp`**, and **`zz3.tmp`**. Remarkably, their exact binary record strides are **identical across Gen 1.1 (2009), Gen 2.0 (2011), and Gen 2.1 (2012)**.

All integers are **32-bit unsigned little-endian (`u32`)**.

---

## `zz1.tmp` — Per-Script Index Table (`4 + count * 4` bytes)

```text
Offset  Size        Type          Field
0x00    4           u32           script_count   Exact count of .obj.gz scripts in the disc
0x04    count * 4   [u32; count]  entries        One u32 metadata value per script (likely base line/flag index or cumulative offset)
```

### Verified Measurements
- **Toradora (`ULJS-00186`)**: `count = 363`, file size = `1,456` bytes (`4 + 363 * 4`). Matches 363 `.obj.gz` files!
- **Oreimo 1 (`ULJS-00358`)**: `count = 300`, file size = `1,204` bytes (`4 + 300 * 4`). Matches 300 `.obj.gz` files!
- **Oreimo 2 Disc 1 (`NPJH-50568`)**: `count = 300`, file size = `1,204` bytes (`4 + 300 * 4`). Matches 300 `.obj.gz` files!
- **Oreimo 2 Disc 2 (`NPJH-50569`)**: `count = 269`, file size = `1,080` bytes (`4 + 269 * 4`). Matches 269 `.obj.gz` files!

---

## `zz2.tmp` — 12-Byte Triple Table (`4 + count * 12` bytes)

```text
Offset  Size         Type            Field
0x00    4            u32             record_count
0x04    count * 12   [(u32,u32,u32)] records   (field_a, field_b, field_c) — likely choice/route/gallery jump table
```

### Verified Measurements
- **Toradora**: `count = 68`, file size = `820` bytes (`4 + 68 * 12`).
- **Oreimo 1**: `count = 126`, file size = `1,516` bytes (`4 + 126 * 12`).
- **Oreimo 2 Disc 1**: `count = 147`, file size = `1,768` bytes (`4 + 147 * 12`).
- **Oreimo 2 Disc 2**: `count = 63`, file size = `760` bytes (`4 + 63 * 12`).

---

## `zz3.tmp` — 8-Byte Pair Table (`4 + count * 8` bytes)

```text
Offset  Size        Type         Field
0x00    4           u32          record_count
0x04    count * 8   [(u32, u32)] records   (script_or_group, line_or_flag_id) — global read-text / message flag table (~17k–19k dialogue entries)
```

### Verified Measurements
- **Toradora**: `count = 17,600`, file size = `140,804` bytes (`4 + 17600 * 8`).
- **Oreimo 1**: `count = 18,458`, file size = `147,668` bytes (`4 + 18458 * 8`).
- **Oreimo 2 Disc 1**: `count = 18,556`, file size = `148,452` bytes (`4 + 18556 * 8`).
- **Oreimo 2 Disc 2**: `count = 18,663`, file size = `149,308` bytes (`4 + 18663 * 8`).

## Open Research (Milestone 2)
- Confirm exact runtime semantics of each field in `zz1.tmp`, `zz2.tmp`, and `zz3.tmp` by cross-referencing against `.obj` message IDs and decrypted `EBOOT.BIN`.
