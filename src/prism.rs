//! Prism Launcher (and MultiMC) instances: a folder with instance.cfg, mmc-pack.json and the game
//! files in minecraft/ (or .minecraft/).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::instance::{Instance, Kind, Loader, Meta, dir_name, folder_name};
use crate::modrinth::Client;

pub const INSTANCE_CFG: &str = "instance.cfg";
const PACK: &str = "mmc-pack.json";
const META: &str = "https://meta.prismlauncher.org/v1";

const MINECRAFT: &str = "net.minecraft";
const INTERMEDIARY: &str = "net.fabricmc.intermediary";

fn loader_uid(loader: Loader) -> Option<&'static str> {
    Some(match loader {
        Loader::Fabric => "net.fabricmc.fabric-loader",
        Loader::Quilt => "org.quiltmc.quilt-loader",
        Loader::Forge => "net.minecraftforge",
        Loader::NeoForge => "net.neoforged",
        Loader::Vanilla | Loader::Unknown => return None,
    })
}

fn loader_from_uid(uid: &str) -> Option<Loader> {
    [Loader::Fabric, Loader::Quilt, Loader::Forge, Loader::NeoForge]
        .into_iter()
        .find(|l| loader_uid(*l) == Some(uid))
}

/// Prism's instances folders on this machine (normal install, Flatpak, and a custom InstanceDir).
pub fn default_dirs() -> Vec<PathBuf> {
    let mut data_dirs = Vec::new();
    if let Some(d) = dirs::data_dir() {
        data_dirs.push(d.join("PrismLauncher"));
    }
    if let Some(home) = dirs::home_dir() {
        data_dirs.push(home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"));
    }
    let mut out = Vec::new();
    for data in data_dirs {
        let custom = fs::read_to_string(data.join("prismlauncher.cfg"))
            .ok()
            .and_then(|cfg| cfg_get(&cfg, "InstanceDir"))
            .filter(|s| !s.is_empty());
        let dir = match custom {
            Some(c) if Path::new(&c).is_absolute() => PathBuf::from(c),
            Some(c) => data.join(c),
            None => data.join("instances"),
        };
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
    }
    out
}

/// Read `key=value` from an instance.cfg / prismlauncher.cfg (Qt INI).
fn cfg_get(cfg: &str, key: &str) -> Option<String> {
    cfg.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| unquote(v.trim()))
    })
}

fn unquote(v: &str) -> String {
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v[1..v.len() - 1].replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        v.to_owned()
    }
}

fn quote_if_needed(v: &str) -> String {
    if v.contains([',', ';', '"', '=', '\\']) || v.starts_with(' ') || v.ends_with(' ') {
        format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        v.to_owned()
    }
}

fn game_dir_of(dir: &Path) -> PathBuf {
    for name in ["minecraft", ".minecraft"] {
        if dir.join(name).is_dir() {
            return dir.join(name);
        }
    }
    dir.join("minecraft")
}

pub fn load(dir: &Path) -> Result<Instance> {
    let cfg = fs::read_to_string(dir.join(INSTANCE_CFG)).context("reading instance.cfg")?;
    let pack: Value = fs::read_to_string(dir.join(PACK))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let components = pack["components"].as_array().cloned().unwrap_or_default();
    let version_of = |uid: &str| {
        components
            .iter()
            .find(|c| c["uid"] == uid)
            .and_then(|c| c["version"].as_str().or(c["cachedVersion"].as_str()))
            .map(str::to_owned)
    };
    let game_version = version_of(MINECRAFT).unwrap_or_default();
    let loader = components
        .iter()
        .filter_map(|c| c["uid"].as_str().and_then(loader_from_uid))
        .next()
        .unwrap_or(Loader::Vanilla);
    let played = cfg_get(&cfg, "totalTimePlayed").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0) > 0
        || cfg_get(&cfg, "lastLaunchTime").and_then(|t| t.parse::<u64>().ok()).unwrap_or(0) > 0;
    Ok(Instance {
        kind: Kind::Prism,
        dir: dir.to_owned(),
        game_dir: game_dir_of(dir),
        name: cfg_get(&cfg, "name").filter(|n| !n.is_empty()).unwrap_or_else(|| dir_name(dir)),
        game_version,
        loader,
        played,
        meta: Meta::Prism { cfg },
    })
}

/// Newest loader version for this Minecraft version, from Prism's own metadata.
fn loader_version(client: &Client, uid: &str, game_version: &str) -> Result<String> {
    let index = client.get_json(&format!("{META}/{uid}/index.json"))?;
    let versions = index["versions"].as_array().context("bad Prism metadata")?;
    let for_mc = |v: &&Value| {
        v["requires"].as_array().is_some_and(|r| {
            r.iter().any(|req| req["uid"] == MINECRAFT && req["equals"] == game_version)
        })
    };
    // Forge and NeoForge are built per Minecraft version; Fabric and Quilt loaders work across versions.
    let candidates: Vec<&Value> = if matches!(uid, "net.minecraftforge" | "net.neoforged") {
        versions.iter().filter(for_mc).collect()
    } else {
        versions.iter().collect()
    };
    candidates
        .iter()
        .find(|v| v["recommended"] == true)
        .or(candidates.first())
        .and_then(|v| v["version"].as_str())
        .map(str::to_owned)
        .with_context(|| format!("{uid} has no version for Minecraft {game_version} yet"))
}

/// Create a new Prism instance next to `template` for `game_version`, same loader, newest loader
/// version. Prism downloads Minecraft and the loader itself on first launch.
pub fn create(client: &Client, template: &Instance, name: &str, game_version: &str) -> Result<Instance> {
    let Meta::Prism { cfg, .. } = &template.meta else {
        bail!("\"{}\" isn't a Prism instance", template.name);
    };
    let dir = template.dir.parent().context("instance has no parent folder")?.join(folder_name(name));
    if dir.exists() {
        bail!("{} already exists", dir.display());
    }

    let mut components = vec![json!({ "uid": MINECRAFT, "version": game_version, "important": true })];
    if let Some(uid) = loader_uid(template.loader) {
        if matches!(template.loader, Loader::Fabric | Loader::Quilt) {
            components.push(json!({ "uid": INTERMEDIARY, "version": game_version, "dependencyOnly": true }));
        }
        components.push(json!({ "uid": uid, "version": loader_version(client, uid, game_version)? }));
    }
    let pack = json!({ "components": components, "formatVersion": 1 });

    // Same settings as the old instance (memory, Java args, icon...), minus play stats and modpack links.
    const DROP: &[&str] = &["name", "totalTimePlayed", "lastTimePlayed", "lastLaunchTime", "JoinServerOnLaunch"];
    let mut lines: Vec<String> = cfg
        .lines()
        .filter(|l| {
            let key = l.split_once('=').map(|(k, _)| k.trim()).unwrap_or("");
            !DROP.contains(&key) && !key.starts_with("ManagedPack")
        })
        .map(str::to_owned)
        .collect();
    let name_line = format!("name={}", quote_if_needed(name));
    match lines.iter().position(|l| l.trim() == "[General]") {
        Some(i) => lines.insert(i + 1, name_line),
        None => lines.insert(0, name_line),
    }

    let game_dir = dir.join(template.game_dir.file_name().unwrap_or("minecraft".as_ref()));
    fs::create_dir_all(game_dir.join("mods"))?;
    fs::write(dir.join(INSTANCE_CFG), lines.join("\n") + "\n")?;
    fs::write(dir.join(PACK), serde_json::to_string_pretty(&pack)?)?;
    load(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_values() {
        let cfg = "[General]\nInstanceType=OneSix\nname=\"Survival, Modded\"\ntotalTimePlayed=120\n";
        assert_eq!(cfg_get(cfg, "name").as_deref(), Some("Survival, Modded"));
        assert_eq!(cfg_get(cfg, "totalTimePlayed").as_deref(), Some("120"));
        assert_eq!(quote_if_needed("Survival, Modded"), "\"Survival, Modded\"");
        assert_eq!(quote_if_needed("Survival 26.4.1"), "Survival 26.4.1");
    }

    #[test]
    fn loads_instance() {
        let dir = std::env::temp_dir().join(format!("modbump-prism-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".minecraft/mods")).unwrap();
        fs::write(dir.join(INSTANCE_CFG), "[General]\nname=Test 26.3\n").unwrap();
        fs::write(
            dir.join(PACK),
            r#"{"components":[{"uid":"net.minecraft","version":"26.3"},{"uid":"net.neoforged","version":"26.3.10"}],"formatVersion":1}"#,
        )
        .unwrap();
        let i = load(&dir).unwrap();
        assert_eq!((i.name.as_str(), i.game_version.as_str(), i.loader), ("Test 26.3", "26.3", Loader::NeoForge));
        assert_eq!(i.game_dir, dir.join(".minecraft"));
        assert!(!i.played);
        let _ = fs::remove_dir_all(&dir);
    }
}
