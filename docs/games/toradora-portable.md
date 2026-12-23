# Toradora! Portable! (とらドラ・ポータブル!)

- **Platform**: PlayStation Portable (PSP)
- **Release Date**: April 30, 2009 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00186` (Standard — verified), `ULJS-00185` (Chou-Dokyuu Premium Box)
- **EBOOT Module Name**: `toradora`
- **Engine Generation**: **Gen 1.1**
- **Fingerprint Status**: **Verified**

## Verified Archive & Asset Layout

- **Main Archive**: `PSP_GAME/USRDIR/resource.dat` (425,861,120 bytes, nested GPDA; 12 top-level containers: `Act.dat`, `albumvoice.dat`, `card.dat`, `clock.dat`, `image_bg.dat`, `image_block.dat`, `image_charactor.dat`, `image_event.dat`, `image_main.dat`, `image_music.dat`, `image_title.dat`, `script.dat`).
- **Resident Archive**: `PSP_GAME/USRDIR/first.dat` (1,509,376 bytes, 8 GPDA entries; clean names without trailing spaces).
- **Seekmap**: `first.dat/seekmap.dat` (direct gzip → 1,375,860 bytes ASCII tree).
- **Scripts**: 363 `.obj.gz` + 363 `.dat.gz` (entry: `STARTPOINT`); `zz1.tmp` = 363, `zz2.tmp` = 68, `zz3.tmp` = 17,600.
- **Character Animation**: MotionPortrait + 3D rig (`.fmdl` × 5,766, `.fmot` × 1,478, `.fgeo2` × 471, `.fskl` × 340, `.aim` × 286, `.vol` × 126, `mptable.dat.gz`, `aim.res.gz`, `amm.res.gz`).
- **Audio**: CRI AFS (`bgm.afs`, `bgm2.afs`, `se.afs`, `voice.afs`) + raw `.adx` / `.ahx`.
- **Video**: 11 `.pmf` files (`Toradora_OP.pmf`, `Toradora_prlg.pmf`, character endings, etc.).
- **Extras**: 6 PSP Custom Themes (`Toradora01..06.ptf`), `1flist.dir`, `3flist.dir`.

## Game-Specific Subsystems (`profiles/toradora`)

- Daily town map & location selection (`placename.txt.gz`).
- Inventory / item gifting (`ItemList.csv.gz`).
- Interior / room cleaning minigame & action sequences (`Act.dat`).
- Alarm clock mode (`clock.dat`), card album (`card.dat`), voice gallery (`albumvoice.dat`).
- Community English fan-translation patch compatibility (Shift-JIS / Latin text wrapping).
