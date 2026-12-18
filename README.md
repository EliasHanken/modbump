# modbump

**New Minecraft version out? Move your CurseForge instance to it in one click.**

modbump takes one of your CurseForge instances, finds the newest version of every mod on
[Modrinth](https://modrinth.com) for the new Minecraft, and builds the upgraded instance for you,
with your settings, keybinds, servers, worlds, resource packs, shaders and minimap data copied over.
Your old instance is never touched.

![modbump checking a 26.3 instance before upgrading it to 26.4.1](docs/check.png)

## Why

Every Minecraft update, the same chore: make a new instance, search for each mod again, find the
right file for the new version, copy `options.txt` and `config/` over, move your worlds and maps…
modbump does all of that and tells you which mods aren't updated yet.

## What it does

- **Finds your mods on Modrinth** by file fingerprint, so it works even if you renamed jars or
  installed them by hand.
- **Picks the newest version for the new Minecraft**, for your loader. If a mod only has a build for
  the nearby version (e.g. `26.4` when you're moving to `26.4.1`), it uses that and marks it
  *should work*. Hotfix releases rarely break mods.
- **Adds required dependencies** that the new versions need.
- **Keeps disabled mods disabled.**
- **Checks every download** against Modrinth's checksum.
- **Creates the new CurseForge instance** (Fabric), or fills an empty one you made yourself.
- **Copies what you choose:**

  | Option | What's copied |
  |---|---|
  | Settings & configs | `options.txt`, `servers.dat`, `config/`, schematics, screenshots, everything else not listed below |
  | Worlds | `saves/` (copied, so the old instance keeps them) |
  | Resource packs & shaders | `resourcepacks/`, `shaderpacks/` |
  | Minimap & world map data | Xaero's (`xaero/`, `XaeroWaypoints*`), JourneyMap, VoxelMap |

  Never copied: `mods/` (those come fresh from Modrinth), logs, crash reports and CurseForge's own
  instance file.

- **Shows you everything first.** Nothing is downloaded or copied until you've seen the plan and
  pressed Upgrade.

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

1. Run modbump. It finds your CurseForge `Instances` folder on its own (or use **Change folder…**).
2. Pick the instance you want to upgrade. The newest Minecraft release is filled in for you.
3. Click **Check mods** to see which mods are ready.
4. Click **Upgrade**, then restart CurseForge. The new instance is in your list.

### Command line

Running `modbump` with no arguments opens the window. For terminal people:

```console
$ modbump list
Survival 26.3                  26.3       Fabric    15 mods

$ modbump upgrade "Survival 26.3" --dry-run
From: Survival 26.3 (Fabric 26.3)
To:   Survival 26.4.1 (Fabric 26.4.1), will be created

Mods:
  ✓ Chat Heads → chat_heads-1.3.5-fabric-26.4.jar
  ✓ Distant Horizons (disabled) → DistantHorizons-3.4.1-26.4-fabric-neoforge.jar.disabled  (built for 26.4, should work)
  ✓ Fabric API → fabric-api-0.170.0+26.4.1.jar
  ✓ Iris Shaders → iris-fabric-1.12.5+mc26.4.1.jar
  ✓ Sodium → sodium-fabric-0.9.4+mc26.4.jar
  ✓ Xaero's Minimap → xaerominimap-fabric-26.4-26.6.4.jar  (built for 26.4, should work)
  …
Will copy from the old instance:
  settings  133 files, 465 KB
  worlds    39 files, 15 MB
  packs     54 files, 51 MB
  maps      1981 files, 133 MB
```

```
modbump upgrade <INSTANCE> [--to <VERSION>] [--target <INSTANCE>] [--dry-run] [-y]
                           [--no-settings] [--no-worlds] [--no-packs] [--no-maps]
```

| Flag | |
|---|---|
| `--to 26.4.1` | Minecraft version to move to (default: newest release) |
| `--target "My Pack 26.4.1"` | Fill this existing instance instead of finding or creating one |
| `--dry-run` | Show the plan and stop |
| `-y`, `--yes` | Don't ask for confirmation |
| `--no-settings` / `--no-worlds` / `--no-packs` / `--no-maps` | Skip that part of the copy |
| `--instances-dir <PATH>` | Use another Instances folder |

## Good to know

- **Loaders:** Fabric instances can be created from scratch. For **Forge, NeoForge and Quilt**,
  create an empty instance for the new version in CurseForge first (takes 10 seconds). modbump
  finds it and fills it.
- **Mods not on Modrinth** (CurseForge-only or custom jars) are listed so you can move them yourself.
- **CurseForge calls the mods "unmanaged"**, because they came from Modrinth. They work normally.
  Next update, run modbump again.
- **Existing files:** if the new instance has never been played, your old settings overwrite its
  defaults. If you've already played it, modbump only adds what's missing and never overwrites.
- **Worlds are upgraded by Minecraft** when you open them in the new version. Your originals stay
  in the old instance, so you always have a backup.

## How it works

1. Hashes every jar in the old instance's `mods/` folder and asks Modrinth which projects they are
   (`POST /v2/version_files`).
2. Asks for the newest version of each project for your loader and the new Minecraft version
   (`POST /v2/version_files/update`), falling back to the nearby version (`26.4` for `26.4.1`).
3. Resolves required dependencies, downloads, and checks sha1s.
4. For a new Fabric instance, writes CurseForge's `minecraftinstance.json` using the loader profile
   published by [Fabric Meta](https://meta.fabricmc.net), which is the same data CurseForge stores.

## Contributing

Issues and pull requests welcome, especially Forge/NeoForge instance creation, other launchers
(Prism, Modrinth App, ATLauncher), and updating resource packs and shaders through Modrinth too.

## License

MIT. Not affiliated with CurseForge, Overwolf, Modrinth or Mojang.
