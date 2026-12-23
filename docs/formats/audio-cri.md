# CRI Audio Middleware (`AFS`/`ADX`/`AHX` vs. `AWB`/`HCA`)

Guyzware transitioned between two major generations of **CRI Middleware** audio between 2009 and 2011.

## Gen 1.x — CRI ADX / AFS (2007–2009, e.g., *Toradora! Portable!*)

- **Streaming Banks (`USRDIR/*.afs`)**: `bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`.
  - Standard CRI **AFS** (`AFS\0`) container storing offset/length table + optional filename directory.
- **Resident / Archive Audio**:
  - **CRI ADX (`.adx`)**: Magic `0x80 0x00`, type `0x03`/`0x04` — 4-bit ADPCM with sample-accurate BGM loop points. Used for BGM and UI sound effects (`systemse.dat/se*.adx`).
  - **CRI AHX (`.ahx`)**: Magic `0x80 0x00`, encoding `0x11` — CRI's MPEG-2 Layer II mono voice codec. Used for dialogue voices (`voice.dat/*.ahx`).
- **Lip-Sync Volume Envelopes (`.wav.vol`)**:
  - Precomputed amplitude curves paired with voice clips (126 `.vol` files observed in Toradora's seekmap) to drive MotionPortrait mouth movement without runtime FFT/envelope overhead on PSP.

## Gen 2.x — CRI ADX2 / AWB + HCA (2011–2013, e.g., *Oreimo 1 & 2*)

- **Streaming Banks (`USRDIR/*.awb`)**: `bgm.awb`, `comment.awb` (audio commentary), `music.awb`, `se.awb`, `voice.awb`.
  - Standard CRI **AFS2** (`AFS2` magic) container mapping integer cue IDs to aligned audio streams.
- **Audio Codec — CRI HCA (`.hca`)**:
  - Magic `HCA\0` (`48 43 41 00`, version `0x0102` / `0x0103` observed in `systemse` & `voice`).
  - Chunked header: `fmt` (sample rate, channels, block count), `comp`/`dec`, optional `loop` (loop start/end block + sample padding), optional `ciph` (encryption type: `0` = none, `1` = static key, `56` = 64-bit key), `vbr`, `rva`.
  - MDCT-based perceptual audio codec cleanly implementable in pure Rust (~1,000 LOC).
- **Lip-Sync**: Computed dynamically from decoded PCM RMS envelope in real time and passed to Live2D's mouth-open parameter.

## Open Research (Milestone 1)
- Verify whether any `.awb` streams in Oreimo 1 / Oreimo 2 use `ciph` encryption keys (and document key type if non-zero — never commit proprietary keys if game-unique, or verify standard unencrypted/type-1 flags).
- Document `.wav.vol` binary sample rate and amplitude scaling in Toradora.
