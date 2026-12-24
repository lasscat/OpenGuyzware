# Global Script Tables (`zz1.tmp`, `zz2.tmp`, `zz3.tmp`)

Every verified Guyzware PSP game stores three binary index files inside `first.dat/script` (or `first.dat/script.dat`): **`zz1.tmp`**, **`zz2.tmp`**, and **`zz3.tmp`**. Both their binary record layouts and their runtime semantics are **100% identical across Gen 1.1 (2009), Gen 2.0 (2011), and Gen 2.1 (2012)**—verified with 0 mismatches across all 1,232 scripts, 404 choice prompts, and 73,277 dialogue lines by `ogw-cli verify-scripts`.

All integers are **32-bit unsigned little-endian (`u32`)**. Script IDs (`script_id`) are **0-based indices into `first.dat/text/scriptname.txt(.gz)`**.

---

## `zz1.tmp` — Per-Script Instruction Count Table (`4 + count * 4` bytes)

```text
Offset  Size        Type          Field
0x00    4           u32           script_count   Exact count of .obj.gz scripts on disc
0x04    count * 4   [u32; count]  insn_counts    Exact ObjHeader::instruction_count for script_id 0..count
```

### Verified Measurements (100% Exact Match)
- **Toradora (`ULJS-00186`)**: `count = 363` (`1,456` bytes), `zz1[0] = 2447` (`STARTPOINT`), `zz1[1] = 234` (`_0000ESS1`), 0/363 mismatches.
- **Ookami Kakushi (`ULJM-05413`)**: `count = 176` (`708` bytes), `zz1[0]` = `A_AA01A`, `zz1[175]` = `StartPoint`, 0/176 mismatches.
- **Oreimo 1 (`ULJS-00358`)**: `count = 300` (`1,204` bytes), `zz1[0] = 1482` (`AASTARTPOINT`), `zz1[1] = 251` (`AKYO_0000A`), 0/300 mismatches.
- **Haganai Portable (`ULJS-00459`)**: `count = 674` (`2,700` bytes), 0/674 mismatches.
- **Oreimo 2 Disc 1 (`NPJH-50568`)**: `count = 300` (`1,204` bytes), `zz1[0] = 1752` (`AASTARTPOINT`), `zz1[1] = 251` (`AKYO_0000A`), 0/300 mismatches.
- **Oreimo 2 Disc 2 (`NPJH-50569`)**: `count = 269` (`1,080` bytes), `zz1[0] = 617` (`_AASTARTPOINT`), `zz1[1] = 1128` (`_AKYO_0000A`), 0/269 mismatches.
- **Henneko (`ULJM-06305`)**: `count = 322` (`1,292` bytes), `zz1[0]` = `A_K00_prologue`, 0/322 mismatches.

---

## `zz2.tmp` — Global Choice Prompt Index (`4 + count * 12` bytes)

```text
Offset  Size         Type            Field
0x00    4            u32             record_count
0x04    count * 12   [(u32,u32,u32)] records   (script_id, insn_index, slot_count)
```

Each record indexes a player choice instruction in exact `(script_id, insn_index)` order across the disc—covering **standard choices (`OP 103` `CHOICE`)** and **Oreimo O.I.S. choices (`OP 1301` `OIS_CHOICE`)**:
- For `OP 103`, `slot_count` equals the choice's `option_count`.
- For `OP 1301` (`OIS_CHOICE`), `slot_count` is always `3` (up to 2 interactive options plus the timeout/silence fall-through branch).
- The record's 0-based index is used by `ScriptVm` to track visited choice options across playthroughs.

### Verified Measurements (100% Exact Position Match)
- **Toradora**: `68` records (`68` `OP 103`).
- **Ookami Kakushi**: `76` records (**all `76` `OP 101`**).
- **Oreimo 1**: `126` records (`126` `OP 1301`).
- **Haganai Portable**: `95` records (`1,144` bytes; all `95` `OP 103`, slot counts `2..154`).
- **Oreimo 2 Disc 1**: `147` records (`21` `OP 103` + `126` `OP 1301`).
- **Oreimo 2 Disc 2**: `63` records (`2` `OP 103` + `61` `OP 1301`).
- **Henneko**: `241` records (**`159` `OP 101` + `52` `OP 1006` + `30` `OP 1008`**).

---

## `zz3.tmp` — Global Read-Text / Dialogue Message Index (`4 + count * 8` bytes)

```text
Offset  Size        Type         Field
0x00    4           u32          record_count
0x04    count * 8   [(u32, u32)] records   (script_id, insn_index)
```

Each pair `(script_id, insn_index)` maps 1-to-1 to every **`OP 100` (`MSG`)** dialogue instruction across the entire disc in exact ascending `(script_id, insn_index)` order. The record index serves as the persistent global bit index for read-text skip tracking (`VmState::read_messages`).

### Verified Measurements (100% Exact Match)
- **Toradora**: `17,600` records (`140,804` bytes) == `17,600` `OP 100` instructions.
- **Ookami Kakushi**: `34,413` records == `34,413` `OP 100` instructions.
- **Oreimo 1**: `18,458` records (`147,668` bytes) == `18,458` `OP 100` instructions.
- **Haganai Portable**: `21,096` records (`168,772` bytes) == `21,096` `OP 100` instructions.
- **Oreimo 2 Disc 1**: `18,556` records (`148,452` bytes) == `18,556` `OP 100` instructions.
- **Oreimo 2 Disc 2**: `18,663` records (`149,308` bytes) == `18,663` `OP 100` instructions.
- **Henneko**: `20,566` records == `20,566` `OP 100` instructions.
