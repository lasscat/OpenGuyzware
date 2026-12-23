# Suzumiya Haruhi no Yakusoku (涼宮ハルヒの約束)

- **Platform**: PlayStation Portable (PSP)
- **Release Date**: December 27, 2007 (Japan)
- **Publisher / Developer**: Bandai Namco Games / Guyzware
- **Known Game IDs**: `ULJS-00124` (Standard), `ULJS-00123` (Super Premium Box)
- **Engine Generation**: **Gen 1.0** *(earliest PSP Guyzware release)*
- **Fingerprint Status**: **Pending** — awaiting `ogw-cli fingerprint` run from a personal UMD dump.

## Known Technical Features

- **Portrait System**: **MotionPortrait** via the `S.O.S.` (*Seamless Operation System*) — first PSP game to feature MotionPortrait facial animation.
- **Game-Specific Subsystems**:
  - `S.O.S.` interactive dialogue with live tension/mood meter and timed choices.
  - School Festival day/map navigation.
  - Built-in minigames (*The Day of Sagittarius III*, *Mikuru* photography/minigame modes).

## Verification Checklist (Once Dumped Locally)

- [ ] Run `ogw-cli fingerprint` and update `docs/engine-versions.md` with exact Gen 1.0 layout.
- [ ] Verify whether archive format is GPDA v1 (`resource.dat` + `first.dat`) or an earlier container.
- [ ] Verify MotionPortrait asset extensions (`.fmdl`/`.fgeo2`/`.fskl`/`.fmot`/`.aim`) vs. Toradora Gen 1.1.
- [ ] Verify CRI audio format (`AFS` / `ADX` / `AHX`) and `zz1/2/3.tmp` schema.
