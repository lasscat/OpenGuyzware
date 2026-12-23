# Script Bytecode (`.obj`) & Virtual Machine

Scenario logic, dialogue, choices, character animation cues, camera pans, BGM/SE/voice triggers, and branch flags live inside compiled `.obj` bytecode files packed under `script/` inside `resource.dat` / `INSDIR/RES.DAT`.

## Script Pairing Across Engine Versions

Every scenario script is paired with a companion data/voice table:

| Engine Gen | Script Entry Example | Companion Entry Example | Script Count |
| :--- | :--- | :--- | :---: |
| **Gen 1.1** (*Toradora*) | `STARTPOINT.obj.gz` | `STARTPOINT.dat.gz` | 363 |
| **Gen 2.0** (*Oreimo 1*) | `AASTARTPOINT.obj.gz` | `AASTARTPOINT.dat.gz` | 300 |
| **Gen 2.1** (*Oreimo 2 D1*) | `000scriptAASTARTPOINT.obj.gz` | `001voicepack.gz` | 300 |
| **Gen 2.1** (*Oreimo 2 D2*) | `000script_AASTARTPOINT.obj.gz` | `001voicepack.gz` | 269 |

The Gen 2.1 filename `001voicepack.gz` confirms the companion `.dat.gz` archive serves as the per-script voice cue / resource mapping pack.

## VM Architecture in OpenGuyzware (Milestone 2–3)

Because opcode numbers and argument signatures shift between engine generations (e.g., MotionPortrait commands in Gen 1.x vs. Live2D & O.I.S. Tsukkomi commands in Gen 2.x), OpenGuyzware separates script execution into two stages:

1. **Per-Version Frontend (`OpcodeTable`)**: Decodes raw `.obj` bytecode headers, pointer/label tables, string pools (Shift-JIS in Gen 1, UTF-16LE in Gen 2+), and version-specific opcodes into a **Unified Intermediate Representation (IR)**.
2. **Shared Runtime VM**: Executes the IR deterministically (stack/registers, global flags, save state snapshots, read-text tracking via `zz3.tmp`, and `GameProfile` native hooks for game-specific minigames/UIs).

## Milestone 2 Reverse-Engineering Tasks

- [ ] Document exact `.obj` binary header layout across Gen 1.1, Gen 2.0, and Gen 2.1.
- [ ] Map 100% of opcodes across all 363 Toradora + 300 Oreimo 1 + 569 Oreimo 2 scripts (verified via `ogw-cli verify-scripts` with 0 unknown opcodes).
- [ ] Document `001voicepack.gz` / `<script>.dat.gz` structure.
- [ ] Document inline dialogue control codes (line breaks, ruby/furigana, wait pauses, text color, voice sync).
