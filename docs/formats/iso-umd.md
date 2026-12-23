# ISO9660 & PSP UMD Layout

Guyzware PSP games ship on standard Sony UMD discs formatted as **ISO9660** (2048-byte logical sectors, Primary Volume Descriptor at sector 16 / offset `0x8000`).

## Standard Directory Layout

```text
/
├── UMD_DATA.BIN                  # 48-byte ASCII disc identifier (e.g. ULJS-00358|...|0001|G)
└── PSP_GAME/
    ├── PARAM.SFO                 # Key-value metadata (TITLE, DISC_ID, DISC_VERSION, PSP_SYSTEM_VER)
    ├── ICON0.PNG / PIC1.PNG      # XMB icon & background
    ├── SYSDIR/
    │   ├── EBOOT.BIN             # Sony ~PSP encrypted main executable
    │   ├── BOOT.BIN              # Zero-filled on retail UMDs
    │   └── UPDATE/               # PSP firmware update payload (unused by OpenGuyzware)
    ├── INSDIR/                   # Gen 2.0+ Media Install directory
    │   ├── RES.DAT               # Main nested GPDA resource archive (Oreimo 1/2, etc.)
    │   └── DUMMY.DAT             # Optional disc padding (Gen 2.1)
    └── USRDIR/
        ├── first.dat             # Resident boot GPDA archive (Gen 1.1+)
        ├── resource.dat          # Main nested GPDA resource archive (Gen 1.1 Toradora)
        ├── envpsp.dat            # UTF-16LE game/system config (Gen 2.0+)
        ├── 1flist.dir / 3flist.dir # Disc/Memory Stick path lists (Gen 1.1)
        ├── *.afs / *.awb         # Streaming CRI audio banks (Gen 1.1+)
        ├── *.pmf                 # Sony PSMF cutscenes
        ├── data/                 # Gen 1.0 loose asset tree (Yakusoku: script/, bg/, bu/, mp/, mp_*/, map/, *.pmf)
        ├── sound/                # Gen 1.0 loose CRI audio tree (bgm/*.adx, se/**/*.adx, voice/*.dat)
        ├── save/contents.dat     # Gen 1.0 3-entry save banner bundle (PIC1.PNG, ICON0.PNG, RIFF WAVE)
        ├── libfont.prx           # Sony PGF font module
        └── libpsmfplayer.prx / psmf.prx
```

## Gen 1.0 Loose-File Layout (*Suzumiya Haruhi no Yakusoku*, `ULJS-00124`)

Gen 1.0 predates Guyzware's GPDA/seekmap packer: `first.dat`, `resource.dat`, and `INSDIR/RES.DAT` are absent, and all **18,709** game assets reside directly in ISO9660 subdirectories under `PSP_GAME/USRDIR/`:
- `data/script/s_*.dat` (640 compact `OBJ\0` scripts), `data/bg/*.gim`, `data/bu/*.{gim,pkg}`, `data/mp/*.btd`, `data/mp_*/*.{mpb,tga,gim}`, `data/map/map*.bin`, `data/*.pmf`.
- `sound/bgm/*.adx`, `sound/se/**/*.adx`, `sound/voice/*.{dat,ahx}`.
- `save/contents.dat`: little-endian header `(u32 total_size, u32 pair_count)` followed by `(offset, size)` pairs for embedded `PIC1.PNG`, `ICON0.PNG`, and RIFF `WAVE` chime.

## `UMD_DATA.BIN` Format

48 bytes of pipe-delimited ASCII fields:

```text
<DISC_ID>|<HASH_HEX>|<VERSION>|<CATEGORY>
Example: ULJS-00358|0A9F105BF7185E5F|0001|G
```

## `PARAM.SFO` Format

Standard Sony System File Object (`\0PSF` magic):
- `0x00`: `[u8; 4]` magic `0x00 0x50 0x53 0x46` (`\0PSF`)
- `0x04`: `u32` version (`0x00000101`)
- `0x08`: `u32` `key_table_start`
- `0x0C`: `u32` `data_table_start`
- `0x10`: `u32` `entry_count`
- Followed by `entry_count` × 16-byte index entries (`key_offset: u16`, `data_fmt: u16`, `data_len: u32`, `data_max_len: u32`, `data_offset: u32`).
- Formats: `0x0004` = UTF-8 (unterminated), `0x0204` = UTF-8 (null-terminated), `0x0404` = `u32` little-endian integer.
- Key fields used by OpenGuyzware: `DISC_ID`, `TITLE`, `DISC_VERSION`, `DISC_NUMBER`, `DISC_TOTAL`, `CATEGORY`.
