# Oreimo Portable (俺の妹がこんなに可愛いわけがない ポータブル)

- **Platform**: PlayStation Portable (PSP)
- **Release Date**: January 27, 2011 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00358` (verified)
- **EBOOT Module Name**: `mysis`
- **Engine Generation**: **Gen 2.0** *(First commercial Live2D video game)*
- **Fingerprint Status**: **Verified**

## Verified Archive & Asset Layout

- **Main Archive**: `PSP_GAME/INSDIR/RES.DAT` (515,491,840 bytes, nested GPDA; 14 top-level containers: `image_bg.dat`, `image_block.dat`, `image_charactor.dat`, `image_cutin.dat`, `image_event.dat`, `image_main.dat`, `image_ornament.dat`, `image_title.dat`, `image_tukkomi.dat`, `live2d.dat`, `main_resource.dat`, `omake.dat`, `script.dat`, `zdummy.dat`).
- **Resident Archive**: `PSP_GAME/USRDIR/first.dat` (1,654,784 bytes, 8 GPDA entries — **note trailing ASCII space quirk** in entry names, e.g. `"script.dat "`).
- **Environment Config**: `PSP_GAME/USRDIR/envpsp.dat` (85,887 bytes, length-prefixed UTF-16LE).
- **Seekmap**: `first.dat/seekmap.dat ` (direct gzip → 338,955 bytes ASCII tree).
- **Scripts**: 300 `.obj.gz` + 300 `.dat.gz` (entry: `AASTARTPOINT`); `zz1.tmp` = 300, `zz2.tmp` = 126, `zz3.tmp` = 18,458.
- **Gen 2.0 Visual Layer Indexing Quirk**:
  - `OP 204/205/206` (`BG_SET`/`BG_OVERLAY_SET`/`BG_SUB_SET`) and `OP 208/209` (`EVENT_CG_SET`/`EVENT_CG_DIFF`) index `image_bg.dat` (75 entries; all 42 `OP 208`/`209` calls across 14 scripts fall in `2..=70`). `EVENT_CG_*` carries the sepia/greyed flashback backgrounds used by prologue and memoir scenes, applying a desaturated warm-tone post-filter to the scene (UI stays unfiltered).
  - `OP 212/213` (`CUTIN_SET`/`CUTIN_ALT_SET`) index `image_event.dat` (210 full-screen event CGs; all 436 calls fall in `0..=209`) directly rather than `image_cutin.dat`.
- **Character Animation**: Cybernoids **Live2D 1.x** (`11` `.moc` models, `201` `.mtn` motions, `22` `hit*.txt` files, `.gim` texture atlases).
- **Audio**: CRI ADX2 / AWB (`bgm.awb`, `comment.awb`, `music.awb`, `se.awb`, `voice.awb`) + `.hca` (`HCA\0`).
- **Video**: 4 `.pmf` files (`OIP_OP.pmf`, `OIP_ED.pmf`, `OIP_GEB01.pmf`, `OIP_GEB02.pmf`).

## Game-Specific Subsystems (`profiles/oreimo`)

- **O.I.S.** (*Oreimo Interactive System*): Live2D dialogue camera pan/zoom, expression triggers, gaze tracking.
- **Tsukkomi / ORE Intervention** (`image_tukkomi.dat`, `image_cutin.dat`, `image_ornament.dat`): timed dialogue interjections branching routes.
- Route flowchart, CG/BGM gallery, cast audio commentary (`comment.awb`), and Omake (`omake.dat`).
- Note: *Ore no Imouto Maker EX* (bundled bonus UMD in Limited Edition) should be fingerprinted separately if owned.
