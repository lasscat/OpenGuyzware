# Sony PSP PMF Cutscene Format (`PSMF`)

Opening movies, endings, and animated transitions (`USRDIR/*.pmf`) use Sony's standard **PSP Movie Format (PSMF)**, played on retail hardware via `libpsmfplayer.prx` and `psmf.prx`.

## Container Overview

1. **PSMF Header (`0x0000`–`0x07FF`, 2048 bytes)**:
   - `0x00`: `[u8; 4]` magic `"PSMF"`
   - `0x04`: `[u8; 4]` version (`"0014"` / `"0015"`)
   - `0x08`: `u32` (big-endian) `stream_offset` (typically `0x00000800`)
   - `0x0C`: `u32` (big-endian) `stream_size`
   - Followed by EP map / stream descriptor table declaring video resolution (`480×272`), frame rate (`29.97 fps`), and stream IDs.
2. **MPEG-2 Program Stream (`stream_offset` onwards)**:
   - Video elementary stream (`0xE0`): **H.264 / AVC** (Main Profile Level 2.1, Annex-B NAL units, `480×272`).
   - Audio elementary stream (`0xBD`, private stream 1 with 4-byte PSP subheader): **Sony ATRAC3plus** (typically 44.1 kHz or 48 kHz stereo).

## OpenGuyzware Playback Strategy (Milestone 1 & 6)

- **Clean-Room PSMF Demuxer (`ogw-video`)**: Parses the 2048-byte header and MPEG-PS packets, extracting H.264 video frames + ATRAC3plus audio frames with 90 kHz PTS timestamps.
- **Codec Backend**:
  - **Windows / macOS / Linux**: Dynamically linked **LGPL FFmpeg** (`libavcodec` decodes both H.264 and Sony ATRAC3plus accurately without GPL taint).
  - **Android**: Hardware `MediaCodec` (H.264) + LGPL `libavcodec` (ATRAC3plus), or unified LGPL FFmpeg static/shared build.
  - **Graceful Fallback**: If video codecs are unavailable in a minimal/headless build, PMF cutscenes can be skipped cleanly without crashing the script VM.
