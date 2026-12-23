# MotionPortrait & 3D Character Rig (`.fmdl`, `.fgeo2`, `.fskl`, `.fmot`, `.aim`)

Gen 1 Guyzware PSP titles (*Suzumiya Haruhi no Yakusoku* 2007 and *Toradora! Portable!* 2009) animate portraits using **MotionPortrait** combined with Guyzware's skeleton/body-mesh system.

## Verified Asset Breakdown (*Toradora! Portable!*, `ULJS-00186`)

| Extension / File | Count | Observed Example | Role |
| :--- | :---: | :--- | :--- |
| `.fmdl` | 5,766 | `Ami_Face.fmdl` | Face/body mesh model definitions |
| `.fmot` | 1,478 | `ACT_ATK0.fmot` | Skeletal & facial animation tracks |
| `.fgeo2` | 471 | `1.fgeo2` | Morph/face geometry v2 |
| `.fskl` | 340 | `BASIC.fskl` | Hierarchical bone skeleton |
| `.aim` | 286 | `_0000ESS1.aim` | Scene-specific animation/gaze control |
| `.vol` | 126 | `SIN_0000.wav.vol` | Precomputed voice volume curve for lip-sync |
| `text/mptable.dat.gz` | 1 (GPDA, 8 entries) | — | MotionPortrait character lookup tables |
| `text/aim.res.gz` | 1 (plain text) | `SKL,BASIC` / `HND,HND_L,HandL_GU,...` | Data-driven skeleton & hand/part assembly manifest |
| `text/amm.res.gz` | 1 (plain text) | `CMNT,...` / `SKL,BASIC` / `TEX,...` | Shared resource binding manifest |

## Discovery Note: Plain-Text Rig Manifests!

Inspecting `first.dat/text/aim.res.gz` and `amm.res.gz` in Toradora revealed CSV-like plain-text manifests (`SKL`, `HND`, `TEX`, `CMNT`) that explicitly wire skeletons, hands, face meshes, and textures together. This makes the MotionPortrait/rig pipeline significantly more data-driven than a hardcoded binary blob.

## Reverse-Engineering Strategy (Milestone 5)

1. Parse `aim.res`, `amm.res`, and `mptable.dat` (nested GPDA).
2. Capture live portrait frames in **PPSSPP GE Debugger** to record exact vertex layouts, bone skinning matrices, morph target weights, and texture/UV transforms.
3. Cross-reference loader functions in locally decrypted `EBOOT.BIN` (Ghidra) to document exact binary headers for `.fmdl`, `.fgeo2`, `.fskl`, `.fmot`, `.aim`, and `.vol`.
4. Implement clean-room `ogw-motionportrait` behind OpenGuyzware's unified `PortraitActor` trait.
