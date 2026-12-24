# Suzumiya Haruhi no Tsuisou (涼宮ハルヒの追想)

- **Platform**: PlayStation Portable (PSP) & PlayStation 3 (PS3)
- **Release Date**: May 12, 2011 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00371` (PSP Retail UMD — verified), `ULJS-00370` (PSP Limited Edition), `NPJH-50401` (PSP PSN / Best), `BLJS-10105` (PS3)
- **Engine Generation**: **Gen 2.0b** *(transitional PSP/PS3 multi-platform build combining Gen 2.0 `RES.DAT`/`envpsp.dat`/`CPK`-AWB with Guyzware `.funi` 3D Union rigs)*
- **Fingerprint Status**: **100% Verified** against personal retail PSP UMD dump (`ULJS-00371`, `EBOOT.BIN` module `haruhi2`).

---

## Verified UMD Architecture (`INSDIR/RES.DAT` + `first.dat` + `CPK `-AWB)

| Location | Contents & Verified Counts |
| :--- | :--- |
| `PSP_GAME/USRDIR/envpsp.dat` | Standard Gen 2.0 UTF-16LE config (`ver = 1`, `active_id = ULJS00371`, 1,601 UI strings). |
| `PSP_GAME/USRDIR/first.dat` | 7 GPDA containers with trailing spaces: `image_sharing.dat `, `logo.dat `, `saveicon.dat ` *(replaces `save.dat`)*, `script.dat ` (`zz1.tmp` 542, `zz2.tmp` 65, `zz3.tmp` 16,063), `seekmap.dat ` (direct gzip seekmap), `systemse.dat `, `text.dat ` (`scriptname.txt.gz` 542, `loadscriptimage.csv.gz` 542, `selist.txt.gz` 260). No `voice.dat` in `first.dat`. |
| `PSP_GAME/INSDIR/RES.DAT` | 519 MB nested GPDA (18 containers with trailing spaces): `script.dat`, `union.dat` (51 `.funi`), `image_clock.dat` (120 `.funi`), `image_bg.dat`, `image_event.dat`, `image_charactor.dat`, `image_cutin.dat`, `image_name.dat`, `main_resource.dat`, `hintmail.dat`, `itemlist.dat`, `pamphlet.dat`, `stamp.dat`, `omake.dat`, `endless.dat`, etc. |
| `PSP_GAME/USRDIR/*.awb` | 6 CRI **`CPK `** (Gen 2.0 ITOC) streaming banks: `bgm.awb`, `efbgm.awb`, `efvoice.awb`, `music.awb`, `se.awb`, `voice.awb` — 100% unencrypted (`ciph = 0`) standard CRI HCA. Plus 967 unencrypted embedded `.hca` files inside `RES.DAT` (`script.dat`: 268, `image_block.dat`: 74, `endless.dat`: 625). |
| `PSP_GAME/USRDIR/*.pmf` | 2 Sony `PSMF0015` cutscenes: `HARUHI_OP.pmf` and `HARUHI_ED.pmf`. |

---

## Verified Portrait, Script & Game-Specific Subsystems

- **Portrait System (`S.O.S. II` — Guyzware `.funi` "Union" 3D Skinned Rig Bundles)**:
  - Does **not** use Live2D (`.moc`); instead evolves *Toradora!*'s `.fmdl`/`.fskl`/`.fmot` 3D character rig into unified **`.funi`** (`FUNI`, version `01 55 D1 3E`) archive bundles.
  - **171/171 `.funi` files** verified (`union.dat`: 51, `image_clock.dat`: 120), packing **1,608 `FMDL` v2** (`01 45 D1 3E`, float-deduplicated 34-byte vertex records, 480,747 verts / 299,325 tris, 0 bad indices), **168 `FSKL`**, **29,494 `FMOT`**, **4,666 `GIM`** textures (with 0–3 trailing zero alignment padding bytes inside `.funi`), and **31 external/shared 0-byte reference entries** (`size == 0`, skipped cleanly at decode time). **127 assembled 3D rigs** evaluated (1,561 skinned meshes, 0 NaNs).
  - Logical actors (e.g., `MG_ASAH`) bind via 7 Shift-JIS CSVs in `union.dat/{jump,map,mg,scene}_union.dat/{Actor,Scene}.csv` (9,974 directives).
- **Script Bytecode (`.obj`, 542/542 scripts, 71,167 instructions, 65 unique opcodes, 0 unknown)**:
  - Uses Gen 1.1 `OP 100`/`104` layout `(i16 voice_id, i16 speaker_id, u32 char_len, [u16])` (no `u8 mode` byte).
  - `zz1.tmp` (542), `zz2.tmp` (65 = 25 `OP 103` + 4 `OP 107` + 36 `OP 1300 sub=2`), and `zz3.tmp` (16,063) cross-reference **100% exact**, plus **542/542 companion voicepacks** (11,369 `.wav.vol` lip-sync entries).
  - Real New Game entry script is **`A01_07AA0`** (script index `2`; `A00_00AA0` and `A00_00AA1` are developer debug menus whose `"プロローグから"` choice jumps via `OP 703 2`).
  - Introduces **11 new opcodes** (`107, 405, 408, 1200, 1701, 1702, 1703, 1704, 1705, 1706, 2200`) and Tsuisou-specific schemas on `1100, 1300, 1400, 1600, 1700, 1800, 1900`.
- **Game-Specific Subsystems & Verified Data CSVs**:
  - **Speaker Table**: `main_resource.dat/main_resource_data.dat/charaname.dat/Charactersname.csv` (76 speaker→nameplate mappings).
  - **Phase-Jump & Bookmark Timeline Flowchart**: `OP 1100`, `1200`, `1400` + `pamphlet.dat/{A1,A2,B1,B2,B4,C1,C2,D1,E1,E2,F1}.csv` (11 phase maps) + `stamp.dat/stamp.csv` (120 bookmark/stamp coordinates).
  - **`S.O.S. II` Interactive Conversation**: `OP 1700`–`1706` (multi-group topic menu, topic unlock/complete flags, 3D Union camera & actor expressions/postures/lip-sync).
  - **Mikuru Hint Mail & Items**: `hintmail.dat/hintmail.csv` (317 lines, `OP 1600`) and `itemlist.dat/itemlist.csv` (41 items, `OP 1300`).
  - **CG Gallery**: `omake.dat/omake_cg.dat/data.dat/AlbumList.txt` (90 CG entries in standard Oreimo format).

---

- **Milestone 13–14 Verified Accuracy & Visual Polish (542/542 All-Scripts Audit: 0E / 0H / 0M)**:
  - **`.funi` 3D Skinning, Default Visibility & Motion Resolution**: `FMDL` v2 meshes inside `.funi` bundles store bind-pose world vertices without bone nodes in `model.nodes`, requiring fallback inverse-bind matrices computed from `FSKL` and absolute bone-local `FMOT` position tracks. Parsing `.funi` `UNITS`/`PARTS`/`MDL_REFS` default visibility renders 3D characters with **eyes open by default** (excluding blink-smile/expression overlay parts unless active) while keeping face meshes visible. `OP 1706` action/blink/talk names resolve through `union.dat/Actor.csv` (`ON,ACTOR`/`ACTION`/`MOTION`/`BLINK`/`TALK`, including cross-costume fallback and `を`-particle normalization) and `.funi` `movements`/`motion_refs`. Skeleton-less `.funi` bundles (`MG_BG*`/`MG_CG*`) resolve as static background/event GIM layers with padded `512×512` right-bar cropping.
  - **`OP 1800` Graphic Title Banners & Audio/Clock Parity**: `OP 1800` (`Sos2ChapterBanner`, e.g. `sg_titlename*`) resolves and renders the matching seekmap `.gim` graphic title banner texture directly in the compositor (falling back to text only when no matching texture exists). `OP 602` (`BGM2_PLAY`, ch=1) routes to `se.awb` (260 entries); `OP 1400 sub=0` packs clock state as `(day << 24) | (hhmm << 8) | phase_sub`; `OP 1900`, `OP 1000`, and `OP 1002` are wired cleanly (0 errors, 0 high-confidence, and 0 medium-confidence findings across all 542/542 scripts / 72,764 yields).

## Verification Checklist

- [x] Fingerprint PSP UMD dump (`ULJS-00371`) and document Gen 2.0b deltas in `docs/engine-versions.md`.
- [x] Confirm `INSDIR/RES.DAT` + `first.dat` (with `saveicon.dat` and trailing-space GPDA names) + `envpsp.dat`.
- [x] Confirm audio middleware (`CPK `-wrapped `.awb` + unencrypted HCA) and portrait format (`.funi` Union bundles with `FMDL` v2, `FSKL`, `FMOT`, `GIM`).
- [x] Disassemble and verify 100% of all 542 `.obj` scripts (65 opcodes, 0 unknown, `zz1`/`zz2`/`zz3` 100% exact) + `verify --deep` (31,315 GIMs, 11,501 audio streams, 2 `.pmf`, 171 `.funi`) + `scene-smoke` + `dump-translations`/`verify-translations` (499/542 templates, 16,359 entries).
- [ ] Document PS3 `GPDA64BY` / big-endian deltas if PS3 version (`BLJS-10105`) is inspected in a future milestone.
