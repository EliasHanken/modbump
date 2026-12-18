//! The modbump window.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Result;
use eframe::egui::{self, Color32, FontId, RichText, text::LayoutJob, text::TextFormat};

use crate::instance::{
    self, Instance, TargetPlan, count_mods, default_instances_dir, display_path, list_instances,
};
use crate::modrinth::Client;
use crate::upgrade::{self, ModStatus, Options, Report};

pub fn run(instances_dir: Option<PathBuf>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("modbump")
            .with_inner_size([920.0, 640.0])
            .with_min_inner_size([720.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native(
        "modbump",
        options,
        Box::new(move |cc| Ok(Box::new(App::new(&cc.egui_ctx, instances_dir)))),
    )
    .map_err(|e| anyhow::anyhow!("couldn't open the window: {e}"))
}

enum Msg {
    Latest(String),
    Log(String),
    Checked(Result<(TargetPlan, Report), String>),
    Done(Result<(Instance, Report), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Checking,
    Checked,
    Upgrading,
    Done,
}

impl Phase {
    fn busy(self) -> bool {
        matches!(self, Phase::Checking | Phase::Upgrading)
    }
}

struct App {
    dir: Option<PathBuf>,
    instances: Vec<(Instance, usize)>,
    selected: Option<usize>,
    version: String,
    latest: Option<String>,
    opts: Options,
    phase: Phase,
    status: String,
    error: Option<String>,
    plan: Option<TargetPlan>,
    report: Option<Report>,
    done: Option<Instance>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    shot: Option<Shot>,
}

const GREEN: Color32 = Color32::from_rgb(0x3f, 0xa8, 0x5a);
const AMBER: Color32 = Color32::from_rgb(0xd0, 0x8c, 0x1e);
const RED: Color32 = Color32::from_rgb(0xd0, 0x4a, 0x4a);
const BLUE: Color32 = Color32::from_rgb(0x4a, 0x8a, 0xd8);

impl App {
    fn new(ctx: &egui::Context, dir: Option<PathBuf>) -> Self {
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(12.0, 5.0);
        });
        let (tx, rx) = channel();
        let mut app = Self {
            dir: dir.or_else(default_instances_dir),
            instances: Vec::new(),
            selected: None,
            version: String::new(),
            latest: None,
            opts: Options::default(),
            phase: Phase::Idle,
            status: "Finding the newest Minecraft release…".into(),
            error: None,
            plan: None,
            report: None,
            done: None,
            tx,
            rx,
            ctx: ctx.clone(),
            shot: Shot::from_env(),
        };
        app.reload();
        app.fetch_latest();
        if let Some(name) = app.shot.as_ref().map(|s| s.select.clone()) {
            app.selected = app.instances.iter().position(|(i, _)| i.name == name);
        }
        app
    }

    fn reload(&mut self) {
        let selected_dir = self.selected.and_then(|i| self.instances.get(i)).map(|(i, _)| i.dir.clone());
        self.instances = match &self.dir {
            Some(d) => match list_instances(d) {
                Ok(list) => list.into_iter().map(|i| { let n = count_mods(&i); (i, n) }).collect(),
                Err(e) => {
                    self.error = Some(format!("{e:#}"));
                    Vec::new()
                }
            },
            None => Vec::new(),
        };
        self.selected = selected_dir.and_then(|d| self.instances.iter().position(|(i, _)| i.dir == d));
    }

    fn fetch_latest(&self) {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let client = Client::new();
            let msg = match instance::latest_minecraft_release(&client) {
                Ok(v) => Msg::Latest(v),
                Err(e) => Msg::Log(format!("Couldn't reach Mojang: {e:#}")),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn reset(&mut self) {
        if !self.phase.busy() {
            self.phase = Phase::Idle;
            self.plan = None;
            self.report = None;
            self.error = None;
            self.done = None;
            self.status.clear();
        }
    }

    fn source(&self) -> Option<&Instance> {
        self.selected.and_then(|i| self.instances.get(i)).map(|(i, _)| i)
    }

    fn start_check(&mut self) {
        let Some(source) = self.source().cloned() else { return };
        let instances: Vec<Instance> = self.instances.iter().map(|(i, _)| i.clone()).collect();
        let version = self.version.trim().to_owned();
        let opts = Options { dry_run: true, ..self.opts };
        self.phase = Phase::Checking;
        self.error = None;
        self.status = "Checking your mods on Modrinth…".into();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = (|| {
                let client = Client::new();
                let plan = instance::plan_target(&instances, &source, &version, None)?;
                let report = upgrade::upgrade(&client, &source, &plan.instance, opts, &mut |_| {})?;
                anyhow::Ok((plan, report))
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Checked(result));
            ctx.request_repaint();
        });
    }

    fn start_upgrade(&mut self) {
        let (Some(source), Some(plan)) = (self.source().cloned(), self.plan.clone()) else { return };
        let opts = Options { dry_run: false, ..self.opts };
        self.phase = Phase::Upgrading;
        self.status = "Starting…".into();
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = (|| {
                let client = Client::new();
                if plan.will_create() {
                    let _ = tx.send(Msg::Log(format!("Creating {}…", plan.new_name)));
                }
                let target = plan.ensure(&client, &source)?;
                let report = upgrade::upgrade(&client, &source, &target, opts, &mut |m| {
                    let _ = tx.send(Msg::Log(m.to_owned()));
                    ctx.request_repaint();
                })?;
                anyhow::Ok((target, report))
            })()
            .map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Done(result));
            ctx.request_repaint();
        });
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Latest(v) => {
                if self.version.is_empty() {
                    self.version = v.clone();
                }
                self.latest = Some(v);
                if self.phase == Phase::Idle {
                    self.status.clear();
                }
                if self.shot.as_ref().is_some_and(|s| s.step != "select") && self.source().is_some() {
                    self.start_check();
                }
            }
            Msg::Log(m) => self.status = m,
            Msg::Checked(Ok((plan, report))) => {
                self.plan = Some(plan);
                self.report = Some(report);
                self.phase = Phase::Checked;
                self.status.clear();
                if self.shot.as_ref().is_some_and(|s| s.step == "upgrade") {
                    self.start_upgrade();
                }
            }
            Msg::Done(Ok((target, report))) => {
                self.report = Some(report);
                self.done = Some(target);
                self.phase = Phase::Done;
                self.status.clear();
                self.reload();
            }
            Msg::Checked(Err(e)) | Msg::Done(Err(e)) => {
                self.error = Some(e);
                self.phase = Phase::Idle;
                self.status.clear();
            }
        }
    }

    fn instance_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.heading("Instances");
        ui.horizontal(|ui| {
            let label = std::env::var("MODBUMP_DISPLAY_DIR")
                .ok()
                .filter(|_| self.shot.is_some())
                .or_else(|| self.dir.as_deref().map(display_path))
                .unwrap_or_else(|| "No folder chosen".into());
            ui.add(egui::Label::new(RichText::new(label).small().weak()).truncate());
        });
        if ui.add_enabled(!self.phase.busy(), egui::Button::new("Change folder…").small()).clicked() {
            if let Some(d) = rfd::FileDialog::new().set_title("CurseForge Instances folder").pick_folder() {
                self.dir = Some(d);
                self.selected = None;
                self.reset();
                self.reload();
            }
        }
        ui.separator();
        if self.instances.is_empty() {
            ui.label(RichText::new("No CurseForge instances here.").weak());
            return;
        }
        let mut clicked = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (idx, (inst, mods)) in self.instances.iter().enumerate() {
                let mut job = LayoutJob::default();
                job.append(
                    &inst.name,
                    0.0,
                    TextFormat { font_id: FontId::proportional(15.0), color: ui.visuals().strong_text_color(), ..Default::default() },
                );
                job.append(
                    &format!("\n{} {}  ·  {mods} mods", inst.loader, inst.game_version),
                    0.0,
                    TextFormat { font_id: FontId::proportional(12.0), color: ui.visuals().weak_text_color(), ..Default::default() },
                );
                let selected = self.selected == Some(idx);
                let button = egui::Button::selectable(selected, job).min_size(egui::vec2(ui.available_width(), 44.0));
                if ui.add_enabled(!self.phase.busy(), button).clicked() && !selected {
                    clicked = Some(idx);
                }
            }
        });
        if let Some(idx) = clicked {
            self.selected = Some(idx);
            self.reset();
        }
    }

    fn main_panel(&mut self, ui: &mut egui::Ui) {
        let Some(source) = self.source().cloned() else {
            ui.centered_and_justified(|ui| {
                ui.label(RichText::new("Pick the instance you want to bring to a newer Minecraft.").weak().size(15.0));
            });
            return;
        };
        let busy = self.phase.busy();
        ui.add_space(6.0);
        ui.heading(RichText::new(&source.name).strong());
        ui.label(RichText::new(format!("{} {}", source.loader, source.game_version)).weak());
        ui.add_space(10.0);

        let instances: Vec<Instance> = self.instances.iter().map(|(i, _)| i.clone()).collect();
        let quick_plan = instance::plan_target(&instances, &source, self.version.trim(), None);
        let mut changed = false;

        egui::Grid::new("form").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
            ui.label("Upgrade to");
            ui.horizontal(|ui| {
                let edit = egui::TextEdit::singleline(&mut self.version).desired_width(90.0).hint_text("26.4.1");
                changed |= ui.add_enabled(!busy, edit).changed();
                match &self.latest {
                    Some(l) if *l == self.version.trim() => {
                        ui.label(RichText::new("newest release").weak());
                    }
                    Some(l) => {
                        if ui.add_enabled(!busy, egui::Button::new(format!("Use newest ({l})")).small()).clicked() {
                            self.version = l.clone();
                            changed = true;
                        }
                    }
                    None => {
                        ui.spinner();
                    }
                }
            });
            ui.end_row();

            ui.label("Into");
            match &quick_plan {
                Ok(p) if p.will_create() => ui.label(format!("a new instance, \"{}\" (modbump creates it)", p.new_name)),
                Ok(p) => ui.label(format!("your existing instance \"{}\"", p.instance.name)),
                Err(e) => ui.label(RichText::new(format!("{e:#}")).color(RED)),
            };
            ui.end_row();

            ui.label("Copy over");
            ui.vertical(|ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    changed |= ui.checkbox(&mut self.opts.settings, "Settings & configs").on_hover_text("options.txt, keybinds, servers, every mod's config").changed();
                    changed |= ui.checkbox(&mut self.opts.worlds, "Worlds").on_hover_text("Copies them: the old instance keeps its worlds").changed();
                    changed |= ui.checkbox(&mut self.opts.packs, "Resource packs & shaders").changed();
                    changed |= ui.checkbox(&mut self.opts.maps, "Minimap & world map data").on_hover_text("Xaero's, JourneyMap, VoxelMap").changed();
                });
            });
            ui.end_row();
        });
        if changed {
            self.reset();
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            let can_check = quick_plan.is_ok() && !busy && !self.version.trim().is_empty();
            let check_label = if self.phase == Phase::Checked { "Check again" } else { "Check mods" };
            if ui.add_enabled(can_check && self.phase != Phase::Done, egui::Button::new(check_label)).clicked() {
                self.start_check();
            }
            let mut upgrade = egui::Button::new(RichText::new("Upgrade").strong());
            if self.phase == Phase::Checked {
                upgrade = egui::Button::new(RichText::new("Upgrade").strong().color(Color32::WHITE)).fill(GREEN);
            }
            if ui
                .add_enabled(self.phase == Phase::Checked, upgrade)
                .on_disabled_hover_text("Check mods first")
                .clicked()
            {
                self.start_upgrade();
            }
            if busy {
                ui.spinner();
                ui.label(&self.status);
            }
            if let (Phase::Done, Some(t)) = (self.phase, &self.done) {
                ui.label(RichText::new(format!("Done. \"{}\" is ready, restart CurseForge to see it.", t.name)).color(GREEN));
                if ui.button("Show in folder").clicked() {
                    open_folder(&t.dir);
                }
            }
        });

        if let Some(e) = &self.error {
            ui.add_space(8.0);
            ui.label(RichText::new(e).color(RED));
        }

        if let Some(report) = &self.report {
            ui.add_space(10.0);
            ui.separator();
            report_view(ui, report, self.phase != Phase::Done);
        }
    }

    fn take_screenshot_if_ready(&mut self, ctx: &egui::Context) {
        let Some(shot) = &mut self.shot else { return };
        let ready = match shot.step.as_str() {
            "select" => self.latest.is_some(),
            "check" => self.phase == Phase::Checked,
            _ => self.phase == Phase::Done,
        };
        if !ready {
            return;
        }
        shot.frames += 1;
        if shot.frames == 10 {
            let path = shot.path.clone();
            let ctx2 = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                save_png(&path, &image);
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx2.request_repaint();
            })));
        }
        ctx.request_repaint();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg);
        }
        egui::Panel::bottom("footer").show(ui, |ui| {
            ui.add_space(2.0);
            ui.label(
                RichText::new("Mods come from Modrinth and are checksum-verified. Your old instance is never changed.")
                    .small()
                    .weak(),
            );
            ui.add_space(2.0);
        });
        egui::Panel::left("instances").resizable(false).exact_size(250.0).show(ui, |ui| self.instance_list(ui));
        egui::CentralPanel::default().show(ui, |ui| self.main_panel(ui));
        self.take_screenshot_if_ready(&ctx);
    }
}

fn report_view(ui: &mut egui::Ui, r: &Report, preview: bool) {
    let total = r.mods.len();
    let ready = r
        .mods
        .iter()
        .filter(|m| matches!(m.status, ModStatus::Updated | ModStatus::UpdatedNearby(_) | ModStatus::AlreadyThere))
        .count();
    let nearby = r.mods.iter().filter(|m| matches!(m.status, ModStatus::UpdatedNearby(_))).count();
    let missing = r
        .mods
        .iter()
        .filter(|m| matches!(m.status, ModStatus::NotUpdatedYet | ModStatus::NotOnModrinth | ModStatus::Failed(_)))
        .count();
    let deps = r.mods.iter().filter(|m| m.status == ModStatus::AddedDependency).count();

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{ready} of {} mods ready", total - deps)).strong().size(15.0));
        if nearby > 0 {
            ui.label(RichText::new(format!("· {nearby} from a nearby version")).color(AMBER));
        }
        if deps > 0 {
            ui.label(RichText::new(format!("· {deps} dependencies added")).color(BLUE));
        }
        if missing > 0 {
            ui.label(RichText::new(format!("· {missing} not available")).color(RED));
        }
    });
    ui.add_space(4.0);

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("mods").num_columns(3).striped(true).spacing([10.0, 4.0]).show(ui, |ui| {
            for m in &r.mods {
                let mc = &r.game_version;
                let (icon, color, note) = match &m.status {
                    ModStatus::Updated => ("✔", GREEN, format!("made for {mc}")),
                    ModStatus::UpdatedNearby(v) => ("✔", AMBER, format!("made for {v}, should work")),
                    ModStatus::AddedDependency => ("+", BLUE, "added, another mod needs it".to_owned()),
                    ModStatus::AlreadyThere => ("=", ui.visuals().weak_text_color(), "already in the new instance".to_owned()),
                    ModStatus::NotUpdatedYet => ("✖", RED, format!("no {mc} version yet")),
                    ModStatus::NotOnModrinth => ("?", RED, "not on Modrinth, move it yourself if it still works".to_owned()),
                    ModStatus::Failed(e) => ("!", RED, format!("failed: {e}")),
                };
                let _ = icon;
                let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, color);
                let name = if m.disabled { format!("{} (disabled)", m.name) } else { m.name.clone() };
                let resp = ui.label(RichText::new(name).color(ui.visuals().strong_text_color()));
                let mut hover = Vec::new();
                if let Some(new) = &m.new_file {
                    hover.push(format!("new: {new}"));
                }
                if let Some(old) = &m.old_file {
                    hover.push(format!("was: {old}"));
                }
                if !hover.is_empty() {
                    resp.on_hover_text(hover.join("\n"));
                }
                let note_color = if matches!(m.status, ModStatus::Updated | ModStatus::AlreadyThere) {
                    ui.visuals().weak_text_color()
                } else {
                    color
                };
                ui.label(RichText::new(note).color(note_color));
                ui.end_row();
            }
        });
        if !r.copied.is_empty() {
            ui.add_space(10.0);
            ui.label(RichText::new(if preview { "Will copy" } else { "Copied" }).strong());
            for c in &r.copied {
                let what = match c.category {
                    "settings" => "Settings & configs",
                    "worlds" => "Worlds",
                    "packs" => "Resource packs & shaders",
                    _ => "Map data",
                };
                let kept = if c.skipped_existing > 0 { format!(", {} already there (kept)", c.skipped_existing) } else { String::new() };
                ui.label(format!("{what}: {} files, {}{kept}", c.files, human(c.bytes)));
            }
        }
    });
}

fn human(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1.0 { format!("{mb:.0} MB") } else { format!("{:.0} KB", bytes as f64 / 1024.0) }
}

fn open_folder(path: &std::path::Path) {
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

/// Automatic screenshots for the README (MODBUMP_SCREENSHOT=out.png, built with --features screenshot).
struct Shot {
    path: PathBuf,
    select: String,
    /// "select", "check" or "upgrade"
    step: String,
    frames: u32,
}

impl Shot {
    fn from_env() -> Option<Self> {
        if !cfg!(feature = "screenshot") {
            return None;
        }
        Some(Self {
            path: std::env::var_os("MODBUMP_SCREENSHOT")?.into(),
            select: std::env::var("MODBUMP_SELECT").unwrap_or_default(),
            step: std::env::var("MODBUMP_STEP").unwrap_or_else(|_| "check".into()),
            frames: 0,
        })
    }
}

#[cfg(feature = "screenshot")]
fn save_png(path: &std::path::Path, image: &egui::ColorImage) {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    if let Err(e) = image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
        eprintln!("screenshot failed: {e}");
    }
}

#[cfg(not(feature = "screenshot"))]
fn save_png(_: &std::path::Path, _: &egui::ColorImage) {}
