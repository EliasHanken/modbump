# modbump

**New Minecraft version out? Move your modded instance to it in one click. Or back to an older one.**

modbump takes a modded Minecraft instance, finds the newest version of every mod on
[Modrinth](https://modrinth.com) for the new Minecraft, and builds the upgraded instance for you,
with your settings, keybinds, servers, worlds, resource packs, shaders and minimap data brought along.
Your old instance is only read, never changed.

Works with **CurseForge**, **Prism Launcher** (and MultiMC), and **any plain folder**: the official
launcher's `.minecraft`, a custom game directory, or a **server**.

![modbump showing a 26.3 instance's mods, checked and ready to move to 26.4.1](docs/check.png)

## Why

Every Minecraft update, the same chore: make a new instance, search for each mod again, find the
right file for the new version, copy `options.txt` and `config/` over, move your worlds and maps…
modbump does all of that, and tells you which mods aren't updated yet.

## What it does

- **Finds your mods on Modrinth** by file fingerprint, so renamed or hand-installed jars work too.
- **Picks the newest version for the new Minecraft** and your loader (Fabric, Quilt, Forge, NeoForge).
  If a mod only has a build for the nearby version (`26.4` when you're moving to `26.4.1`), it
  uses that and tells you. Hotfix releases rarely break mods.
- **Adds required dependencies** the new versions need, and **keeps disabled mods disabled**.
- **Checks every download** against Modrinth's checksum.
- **Creates the new instance for you**, or fills one you made:

  | Where your instance lives | New instance |
  |---|---|
  | Prism Launcher / MultiMC | Created for every loader. Prism downloads Minecraft and the loader on first launch. |
  | CurseForge | Created for Fabric. For Forge/NeoForge/Quilt, make an empty instance in CurseForge first; modbump fills it. |
  | Any folder (`.minecraft`, server, …) | A new folder next to the old one, e.g. `my-server 26.4.1`. The version and loader are read from the mods. |

- **Brings along what you choose:**

  | Option | What's copied |
  |---|---|
  | Settings | `options.txt`, `servers.dat`, `config/`, `server.properties`, schematics, screenshots and everything else not listed here |
  | Worlds | `saves/`, or `world*/` on a server (copied, so the old instance keeps them) |
  | Packs & shaders | `resourcepacks/`, `shaderpacks/` |
  | Map data | Xaero's (`xaero/`, `XaeroWaypoints*`), JourneyMap, VoxelMap |

  Never copied: `mods/` (those come fresh from Modrinth), logs, crash reports, old server jars and
  the launcher's own instance files.

- **Goes backwards too.** Pick any release, say 26.1 for a server that hasn't updated yet, and you get
  each mod's newest build for that version. Worlds stay behind by default when you go back, since
  Minecraft can break a world opened in an older version (turn them on if you have a backup).
- **Shows you everything first.** Check looks things up; nothing is downloaded or copied until you
  press Upgrade.

![After upgrading](docs/upgrade.png)

## Download

Grab the latest build from [Releases](https://github.com/EliasHanken/modbump/releases):

| OS | File |
|---|---|
| Windows | `modbump-windows-x64.zip`: unzip and run `modbump.exe` |
| macOS (Apple Silicon & Intel) | `modbump-macos-universal.zip`: unzip and open `modbump.app` |
| Linux | `modbump-linux-x64.tar.gz` |

The builds aren't code-signed yet, so the first launch needs one extra step:

- **macOS:** right-click `modbump.app` → **Open** → **Open**. Or run
  `xattr -dr com.apple.quarantine modbump.app`.
- **Windows:** on the SmartScreen box, click **More info** → **Run anyway**.

Or build it yourself with [Rust](https://rustup.rs):

```sh
cargo install --git https://github.com/EliasHanken/modbump
```

## Using it

1. Open modbump. CurseForge and Prism instances show up on their own. For anything else, click
   **Add folder** and pick the instance, `.minecraft` or server folder (or a folder full of them).
2. Pick the instance. The newest Minecraft release is filled in; click it to pick any version,
   older ones included (type a snapshot's name to find it).
3. **Check mods** lights up every mod: green is ready, gold uses a nearby build, red has no version
   yet. Hover a slot for details.
4. **Upgrade**, then restart your launcher. The new instance is in your list.

![A server folder: version and loader detected from its mods](docs/folder.png)

### Command line

Running `modbump` with no arguments opens the window. For terminal people:

```console
$ modbump list
CurseForge
  Survival 26.3                  Fabric 26.3            15 mods
Prism Launcher
  Skyblock 26.3                  Fabric 26.3            15 mods

$ modbump upgrade "Survival 26.3" --dry-run
From: Survival 26.3 (CurseForge, Fabric 26.3)
To:   a new CurseForge instance "Survival 26.4.1" (modbump creates it) (Fabric 26.4.1)

Mods:
  ✓ Distant Horizons (disabled) → DistantHorizons-3.4.1-26.4-fabric-neoforge.jar.disabled  (built for 26.4, should work)
  ✓ Fabric API → fabric-api-0.170.0+26.4.1.jar
  ✓ Iris Shaders → iris-fabric-1.12.5+mc26.4.1.jar
  ✓ Sodium → sodium-fabric-0.9.4+mc26.4.jar
  …
Will copy from the old instance:
  settings  133 files, 465 KB
  worlds    39 files, 15 MB
  packs     54 files, 51 MB
  maps      1981 files, 133 MB

$ modbump upgrade ~/servers/smp            # any folder, by path
Detecting "smp" from its mods…
From: smp (Folder, Fabric 26.3)
To:   a new folder "smp 26.4.1" next to the old one (Fabric 26.4.1)
```

```
modbump upgrade <NAME or PATH> [--to <VERSION>] [--target <NAME or PATH>] [--dry-run] [-y]
                               [--from-version <VERSION>] [--loader fabric|quilt|forge|neoforge]
                               [--no-settings] [--no-worlds] [--no-packs] [--no-maps] [--worlds]
```

| Flag | |
|---|---|
| `--to 26.4.1` | Minecraft version to move to (default: newest release). Older versions work too. |
| `--target <NAME or PATH>` | Fill this instance or folder instead of finding or creating one |
| `--from-version`, `--loader` | For plain folders whose mods aren't on Modrinth |
| `--dry-run` | Show the plan and stop |
| `-y`, `--yes` | Don't ask for confirmation |
| `--no-settings` / `--no-worlds` / `--no-packs` / `--no-maps` | Leave that part behind |
| `--worlds` | Copy worlds even when going back to an older version |
| `--dir <PATH>` | Also look here (repeatable) |

## Good to know

- **Mods not on Modrinth** (CurseForge-only or custom jars) are listed so you can move them yourself.
- **CurseForge calls the mods "unmanaged"**, because they came from Modrinth. They work normally;
  next update, run modbump again.
- **Servers:** modbump moves mods, configs and the world. Put the new server jar in yourself
  (e.g. the Fabric server launcher for the new version).
- **Existing files:** if the new instance has never been played, your old settings replace its
  defaults. If you've already played it, modbump only adds what's missing and never overwrites.
- **Worlds are upgraded by Minecraft** when you open them in the new version. Your originals stay
  in the old instance, so you always have a backup.

## How it works

1. Hashes every jar in `mods/` and asks Modrinth which projects they are (`POST /v2/version_files`).
2. Asks for the newest version of each for your loader and the new Minecraft
   (`POST /v2/version_files/update`), falling back to the nearby version.
3. Resolves required dependencies, downloads, and checks sha1s.
4. Creates the instance in the launcher's own format: Prism's `instance.cfg` + `mmc-pack.json` (loader
   versions from [Prism's metadata](https://meta.prismlauncher.org)), or CurseForge's
   `minecraftinstance.json` (loader profile from [Fabric Meta](https://meta.fabricmc.net)).

## Contributing

Issues and pull requests welcome, especially the Modrinth App and ATLauncher, Forge/NeoForge
instance creation for CurseForge, and updating resource packs and shaders through Modrinth too.

## License

MIT. Fonts: [Chakra Petch](https://github.com/m4rc1e/Chakra-Petch) and
[IBM Plex Sans](https://github.com/IBM/plex), both under the SIL Open Font License (see
`assets/fonts`). Not affiliated with CurseForge, Overwolf, Prism Launcher, Modrinth or Mojang.
