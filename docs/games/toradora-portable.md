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

## Implemented Gameplay Subsystems (Milestone 6)

- **Interactive `OP 803` / `OP 804` MotionPortrait Conversation Topic & Intensity Menu**:
  - `OP 803` (`MP_TOPIC_MENU`) registers topic cards and intensity options with 8 emotion branch targets (`喜①..楽②`); `OP 804` (`MP_SLOT_LIST`) presents the interactive topic selector via `ogw-gfx::push_mp_topic_menu_ui`.
  - Selecting a topic + intensity option resolves the active character's emotion row in `first.dat/text/mptable.dat.gz` (e.g. `taiga.csv`, `ami_tiwawa.csv`, `minori.csv`) and jumps cleanly to the corresponding emotion branch instruction in `SceneRuntime`.
- **Town Map Location Display (`OP 712`/`713`, `OP 1100`–`1102`, `BG_SET` + `placename.txt.gz`) & Calendar (`OP 1004`)**:
  - Automatically matches loaded `BG_SET` (`OP 204`) filenames, `OP 712`/`713` place indices, and `OP 1102` (`MAP_PIN`) coordinates against `placename.txt.gz`, displaying a top-left calendar & location pill plus town map pins (`OP 1100`/`1101`/`1102`) in `ogw-gfx::push_toradora_hud_ui`.
  - `OP 712` (`SLOT_MASK`) also drives multi-speaker simultaneous lip-sync when multiple character portrait slots speak together.
- **Inventory / Item Tracking (`OP 904` + `ItemList.csv.gz`)**:
  - `OP 904` (`ITEM_EVENT`, e.g. `D_ITM_004`) resolves item names and descriptions from `ItemList.csv.gz`, records acquired items in `SceneState` & `SaveSnapshot`, displays an acquisition banner, and provides a toggleable inventory drawer (`I` key / Gamepad `X` / HUD button).
- **Milestone 14 Verified 100% All-Scripts Audit (`363/363` scripts, `31,153` yields: 0E / 0H / 0M)**:
  - `OP 1001` (`SYS_CLOCK_END`) room-search/clock loop exit handler advances `L[125]` cleanly across all hotspot branches.
  - `OP 602` (`BGM2_PLAY`, channel 1) routes ambient/looping tracks (e.g., track IDs 45–194) to `se.afs` cleanly.
- **Planned Future Extras**: Room cleaning minigame sequences (`Act.dat`), alarm clock mode (`clock.dat`), card album (`card.dat`), and voice gallery (`albumvoice.dat`).
