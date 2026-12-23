# Oreimo Portable ga Tsuzuku Wake ga Nai (俺の妹がこんなに可愛いわけがない ポータブルが続くわけがない)

- **Platform**: PlayStation Portable (PSP — 2 UMD Discs)
- **Release Date**: May 17, 2012 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `NPJH-50568` (Disc 1 — verified), `NPJH-50569` (Disc 2 — verified)
- **EBOOT Module Name**: `mysis`
- **Engine Generation**: **Gen 2.1 (Multi-Disc)**
- **Fingerprint Status**: **Verified (Both Discs)**

## Verified Archive & Asset Layout

- **Multi-Disc Structure**:
  - **Disc 1 (`NPJH-50568`)**: Revised edition of *Oreimo Portable* routes (`RES.DAT` = 203,726,848 bytes, `first.dat` = 1,742,848 bytes, 300 scripts, 13 `.moc`, 689 `.mtn`).
  - **Disc 2 (`NPJH-50569`)**: Sequel routes (`RES.DAT` = 205,637,632 bytes, `first.dat` = 2,058,240 bytes, 269 scripts, 24 `.moc`, 381 `.mtn`).
- **Gen 2.1 Format Changes (Both Discs)**:
  - Dropped `.dat` suffix on GPDA container names (`image_bg`, `live2d`, `script`, etc., 13 top-level containers).
  - `first.dat/seekmap` is now a nested GPDA wrapping `res.map.gz` (root named `res.dat`).
  - Un-suffixed gzipped payloads inside `first.dat` (e.g., `tt_guyzware.gim` starts with `1F 8B 08`).
  - Script entries use numeric prefixes:
    - Disc 1: `000scriptAASTARTPOINT.obj.gz` + `001voicepack.gz` (`zz1`=300, `zz2`=147, `zz3`=18,556).
    - Disc 2: `000script_AASTARTPOINT.obj.gz` + `001voicepack.gz` (`zz1`=269, `zz2`=63, `zz3`=18,663).
  - Audio: CRI ADX2 / AWB (`bgm.awb`, `comment.awb`, `music.awb`, `se.awb`, `voice.awb`) + `.hca` (`v1.02` & `v1.03`).
  - Video: Disc 1 has `OIP_OP/ED/GEB01/GEB02.pmf`; Disc 2 has `OIP_OP.pmf`, `OreImo_BS_ED2.pmf`, `OreImo_BS_ED_KA.pmf`.

## Game-Specific Subsystems (`profiles/oreimo`)

- Shares core O.I.S. & Tsukkomi framework with *Oreimo Portable* (Gen 2.0), plus expanded routes, additional Live2D models, and **seamless Disc 1 ↔ Disc 2 switching** with shared system save flags.
