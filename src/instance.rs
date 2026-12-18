//! Instances from any launcher: CurseForge, Prism Launcher / MultiMC, or a plain folder.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::modrinth::{Client, sha1_hex};
use crate::{curseforge, prism};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Loader {
    Fabric,
    Quilt,
    Forge,
    NeoForge,
    Vanilla,
    /// A plain folder we haven't looked at yet.
    Unknown,
}

impl Loader {
    /// Loader id as Modrinth spells it.
    pub fn modrinth(self) -> &'static str {
        match self {
            Loader::Fabric => "fabric",
            Loader::Quilt => "quilt",
            Loader::Forge => "forge",
            Loader::NeoForge => "neoforge",
            Loader::Vanilla | Loader::Unknown => "minecraft",
        }
    }

    pub fn from_modrinth(s: &str) -> Option<Self> {
        Some(match s {
            "fabric" => Loader::Fabric,
            "quilt" => Loader::Quilt,
            "forge" => Loader::Forge,
            "neoforge" => Loader::NeoForge,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Loader::Fabric => "Fabric",
            Loader::Quilt => "Quilt",
            Loader::Forge => "Forge",
            Loader::NeoForge => "NeoForge",
            Loader::Vanilla => "Vanilla",
            Loader::Unknown => "Unknown loader",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    CurseForge,
    Prism,
    Folder,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::CurseForge => "CurseForge",
            Kind::Prism => "Prism Launcher",
            Kind::Folder => "Folder",
        }
    }
}

/// Launcher-specific data kept around so a new instance can be modelled on this one.
#[derive(Debug, Clone)]
pub enum Meta {
    CurseForge(Value),
    Prism { cfg: String },
    None,
}

#[derive(Debug, Clone)]
pub struct Instance {
    pub kind: Kind,
    /// The instance folder as the launcher shows it.
    pub dir: PathBuf,
    /// Where mods/, config/, saves/ live (the same as `dir` except for Prism's minecraft/ subfolder).
    pub game_dir: PathBuf,
    pub name: String,
    /// Empty for a plain folder until `detect` has run.
    pub game_version: String,
    pub loader: Loader,
    /// Has this instance been launched? If not, copied settings may overwrite its defaults.
    pub played: bool,
    pub meta: Meta,
}

impl Instance {
    /// Load whatever kind of instance lives in `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        if dir.join(curseforge::INSTANCE_FILE).is_file() {
            curseforge::load(dir)
        } else if dir.join(prism::INSTANCE_CFG).is_file() {
            prism::load(dir)
        } else {
            Ok(Self::folder(dir))
        }
    }

    /// Any folder laid out like .minecraft (or a server): mods/, config/, saves/...
    pub fn folder(dir: &Path) -> Self {
        let played = dir.join("options.txt").exists()
            || dir.join("server.properties").exists()
            || fs::read_dir(dir.join("saves")).is_ok_and(|mut d| d.next().is_some());
        Self {
            kind: Kind::Folder,
            dir: dir.to_owned(),
            game_dir: dir.to_owned(),
            name: dir_name(dir),
            game_version: String::new(),
            loader: Loader::Unknown,
            played,
            meta: Meta::None,
        }
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.game_dir.join("mods")
    }

    pub fn is_detected(&self) -> bool {
        !self.game_version.is_empty() && self.loader != Loader::Unknown
    }

    /// "Fabric 26.3", or a hint for folders we haven't looked into yet.
    pub fn summary(&self) -> String {
        if self.is_detected() {
            format!("{} {}", self.loader, self.game_version)
        } else {
            "version not detected yet".into()
        }
    }
}

/// Does this folder look like an instance or a .minecraft / server folder?
pub fn looks_like_instance(dir: &Path) -> bool {
    [curseforge::INSTANCE_FILE, prism::INSTANCE_CFG, "mods", "options.txt", "server.properties"]
        .iter()
        .any(|f| dir.join(f).exists())
}

/// A group of instances shown together: one launcher's folder, or folders the user added.
#[derive(Debug, Clone)]
pub struct Group {
    pub label: String,
    pub instances: Vec<Instance>,
}

/// Every instance modbump can find: CurseForge and Prism in their usual places, plus `extra`
/// folders (each either an instance itself or a folder full of them).
/// Set MODBUMP_NO_AUTODETECT=1 to skip the usual CurseForge / Prism locations.
pub fn discover(extra: &[PathBuf]) -> Vec<Group> {
    let mut groups = Vec::new();
    if std::env::var_os("MODBUMP_NO_AUTODETECT").is_none() {
        for dir in curseforge::default_dirs() {
            groups.push(Group { label: Kind::CurseForge.label().into(), instances: list_dir(&dir) });
        }
        for dir in prism::default_dirs() {
            groups.push(Group { label: Kind::Prism.label().into(), instances: list_dir(&dir) });
        }
    }
    let mut singles = Vec::new();
    for path in extra {
        if !path.is_dir() {
            continue;
        }
        if looks_like_instance(path) {
            if let Ok(i) = Instance::load(path) {
                singles.push(i);
            }
        } else {
            let instances = list_dir(path);
            // A folder of one launcher's instances is labelled with that launcher.
            let label = match instances.first().map(|i| i.kind) {
                Some(k) if k != Kind::Folder && instances.iter().all(|i| i.kind == k) => k.label().to_owned(),
                _ => display_path(path),
            };
            groups.push(Group { label, instances });
        }
    }
    if !singles.is_empty() {
        groups.push(Group { label: "Folders".into(), instances: singles });
    }
    groups.retain(|g| !g.instances.is_empty());
    groups
}

/// Every instance directly inside `root`.
pub fn list_dir(root: &Path) -> Vec<Instance> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(root) else { return out };
    for entry in entries.flatten() {
        let dir = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !dir.is_dir() || name.starts_with('.') || name.starts_with('_') || !looks_like_instance(&dir) {
            continue;
        }
        match Instance::load(&dir) {
            Ok(i) => out.push(i),
            Err(e) => eprintln!("skipping {}: {e:#}", dir.display()),
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

/// Work out a plain folder's Minecraft version and loader from its mods, via Modrinth.
pub fn detect(client: &Client, inst: &mut Instance) -> Result<()> {
    if inst.is_detected() {
        return Ok(());
    }
    let mut hashes = Vec::new();
    if let Ok(entries) = fs::read_dir(inst.mods_dir()) {
        for e in entries.flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.ends_with(".jar") {
                if let Ok(bytes) = fs::read(e.path()) {
                    hashes.push(sha1_hex(&bytes));
                }
            }
        }
    }
    let versions = client.identify(&hashes)?;
    if versions.is_empty() {
        bail!(
            "couldn't tell which Minecraft version \"{}\" is for: none of its mods are on Modrinth",
            inst.name
        );
    }
    let mut loaders: HashMap<Loader, usize> = HashMap::new();
    let mut games: HashMap<&str, usize> = HashMap::new();
    for v in versions.values() {
        for l in v.loaders.iter().filter_map(|l| Loader::from_modrinth(l)) {
            *loaders.entry(l).or_default() += 1;
        }
        for g in &v.game_versions {
            *games.entry(g.as_str()).or_default() += 1;
        }
    }
    let loader = loaders
        .into_iter()
        .max_by_key(|(l, n)| (*n, *l == Loader::Fabric))
        .map(|(l, _)| l)
        .context("couldn't tell the mod loader")?;
    let game = games
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| version_key(a.0).cmp(&version_key(b.0))))
        .map(|(g, _)| g.to_owned())
        .context("couldn't tell the Minecraft version")?;
    inst.loader = loader;
    inst.game_version = game;
    Ok(())
}

/// "26.4.1" -> [26, 4, 1] for ordering; anything unparsable sorts low.
fn version_key(v: &str) -> Vec<u32> {
    v.split(['.', '-']).map(|p| p.parse().unwrap_or(0)).collect()
}

/// Name for the upgraded instance: "Survival 26.3" -> "Survival 26.4.1", otherwise "<name> <version>".
pub fn upgraded_name(source: &Instance, target_version: &str) -> String {
    if !source.game_version.is_empty() && source.name.contains(&source.game_version) {
        source.name.replace(&source.game_version, target_version)
    } else {
        format!("{} {}", source.name, target_version)
    }
}

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

/// Newest release of Minecraft, from Mojang's version manifest.
pub fn latest_minecraft_release(client: &Client) -> Result<String> {
    let manifest = client.get_json(MANIFEST)?;
    manifest["latest"]["release"]
        .as_str()
        .map(str::to_owned)
        .context("Mojang's version list has no latest release")
}

/// Every Minecraft version Mojang lists, newest first, with whether it's a full release.
pub fn minecraft_versions(client: &Client) -> Result<Vec<(String, bool)>> {
    let manifest = client.get_json(MANIFEST)?;
    let list: Vec<(String, bool)> = manifest["versions"]
        .as_array()
        .context("Mojang's version list is empty")?
        .iter()
        .filter_map(|v| Some((v["id"].as_str()?.to_owned(), v["type"] == "release")))
        .collect();
    if list.is_empty() {
        bail!("Mojang's version list is empty");
    }
    Ok(list)
}

/// Whether moving from `from` to `to` goes back to an older Minecraft.
pub fn is_older(to: &str, from: &str) -> bool {
    !to.is_empty() && !from.is_empty() && version_key(to) < version_key(from)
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

    /// Human description of where the upgrade goes.
    pub fn describe(&self) -> String {
        let i = &self.instance;
        match (&self.existing, i.kind) {
            (Some(_), Kind::Folder) if !i.dir.exists() => format!("a new folder \"{}\"", display_path(&i.dir)),
            (Some(_), Kind::Folder) => format!("the existing folder \"{}\"", i.name),
            (Some(_), _) => format!("your existing {} instance \"{}\"", i.kind.label(), i.name),
            (None, Kind::Folder) => format!("a new folder \"{}\" next to the old one", self.new_name),
            (None, k) => format!("a new {} instance \"{}\" (modbump creates it)", k.label(), self.new_name),
        }
    }

    /// The real target: the existing instance, or a freshly created one.
    pub fn ensure(&self, client: &Client, source: &Instance) -> Result<Instance> {
        if let Some(i) = &self.existing {
            return Ok(i.clone());
        }
        let mc = &self.instance.game_version;
        match source.kind {
            Kind::CurseForge => curseforge::create(client, source, &self.new_name, mc),
            Kind::Prism => prism::create(client, source, &self.new_name, mc),
            Kind::Folder => {
                fs::create_dir_all(&self.instance.dir)
                    .with_context(|| format!("creating {}", self.instance.dir.display()))?;
                Ok(self.instance.clone())
            }
        }
    }
}

pub fn plan_target(
    instances: &[Instance],
    source: &Instance,
    game_version: &str,
    explicit: Option<&Instance>,
) -> Result<TargetPlan> {
    if !source.is_detected() {
        bail!("modbump doesn't know which Minecraft version \"{}\" is for yet", source.name);
    }
    if game_version.is_empty() {
        bail!("pick a Minecraft version to move to");
    }
    let new_name = upgraded_name(source, game_version);
    let parent = source.dir.parent().context("instance has no parent folder")?;
    let new_dir = parent.join(folder_name(&new_name));

    let existing = match explicit {
        Some(i) => Some(i.clone()),
        None => {
            if game_version == source.game_version {
                bail!("\"{}\" is already on Minecraft {game_version}", source.name);
            }
            match source.kind {
                Kind::Folder => new_dir.is_dir().then(|| Instance::folder(&new_dir)),
                kind => {
                    let mut matches: Vec<&Instance> = instances
                        .iter()
                        .filter(|i| {
                            i.kind == kind
                                && i.dir != source.dir
                                && i.dir.parent() == Some(parent)
                                && i.game_version == game_version
                                && i.loader == source.loader
                        })
                        .collect();
                    matches.sort_by_key(|i| i.name != new_name);
                    matches.first().map(|i| (*i).clone())
                }
            }
        }
    };
    let existing = existing.map(|mut e| {
        // A plain folder target takes on the version we're moving to.
        if e.kind == Kind::Folder {
            e.game_version = game_version.to_owned();
            e.loader = source.loader;
        }
        e
    });
    if let Some(e) = &existing {
        if e.dir == source.dir {
            bail!("can't move an instance into itself");
        }
    }
    if existing.is_none() && source.kind == Kind::CurseForge && !curseforge::can_create(source.loader) {
        bail!(
            "modbump can't create CurseForge {} instances yet. In CurseForge, create an empty {} {game_version} instance (name it \"{new_name}\"), then try again.",
            source.loader,
            source.loader
        );
    }
    let instance = match &existing {
        Some(i) => i.clone(),
        None => {
            let game_dir = match source.kind {
                Kind::Prism => new_dir.join(source.game_dir.file_name().unwrap_or("minecraft".as_ref())),
                _ => new_dir.clone(),
            };
            Instance {
                kind: source.kind,
                dir: new_dir,
                game_dir,
                name: new_name.clone(),
                game_version: game_version.to_owned(),
                loader: source.loader,
                played: false,
                meta: Meta::None,
            }
        }
    };
    Ok(TargetPlan { existing, new_name, instance })
}

pub fn dir_name(dir: &Path) -> String {
    dir.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// A folder name that's safe on every OS.
pub fn folder_name(name: &str) -> String {
    name.chars()
        .map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect::<String>()
        .trim()
        .to_owned()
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
        let mut i = Instance::folder(&PathBuf::from("/nonexistent").join(name));
        i.game_version = version.into();
        i.loader = Loader::Fabric;
        i
    }

    #[test]
    fn upgraded_names() {
        assert_eq!(upgraded_name(&inst("Survival 26.3", "26.3"), "26.4.1"), "Survival 26.4.1");
        assert_eq!(upgraded_name(&inst("My Pack", "26.3"), "26.4.1"), "My Pack 26.4.1");
    }

    #[test]
    fn folder_names() {
        assert_eq!(folder_name("a/b: c?"), "a_b_ c_");
    }

    #[test]
    fn version_order() {
        assert!(version_key("26.4.1") > version_key("26.4"));
        assert!(version_key("26.10") > version_key("26.9"));
        assert!(is_older("26.1", "26.3"));
        assert!(is_older("1.21.1", "26.3"));
        assert!(!is_older("26.4.1", "26.3"));
        assert!(!is_older("26.3", "26.3"));
    }

    #[test]
    fn folder_targets() {
        let src = inst("server", "26.3");
        let plan = plan_target(&[], &src, "26.4.1", None).unwrap();
        assert!(plan.will_create());
        assert_eq!(plan.instance.dir, PathBuf::from("/nonexistent/server 26.4.1"));
        assert_eq!(plan.instance.kind, Kind::Folder);
    }
}
