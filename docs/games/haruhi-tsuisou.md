# Suzumiya Haruhi no Tsuisou (涼宮ハルヒの追想)

- **Platform**: PlayStation Portable (PSP) & PlayStation 3 (PS3)
- **Release Date**: May 12, 2011 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `NPJH-50401` (PSP), `BLJS-10105` (PS3)
- **Engine Generation**: **Gen 2.0b** *(transitional PSP/PS3 multi-platform build)*
- **Fingerprint Status**: **Pending** — awaiting `ogw-cli fingerprint` run from a personal UMD dump.

## Known Technical Features

- **Portrait System**: `S.O.S. II` — sequel to *Haruhi no Yakusoku*'s `S.O.S.` system; awaiting dump verification to confirm MotionPortrait vs. Live2D asset format.
- **Game-Specific Subsystems**:
  - Multi-timeline / time-loop branching (*Disappearance of Haruhi Suzumiya* direct sequel) with bookmarking and Phase-Jump flowchart.
  - PSP ↔ PS3 cross-save compatibility.

## Verification Checklist (Once Dumped Locally)

- [ ] Run `ogw-cli fingerprint` on PSP dump (and PS3 dump if owned).
- [ ] Determine whether `INSDIR/RES.DAT` or `USRDIR/resource.dat` is used.
- [ ] Determine audio middleware (`AFS`/`ADX` vs. `AWB`/`HCA`) and portrait format (`.fmdl` vs. `.moc`).
- [ ] Document PS3 `GPDA64BY` / big-endian deltas if PS3 version is inspected.
