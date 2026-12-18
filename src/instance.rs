//! Reading and creating CurseForge instances (folders with a minecraftinstance.json).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};

use crate::modrinth::Client;

pub const INSTANCE_FILE: &str = "minecraftinstance.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loader {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    Vanilla,
}

impl Loader {
    fn from_cf_name(name: &str) -> Self {
        match name.split('-').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "fabric" => Loader::Fabric,
            "quilt" => Loader::Quilt,
            "forge" => Loader::Forge,
            "neoforge" => Loader::NeoForge,
            _ => Loader::Vanilla,
        }
    }

    /// Loader id as Modrinth spells it.
    pub fn modrinth(self) -> &'static str {
        match self {
            Loader::Fabric => "fabric",
            Loader::Quilt => "quilt",
            Loader::Forge => "forge",
            Loader::NeoForge => "neoforge",
            Loader::Vanilla => "minecraft",
        }
    }

    /// Whether modbump can create a new CurseForge instance for this loader by itself.
    pub fn can_create(self) -> bool {
        matches!(self, Loader::Fabric)
    }
}

impl std::fmt::Display for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            Loader::Fabric => "Fabric",
            Loader::Quilt => "Quilt",
            Loader::Forge => "Forge",
            Loader::NeoForge => "NeoForge",
            Loader::Vanilla => "Vanilla",
        };
        f.write_str(s)
    }
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub dir: PathBuf,
    pub name: String,
    pub game_version: String,
    pub loader: Loader,
    pub played_count: u64,
    raw: Value,
}

impl Instance {
    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join(INSTANCE_FILE);
        let text = fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        let raw: Value = serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        let name = raw["name"].as_str().map(str::to_owned).unwrap_or_else(|| {
            dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
        });
        let game_version = raw["gameVersion"].as_str().unwrap_or_default().to_owned();
        let loader = raw["baseModLoader"]["name"]
            .as_str()
            .map(Loader::from_cf_name)
            .unwrap_or(Loader::Vanilla);
        let played_count = raw["playedCount"].as_u64().unwrap_or(0);
        Ok(Self { dir: dir.to_owned(), name, game_version, loader, played_count, raw })
    }

    /// An instance that doesn't exist yet (for previews).
    pub fn planned(dir: PathBuf, name: &str, game_version: &str, loader: Loader) -> Self {
        Self { dir, name: name.to_owned(), game_version: game_version.to_owned(), loader, played_count: 0, raw: Value::Null }
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.dir.join("mods")
    }
}

/// Where CurseForge keeps instances by default on this OS.
pub fn default_instances_dir() -> Option<PathBuf> {
    let candidates: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec![dirs::document_dir()?.join("curseforge/minecraft/Instances")]
    } else {
        let home = dirs::home_dir()?;
        let mut v = vec![home.join("curseforge/minecraft/Instances")];
        if let Some(docs) = dirs::document_dir() {
            v.push(docs.join("curseforge/minecraft/Instances"));
        }
        v
    };
    candidates.into_iter().find(|p| p.is_dir())
}

pub fn list_instances(instances_dir: &Path) -> Result<Vec<Instance>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(instances_dir).with_context(|| format!("reading {}", instances_dir.display()))? {
        let dir = entry?.path();
        if dir.join(INSTANCE_FILE).is_file() {
            match Instance::load(&dir) {
                Ok(i) => out.push(i),
                Err(e) => eprintln!("skipping {}: {e:#}", dir.display()),
            }
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(out)
}

/// Name for the upgraded instance: "Survival 26.3" -> "Survival 26.4.1", otherwise "<name> <version>".
pub fn upgraded_name(source: &Instance, target_version: &str) -> String {
    if !source.game_version.is_empty() && source.name.contains(&source.game_version) {
        source.name.replace(&source.game_version, target_version)
    } else {
        format!("{} {}", source.name, target_version)
    }
}

/// Newest release of Minecraft, from Mojang's version manifest.
pub fn latest_minecraft_release(client: &Client) -> Result<String> {
    let manifest = client.get_json("https://piston-meta.mojang.com/mc/game/version_manifest_v2.json")?;
    manifest["latest"]["release"]
        .as_str()
        .map(str::to_owned)
        .context("Mojang's version list has no latest release")
}

/// Create a new CurseForge instance next to `template`, for `game_version`, with the newest
/// stable loader. Only Fabric is supported: its install profile is published by Fabric and is
/// what CurseForge stores.
pub fn create_instance(client: &Client, template: &Instance, name: &str, game_version: &str) -> Result<Instance> {
    if !template.loader.can_create() {
        bail!(
            "modbump can't create {} instances yet. Create an empty {} {} instance named \"{}\" in CurseForge, then run modbump again and it will fill that one.",
            template.loader, template.loader, game_version, name
        );
    }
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
    // Make sure it's valid JSON before we hand it to CurseForge.
    let _: Value = serde_json::from_str(&profile).context("Fabric returned a bad install profile")?;

    let mut raw = template.raw.clone();
    let mut install_path = dir.to_string_lossy().into_owned();
    install_path.push(std::path::MAIN_SEPARATOR);
    let set = |raw: &mut Value, k: &str, v: Value| raw[k] = v;
    set(&mut raw, "name", json!(name));
    set(&mut raw, "installPath", json!(install_path));
    set(&mut raw, "gameVersion", json!(game_version));
    set(&mut raw, "guid", json!(uuid::Uuid::new_v4().to_string()));
    set(&mut raw, "installDate", json!(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)));
    set(&mut raw, "installedAddons", json!([]));
    set(&mut raw, "cachedScans", json!([]));
    set(&mut raw, "installedModpack", Value::Null);
    set(&mut raw, "manifest", Value::Null);
    set(&mut raw, "modpackOverrides", json!([]));
    set(&mut raw, "projectID", json!(0));
    set(&mut raw, "fileID", json!(0));
    set(&mut raw, "playedCount", json!(0));
    set(&mut raw, "timePlayed", json!(0));
    set(&mut raw, "lastPlayed", json!("0001-01-01T00:00:00"));
    set(&mut raw, "wasNameManuallyChanged", json!(false));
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
    Instance::load(&dir)
}

pub fn folder_name(name: &str) -> String {
    name.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Where an upgrade will go: an existing instance, or a new one modbump will create.
#[derive(Debug, Clone)]
pub struct TargetPlan {
    pub existing: Option<Instance>,
    pub new_name: String,
    /// The existing instance, or a placeholder for the one to be created.
    pub instance: Instance,
}

impl TargetPlan {
    pub fn will_create(&self) -> bool {
        self.existing.is_none()
    }

    /// The real target: the existing instance, or a freshly created one.
    pub fn ensure(&self, client: &Client, source: &Instance) -> Result<Instance> {
        match &self.existing {
            Some(i) => Ok(i.clone()),
            None => create_instance(client, source, &self.new_name, &self.instance.game_version),
        }
    }
}

pub fn plan_target(
    instances: &[Instance],
    source: &Instance,
    game_version: &str,
    explicit: Option<&Instance>,
) -> Result<TargetPlan> {
    let new_name = upgraded_name(source, game_version);
    let existing = match explicit {
        Some(i) => Some(i.clone()),
        None => {
            if game_version == source.game_version {
                bail!("{} is already on Minecraft {game_version}", source.name);
            }
            let mut matches: Vec<&Instance> = instances
                .iter()
                .filter(|i| i.dir != source.dir && i.game_version == game_version && i.loader == source.loader)
                .collect();
            matches.sort_by_key(|i| i.name != new_name);
            matches.first().map(|i| (*i).clone())
        }
    };
    if let Some(e) = &existing {
        if e.dir == source.dir {
            bail!("can't upgrade an instance into itself");
        }
    }
    if existing.is_none() && !source.loader.can_create() {
        bail!(
            "modbump can't create {} instances yet. In CurseForge, create an empty {} {game_version} instance (name it \"{new_name}\"), then try again.",
            source.loader,
            source.loader
        );
    }
    let instance = match &existing {
        Some(i) => i.clone(),
        None => {
            let parent = source.dir.parent().context("instance has no parent folder")?;
            Instance::planned(parent.join(folder_name(&new_name)), &new_name, game_version, source.loader)
        }
    };
    Ok(TargetPlan { existing, new_name, instance })
}

/// Path for display, with the home folder shortened to ~.
pub fn display_path(p: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rest) = p.strip_prefix(&home) {
            return format!("~/{}", rest.display());
        }
    }
    p.display().to_string()
}

pub fn count_mods(i: &Instance) -> usize {
    fs::read_dir(i.mods_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().to_lowercase();
                    n.ends_with(".jar") || n.ends_with(".jar.disabled")
                })
                .count()
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inst(name: &str, version: &str) -> Instance {
        Instance::planned(PathBuf::from(name), name, version, Loader::Fabric)
    }

    #[test]
    fn upgraded_names() {
        assert_eq!(upgraded_name(&inst("Survival 26.3", "26.3"), "26.4.1"), "Survival 26.4.1");
        assert_eq!(upgraded_name(&inst("My Pack", "26.3"), "26.4.1"), "My Pack 26.4.1");
    }

    #[test]
    fn loader_names() {
        assert_eq!(Loader::from_cf_name("fabric-0.20.1-26.3"), Loader::Fabric);
        assert_eq!(Loader::from_cf_name("neoforge-21.4.1"), Loader::NeoForge);
        assert_eq!(Loader::from_cf_name("forge-54.0.1"), Loader::Forge);
    }

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("a/b: c?"), "a_b_ c_");
    }
}
