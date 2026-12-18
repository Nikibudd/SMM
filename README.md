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
- **The game doesn't read Lua scripts or text files from disk** when they're
  in `Cache\Bundle\core_data.cbo`: an LZ4-compressed bundle with the source
  of ~34,650 data files (all `.lua`, language files like `InterfaceTags.txt`).
  Without that file, the game reads everything from the folder it runs from
  (`Raw cache miss!` in the log) and writes a new bundle. So each instance
  gets its own `Cache\Bundle`, and SMM deletes its `core_data.cbo` whenever
  the mod files change. Tested: modded Lua (alert on world load) and text
  (Play button) both show in game.
- The rest of `Cache` (compiled shaders etc., ~5 GB) is one shared, complete
  copy (junctions from each instance): the game writes into it, and without
  it shaders fail to load. **Starting the game with an incomplete `Cache`
  made Steam mark the install as corrupt and repair it**, which reverts
  hand-edited game files. `Logs` is written too. Checked on game 1.1
  (#3): the game writes nothing else in its folder; files mods save while
  playing (`sm.json.save`) are new files, so they don't touch a link.
- Saves still live in `%APPDATA%\Axolot Games\Scrap Mechanic\User`, shared
  with the unmodded game.
- Lua `print` doesn't reach the game log; `sm.log.info` does (from scripts
  the game actually loads from disk).

## Guarding the real install

A profile's game files are hardlinks to the Steam install: something that
writes *into* one of them (a mod saving onto a file the game ships, a hand
edit in `instances\`) would change Steam's copy. So after every session SMM
checks the real install for files changed while the game ran (about a
second; logged to the profile's `Logs\smm-guard.log`). If it finds some, the
window says which (also `smm status`), with a button for Steam's "Verify
integrity", and from then on builds copy those files into profiles instead
of linking them (`copy-instead.json` in SMM's data folder).

## Game updates

After a game update SMM rebuilds every profile's game copy (the window
notices the new build while it's open). Files that mods saved in the copy
while playing, like a map mod's images, are kept: everything that is neither
a game file nor a mod file waits in `instances\.kept-<profile>` during the
rebuild (also after REBUILD, until the next build). A mod that
replaces whole game files (a `.lua`, a layout) still ships them as they were
when it was made, so it would silently undo the update's changes there. SMM
remembers what each game file a mod replaces looked like (`mods\<id>\base.json`,
recorded on the build the mod was made for, `game_build` in `mod.json`, or on
any build if it names none) and, after an update, shows which of them
changed: in the mod's details, as a red "!" on its row in a profile, and in
`smm mods` / `smm build`. It goes away when the mod is updated (importing a
new version records its files again).

## Patches

Two mods that replace the same whole file clash: only the later one in the
profile's load order works (SMM marks those mods with "!"). Instead, a mod
can ship edits to a game file in `patches\<game path>.patch.json`:

```json
{ "edits": [
    { "append": "dofile( \"$CONTENT_DATA/Scripts/mine.lua\" )" },
    { "find": "function SurvivalGame.client_onUpdate( self, dt )", "after": "\tMine.tick( self )" }
] }
```

- `append` / `prepend` add lines at the end / start; they always fit.
- `find` (must occur exactly once) with `replace`, `before` or `after`.
- Texts are a string or a list of lines; line endings follow the file.

SMM applies the patches of all enabled mods in load order, on top of the
game's file (or of a mod's whole copy of it), every time it builds a
profile, so they also follow game updates. If a `find` doesn't fit (an
earlier mod or a game update changed those lines), the build stops before
anything changes and names the mod, the file and the mods that changed it
first.

`smm bake <mod folder>` writes a mod's patched files (applied to the
installed game) to `<mod folder>\standalone\`, for a download without SMM.

## Mod settings

A mod can declare settings in `mod.json` (`"settings": [...]`: `toggle`,
`number` with `min` / `max` / `step`, `choice` with `options`, `text`;
`advanced` ones sit under a collapsed "Advanced settings", `section` adds a
heading). In a profile, the gear on the mod's row opens its settings page.
Values are stored per profile (only what differs from the defaults), and
when SMM builds the profile it writes all of them to
`Survival\SmmSettings\<id>.json` in the game copy, where the mod reads them
with `sm.json.open( "$SURVIVAL_DATA/SmmSettings/<id>.json" )`. Changes
apply at the next game start. `smm settings <profile> <mod> [key=value...]`
does the same from the command line, and `smm bake` puts the defaults into
the mod's download without SMM.

## Mods that need other mods

A mod lists the mods it needs in `mod.json`:

```json
"depends": [{ "id": "smm-ui", "version": "0.1.0", "url": "https://nikibudd-sm-mods.pages.dev/smm-ui/smm.json" }]
```

`version` is the oldest version that works and `url` the needed mod's feed;
both are optional. Switching the mod on in a profile (or adding it) also
switches on what it needs, placed before it in the load order; a needed mod
that isn't in the library, or is older than `version`, is installed or
updated from its feed (also when the mod itself is installed from a link).
PLAY waits for those downloads. Switching off or removing a mod that others
need asks to switch those off too. A need that still isn't met stops the
build with a message naming it. The profile's mod list shows what each mod
needs (a red mark when something's missing), the library shows it per mod;
`smm enable` / `smm build` do the same, and `smm mods` lists the needs.
SMM versions before 0.8 ignore the field.

## DLL mods

Native mods (a DLL that hooks the game once it's loaded, like FastPhysics or
SM-BetterPaintTool) go in a mod's `files\Release\DLLModules\`, the folder
SM-DLL-Injector and the SM Mod Loader use, so mods made for those work
unchanged: just the `.dll` (and its settings file, if it has one).

In a profile with DLL mods, SMM puts its own small loader into the game copy
as `Release\vcruntime140_1.dll` (source: `loader/smm_loader.c`), with the
game's own copy next to it as `vcruntime140_1_orig.dll`; the loader passes
everything through to it. The game loads it at start, and it loads every
`*.dll` in `Release\DLLModules` (name order) and writes what happened to
`Logs\smm-dll.log` in the profile's folder. Profiles without DLL mods, and
the real game folder, stay as they are. A mod that brings its own
`vcruntime140_1.dll` (e.g. the SM Mod Loader) is used instead of SMM's.
SMM itself never touches the running game: loading the DLLs into it from
outside, as 0.4.0 did, got SMM removed by Windows Defender (#37).

Unlike Lua mods, DLL mods run native code with your user's rights, and a game
update can break them. In multiplayer, what each player needs depends on the
mod (FastPhysics: only the host).

## Images for mods

Game scripts can only write JSON, so a mod that needs a picture made at
runtime (a map of the world it just generated, say) saves an image request
and SMM turns it into a PNG while the game runs. A request is a `.json` file
in a `SmmImages` folder of an instance's content folder, e.g. saved with
`sm.json.save( request, "$SURVIVAL_DATA/SmmImages/map.json" )`:

```json
{ "smm_image": 1, "output": "map.png", "width": 2, "height": 1,
  "encoding": "rgb444-b64", "rows": ["//AA"] }
```

`rows` run top to bottom, 2 base64 characters per pixel (4 bits each of red,
green and blue). An optional `"scale": n` (1 to 8) writes each pixel as an
n x n block, so a zoomed-in image stays crisp instead of blurry. While a game it started runs, SMM checks every second; it writes the PNG next to the
request (the game loads it by its full path, e.g. the texture
`$SURVIVAL_DATA/SmmImages/map.png`) and then writes `map.done.json`; a
request it can't convert gets `map.error.txt` with the reason. JSON files without `smm_image` (a mod's own settings, say) are left alone. A request that
changes later is converted again. The game only loads textures from files
that existed when it started, so a plain request's image shows from the next
start on.

To show it in the same session, add `"slot": true`. When SMM starts the game
it puts placeholder PNGs into `SmmImages\slots` (the game reads a texture's
pixels when it first draws it, but takes its size from the file at start),
and watches for requests for as long as the game runs. It puts the finished
image into a free slot and then writes `map.ready.json`, e.g.
`{ "slot": "slots/slot_4608x3584_0.png", "width": 4608, "height": 3584 }`,
so the mod shows `$SURVIVAL_DATA/SmmImages/` .. `slot`. Poll it with
`sm.json.open` (it fails until the file exists; once read, the game caches
it). Every instance gets 8 slots of 1024x1024; a mod that needs other sizes
asks for them in its `mod.json`:

```json
"image_slots": [{ "count": 2, "width": 4608, "height": 3584 }]
```

An image without a free slot of its size goes into the smallest bigger one
(or the biggest), resized with hard pixel edges, so give its widget the
`width` and `height` from `map.ready.json`. A slot the game has drawn keeps
its texture for the session, so each slot is used once per session and a
request gets one slot per session; use a new request name for a newer image.

For multiplayer, `"b64": true` also writes `map.b64.json`: the image
(unscaled) as a PNG in base64 chunks of 16384 characters,
`{ "width": 2304, "height": 1792, "chunks": [...] }`. A server script can
read it and send the chunks to other players (a terrain map is about 4x
smaller that way than as rows), and their scripts save it as a request with
`"encoding": "png-b64"` and the chunks as `rows` (plus `scale` and `slot` as
usual), which their SMM just unpacks.

## Building

```
cargo build --release
```

CI builds with MSVC. Locally the GNU toolchain works too:
`cargo +stable-x86_64-pc-windows-gnu build --release` with MinGW on `PATH`.

**Dev builds** (#58): every build that isn't made by the release workflow
keeps its data in `%LOCALAPPDATA%\SMM-dev` instead of `%LOCALAPPDATA%\SMM`
and never updates itself, so developing SMM never changes the installed
one. Its first start copies the installed SMM's library and profiles and
links its game Cache copy (no 5 GB copy). It says DEV in the sidebar and
"(dev)" in the title. With [Task](https://taskfile.dev) (`scoop install task`):

| Command | What |
|---|---|
| `task dev` | build the dev SMM (`target\smm-dev.exe`) and start it |
| `task build` | build it without starting |
| `task test` | run the tests |
| `task cli -- <args>` | its command line, e.g. `task cli -- profiles` |
| `task reset-dev` | delete `SMM-dev` (asks first); the next start copies the library and profiles again |

`smm-dev.exe` doesn't block the next build while it runs. Without Task:
`powershell -File tools\dev.ps1 [-Test] [-Run]`. Don't delete `SMM-dev`
with `Remove-Item -Recurse`: its `cache` is a junction to the installed
SMM's cache (`task reset-dev` removes only the link).
`SMM_HOME` still picks any data folder.

## Releases

Every push builds an installer and a portable exe as a workflow artifact.
Merging a PR into `main` publishes a release if its description has a
`Release: patch | minor | major | X.Y.Z` line (see
`.github/pull_request_template.md`).

## Updates

SMM checks the latest release's `latest.json` (made by
`.github/workflows/build.yml`) on start and every 6 hours. When there's a
newer version, **UPDATE TO x.y.z** appears in the sidebar: it downloads the
installer (or, for the portable exe, the new exe), checks its SHA-256, runs
it silently and closes. Open SMM again from the Start menu: setup never
starts SMM, because the game crashes when SMM was started by setup (#23).
The portable exe restarts itself. The first start
after an update shows what changed. Keep `latest.json`'s shape stable:
released copies read it (bump `schema` on breaking changes).

## Mods from a URL

**ADD FROM URL** in the Library (or `smm add-url <url>`) installs a mod
from a link:

- A link to a mod's **zip** installs it once.
- A link to a mod **feed** installs it and keeps it updatable: SMM checks
  the feed on start and on REFRESH, marks the mod "Update: vX" and offers
  **UPDATE TO X** in its details (or `smm update [<mod>]`).

A feed is a small JSON file at a fixed address that the mod's author
updates with every release:

```json
{
  "id": "realistic-engines",
  "name": "Realistic Engines",
  "version": "0.4.2",
  "url": "https://example.pages.dev/realistic-engines-0.4.2-smm.zip",
  "notes": "What changed"
}
```

`id` must be the mod's id (`mod.json`), `url` points at that version's
zip. Only `https://` links are accepted. SMM remembers the feed in
`mods\<id>\source.json`, and keeps it when you import a zip or folder over
the mod (a test build, say), so its updates are still found. If a download
brings native code (DLLs, exes) the installed version didn't have, SMM asks
before installing it.

Versions compare like semver: `0.10.0` is newer than `0.9.3`, and a
release is newer than its pre-releases (`0.2.0` > `0.2.0-beta.2` >
`0.2.0-beta.1`), so a mod's betas update to its final release.
