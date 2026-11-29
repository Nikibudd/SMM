# SMM: Scrap Mechanic Mod Manager

Turn Scrap Mechanic mods, code changes and content packs on and off without
ever changing the real game files.

**How it works:** when you press Launch, SMM builds a mirror of the game
folder out of NTFS hardlinks (instant, no extra disk space), puts the files
of your enabled mods in it, and starts `ScrapMechanic.exe` from the mirror.
The Steam install is never written to, so disabling a mod or switching
profiles can't leave the game broken, and Steam updates keep working.

Requires Windows 10 2004 or newer, and the SMM data folder on the same drive
as your Steam library (hardlinks can't cross drives).

## Status

Early development. Proof of concept findings:

- The game loads everything relative to its own folder, so a mirror started
  from `Release\ScrapMechanic.exe` uses the mirror's `Data`, `Survival` etc.
  It logs `NOT Running from steam install dir` but runs normally with Steam
  open and `steam_appid.txt` (`387990`) next to the exe.
- Modded Lua in the mirror runs (tested with a changed log line in
  `terrain_warehouse.lua`), while the Steam install stays untouched.
- `Cache` (compiled shaders etc., ~5 GB) has to be a real, complete copy: the
  game writes into it, and without it shaders fail to load. **Starting the
  game with an incomplete `Cache` makes Steam mark the install as corrupt and
  repair it**, which reverts hand-edited game files. `Logs` is written too,
  and the game creates icon folders under `*/Gui/*Icons`.
- Saves still live in `%APPDATA%\Axolot Games\Scrap Mechanic\User`, shared
  with the unmodded game.
- Lua `print` doesn't reach the game log; `sm.log.info` does.

## Building

```
cargo build --release
```

CI builds with MSVC. Locally the GNU toolchain works too:
`cargo +stable-x86_64-pc-windows-gnu build --release` with MinGW on `PATH`.

## Releases

Every push builds an installer and a portable exe as a workflow artifact.
Merging a PR into `main` publishes a release if its description has a
`Release: patch | minor | major | X.Y.Z` line (see
`.github/pull_request_template.md`).
