//! CurseForge instances: folders with a minecraftinstance.json.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::instance::{Instance, Kind, Loader, Meta, dir_name, folder_name};
use crate::modrinth::Client;

pub const INSTANCE_FILE: &str = "minecraftinstance.json";

/// Where CurseForge keeps instances by default on this OS.
pub fn default_dirs() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(docs) = dirs::document_dir() {
        candidates.push(docs.join("curseforge/minecraft/Instances"));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("curseforge/minecraft/Instances"));
    }
    candidates.dedup();
    candidates.into_iter().filter(|p| p.is_dir()).collect()
}

fn loader_from_name(name: &str) -> Loader {
    match name.split('-').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "fabric" => Loader::Fabric,
        "quilt" => Loader::Quilt,
        "forge" => Loader::Forge,
        "neoforge" => Loader::NeoForge,
        _ => Loader::Vanilla,
    }
}

pub fn load(dir: &Path) -> Result<Instance> {
    let path = dir.join(INSTANCE_FILE);
    let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let raw: Value = serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    let name = raw["name"].as_str().map(str::to_owned).unwrap_or_else(|| dir_name(dir));
    let game_version = raw["gameVersion"].as_str().unwrap_or_default().to_owned();
    let loader = raw["baseModLoader"]["name"].as_str().map(loader_from_name).unwrap_or(Loader::Vanilla);
    let played = raw["playedCount"].as_u64().unwrap_or(0) > 0;
    Ok(Instance {
        kind: Kind::CurseForge,
        dir: dir.to_owned(),
        game_dir: dir.to_owned(),
        name,
        game_version,
        loader,
        played,
        meta: Meta::CurseForge(raw),
    })
}

/// Whether modbump can create a new CurseForge instance for this loader by itself.
pub fn can_create(loader: Loader) -> bool {
    matches!(loader, Loader::Fabric)
}

/// Create a new CurseForge instance next to `template`, for `game_version`, with the newest
/// stable loader. Only Fabric: its install profile is published by Fabric and is what
/// CurseForge stores.
pub fn create(client: &Client, template: &Instance, name: &str, game_version: &str) -> Result<Instance> {
    if !can_create(template.loader) {
        bail!(
            "modbump can't create CurseForge {} instances yet. Create an empty {} {} instance named \"{}\" in CurseForge, then run modbump again and it will fill that one.",
            template.loader, template.loader, game_version, name
        );
    }
    let Meta::CurseForge(template_raw) = &template.meta else {
        bail!("\"{}\" isn't a CurseForge instance", template.name);
    };
    let instances_dir = template.dir.parent().context("instance has no parent folder")?;
    let dir = instances_dir.join(folder_name(name));
    if dir.exists() {
        bail!("{} already exists", dir.display());
    }

    let loaders = client.get_json(&format!("https://meta.fabricmc.net/v2/versions/loader/{game_version}"))?;
    let loader_version = loaders
        .as_array()
        .and_then(|a| a.iter().find(|l| l["loader"]["stable"].as_bool() == Some(true)).or(a.first()))
        .and_then(|l| l["loader"]["version"].as_str())
        .with_context(|| format!("Fabric has no loader for Minecraft {game_version} yet"))?
        .to_owned();
    let profile = client.get_text(&format!(
        "https://meta.fabricmc.net/v2/versions/loader/{game_version}/{loader_version}/profile/json"
    ))?;
    let _: Value = serde_json::from_str(&profile).context("Fabric returned a bad install profile")?;

    let mut raw = template_raw.clone();
    let mut install_path = dir.to_string_lossy().into_owned();
    install_path.push(std::path::MAIN_SEPARATOR);
    for (k, v) in [
        ("name", json!(name)),
        ("installPath", json!(install_path)),
        ("gameVersion", json!(game_version)),
        ("guid", json!(uuid::Uuid::new_v4().to_string())),
        ("installDate", json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true))),
        ("installedAddons", json!([])),
        ("cachedScans", json!([])),
        ("installedModpack", Value::Null),
        ("manifest", Value::Null),
        ("modpackOverrides", json!([])),
        ("projectID", json!(0)),
        ("fileID", json!(0)),
        ("playedCount", json!(0)),
        ("timePlayed", json!(0)),
        ("lastPlayed", json!("0001-01-01T00:00:00")),
        ("wasNameManuallyChanged", json!(false)),
    ] {
        raw[k] = v;
    }
    let jar = format!("fabric-loader-{loader_version}.jar");
    raw["baseModLoader"] = json!({
        "forgeVersion": loader_version,
        "name": format!("fabric-{loader_version}-{game_version}"),
        "type": 4,
        "downloadUrl": format!("https://fabricmc.forgecdn.net/net/fabricmc/fabric-loader/{loader_version}/{jar}"),
        "filename": jar,
        "installMethod": 4,
        "latest": true,
        "recommended": true,
        "versionJson": profile,
        "librariesInstallLocation": format!("{{0}}libraries/net/fabricmc/fabric-loader/{loader_version}"),
        "minecraftVersion": game_version,
    });

    fs::create_dir_all(dir.join("mods"))?;
    fs::write(dir.join(INSTANCE_FILE), serde_json::to_string_pretty(&raw)?)?;
    load(&dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_names() {
        assert_eq!(loader_from_name("fabric-0.20.1-26.3"), Loader::Fabric);
        assert_eq!(loader_from_name("neoforge-21.4.1"), Loader::NeoForge);
        assert_eq!(loader_from_name("forge-54.0.1"), Loader::Forge);
    }
}
