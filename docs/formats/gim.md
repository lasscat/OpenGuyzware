# Sony PSP GIM Image Format (`MIG.00.1PSP`)

All 2D artwork in Guyzware PSP titles—backgrounds (`BG*.gim`), event CGs, UI sprites, logos (`logo.dat`), Live2D texture atlases, and MotionPortrait face textures—are stored as Sony **GIM** (*Graphic Image*) files, often individually gzip-compressed (with or without a `.gz` filename suffix).

## File Header (16 bytes)

```text
Offset  Size  Value
0x00    11    "MIG.00.1PSP"   (little-endian PSP GIM magic)
0x0B    1     0x00
0x0C    4     0x00000000      (reserved / style)
```

## Chunk Structure (16-byte Chunk Header)

Every block following offset `0x10` begins with a 16-byte header:

```text
Offset  Size  Type  Field
0x00    2     u16   chunk_type    0x0002=Root, 0x0003=Picture, 0x0004=Image, 0x0005=Palette, 0x00FF=FileInfo
0x02    2     u16   reserved      0
0x04    4     u32   next_offset   Bytes from start of THIS chunk to next sibling (or end of parent)
0x08    4     u32   child_offset  Bytes from start of THIS chunk to first child chunk
0x0C    4     u32   data_offset   Bytes from start of THIS chunk to chunk data payload (usually 16)
```

Typical hierarchy:
- `0x0002` Root
  - `0x0003` Picture
    - `0x0004` Image (pixel data)
    - `0x0005` Palette (optional CLUT for `INDEX4`/`INDEX8` images)
  - `0x00FF` FileInfo (optional metadata string such as original source filename & timestamp)

## Image / Palette Data Header (`0x0004` / `0x0005`, starting at `chunk_start + data_offset`)

```text
Offset  Size  Type  Field
0x00    2     u16   header_size     Usually 48 (0x30)
0x02    2     u16   reference       0
0x04    2     u16   pixel_format    0=RGBA5650, 1=RGBA5551, 2=RGBA4444, 3=RGBA8888, 4=INDEX4, 5=INDEX8, 6=INDEX16, 7=INDEX32
0x06    2     u16   pixel_order     0=Linear (Normal), 1=PSP Swizzled (Faster)
0x08    2     u16   width           Image width in pixels
0x0A    2     u16   height          Image height in pixels
0x0C    2     u16   bpp             Bits per pixel (4, 8, 16, 32)
0x0E    2     u16   pitch_align     Row alignment in bytes (typically 16)
0x10    2     u16   height_align    Height alignment in rows (typically 8)
0x12    2     u16   dim_count       Usually 2
0x14    2     u16   reserved
0x16    2     u16   index_align     Reserved / 0
0x18    4     u32   offsets_offset  Offset from data header start to frame/level offset table (typically 0x30)
0x1C    4     u32   images_offset   Offset from data header start to raw pixel data (typically 0x40)
0x20    4     u32   total_size      Byte size of image block data
0x24    4     u32   plane_mask      0
0x28    2     u16   level_type      Mipmap level type
0x2A    2     u16   level_count     Number of mipmap levels (usually 1)
0x2C    2     u16   frame_type      Animation frame type
0x2E    2     u16   frame_count     Number of frames (usually 1)
```

## PSP Hardware Texture Swizzle (`pixel_order == 1`)

PSP GE textures with `pixel_order == 1` organize image bytes into **16-byte wide × 8-row tall tiles**:

- `stride_bytes = align_up(ceil(width * bpp / 8), pitch_align)` (where `pitch_align` is 16)
- `row_blocks = stride_bytes / 16`
- `aligned_height = align_up(height, max(height_align, 8))`
- For each byte coordinate `(bx, y)` (`0 <= bx < stride_bytes`, `0 <= y < aligned_height`):
  - `block_x = bx / 16`, `block_y = y / 8`
  - `src_index = ((block_y * row_blocks + block_x) * 8 + (y % 8)) * 16 + (bx % 16)`

## Pixel Formats Observed in Guyzware ROMs

- **`INDEX8` (`format=5`, 8bpp)** + **`RGBA8888` (`format=3`, 256×1)** palette — Most common for logos, backgrounds, and UI (both `order=0` linear and `order=1` swizzled!).
- **`INDEX4` (`format=4`, 4bpp, low nibble = even x, high nibble = odd x)** + **`RGBA8888` (16×1)** palette — Small icons (`heart.gim.gz`, `ef_rain.gim.gz`).
- **`RGBA5650` (`format=0`, 16bpp, `order=1`)** — Observed in `load.gim.gz` (`R=5, G=6, B=5`, alpha=255).
- **`RGBA5551` (`format=1`)**, **`RGBA4444` (`format=2`)**, **`RGBA8888` (`format=3`)** — Supported for full compatibility across all CGs and Live2D/MotionPortrait atlases.
- **`INDEX16` (`format=6`, 16bpp LE index)** — Observed in *Toradora! Portable!* (`Act.dat/first.dat/BG0.gim`, 32×32 swizzled with `RGBA5650` palette).
- **`DXT1` (`format=8`, 4bpp block-compressed)** — Observed in 17 *Toradora! Portable!* 3D head/face textures (`Ryuji_head*.gim`, `Tra_face*.gim`, 128×128 with 4 mipmap levels). Note Sony PSP GE reverses the 32-bit half order relative to PC BC1: each 8-byte 4×4 block stores `[color_indices: u32 LE, color0: u16 LE, color1: u16 LE]`.
