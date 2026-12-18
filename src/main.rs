mod gui;
mod instance;
mod modrinth;
mod upgrade;

use std::io::{self, Write};
use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};

use instance::{Instance, count_mods, default_instances_dir, list_instances};
use modrinth::Client;
use upgrade::{ModStatus, Options, Report};

/// Move a CurseForge Minecraft instance to a new Minecraft version: newest mods from Modrinth,
/// with your configs, settings, worlds, packs and maps copied over.
#[derive(Parser)]
#[command(version)]
struct Cli {
    /// CurseForge Instances folder (found automatically if omitted)
    #[arg(long, global = true)]
    instances_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open the window (same as running with no command)
    Gui,
    /// List your CurseForge instances
    List,
    /// Upgrade an instance to a newer Minecraft version
    Upgrade {
        /// Name of the instance to upgrade from, e.g. "Survival 26.3"
        instance: String,
        /// Minecraft version to move to (default: newest release)
        #[arg(long)]
        to: Option<String>,
        /// Fill this existing instance instead of finding or creating one
        #[arg(long)]
        target: Option<String>,
        /// Only show what would happen
        #[arg(long)]
        dry_run: bool,
        /// Don't ask before making changes
        #[arg(short, long)]
        yes: bool,
        /// Don't copy config/, options.txt, servers.dat etc.
        #[arg(long)]
        no_settings: bool,
        /// Don't copy worlds (saves/)
        #[arg(long)]
        no_worlds: bool,
        /// Don't copy resource packs and shader packs
        #[arg(long)]
        no_packs: bool,
        /// Don't copy minimap / world map data
        #[arg(long)]
        no_maps: bool,
    },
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
            return gui::run(cli.instances_dir);
        }
        Some(c) => c,
    };
    let dir = match cli.instances_dir {
        Some(d) => d,
        None => default_instances_dir()
            .context("couldn't find your CurseForge Instances folder; pass --instances-dir")?,
    };
    let instances = list_instances(&dir)?;

    match command {
        Command::Gui => unreachable!(),
        Command::List => {
            for i in &instances {
                let mods = count_mods(i);
                println!("{:<30} {:<10} {:<9} {mods} mods", i.name, i.game_version, i.loader.to_string());
            }
        }
        Command::Upgrade { instance, to, target, dry_run, yes, no_settings, no_worlds, no_packs, no_maps } => {
            let client = Client::new();
            let source = find(&instances, &instance)?;
            let mc = match to {
                Some(v) => v,
                None => instance::latest_minecraft_release(&client)?,
            };
            let opts = Options {
                settings: !no_settings,
                worlds: !no_worlds,
                packs: !no_packs,
                maps: !no_maps,
                dry_run: true,
            };

            let explicit = match &target {
                Some(t) => Some(find(&instances, t)?),
                None => None,
            };
            let plan = instance::plan_target(&instances, source, &mc, explicit)?;

            println!("From: {} ({} {})", source.name, source.loader, source.game_version);
            match &plan.existing {
                Some(t) => println!("To:   {} ({} {}), existing instance", t.name, t.loader, t.game_version),
                None => println!("To:   {} ({} {}), will be created", plan.new_name, source.loader, mc),
            }
            println!();

            let preview = upgrade::upgrade(&client, source, &plan.instance, opts, &mut |_| {})?;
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
            let target_instance = plan.ensure(&client, source)?;
            let report = upgrade::upgrade(
                &client,
                source,
                &target_instance,
                Options { dry_run: false, ..opts },
                &mut |msg| println!("  {msg}"),
            )?;
            println!();
            print_report(&report, false);
            println!(
                "Done. {} is ready. If CurseForge was open, restart it to see changes.",
                target_instance.name
            );
        }
    }
    Ok(())
}

fn find<'a>(instances: &'a [Instance], name: &str) -> Result<&'a Instance> {
    instances
        .iter()
        .find(|i| i.name == name)
        .or_else(|| instances.iter().find(|i| i.name.eq_ignore_ascii_case(name)))
        .or_else(|| instances.iter().find(|i| i.dir.file_name().is_some_and(|f| f.to_string_lossy() == name)))
        .with_context(|| {
            let names: Vec<_> = instances.iter().map(|i| format!("\"{}\"", i.name)).collect();
            format!("no instance called \"{name}\". You have: {}", names.join(", "))
        })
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
            ModStatus::NotUpdatedYet => format!("  ✗ {}{off}: no version for the new Minecraft yet", m.name),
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
