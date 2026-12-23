# Seekmap Virtual Filesystem Tree (`seekmap.dat` / `res.map.gz`)

To avoid slow UMD optical seeks while walking deeply nested GPDA containers in `resource.dat` / `INSDIR/RES.DAT`, Guyzware precomputes a complete virtual directory index inside `first.dat`.

## Location Across Engine Versions

| Generation | Path inside `first.dat` | Wrapper | Root Name in Map |
| :--- | :--- | :--- | :--- |
| **Gen 1.1** (*Toradora*) | `seekmap.dat` | Direct Gzip (`1F 8B`) | `resource.dat` |
| **Gen 2.0** (*Oreimo 1*) | `seekmap.dat ` (trailing space) | Direct Gzip (`1F 8B`) | `resource.dat` (maps `INSDIR/RES.DAT`) |
| **Gen 2.1** (*Oreimo 2 D1/D2*) | `seekmap` → `res.map.gz` | Nested GPDA → Gzip | `res.dat` |

## Text Format

Once gunzipped, the seekmap is a **CRLF-delimited, tab-indented ASCII/Shift-JIS tree**:

### Directory / Container Line (6 space-separated fields)
```text
<tabs><name> <abs_offset> <size> <crc32> <unknown_0> <child_count>
```
Example (Oreimo 2 Disc 1):
```text
res.dat 0 203726848 1098997285 0 13 
	image_bg 2048 5144576 3962563235 0 75 
```

### Leaf File Line (4 space-separated fields)
```text
<tabs><name> <abs_offset> <size> <crc32>
```
Example:
```text
		BG00A.gim 6144 59470 4211150852 
```

## Field Semantics

- **Leading `\t` count**: Tree depth (`0` = root archive, `1` = top-level container such as `image_bg` or `script`, `2+` = nested sub-containers or leaf files).
- **`name`**: Entry filename. Note that in Gen 2.0 (*Oreimo 1*), container names may have a trailing space inside the line (`\timage_bg.dat  2048 ...` — producing two spaces before the offset!). Parsers must split whitespace robustly rather than assuming a single space separator.
- **`abs_offset`**: **Absolute byte offset** from byte 0 of `resource.dat` / `INSDIR/RES.DAT`. Reading `size` bytes directly from `abs_offset` yields the exact payload without walking parent GPDA headers!
- **`size`**: Byte length of the entry.
- **`crc32`**: Unsigned 32-bit decimal checksum (`u32`) of the raw entry payload using **CRC-32/MPEG-2** (polynomial `0x04C11DB7`, init `0xFFFFFFFF`, MSB-first, no final XOR — verified 100% across *Toradora*, *Oreimo 1*, and *Oreimo 2* Discs 1 & 2).
- **`child_count`** (containers only): Number of immediate children at `depth + 1`.
