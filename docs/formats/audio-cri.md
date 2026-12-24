# CRI Audio Middleware (`AFS`/`ADX`/`AHX` vs. `AWB`/`HCA`)

Guyzware transitioned between two major generations of **CRI Middleware** audio between 2009 and 2012, with an important container transition between Gen 2.0 and Gen 2.1 discovered during Milestone 1 ROM verification.

---

## Gen 1.0 — Loose CRI ADX / AHX + Lip-Sync Voice Wrapper (2007, *Suzumiya Haruhi no Yakusoku*)

- **Loose Audio Tree (`PSP_GAME/USRDIR/sound/`)** — no AFS containers:
  - `sound/bgm/*.adx` (35 tracks): unencrypted CRI ADX v4 (`44100 Hz` stereo, `enc = 0x03`, standard loop metadata).
  - `sound/se/**/*.adx` (338 tracks): unencrypted CRI ADX v4 (`44100 Hz` mono/stereo).
  - `sound/voice/*.ahx` (25 tracks): loose unencrypted **44.1 kHz mono CRI AHX** (`enc = 0x11`, `ver = 6`, `flags = 0`).
- **Voice `.dat` Wrapper (`sound/voice/*.dat`, 15,743 files)**:
  - `0x00..0x04`: `u32 file_size` (little-endian, equals file byte length).
  - `0x04..0x08`: `u32 audio_offset` (little-endian).
  - `0x08..audio_offset`: array of little-endian `i16` lip-sync amplitude envelope samples driving MotionPortrait v1 mouth animation.
  - `audio_offset..EOF`: standard unencrypted **44.1 kHz mono CRI AHX** (`80 00 00 20 11 00 00 01 00 00 AC 44`, MPEG-2 Layer II LSF frames `0xFF 0xF5 0xE0 0xC0`, terminated by `0x80 0x01 ... "AHXE(c)CRI"`).

---

## Gen 1.1 — CRI ADX / AHX / AFS (2009, *Toradora! Portable!*)

- **Streaming Banks (`USRDIR/*.afs`)**:
  - `bgm.afs` (17 tracks), `bgm2.afs` (27 tracks), `se.afs` (197 tracks), `voice.afs` (21,343 tracks).
  - Standard CRI **`AFS\0`** container with `(offset: u32, size: u32)` table starting at `0x08` and a 48-byte-per-entry filename/timestamp directory appended at EOF (pointed to by the 8-byte `(offset, size)` pair immediately following the entry table).
- **CRI ADX (`.adx`)** — BGM & UI/Scene Sound Effects (`bgm*.afs`, `se.afs`, `first.dat/systemse.dat`):
  - Magic `0x80 0x00`, `encoding = 0x03` (standard 4-bit ADPCM, 18-byte blocks = 2-byte scale + 32 nibbles), `sample_rate = 44100 Hz`, `highpass_freq = 500 Hz`, `version = 4`, `flags = 0x00` (**unencrypted** across all verified files).
  - Stereo (`channels = 2`) for BGM; mono (`channels = 1`) for SE.
  - Version 4 BGM loop metadata starts at offset `0x24`: `loop_enabled: u32`, `loop_start_sample: u32`, `loop_start_byte: u32`, `loop_end_sample: u32`, `loop_end_byte: u32` (big-endian).
- **CRI AHX (`.ahx`)** — Character Voice Dialogue (`voice.afs`, `first.dat/voice.dat`):
  - Magic `0x80 0x00`, `copyright_offset = 0x0020` (payload at `0x24`), `encoding = 0x11`, `channels = 1` (mono), `sample_rate = 22050 Hz`, `version = 6`, `flags = 0x00` (**unencrypted**).
  - Payload consists of **variable-length, byte-aligned ISO/IEC 13818-3 MPEG-2 Layer II LSF mono frames** (`0xFF 0xF5 0xE0 0xC0`, no CRC, Table B.1 `sblimit = 30`: 4-bit alloc with 7-level class on subbands `0..4`, 3-bit alloc without 7-level class on subbands `4..11`, 2-bit alloc without 7-level class on subbands `11..30`) packed back-to-back without bitrate padding, terminated by `0x80 0x01 0x00 0x0C "AHXE(c)CRI\0\0"`.
- **Lip-Sync Volume Envelopes (`.wav.vol`)**:
  - Verified across all 126 `.wav.vol` files in *Toradora! Portable!*'s `resource.dat`: plain ASCII text formatted as `<duration_ms>,<binary_digits>` (e.g., `745,111111111` or `7579,1111111111110000111...`).
  - Only `'0'` (mouth closed) and `'1'` (mouth open) characters occur, sampled at ~**83.3 ms per step** (~12 Hz, or 5 PSP frames at 60 fps).

---

## Gen 2.0 & 2.0b — Early CRI ADX2 (`CPK `-Wrapped `.awb` + HCA v1.02, *Oreimo Portable* & *Haruhi no Tsuisou*, 2011)

- **Streaming Banks (`USRDIR/*.awb`)**:
  - *Oreimo Portable* (Gen 2.0): `bgm.awb` (17), `comment.awb` (381), `music.awb` (17), `se.awb` (164), `voice.awb` (14,147).
  - *Suzumiya Haruhi no Tsuisou* (Gen 2.0b): `bgm.awb`, `efbgm.awb`, `efvoice.awb`, `music.awb`, `se.awb`, `voice.awb` (all 6 use the exact same `CPK ` ITOC format and 100% unencrypted `ciph = 0` HCA). In addition, `RES.DAT` embeds 967 unencrypted `.hca` files across `script.dat` (268), `image_block.dat` (74), and `endless.dat` (625).
- **Container Format (Observed Quirk!)**: Unlike Gen 2.1+, *Oreimo Portable*'s `.awb` files do **not** use the `AFS2` header. Built with early CRI ADX2 (`awb for ADX2.1.07.00` / `awb for PSP.1.07.00`), they are **CRI `CPK ` containers**:
  - `0x00`: `"CPK "` chunk containing a `@UTF` `CpkHeader` table (`ContentOffset`, `ItocOffset`, `ItocSize`, `Align = 32`, `Version = 7`).
  - `ItocOffset`: `"ITOC"` chunk containing a `@UTF` `CpkItocInfo` table with nested `DataL` (`u16` sizes) and `DataH` (`u32` sizes) `@UTF` tables of `(ID, FileSize, ExtractSize)`.
  - Combining `DataL` + `DataH`, sorting ascending by `ID`, and advancing from `ContentOffset` with 32-byte alignment yields exact byte offsets for every embedded HCA stream.
- **Resident Audio (`first.dat/systemse.dat`, `first.dat/voice.dat`)**: Raw `.hca` files inside GPDA.
- **Encryption**: Verified **`ciph = 0` (unencrypted)** across 100% of verified `.awb` and `first.dat` streams.

---

## Gen 2.0c — Mixed `CPK ` + `AFS2` `.awb` Banks (*Haganai Portable*, `ULJS-00459`, Feb 2012)

- **Streaming Banks (`USRDIR/*.awb`, 17,352 tracks, all HCA `0x0103`, `ciph = 0`)**:
  - **`CPK `** (Gen 2.0 ITOC, `align = 32`): `bgm.awb` (21, 44.1 kHz stereo, all 21 looped), `music.awb` (21, 44.1 kHz stereo, 0 looped).
  - **`AFS2`** (Gen 2.1, `ver = 1, off_sz = 4, id_sz = 2, align = 32, subkey = 0`): `comment.awb` (79, 22.05 kHz mono), `se.awb` (221, 44.1 kHz: 175 mono / 46 stereo), `voice.awb` (17,010, 22.05 kHz: 16,831 mono / 179 stereo).
  - *Rule*: Always detect `CPK ` vs `AFS2` per `.awb` file by magic header, never by engine generation alone!
- **Embedded `.hca`**:
  - `RES.DAT`: 625 `.hca` (`0x0103`, `ciph = 0`): `image_block.dat` (92), `system_voices.dat` (185), `script.dat/*` (348).
  - `first.dat/systemse.dat`: 26 `.hca` (**mixed versions `0x0101` (9), `0x0102` (10), `0x0103` (7)**, all `ciph = 0`).

---

## Gen 2.1 — Standard CRI ADX2 (`AFS2` `.awb` + HCA v1.02/v1.03, *Oreimo Tsuzuku* D1/D2, 2012)

- **Streaming Banks (`USRDIR/*.awb`)**:
  - Disc 1: `bgm.awb` (17), `comment.awb` (174), `music.awb` (17), `se.awb` (166), `voice.awb` (18,198).
  - Disc 2: `bgm.awb` (29), `comment.awb` (142), `music.awb` (26), `se.awb` (276), `voice.awb` (17,717).
  - Standard CRI **`AFS2`** container (`version = 1`, `offset_size = 4`, `id_size = 2`, `alignment = 32`, `subkey = 0x0000`). Each entry's actual byte offset is `align_up(raw_offset[i], alignment)` and byte size is `raw_offset[i + 1] - aligned_start`.
- **Audio Codec — CRI HCA (`.hca`)**:
  - Magic `HCA\0` (`48 43 41 00`), observed versions **`0x0102`** and **`0x0103`**, header + per-frame CRC-16 (`0x8005`, MSB-first, init `0x0000`).
  - Observed chunks: `fmt\0` (`44100 Hz` stereo for BGM/music, `44100 Hz` mono for SE/commentary, `22050 Hz` mono for voice), `dec\0` (`min_res = 1`, `max_res = 15`, `total_bands = 128`, `stereo_type = 0`), `ath\0` (`ath_type = 0`), optional `loop` (sample-accurate loop frames + pre/post padding), `ciph`, and `pad\0`.
  - **Encryption**: Verified **`ciph = 0` (unencrypted)** across 100% of verified streams in both Disc 1 and Disc 2 (and `ogw-audio` detects `ciph = 1` / `56` cleanly for future titles).
- **Lip-Sync**: Computed dynamically from decoded PCM RMS amplitude envelopes (`DecodedAudio::rms_envelope`) in real time for Live2D mouth-open parameters.

---

## Gen 1.1b (*Ookami Kakushi*, Aug 2009) — CRI AFS + 44.1 kHz AHX
- 5 `AFS\0` banks (`bgm.afs` 24, `bgm2.afs` 23, `se.afs` 194, `comment.afs` 7, `voice.afs` 9,159) + `first.dat/systemse.dat` (13 ADX) + 691 byte-identical preloaded SE copies in `script.dat`.
- Unlike Gen 1.1 *Toradora!* (22.05 kHz AHX), `voice.afs` and `comment.afs` use **44.1 kHz mono AHX v6 (`enc = 0x11`, `flags = 0`)**. 100% unencrypted.

## Gen 2.2 (*Henneko*, Oct 2013) — 100% `AFS2` v1 + HCA `0x0200`
- All 5 `.awb` banks (`bgm` 38, `comment` 32, `music` 55, `se` 384 incl. 8×48 kHz, `voice` 15,391 = 15,900 tracks) + 15 `systemse.dat` + 1,307 `RES.DAT` `.hca` are **100% unencrypted (`ciph = 0`)** HCA `0x0103` / `0x0200` (`comp`).

## CPK-Based Titles (*Anohana* `ULJM-06115` & *Toaru Ensemble* `NPJH-50700`)
- **Anohana (Aug 2012)**: `BGM.acb`+`BGM.AWB` (`AFS2`, 32×2ch looped), `VOICE.acb`+`VOICE.AWB` (`AFS2`, 24,752×1ch), and `SE.CPK` (`CPK ` `CpkMode=3` `GTOC`, 223 uncompressed `.hca`). All 25,007 streams are unencrypted (`ciph = 0`) HCA `0x0103` @ 22.05 kHz.
- **Toaru Ensemble (Feb 2013)**: `STRM.cpk` (7,559 unencrypted HCA `0x0200` 22.05 kHz 1ch + 18 BGM ADX v4 22.05 kHz 2ch + 203 SE ADX v4 16 kHz) + `DATA.cpk/systemSE.awb` (`AFS2` v1: 24 ADX v4 + 1 HCA `0x0200`).
