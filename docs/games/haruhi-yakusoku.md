# Suzumiya Haruhi no Yakusoku (涼宮ハルヒの約束)

- **Platform**: PlayStation Portable (PSP)
- **Release Date**: December 27, 2007 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00124` (Standard — verified), `ULJS-00123` (Super Premium Box)
- **Engine Generation**: **Gen 1.0** *(earliest PSP Guyzware release — loose-file UMD architecture)*
- **Fingerprint Status**: **100% Verified** against personal retail UMD dump (`ULJS-00124`, `EBOOT.BIN` module `HARUHI_PSP_Main`).

---

## Verified UMD Architecture (Loose Files — Pre-GPDA Era)

Unlike Gen 1.1+ titles (*Toradora!*, *Oreimo*, *Haruhi no Tsuisou*), **Gen 1.0 does NOT pack assets into `first.dat`, `resource.dat`, or `INSDIR/RES.DAT`**, and has no `seekmap.dat` or `envpsp.dat`. Instead, all **18,709 assets** live as loose files directly under `PSP_GAME/USRDIR/`:

| Directory / File | Count | Format & Role |
| :--- | :---: | :--- |
| `data/script/s_*.dat` | 640 | Compact `OBJ\0` script bytecode (181,929 instructions, 71 unique opcodes, Shift-JIS text). Entry script: `s_0000ess0.dat`. |
| `data/bg/*.gim` | 212 | Uncompressed Sony GIM (`MIG.00.1PSP\0`) backgrounds (`bg001_0.gim`..`bg033_3.gim`), event CGs (`cg001_0.gim`..`cg071_5.gim`), and clock BGs (`y_clock_bg*.gim`). Total **1,376 `.gim`** files across disc. |
| `data/bu/*.gim` + `*.pkg` | 211 | 2D character bust-up sprite sheets + `.pkg` sprite layout tables (262 `.pkg` files total across `bu/`, `map/`, `system/`, `obj/`, `beach/`, `poker/`, `tdos/`). |
| `data/mp/*.btd` | 25 | `BTD\0` v1 interactive `S.O.S.` conversation topic tables (fixed 2,952 bytes each: 12 topic groups × 3 Shift-JIS choices + mood weights + target `s_*.dat` script). |
| `data/mp_{haruhi,mikuru,nagato,koizumi,turuya,shamisen}/` | 90 `.mpb` + 36 `.tga` + `.gim` | **MotionPortrait v1**: `ITOM` v1 (`.mpb`, fixed 9,616 bytes, identical 18×260-byte facial landmark contours at `0x30..0x1278` to Gen 1.1 `ITOM` v2), 128×128 uncompressed 8-bit grayscale TGA depth maps (`facez.tga`, `hairz.tga`, `torso_factor.tga`), and loose layered `.gim` textures. |
| `data/map/map*.bin` | 40 | School Festival map event placement tables linking locations/characters to `s_*.dat` scripts (e.g., `map0101m.bin`). |
| `data/*.pmf` | 27 | Standard Sony `PSMF0014` cutscenes (`OP_PSP.pmf`, `ED_1A..1D`, `ED_2A..2D`, `ED_3`, `title_logo.pmf`, `movie_prologue.pmf`, `movie_mikuru.pmf`, `movie_godman1..2.pmf`, `movie_goodED.pmf`, `movie_tdos1..11.pmf`). |
| `sound/bgm/*.adx` | 35 | Unencrypted CRI ADX v4 (44.1 kHz stereo, `enc = 3`). |
| `sound/se/**/*.adx` | 338 | Unencrypted CRI ADX v4 sound effects (44.1 kHz mono/stereo). |
| `sound/voice/*.dat` + `*.ahx` | 15,743 `.dat` + 25 `.ahx` | Voice `.dat` wrapper: `(u32 file_size, u32 audio_offset)`, `i16` lip-sync amplitude envelope (`0x08..audio_offset`), followed by unencrypted **44.1 kHz mono CRI AHX** (`enc = 0x11`, MPEG-2 Layer II LSF `0xFF 0xF5 0xE0 0xC0` frames). |
| `save/contents.dat` | 1 | 3-entry custom bundle `(PIC1.PNG, ICON0.PNG, RIFF WAVE)`. |

---

## Verified Script & Game Subsystems

- **Script Bytecode (`OBJ\0`)**: 8-byte header (`"OBJ\0"`, `u32 file_size`), followed by 1-byte opcodes with variable-length operands and Shift-JIS strings (`u16 len` + bytes). **640/640 scripts** and **19,442/19,442 jump/call/if/choice targets** verified with 0 unknown opcodes.
- **Speaker IDs (`0x3d`)**: `1`=キョン (`kyo`), `2`=ハルヒ (`har`), `3`=朝比奈さん (`mik`), `4`=長門 (`nag`), `5`=古泉 (`koi`), `6`=鶴屋さん (`tur`), `7`=シャミセン (`shm`), `8`=クラスメイト (`koh`), `9`=谷口 (`tan`), `10`=国木田 (`kun`), `11`=キミドリさん (`kim`), `12`=朝比奈さん(大) (`mk2`), `13`=コンピ研部長 (`bty`), `16`=キョンの妹 (`sis`), `99`=Narration.
- **`S.O.S.` (*Seamless Operation System*)**:
  - Live mood/tension meter updated via `0x6a` (`MP_MOOD_DELTA`) and `0x6b` (`MP_TENSION_SET`).
  - Topic conversation menu invoked via `0x20` (`SOS_TALK`, `u16 mode`: non-zero opens `data/mp/<stem_without_s_>.btd`, `0` closes) paired with MotionPortrait v1 lip-synced rigs (`0x66`–`0x69`).
  - Timed choices & School Festival map navigation (`0x21` `LOAD_MAP` → `data/map/map*.bin`).

---

- **Milestone 13–14 Verified Accuracy & Rendering Quirks (640/640 All-Scripts Audit: 0E / 0H / 0M)**:
  - **`ITOM` v1 Eye Compositing (Human & Shamisen)**: `*_shadow.gim` textures carry the opaque white sclera + eyelid shading and draw **before** `*eye.gim` irises and `*_reflect*.gim` catchlights, masked behind `face.gim`'s transparent eye-socket cutouts (without duplicating front `hair.gim` as backhair), with non-human eye-socket UV/layer bounds handled cleanly so Shamisen renders without socket artifacts.
  - **Padded `512×512` `data/bg/*.gim` Framing & Saves**: Top-aligned `bg*.gim`/`cg*.gim` textures with transparent bottom padding crop cleanly to their opaque content height; `SaveSnapshot::scene_layer_paths` preserves loose Gen 1.0 BG/CG paths across save/load round-trips.
  - **100% Opcode Parity**: All Gen 1.0 script opcodes surfaced across 640/640 scripts — including tail opcodes `0x52` (`BG_SCROLL`), `0x53` (`OBJ_SCROLL`), `0x6f`/`0x71`/`0x72`/`0x74`/`0x7f` — are implemented (0 errors, 0 high-confidence, and 0 medium-confidence findings across all 640/640 scripts / 19,172 yields).

## Verification Checklist

- [x] Fingerprint and catalog all 18,709 loose UMD files; update `docs/engine-versions.md` with exact Gen 1.0 layout.
- [x] Verify archive/container format: loose ISO9660 files (no GPDA/`first.dat`/`resource.dat`/`seekmap.dat`), plus 262/262 `.pkg` sprite layouts and 25/25 `BTD\0` topic tables.
- [x] Verify MotionPortrait v1 asset formats (`ITOM` v1 `.mpb`, 36/36 8-bit grayscale `.tga` depth maps, 90/90 rigs & 1,376/1,376 loose `.gim` layers).
- [x] Verify CRI audio formats (398/398 loose ADX/AHX and 15,743/15,743 voice `.dat` lip-sync + 44.1 kHz AHX wrappers) and 27/27 `.pmf` cutscenes.
- [x] Disassemble and verify 100% of all 640 `OBJ\0` scripts (71 opcodes, 0 unknown) + `scene-smoke` + `dump-translations`/`verify-translations` (635/640 templates, 22,958 entries).
