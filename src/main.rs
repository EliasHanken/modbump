mod curseforge;
mod gui;
mod instance;
mod modrinth;
mod prism;
mod settings;
mod theme;
mod upgrade;

use std::io::{self, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};

use instance::{Instance, Loader, count_mods, discover, display_path};
use modrinth::Client;
use upgrade::{ModStatus, Options, Report};

/// Move a modded Minecraft instance to a new Minecraft version: newest mods from Modrinth, with
/// your configs, settings, worlds, packs and maps copied over. Works with CurseForge, Prism
/// Launcher / MultiMC, and any plain .minecraft or server folder.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// Extra folder to look in: an instance / .minecraft / server folder, or a folder of instances.
    /// Repeatable. CurseForge and Prism are found automatically.
    #[arg(long = "dir", visible_alias = "instances-dir", global = true)]
    dirs: Vec<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the window (same as running with no command)
    Gui,
    /// List the instances modbump can find
    List,
    /// Move an instance to another Minecraft version (newer, or older)
    Upgrade {
        /// Instance name (e.g. "Survival 26.3") or a path to any instance / .minecraft / server folder
        instance: String,
        /// Minecraft version to move to (default: newest release). Older versions work too.
        #[arg(long)]
        to: Option<String>,
        /// Fill this existing instance or folder instead of finding or creating one (name or path)
        #[arg(long)]
        target: Option<String>,
        /// For plain folders: the Minecraft version it's on now (normally detected from the mods)
        #[arg(long)]
        from_version: Option<String>,
        /// For plain folders: the mod loader (normally detected from the mods)
        #[arg(long, value_enum)]
        loader: Option<LoaderArg>,
        /// Only show what would happen
        #[arg(long)]
        dry_run: bool,
        /// Don't ask before making changes
        #[arg(short, long)]
        yes: bool,
        /// Don't copy config/, options.txt, servers.dat etc.
        #[arg(long)]
        no_settings: bool,
        /// Don't copy worlds (saves/, or world/ on servers)
        #[arg(long)]
        no_worlds: bool,
        /// Copy worlds even when going back to an older Minecraft (it can damage them)
        #[arg(long, conflicts_with = "no_worlds")]
        worlds: bool,
        /// Don't copy resource packs and shader packs
        #[arg(long)]
        no_packs: bool,
        /// Don't copy minimap / world map data
        #[arg(long)]
        no_maps: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum LoaderArg {
    Fabric,
    Quilt,
    Forge,
    Neoforge,
}

impl From<LoaderArg> for Loader {
    fn from(l: LoaderArg) -> Self {
        match l {
            LoaderArg::Fabric => Loader::Fabric,
            LoaderArg::Quilt => Loader::Quilt,
            LoaderArg::Forge => Loader::Forge,
            LoaderArg::Neoforge => Loader::NeoForge,
        }
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let command = match cli.command {
        None | Some(Command::Gui) => {
            hide_console_if_double_clicked();
            return gui::run(cli.dirs);
        }
        Some(c) => c,
    };
    let mut extra = cli.dirs.clone();
    extra.extend(settings::Settings::load().folders);
    let groups = discover(&extra);
    let mut instances: Vec<Instance> = groups.iter().flat_map(|g| g.instances.clone()).collect();

    match command {
        Command::Gui => unreachable!(),
        Command::List => {
            if groups.is_empty() {
                println!("No instances found. Point modbump at a folder with --dir <PATH>.");
            }
            for g in &groups {
                println!("{}", g.label);
                for i in &g.instances {
                    let version = if i.is_detected() { i.summary() } else { "(detected on upgrade)".into() };
                    println!("  {:<30} {:<22} {} mods", i.name, version, count_mods(i));
                }
            }
        }
        Command::Upgrade {
            instance,
            to,
            target,
            from_version,
            loader,
            dry_run,
            yes,
            no_settings,
            no_worlds,
            worlds,
            no_packs,
            no_maps,
        } => {
            let client = Client::new();
            let mut source = find(&mut instances, &instance)?;
            if let Some(v) = from_version {
                source.game_version = v;
            }
            if let Some(l) = loader {
                source.loader = l.into();
            }
            if !source.is_detected() {
                println!("Detecting \"{}\" from its mods…", source.name);
                instance::detect(&client, &mut source)
                    .context("pass --from-version and --loader to say what it is")?;
            }
            let mc = match to {
                Some(v) => {
                    check_version_exists(&client, &v)?;
                    v
                }
                None => instance::latest_minecraft_release(&client)?,
            };
            let older = instance::is_older(&mc, &source.game_version);
            if older && !worlds && !no_worlds {
                println!(
                    "Minecraft {mc} is older than {}, so worlds stay behind: opening a world in an older version can break it. Pass --worlds to copy them anyway.\n",
                    source.game_version
                );
            }
            let opts = Options {
                settings: !no_settings,
                worlds: !no_worlds && (!older || worlds),
                packs: !no_packs,
                maps: !no_maps,
                dry_run: true,
            };

            let explicit = match &target {
                Some(t) => Some(find_target(&mut instances, t, &source, &mc)?),
                None => None,
            };
            let plan = instance::plan_target(&instances, &source, &mc, explicit.as_ref())?;

            println!("From: {} ({}, {})", source.name, source.kind.label(), source.summary());
            println!("To:   {} ({} {})", plan.describe(), source.loader, mc);
            println!();

            let preview = upgrade::upgrade(&client, &source, &plan.instance, opts, &mut |_| {})?;
            print_report(&preview, true);
            if dry_run {
                return Ok(());
            }
            if !yes && !confirm("Go ahead?")? {
                println!("Nothing changed.");
                return Ok(());
            }

            if plan.will_create() {
                println!("Creating {}…", plan.new_name);
            }
            let target_instance = plan.ensure(&client, &source)?;
            let report = upgrade::upgrade(
                &client,
                &source,
                &target_instance,
                Options { dry_run: false, ..opts },
                &mut |msg| println!("  {msg}"),
            )?;
            println!();
            print_report(&report, false);
            println!("Done. \"{}\" is ready at {}.", target_instance.name, display_path(&target_instance.dir));
            if target_instance.kind != instance::Kind::Folder {
                println!("If {} is open, restart it to see the new instance.", target_instance.kind.label());
            }
        }
    }
    Ok(())
}

/// Catch typos in --to: the version must be one Mojang lists. If Mojang can't be reached, carry on.
fn check_version_exists(client: &Client, version: &str) -> Result<()> {
    match instance::minecraft_versions(client) {
        Ok(all) if !all.iter().any(|(v, _)| v == version) => {
            let near: Vec<&str> = all
                .iter()
                .filter(|(v, release)| *release && v.starts_with(version.split('.').next().unwrap_or("")))
                .map(|(v, _)| v.as_str())
                .take(5)
                .collect();
            if near.is_empty() {
                bail!("Minecraft {version} doesn't exist (not in Mojang's version list)");
            }
            bail!("Minecraft {version} doesn't exist (not in Mojang's version list). Did you mean one of: {}?", near.join(", "))
        }
        _ => Ok(()),
    }
}

/// An instance by name, or any folder by path (also loading its neighbours, so targets can be found).
fn find(instances: &mut Vec<Instance>, name_or_path: &str) -> Result<Instance> {
    let path = Path::new(name_or_path);
    if path.is_dir() {
        let path = path.canonicalize()?;
        if let Some(parent) = path.parent() {
            for i in instance::list_dir(parent) {
                if !instances.iter().any(|x| x.dir == i.dir) {
                    instances.push(i);
                }
            }
        }
        return match instances.iter().find(|i| i.dir == path) {
            Some(i) => Ok(i.clone()),
            None => Instance::load(&path),
        };
    }
    let exact: Vec<&Instance> = instances.iter().filter(|i| i.name == name_or_path).collect();
    let matches = if exact.is_empty() {
        instances.iter().filter(|i| i.name.eq_ignore_ascii_case(name_or_path)).collect()
    } else {
        exact
    };
    match matches.as_slice() {
        [one] => Ok((*one).clone()),
        [] => {
            let names: Vec<_> = instances.iter().map(|i| format!("\"{}\"", i.name)).collect();
            bail!(
                "no instance called \"{name_or_path}\". Found: {}. You can also pass a folder path.",
                if names.is_empty() { "none".into() } else { names.join(", ") }
            )
        }
        many => {
            let places: Vec<_> = many.iter().map(|i| format!("{} ({})", i.kind.label(), display_path(&i.dir))).collect();
            bail!("\"{name_or_path}\" exists in several places: {}. Pass the folder path instead.", places.join(", "))
        }
    }
}

/// --target: an instance by name, or a folder path (which doesn't have to exist yet).
fn find_target(instances: &mut Vec<Instance>, t: &str, source: &Instance, mc: &str) -> Result<Instance> {
    let looks_like_path = t.contains(std::path::MAIN_SEPARATOR) || t.contains('/') || Path::new(t).is_dir();
    let mut target = if looks_like_path {
        let p = PathBuf::from(t);
        if p.is_dir() { Instance::load(&p)? } else { Instance::folder(&p) }
    } else {
        find(instances, t)?
    };
    if target.kind == instance::Kind::Folder {
        target.game_version = mc.to_owned();
        target.loader = source.loader;
    }
    Ok(target)
}

fn print_report(r: &Report, preview: bool) {
    println!("Mods:");
    for m in &r.mods {
        let off = if m.disabled { " (disabled)" } else { "" };
        let new = m.new_file.as_deref().unwrap_or("");
        let line = match &m.status {
            ModStatus::Updated => format!("  ✓ {}{off} → {new}", m.name),
            ModStatus::UpdatedNearby(v) => format!("  ✓ {}{off} → {new}  (built for {v}, should work)", m.name),
            ModStatus::AddedDependency => format!("  + {} → {new}  (needed by another mod)", m.name),
            ModStatus::AlreadyThere => format!("  = {}  (already in the new instance)", m.name),
            ModStatus::NotUpdatedYet => format!("  ✗ {}{off}: no version for Minecraft {} on Modrinth", m.name, r.game_version),
            ModStatus::NotOnModrinth => format!("  ? {}{off}: not on Modrinth, copy it over yourself if it still works", m.name),
            ModStatus::Failed(e) => format!("  ! {}: failed: {e}", m.name),
        };
        println!("{line}");
    }
    if !r.copied.is_empty() {
        println!("{}", if preview { "Will copy from the old instance:" } else { "Copied from the old instance:" });
        for c in &r.copied {
            let skipped = if c.skipped_existing > 0 {
                format!(", {} already there (kept)", c.skipped_existing)
            } else {
                String::new()
            };
            println!("  {:<9} {} files, {}{skipped}", c.category, c.files, human(c.bytes));
        }
    }
    println!();
}

fn human(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1.0 { format!("{mb:.0} MB") } else { format!("{:.0} KB", bytes as f64 / 1024.0) }
}

fn confirm(q: &str) -> Result<bool> {
    print!("{q} [y/N] ");
    io::stdout().flush()?;
    let mut s = String::new();
    io::stdin().read_line(&mut s)?;
    Ok(matches!(s.trim().to_lowercase().as_str(), "y" | "yes"))
}

/// On Windows, double-clicking the exe opens a console window next to ours. If nobody else is
/// using that console (we weren't started from a terminal), let it go.
#[cfg(windows)]
fn hide_console_if_double_clicked() {
    use windows_sys::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
    let mut pids = [0u32; 2];
    // SAFETY: plain Win32 calls with a valid buffer.
    unsafe {
        if GetConsoleProcessList(pids.as_mut_ptr(), pids.len() as u32) == 1 {
            FreeConsole();
        }
    }
}

#[cfg(not(windows))]
fn hide_console_if_double_clicked() {}
