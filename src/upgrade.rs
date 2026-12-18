//! Moving an instance's mods and settings to a newer Minecraft version.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::instance::Instance;
use crate::modrinth::{Client, Version, sha1_hex};

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// config/, options.txt, servers.dat and everything else not covered below.
    pub settings: bool,
    /// saves/
    pub worlds: bool,
    /// resourcepacks/ and shaderpacks/
    pub packs: bool,
    /// Minimap / world map data (Xaero, JourneyMap, VoxelMap).
    pub maps: bool,
    /// Work out what would happen without downloading or copying anything.
    pub dry_run: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self { settings: true, worlds: true, packs: true, maps: true, dry_run: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModStatus {
    /// A version made for the exact target Minecraft version.
    Updated,
    /// Only a version for a nearby Minecraft version (e.g. 26.4 for 26.4.1); usually works.
    UpdatedNearby(String),
    /// Not in the old instance, but an updated mod needs it.
    AddedDependency,
    /// The new instance already has this mod.
    AlreadyThere,
    /// On Modrinth, but there's no version for the new Minecraft yet.
    NotUpdatedYet,
    /// Not on Modrinth (e.g. CurseForge-only, or a custom jar).
    NotOnModrinth,
    /// Download or write failed.
    Failed(String),
}

#[derive(Debug, Clone)]
pub struct ModOutcome {
    pub name: String,
    pub old_file: Option<String>,
    pub new_file: Option<String>,
    pub disabled: bool,
    pub status: ModStatus,
    /// Modrinth project icon, when known.
    pub icon_url: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub struct CopyOutcome {
    pub category: &'static str,
    pub files: u64,
    pub bytes: u64,
    pub skipped_existing: u64,
}

#[derive(Debug, Default)]
pub struct Report {
    /// The Minecraft version mods were picked for.
    pub game_version: String,
    /// Going back to an older Minecraft than the source instance.
    pub older: bool,
    pub mods: Vec<ModOutcome>,
    pub copied: Vec<CopyOutcome>,
}

struct LocalMod {
    file: String,
    sha1: String,
    disabled: bool,
}

/// "26.4.1" -> Some("26.4"); "26.4" -> None.
pub fn nearby_version(mc: &str) -> Option<String> {
    let parts: Vec<&str> = mc.split('.').collect();
    (parts.len() >= 3).then(|| parts[..2].join("."))
}

fn scan_mods(dir: &Path) -> Result<Vec<LocalMod>> {
    let mut out = Vec::new();
    if !dir.is_dir() {
        return Ok(out);
    }
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let disabled = file.ends_with(".jar.disabled");
        if !(file.ends_with(".jar") || disabled) || !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;
        out.push(LocalMod { file, sha1: sha1_hex(&bytes), disabled });
    }
    out.sort_by(|a, b| a.file.to_lowercase().cmp(&b.file.to_lowercase()));
    Ok(out)
}

pub fn upgrade(
    client: &Client,
    source: &Instance,
    target: &Instance,
    opts: Options,
    log: &mut dyn FnMut(&str),
) -> Result<Report> {
    let mc = target.game_version.clone();
    let loader = source.loader.modrinth();
    let nearby = nearby_version(&mc);
    let mut report = Report {
        game_version: mc.clone(),
        older: crate::instance::is_older(&mc, &source.game_version),
        ..Default::default()
    };

    log("Scanning mods…");
    let old_mods = scan_mods(&source.mods_dir())?;
    let target_mods = scan_mods(&target.mods_dir())?;
    let old_hashes: Vec<String> = old_mods.iter().map(|m| m.sha1.clone()).collect();
    let target_hashes: Vec<String> = target_mods.iter().map(|m| m.sha1.clone()).collect();

    log("Looking up mods on Modrinth…");
    let known = client.identify(&old_hashes)?;
    let target_known = client.identify(&target_hashes)?;
    let mut have_projects: HashSet<String> = target_known.values().map(|v| v.project_id.clone()).collect();

    let known_hashes: Vec<String> = old_hashes.iter().filter(|h| known.contains_key(*h)).cloned().collect();
    let exact = client.latest_for(&known_hashes, loader, std::slice::from_ref(&mc))?;
    let mut near = HashMap::new();
    if let Some(nv) = &nearby {
        let missing: Vec<String> = known_hashes.iter().filter(|h| !exact.contains_key(*h)).cloned().collect();
        near = client.latest_for(&missing, loader, std::slice::from_ref(nv))?;
    }

    // What to install: (version, status, old file, disabled)
    let mut to_install: Vec<(Version, ModStatus, Option<String>, bool)> = Vec::new();
    let mut chosen_projects: HashSet<String> = HashSet::new();
    let mut pending_names: Vec<(usize, String)> = Vec::new(); // (index in report.mods, project id)

    for m in &old_mods {
        let Some(old_version) = known.get(&m.sha1) else {
            report.mods.push(ModOutcome {
                name: m.file.clone(),
                old_file: Some(m.file.clone()),
                new_file: None,
                disabled: m.disabled,
                status: ModStatus::NotOnModrinth,
                icon_url: None,
            });
            continue;
        };
        let project = old_version.project_id.clone();
        if have_projects.contains(&project) || !chosen_projects.insert(project.clone()) {
            pending_names.push((report.mods.len(), project));
            report.mods.push(ModOutcome {
                name: m.file.clone(),
                old_file: Some(m.file.clone()),
                new_file: None,
                disabled: m.disabled,
                status: ModStatus::AlreadyThere,
                icon_url: None,
            });
            continue;
        }
        let pick = match (exact.get(&m.sha1), near.get(&m.sha1)) {
            (Some(v), _) => Some((v.clone(), ModStatus::Updated)),
            (None, Some(v)) => Some((v.clone(), ModStatus::UpdatedNearby(nearby.clone().unwrap_or_default()))),
            _ => None,
        };
        match pick {
            Some((v, status)) => to_install.push((v, status, Some(m.file.clone()), m.disabled)),
            None => {
                chosen_projects.remove(&project);
                pending_names.push((report.mods.len(), project));
                report.mods.push(ModOutcome {
                    name: m.file.clone(),
                    old_file: Some(m.file.clone()),
                    new_file: None,
                    disabled: m.disabled,
                    status: ModStatus::NotUpdatedYet,
                    icon_url: None,
                });
            }
        }
    }

    // Required dependencies the new versions need that nobody has yet.
    log("Checking dependencies…");
    let mut queue: VecDeque<Version> = to_install.iter().map(|(v, ..)| v.clone()).collect();
    while let Some(v) = queue.pop_front() {
        for dep in v.dependencies.iter().filter(|d| d.dependency_type == "required") {
            let Some(pid) = &dep.project_id else { continue };
            if have_projects.contains(pid) || chosen_projects.contains(pid) {
                continue;
            }
            chosen_projects.insert(pid.clone());
            let mut found = client.project_versions(pid, loader, std::slice::from_ref(&mc))?.into_iter().next();
            if found.is_none() {
                if let Some(nv) = &nearby {
                    found = client.project_versions(pid, loader, std::slice::from_ref(nv))?.into_iter().next();
                }
            }
            match found {
                Some(dv) => {
                    queue.push_back(dv.clone());
                    to_install.push((dv, ModStatus::AddedDependency, None, false));
                }
                None => {
                    pending_names.push((report.mods.len(), pid.clone()));
                    report.mods.push(ModOutcome {
                        name: pid.clone(),
                        old_file: None,
                        new_file: None,
                        disabled: false,
                        status: ModStatus::NotUpdatedYet,
                        icon_url: None,
                    });
                }
            }
        }
    }

    // Friendly names.
    let mut ids: Vec<String> = to_install.iter().map(|(v, ..)| v.project_id.clone()).collect();
    ids.extend(pending_names.iter().map(|(_, p)| p.clone()));
    ids.sort();
    ids.dedup();
    let projects = client.projects(&ids)?;
    let titles: HashMap<String, String> = projects.iter().map(|p| (p.id.clone(), p.title.clone())).collect();
    let icons: HashMap<String, String> =
        projects.into_iter().filter_map(|p| Some((p.id, p.icon_url?))).collect();
    for (i, pid) in &pending_names {
        if let Some(t) = titles.get(pid) {
            report.mods[*i].name = t.clone();
        }
        report.mods[*i].icon_url = icons.get(pid).cloned();
    }

    // Download.
    let mods_dir = target.mods_dir();
    if !opts.dry_run {
        fs::create_dir_all(&mods_dir)?;
    }
    for (v, status, old_file, disabled) in to_install {
        let name = titles.get(&v.project_id).cloned().unwrap_or_else(|| v.project_id.clone());
        let Some(file) = v.primary_file().cloned() else {
            report.mods.push(ModOutcome { name, old_file, new_file: None, disabled, status: ModStatus::Failed("no file".into()), icon_url: None });
            continue;
        };
        if !is_safe_jar_name(&file.filename) || !file.url.starts_with("https://") {
            let status = ModStatus::Failed(format!("refusing unsafe download {:?}", file.filename));
            report.mods.push(ModOutcome { name, old_file, new_file: None, disabled, status, icon_url: None });
            continue;
        }
        let out_name = if disabled { format!("{}.disabled", file.filename) } else { file.filename.clone() };
        let icon_url = icons.get(&v.project_id).cloned();
        let mut outcome = ModOutcome { name: name.clone(), old_file, new_file: Some(out_name.clone()), disabled, status, icon_url };
        if !opts.dry_run {
            log(&format!("Downloading {name} {}…", v.version_number));
            let dest = mods_dir.join(&out_name);
            if !dest.exists() {
                let result = client.download(&file).and_then(|bytes| {
                    let tmp = mods_dir.join(format!(".{out_name}.part"));
                    fs::write(&tmp, &bytes)?;
                    fs::rename(&tmp, &dest)?;
                    Ok(())
                });
                if let Err(e) = result {
                    outcome.status = ModStatus::Failed(format!("{e:#}"));
                }
            }
        }
        have_projects.insert(v.project_id.clone());
        report.mods.push(outcome);
    }

    // Settings, worlds, packs, maps.
    let overwrite = !target.played;
    let mut copied: HashMap<&'static str, CopyOutcome> = HashMap::new();
    for entry in fs::read_dir(&source.game_dir)? {
        let path = entry?.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some(category) = categorize(&name) else { continue };
        let wanted = match category {
            "worlds" => opts.worlds,
            "packs" => opts.packs,
            "maps" => opts.maps,
            _ => opts.settings,
        };
        if !wanted {
            continue;
        }
        log(&format!("Copying {name}…"));
        let c = copied.entry(category).or_insert_with(|| CopyOutcome { category, ..Default::default() });
        copy_tree(&path, &target.game_dir.join(&name), overwrite, opts.dry_run, c)?;
    }
    let mut copied: Vec<CopyOutcome> = copied.into_values().collect();
    copied.sort_by_key(|c| ["settings", "worlds", "packs", "maps"].iter().position(|x| *x == c.category));
    report.copied = copied;

    report.mods.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(report)
}

/// A plain file name (no folders, no `..`) ending in .jar, safe to join onto mods/.
fn is_safe_jar_name(name: &str) -> bool {
    let p = Path::new(name);
    p.file_name().is_some_and(|f| f == name)
        && !name.contains(['/', '\\', ':'])
        && !name.starts_with('.')
        && name.to_ascii_lowercase().ends_with(".jar")
}

/// Which option a top-level instance entry belongs to; None = never copy.
fn categorize(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    const SKIP: &[&str] = &[
        "mods", "logs", "crash-reports", "minecraftinstance.json", "downloads", ".ds_store",
        "debug-profile.json", ".fabric", ".quilt", ".mixin.out", "natives", ".cache", "versions", "libraries",
    ];
    // Top-level jars are server/launcher jars for the old version, not mods.
    let junk = lower.starts_with("hs_err_pid") || lower.ends_with(".log") || lower.ends_with(".jar");
    if SKIP.contains(&lower.as_str()) || junk {
        return None;
    }
    Some(match lower.as_str() {
        // saves/ on clients; world*/ on servers
        "saves" | "world" | "world_nether" | "world_the_end" => "worlds",
        "resourcepacks" | "shaderpacks" => "packs",
        _ if lower.starts_with("xaero") || lower == "journeymap" || lower == "voxelmap" => "maps",
        _ => "settings",
    })
}

fn copy_tree(from: &Path, to: &Path, overwrite: bool, dry_run: bool, out: &mut CopyOutcome) -> Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        if !dry_run {
            fs::create_dir_all(to)?;
        }
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            if entry.file_name() == ".DS_Store" {
                continue;
            }
            copy_tree(&entry.path(), &to.join(entry.file_name()), overwrite, dry_run, out)?;
        }
        return Ok(());
    }
    if to.exists() && !overwrite {
        out.skipped_existing += 1;
        return Ok(());
    }
    if !dry_run {
        fs::copy(from, to).with_context(|| format!("copying {}", from.display()))?;
    }
    out.files += 1;
    out.bytes += meta.len();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearby_versions() {
        assert_eq!(nearby_version("26.4.1").as_deref(), Some("26.4"));
        assert_eq!(nearby_version("1.21.4").as_deref(), Some("1.21"));
        assert_eq!(nearby_version("26.4"), None);
    }

    #[test]
    fn jar_names() {
        assert!(is_safe_jar_name("sodium-fabric-0.9.4+mc26.4.jar"));
        for bad in ["../evil.jar", "a/b.jar", "a\\b.jar", "/abs.jar", "C:x.jar", "..", ".hidden.jar", "readme.txt"] {
            assert!(!is_safe_jar_name(bad), "{bad}");
        }
    }

    #[test]
    fn categories() {
        assert_eq!(categorize("saves"), Some("worlds"));
        assert_eq!(categorize("world_nether"), Some("worlds"));
        assert_eq!(categorize("fabric-server-launch.jar"), None);
        assert_eq!(categorize("server.properties"), Some("settings"));
        assert_eq!(categorize("shaderpacks"), Some("packs"));
        assert_eq!(categorize("XaeroWaypoints_BACKUP240807"), Some("maps"));
        assert_eq!(categorize("options.txt"), Some("settings"));
        assert_eq!(categorize("config"), Some("settings"));
        for skipped in ["mods", "logs", "minecraftinstance.json", "hs_err_pid25042.log", "latest.log", ".DS_Store"] {
            assert_eq!(categorize(skipped), None, "{skipped}");
        }
    }
}
