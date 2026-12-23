# Cybernoids Live2D 1.x Format (`.moc`, `.mtn`, `hit*.txt`)

*Oreimo Portable* (Jan 2011) was the **first commercial video game to ship Live2D**, built on early **Cybernoids Live2D 1.x** (pre-Cubism 3). Because modern Live2D Cubism 4/5 SDKs do not load legacy `.moc` binaries and Cubism 2.1 SDK is closed-source, OpenGuyzware will implement a **clean-room `ogw-live2d` runtime**.

## Observed Assets in Oreimo 1 & Oreimo 2 (`live2d`)

| Game | `.moc` Models | `.mtn` Motions | Hit/Meta `.txt` | Textures |
| :--- | :---: | :---: | :---: | :--- |
| **Oreimo 1** (`ULJS-00358`) | 11 (e.g. `ayase_seifuku.moc`) | 201 (e.g. `idle_01.mtn`) | 22 (`hit00.txt`…) | `.gim` texture atlases |
| **Oreimo 2 D1** (`NPJH-50568`) | 13 | 689 (e.g. `active_0.mtn`) | 22 | `.gim` texture atlases |
| **Oreimo 2 D2** (`NPJH-50569`) | 24 | 381 (e.g. `AY_IDLE01.mtn`) | 22 | `.gim` texture atlases |

## Format Overview

1. **`.moc` (Binary Model Rig)**:
   - Big-endian binary object graph starting with `moc` signature + format version byte (`0x06`–`0x0B` in Cubism 1.x–2.x; exact PSP Oreimo version to be verified in M4).
   - Encodes:
     - Canvas dimensions & parameter definitions (`PARAM_ANGLE_X`, `PARAM_EYE_L_OPEN`, `PARAM_MOUTH_OPEN_Y`, etc.) with min/default/max ranges.
     - Hierarchical **Deformer Tree**:
       - **Rotation Deformers** (`BDRotation`): origin, scale, angle interpolated across bound parameter pivots.
       - **Warp / Curved Surface Deformers** (`BDBoxGrid`): control-point grids evaluated via bilinear/Bezier interpolation.
     - **Drawables / Art Meshes** (`DDTexture`): texture index, triangle index list, UV coordinates, per-pivot vertex arrays, opacity, draw order, and blend mode.
2. **`.mtn` (Text Motion Curves)**:
   - Human-readable ASCII keyframe files (`# Live2D Animator Motion Data`, `$fps=30`, `$fadein=...`, `PARAM_NAME=v0,v1,v2,...`).
   - Supports looping idle motions, one-shot gesture motions, and cross-fade blending between active motions.
3. **`hit*.txt` (Hitbox / Interaction Metadata)**:
   - Plain-text definitions mapping touch/gaze hit regions or model bindings for O.I.S. interactions.

## HiDPI Advantage

Because `.moc` drawables are triangle meshes textured from `.gim` atlases, OpenGuyzware evaluates the deformer hierarchy in floating-point and rasterizes at **native display resolution (1080p/4K/mobile retina)** rather than downsampling to `480×272`.
