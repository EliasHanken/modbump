//! The modbump window.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use anyhow::Result;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use crate::instance::{self, Instance, Kind, Loader, TargetPlan, count_mods, discover, display_path};
use crate::modrinth::Client;
use crate::settings::Settings;
use crate::theme::{self, *};
use crate::upgrade::{self, ModOutcome, ModStatus, Options, Report};

pub fn run(extra_dirs: Vec<PathBuf>) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("modbump")
            .with_inner_size([1040.0, 700.0])
            .with_min_inner_size([820.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "modbump",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            theme::install(&cc.egui_ctx);
            Ok(Box::new(App::new(&cc.egui_ctx, extra_dirs)))
        }),
    )
    .map_err(|e| anyhow::anyhow!("couldn't open the window: {e}"))
}

enum Msg {
    /// Every Minecraft version, newest first, and whether it's a full release.
    Versions(Vec<(String, bool)>),
    Detected(PathBuf, Result<(String, Loader), String>),
    /// Names and icons of an instance's mods, looked up on Modrinth when it's selected.
    Preview(PathBuf, Vec<(String, Option<String>)>),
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

struct Entry {
    inst: Instance,
    mods: usize,
    group: String,
    /// The saved folder that put this here (so it can be removed from the list).
    saved: Option<PathBuf>,
}

struct App {
    extra_dirs: Vec<PathBuf>,
    settings: Settings,
    instances: Vec<Entry>,
    detected: HashMap<PathBuf, Result<(String, Loader), String>>,
    detecting: HashSet<PathBuf>,
    selected: Option<usize>,
    /// The selected instance's mods (name, icon), shown before checking.
    local_mods: Vec<(String, Option<String>)>,
    version: String,
    /// Minecraft versions from Mojang, newest first (id, is a release).
    versions: Vec<(String, bool)>,
    version_filter: String,
    latest: Option<String>,
    /// The picked version is older than the selected instance's.
    older: bool,
    opts: Options,
    phase: Phase,
    status: String,
    progress: (usize, usize),
    error: Option<String>,
    plan: Option<TargetPlan>,
    report: Option<Report>,
    revealed_at: f64,
    done: Option<Instance>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    ctx: egui::Context,
    shot: Option<Shot>,
}

impl App {
    fn new(ctx: &egui::Context, extra_dirs: Vec<PathBuf>) -> Self {
        let (tx, rx) = channel();
        let mut app = Self {
            extra_dirs,
            settings: Settings::load(),
            instances: Vec::new(),
            detected: HashMap::new(),
            detecting: HashSet::new(),
            selected: None,
            local_mods: Vec::new(),
            version: String::new(),
            versions: Vec::new(),
            version_filter: String::new(),
            latest: None,
            older: false,
            opts: Options::default(),
            phase: Phase::Idle,
            status: String::new(),
            progress: (0, 0),
            error: None,
            plan: None,
            report: None,
            revealed_at: 0.0,
            done: None,
            tx,
            rx,
            ctx: ctx.clone(),
            shot: Shot::from_env(),
        };
        app.reload();
        app.fetch_latest();
        if let Some(name) = app.shot.as_ref().map(|s| s.select.clone()) {
            if let Some(i) = app.instances.iter().position(|e| e.inst.name == name) {
                app.select(i);
            }
        }
        app
    }

    // ---------------------------------------------------------------- data

    fn reload(&mut self) {
        let selected_dir = self.source().map(|i| i.dir.clone());
        let mut extra = self.extra_dirs.clone();
        extra.extend(self.settings.folders.iter().cloned());
        let saved = self.settings.folders.clone();
        self.instances = discover(&extra)
            .into_iter()
            .flat_map(|g| {
                let label = g.label.clone();
                let saved = saved.clone();
                g.instances.into_iter().map(move |inst| {
                    let from = saved
                        .iter()
                        .find(|f| **f == inst.dir || inst.dir.parent() == Some(f.as_path()))
                        .cloned();
                    Entry { mods: count_mods(&inst), inst, group: label.clone(), saved: from }
                })
            })
            .collect();
        for e in &mut self.instances {
            if let Some(Ok((v, l))) = self.detected.get(&e.inst.dir) {
                e.inst.game_version = v.clone();
                e.inst.loader = *l;
            }
        }
        self.selected = selected_dir.and_then(|d| self.instances.iter().position(|e| e.inst.dir == d));
        self.detect_folders();
    }

    /// Plain folders don't say which Minecraft they're for: ask Modrinth about their mods.
    fn detect_folders(&mut self) {
        for e in &self.instances {
            let dir = e.inst.dir.clone();
            if e.inst.is_detected() || self.detected.contains_key(&dir) || self.detecting.contains(&dir) {
                continue;
            }
            self.detecting.insert(dir.clone());
            let mut inst = e.inst.clone();
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                let result = instance::detect(&Client::new(), &mut inst)
                    .map(|_| (inst.game_version.clone(), inst.loader))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(Msg::Detected(dir, result));
                ctx.request_repaint();
            });
        }
    }

    fn fetch_latest(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let msg = match instance::minecraft_versions(&Client::new()) {
                Ok(v) => Msg::Versions(v),
                Err(e) => Msg::Log(format!("Couldn't reach Mojang for the list of Minecraft versions: {e:#}")),
            };
            let _ = tx.send(msg);
            ctx.request_repaint();
        });
    }

    fn add_folder(&mut self) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Pick an instance, .minecraft or server folder, or a folder full of them")
            .pick_folder()
        else {
            return;
        };
        if !self.settings.folders.contains(&dir) {
            self.settings.folders.push(dir.clone());
            self.settings.save();
        }
        self.reload();
        if let Some(i) =
            self.instances.iter().position(|e| e.inst.dir == dir || e.inst.dir.parent() == Some(dir.as_path()))
        {
            self.select(i);
        }
    }

    fn remove_folder(&mut self, folder: &Path) {
        self.settings.folders.retain(|f| f != folder);
        self.settings.save();
        self.selected = None;
        self.reset();
        self.reload();
    }

    fn select(&mut self, idx: usize) {
        self.selected = Some(idx);
        self.local_mods = self
            .instances
            .get(idx)
            .map(|e| local_mod_names(&e.inst).into_iter().map(|n| (n, None)).collect())
            .unwrap_or_default();
        self.reset();
        if let Some(inst) = self.source().cloned() {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            std::thread::spawn(move || {
                if let Ok(mods) = preview_mods(&Client::new(), &inst) {
                    let _ = tx.send(Msg::Preview(inst.dir.clone(), mods));
                    ctx.request_repaint();
                }
            });
        }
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

    /// Going back to an older Minecraft leaves worlds behind by default; flip back when it's newer again.
    fn sync_direction(&mut self) {
        if self.phase.busy() {
            return;
        }
        let older = self
            .source()
            .is_some_and(|s| s.is_detected() && instance::is_older(self.version.trim(), &s.game_version));
        if older != self.older {
            self.older = older;
            self.opts.worlds = !older;
        }
    }

    fn pick_version(&mut self, v: String) {
        self.version = v;
        self.reset();
        self.sync_direction();
    }

    /// The list inside the version picker. Returns the version clicked, if any.
    fn version_list(&mut self, ui: &mut Ui, from: &str) -> Option<String> {
        let edit = egui::TextEdit::singleline(&mut self.version_filter)
            .hint_text("Type a version")
            .font(body(14.5))
            .desired_width(f32::INFINITY)
            .margin(Margin::symmetric(10, 7));
        let r = ui.add(edit);
        r.request_focus();
        let q = self.version_filter.trim().to_owned();
        let mut list: Vec<&(String, bool)> =
            self.versions.iter().filter(|(v, release)| *release && v.starts_with(&q)).collect();
        if list.is_empty() && !q.is_empty() {
            // Snapshots and pre-releases only when asked for by name.
            list = self.versions.iter().filter(|(v, _)| v.starts_with(&q)).take(40).collect();
        }
        let mut picked = None;
        // Enter takes the first match, or (offline) whatever was typed.
        if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Some((v, _)) = list.iter().find(|(v, _)| v != from) {
                picked = Some(v.clone());
            } else if self.versions.is_empty() && !q.is_empty() {
                picked = Some(q.clone());
            }
        }
        ui.add_space(6.0);
        if self.versions.is_empty() {
            ui.label(RichText::new("Couldn't load Mojang's version list. Type a version and press Enter.").font(body(13.0)).color(MUTED));
            return picked;
        }
        if list.is_empty() {
            ui.label(RichText::new(format!("No Minecraft version starts with \"{q}\".")).font(body(13.0)).color(MUTED));
            return picked;
        }
        egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
            for (v, release) in list {
                let current = v == from;
                let chosen = *v == self.version.trim();
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
                let p = ui.painter();
                if chosen {
                    p.rect_filled(rect, CornerRadius::same(6), EMERALD.gamma_multiply(0.12));
                } else if resp.hovered() && !current {
                    p.rect_filled(rect, CornerRadius::same(6), SURFACE);
                }
                let color = if current { FAINT } else if chosen { EMERALD } else { TEXT };
                p.text(pos2(rect.left() + 12.0, rect.center().y), Align2::LEFT_CENTER, v, medium(14.5), color);
                let (tag, tag_color) = if current {
                    ("this instance", FAINT)
                } else if Some(v) == self.latest.as_ref() {
                    ("newest", EMERALD)
                } else if !release {
                    ("snapshot", LAPIS)
                } else if instance::is_older(v, from) {
                    ("older", GOLD)
                } else {
                    ("", FAINT)
                };
                p.text(pos2(rect.right() - 12.0, rect.center().y), Align2::RIGHT_CENTER, tag, body(12.5), tag_color);
                if resp.clicked() && !current {
                    picked = Some(v.clone());
                }
            }
        });
        picked
    }

    fn source(&self) -> Option<&Instance> {
        self.selected.and_then(|i| self.instances.get(i)).map(|e| &e.inst)
    }

    fn all(&self) -> Vec<Instance> {
        self.instances.iter().map(|e| e.inst.clone()).collect()
    }

    fn start_check(&mut self) {
        let Some(source) = self.source().cloned() else { return };
        let instances = self.all();
        let version = self.version.trim().to_owned();
        let opts = Options { dry_run: true, ..self.opts };
        self.phase = Phase::Checking;
        self.error = None;
        self.status = "Looking up your mods on Modrinth…".into();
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
        let steps = self.report.as_ref().map_or(0, |r| {
            r.mods.iter().filter(|m| m.new_file.is_some()).count() + r.copied.len() + 3
        });
        self.progress = (0, steps.max(1));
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
            Msg::Versions(list) => {
                let latest = list.iter().find(|(_, release)| *release).map(|(v, _)| v.clone());
                if self.version.is_empty() {
                    let wanted = self.shot.as_ref().and_then(|s| s.to.clone());
                    self.version = wanted.or_else(|| latest.clone()).unwrap_or_default();
                }
                self.latest = latest;
                self.versions = list;
            }
            Msg::Detected(dir, result) => {
                self.detecting.remove(&dir);
                if let Ok((v, l)) = &result {
                    for e in self.instances.iter_mut().filter(|e| e.inst.dir == dir) {
                        e.inst.game_version = v.clone();
                        e.inst.loader = *l;
                    }
                }
                self.detected.insert(dir, result);
            }
            Msg::Preview(dir, mods) => {
                if self.source().is_some_and(|s| s.dir == dir) {
                    self.local_mods = mods;
                }
            }
            Msg::Log(m) => {
                if self.phase == Phase::Upgrading {
                    self.progress.0 = (self.progress.0 + 1).min(self.progress.1);
                }
                self.status = m;
            }
            Msg::Checked(Ok((plan, report))) => {
                self.plan = Some(plan);
                self.report = Some(report);
                self.revealed_at = self.ctx.input(|i| i.time);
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

    // ---------------------------------------------------------------- sidebar

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        ui.label(RichText::new("modbump").font(display(24.0)).color(TEXT));
        ui.label(RichText::new("New Minecraft, same mods").font(body(12.5)).color(FAINT));
        ui.add_space(18.0);

        let busy = self.phase.busy();
        let mut clicked = None;
        let mut remove = None;
        let add_height = 40.0;
        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - add_height - 8.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.instances.is_empty() {
                    ui.label(
                        RichText::new("No CurseForge or Prism instances on this computer yet.")
                            .font(body(13.0))
                            .color(MUTED),
                    );
                }
                let mut last_group: Option<&str> = None;
                for (idx, e) in self.instances.iter().enumerate() {
                    if last_group != Some(e.group.as_str()) {
                        if last_group.is_some() {
                            ui.add_space(14.0);
                        }
                        ui.label(RichText::new(&e.group).font(medium(12.5)).color(FAINT));
                        ui.add_space(2.0);
                        last_group = Some(e.group.as_str());
                    }
                    let sub = match self.detected.get(&e.inst.dir) {
                        _ if e.inst.is_detected() => e.inst.summary(),
                        Some(Err(_)) => "Version unknown".into(),
                        _ => "Reading mods…".into(),
                    };
                    let resp = instance_row(ui, &e.inst.name, &sub, e.mods, self.selected == Some(idx), busy)
                        .on_hover_text(display_path(&e.inst.dir));
                    if resp.clicked() && !busy && self.selected != Some(idx) {
                        clicked = Some(idx);
                    }
                    if let Some(folder) = &e.saved {
                        resp.context_menu(|ui| {
                            if ui.button("Remove from list").clicked() {
                                remove = Some(folder.clone());
                            }
                        });
                    }
                }
            });

        ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
            let add = ui
                .add_enabled(
                    !busy,
                    egui::Button::new(RichText::new("+  Add folder").font(medium(13.5)).color(MUTED))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::new(1.0, LINE))
                        .min_size(vec2(ui.available_width(), 34.0)),
                )
                .on_hover_text("Any launcher: an instance, a .minecraft or server folder, or a folder full of them");
            if add.clicked() {
                self.add_folder();
            }
        });

        if let Some(idx) = clicked {
            self.select(idx);
        }
        if let Some(folder) = remove {
            self.remove_folder(&folder);
        }
    }

    // ---------------------------------------------------------------- main area

    fn main_area(&mut self, ui: &mut Ui) {
        let Some(source) = self.source().cloned() else {
            self.empty_state(ui);
            return;
        };
        let instances = self.all();
        let plan = instance::plan_target(&instances, &source, self.version.trim(), None);

        // Title row
        ui.horizontal(|ui| {
            ui.label(RichText::new(&source.name).font(display(28.0)).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                badge(ui, source.kind.label());
            });
        });
        ui.label(RichText::new(display_path(&source.dir)).font(body(12.0)).color(FAINT));
        ui.add_space(22.0);

        self.version_bridge(ui, &source, &plan);
        ui.add_space(24.0);

        // Mods
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mods").font(strong(15.0)).color(TEXT));
            ui.add_space(6.0);
            if let Some(r) = &self.report {
                summary_pills(ui, r);
            } else {
                let n = self.local_mods.len();
                let hint = match self.phase {
                    Phase::Checking => "checking…".to_owned(),
                    _ => format!("{n} in this instance"),
                };
                ui.label(RichText::new(hint).font(body(13.0)).color(MUTED));
            }
        });
        ui.add_space(8.0);
        let now = ui.input(|i| i.time);
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height() - 4.0).show(
            ui,
            |ui| {
                match &self.report {
                    Some(r) => {
                        let animating = slot_grid_report(ui, &r.mods, &r.game_version, r.older, now - self.revealed_at);
                        if animating {
                            ui.ctx().request_repaint();
                        }
                        attention_list(ui, r);
                    }
                    None => slot_grid_local(ui, &self.local_mods, self.phase == Phase::Checking, now),
                }
                if let Some(r) = &self.report {
                    if !r.copied.is_empty() {
                        ui.add_space(14.0);
                        let parts: Vec<String> = r
                            .copied
                            .iter()
                            .map(|c| format!("{} {}", copy_label(c.category), human(c.bytes)))
                            .collect();
                        let lead = if self.phase == Phase::Done { "Copied" } else { "Will copy" };
                        ui.label(RichText::new(format!("{lead}: {}", parts.join(", "))).font(body(12.5)).color(FAINT));
                    }
                }
            },
        );
    }

    /// The big "26.3 → 26.4.1" header: the thing this app is about.
    fn version_bridge(&mut self, ui: &mut Ui, source: &Instance, plan: &anyhow::Result<TargetPlan>) {
        let busy = self.phase.busy();
        let from = if source.is_detected() { source.game_version.clone() } else { "?".into() };
        let frame = Frame::new()
            .fill(SURFACE)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(26, 20));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                // From
                ui.vertical(|ui| {
                    ui.label(RichText::new("From").font(body(12.5)).color(FAINT));
                    ui.label(RichText::new(&from).font(display(44.0)).color(MUTED));
                    let sub = match self.detected.get(&source.dir) {
                        _ if source.is_detected() => format!("{}, {} mods", source.loader, self.local_mods.len()),
                        Some(Err(e)) => e.clone(),
                        _ => "Reading the mods to find the version…".into(),
                    };
                    ui.label(RichText::new(sub).font(body(13.0)).color(MUTED));
                });

                // Arrow: gold when going back to an older version.
                let accent = if self.older { GOLD } else { EMERALD };
                let (rect, _) = ui.allocate_exact_size(vec2(130.0, 70.0), Sense::hover());
                let y = rect.top() + 46.0;
                let (a, b) = (pos2(rect.left() + 18.0, y), pos2(rect.right() - 18.0, y));
                let p = ui.painter();
                let steps = 24;
                for i in 0..steps {
                    let t0 = i as f32 / steps as f32;
                    let t1 = (i + 1) as f32 / steps as f32;
                    let c = FAINT.lerp_to_gamma(accent, t1);
                    p.line_segment([a.lerp(b, t0), a.lerp(b, t1)], Stroke::new(2.0, c));
                }
                p.line_segment([b, b + vec2(-9.0, -7.0)], Stroke::new(2.0, accent));
                p.line_segment([b, b + vec2(-9.0, 7.0)], Stroke::new(2.0, accent));

                // To
                ui.vertical(|ui| {
                    ui.label(RichText::new("To").font(body(12.5)).color(FAINT));
                    let can_pick = !busy && self.phase != Phase::Done;
                    let shown = if self.version.is_empty() { "…" } else { self.version.trim() };
                    let r = ui
                        .horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let label = ui.add(
                                egui::Label::new(RichText::new(shown).font(display(44.0)).color(TEXT)).sense(Sense::click()),
                            );
                            let (cr, chevron) = ui.allocate_exact_size(vec2(18.0, 50.0), Sense::click());
                            let r = label | chevron;
                            if can_pick {
                                let col = if r.hovered() { TEXT } else { FAINT };
                                let c = cr.center() + vec2(0.0, 2.0);
                                let s = Stroke::new(2.0, col);
                                ui.painter().line_segment([c + vec2(-6.0, -3.0), c + vec2(0.0, 3.0)], s);
                                ui.painter().line_segment([c + vec2(0.0, 3.0), c + vec2(6.0, -3.0)], s);
                            }
                            r
                        })
                        .inner;
                    let r = if can_pick {
                        r.on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Pick another Minecraft version, newer or older")
                    } else {
                        r
                    };
                    let open_for_shot = self.shot.as_mut().is_some_and(|s| {
                        let open = s.step == "picker" && !s.checked && !self.versions.is_empty();
                        s.checked |= open;
                        open
                    });
                    let open_cmd = if open_for_shot {
                        Some(egui::SetOpenCommand::Bool(true))
                    } else if r.clicked() && can_pick {
                        self.version_filter.clear();
                        Some(egui::SetOpenCommand::Toggle)
                    } else {
                        None
                    };
                    let popup_frame = Frame::new()
                        .fill(SURFACE_HI)
                        .corner_radius(CornerRadius::same(10))
                        .stroke(Stroke::new(1.0, LINE))
                        .inner_margin(Margin::same(8));
                    let from_v = source.game_version.clone();
                    let picked = egui::Popup::from_response(&r)
                        .open_memory(open_cmd)
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .gap(4.0)
                        .width(250.0)
                        .frame(popup_frame)
                        .show(|ui| self.version_list(ui, &from_v))
                        .and_then(|r| r.inner);
                    if let Some(v) = picked {
                        egui::Popup::close_all(ui.ctx());
                        self.pick_version(v);
                    }
                    let mut line = String::new();
                    if let Some(l) = &self.latest {
                        if *l == self.version.trim() {
                            line.push_str("Newest release. ");
                        }
                    }
                    match plan {
                        _ if self.phase == Phase::Done && self.done.is_some() => {
                            let t = self.done.as_ref().map(|t| t.name.clone()).unwrap_or_default();
                            let verb = if self.older { "Downgraded" } else { "Upgraded" };
                            ui.label(RichText::new(format!("{verb} into \"{t}\"")).font(body(13.0)).color(EMERALD));
                        }
                        Ok(p) => {
                            line.push_str(&capitalize(&p.describe()));
                            ui.label(RichText::new(line).font(body(13.0)).color(MUTED));
                        }
                        Err(e) => {
                            ui.label(RichText::new(format!("{e:#}")).font(body(13.0)).color(REDSTONE));
                        }
                    }
                    if self.older && self.phase != Phase::Done {
                        ui.label(
                            RichText::new(format!(
                                "Older than {from}. Worlds stay behind unless you turn them on: a world opened in an older Minecraft can break."
                            ))
                            .font(body(13.0))
                            .color(GOLD),
                        );
                    }
                    if let Some(l) = self.latest.clone() {
                        if l != self.version.trim() && !busy && self.phase != Phase::Done {
                            if ui.link(RichText::new(format!("Use the newest, {l}")).font(body(13.0))).clicked() {
                                self.pick_version(l);
                            }
                        }
                    }
                });
            });

            ui.add_space(16.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(line, CornerRadius::ZERO, LINE);
            ui.add_space(14.0);
            let mut changed = false;
            let worlds_hover = if self.older {
                "Careful: a world opened in an older Minecraft can break. Your originals stay in the old instance either way."
            } else {
                "Copied, so the old instance keeps its worlds"
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Bring along").font(medium(13.5)).color(MUTED));
                ui.add_space(6.0);
                ui.add_enabled_ui(!busy && self.phase != Phase::Done, |ui| {
                    changed |= chip(ui, &mut self.opts.settings, "Settings", "Video settings, keybinds, servers and every mod's config");
                    changed |= chip(ui, &mut self.opts.worlds, "Worlds", worlds_hover);
                    changed |= chip(ui, &mut self.opts.packs, "Packs & shaders", "Resource packs and shader packs");
                    changed |= chip(ui, &mut self.opts.maps, "Map data", "Xaero's, JourneyMap and VoxelMap waypoints and explored areas");
                });
            });
            if changed {
                self.reset();
            }
        });
    }

    fn empty_state(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.28);
            ui.label(RichText::new("Pick an instance").font(display(32.0)).color(TEXT));
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Choose what you want on another Minecraft version. modbump finds matching\nversions of its mods on Modrinth and brings your settings and worlds along.",
                )
                .font(body(14.5))
                .color(MUTED),
            );
            if self.instances.is_empty() {
                ui.add_space(16.0);
                if primary_button(ui, "Add a folder", true).clicked() {
                    self.add_folder();
                }
            }
        });
    }

    // ---------------------------------------------------------------- action bar

    fn action_bar(&mut self, ui: &mut Ui) {
        let Some(source) = self.source().cloned() else {
            ui.label(RichText::new("Mods come from Modrinth and are checked against its checksums.").font(body(12.5)).color(FAINT));
            return;
        };
        let version = self.version.trim().to_owned();
        let can_plan = instance::plan_target(&self.all(), &source, &version, None).is_ok();
        ui.horizontal(|ui| {
            ui.set_min_height(40.0);
            // Left: what's going on
            ui.vertical(|ui| {
                ui.add_space(2.0);
                if let Some(e) = &self.error {
                    ui.label(RichText::new(e).font(body(13.0)).color(REDSTONE));
                } else if self.phase == Phase::Upgrading {
                    let (done, total) = self.progress;
                    ui.label(RichText::new(&self.status).font(body(13.0)).color(MUTED));
                    let (rect, _) = ui.allocate_exact_size(vec2(320.0, 4.0), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(2), SLOT);
                    let mut fill = rect;
                    fill.set_width(rect.width() * done as f32 / total as f32);
                    ui.painter().rect_filled(fill, CornerRadius::same(2), EMERALD);
                } else if self.phase == Phase::Checking {
                    ui.label(RichText::new(&self.status).font(body(13.0)).color(MUTED));
                } else if let (Phase::Done, Some(t)) = (self.phase, &self.done) {
                    let note = match t.kind {
                        Kind::Folder => format!("\"{}\" is ready.", t.name),
                        k => format!("\"{}\" is ready. Restart {} to see it.", t.name, k.label()),
                    };
                    ui.label(RichText::new(note).font(medium(13.5)).color(EMERALD));
                } else if self.phase == Phase::Checked {
                    ui.label(RichText::new("Nothing has changed yet. Your old instance is only read, never changed.").font(body(13.0)).color(MUTED));
                } else {
                    ui.label(RichText::new("Checking only looks things up. Nothing is downloaded until you upgrade.").font(body(13.0)).color(FAINT));
                }
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match self.phase {
                Phase::Idle => {
                    if primary_button(ui, "Check mods", can_plan && !version.is_empty()).clicked() {
                        self.start_check();
                    }
                }
                Phase::Checking => {
                    primary_button(ui, "Checking…", false);
                    ui.spinner();
                }
                Phase::Checked => {
                    let verb = if self.older { "Downgrade" } else { "Upgrade" };
                    if primary_button(ui, &format!("{verb} to {version}"), true).clicked() {
                        self.start_upgrade();
                    }
                    if secondary_button(ui, "Check again").clicked() {
                        self.start_check();
                    }
                }
                Phase::Upgrading => {
                    primary_button(ui, if self.older { "Downgrading…" } else { "Upgrading…" }, false);
                }
                Phase::Done => {
                    if let Some(t) = self.done.clone() {
                        if primary_button(ui, "Open folder", true).clicked() {
                            open_folder(&t.dir);
                        }
                    }
                }
            });
        });
    }

    fn take_screenshot_if_ready(&mut self, ctx: &egui::Context) {
        let wants_check = self.shot.as_ref().is_some_and(|s| !matches!(s.step.as_str(), "select" | "picker") && !s.checked);
        if wants_check && self.latest.is_some() && self.source().is_some_and(|s| s.is_detected()) {
            if let Some(s) = &mut self.shot {
                s.checked = true;
            }
            self.start_check();
        }
        let Some(shot) = &mut self.shot else { return };
        let ready = match shot.step.as_str() {
            "select" => self.latest.is_some() && self.detecting.is_empty(),
            "picker" => shot.checked,
            "check" => self.phase == Phase::Checked,
            _ => self.phase == Phase::Done,
        };
        if !ready {
            return;
        }
        shot.frames += 1;
        // Leave time for the slot reveal and the icons to load.
        if shot.frames == 90 {
            let path = shot.path.clone();
            let ctx2 = ctx.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |image| {
                save_png(&path, &image);
                ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
                ctx2.request_repaint();
            })));
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg);
        }
        self.sync_direction();
        egui::Panel::left("sidebar")
            .resizable(false)
            .exact_size(268.0)
            .frame(Frame::new().fill(SIDEBAR).inner_margin(Margin { left: 18, right: 14, top: 20, bottom: 16 }))
            .show(ui, |ui| self.sidebar(ui));
        egui::Panel::bottom("actions")
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(32, 14)).stroke(Stroke::new(1.0, LINE)))
            .show(ui, |ui| self.action_bar(ui));
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin { left: 32, right: 32, top: 26, bottom: 8 }))
            .show(ui, |ui| self.main_area(ui));
        self.take_screenshot_if_ready(&ctx);
    }
}

// -------------------------------------------------------------------- widgets

fn instance_row(ui: &mut Ui, name: &str, sub: &str, mods: usize, selected: bool, busy: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 50.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, CornerRadius::same(7), SURFACE);
        let bar = Rect::from_min_size(rect.left_top() + vec2(0.0, 12.0), vec2(3.0, rect.height() - 24.0));
        p.rect_filled(bar, CornerRadius::same(2), EMERALD);
    } else if resp.hovered() && !busy {
        p.rect_filled(rect, CornerRadius::same(7), SURFACE.gamma_multiply(0.55));
    }
    let x = rect.left() + 14.0;
    let name_color = if selected { TEXT } else { TEXT.gamma_multiply(0.88) };
    p.text(pos2(x, rect.top() + 9.0), Align2::LEFT_TOP, name, medium(14.5), name_color);
    p.text(pos2(x, rect.top() + 29.0), Align2::LEFT_TOP, sub, body(12.5), MUTED);
    p.text(pos2(rect.right() - 10.0, rect.center().y), Align2::RIGHT_CENTER, mods.to_string(), display(15.0), FAINT);
    resp
}

fn badge(ui: &mut Ui, text: &str) {
    Frame::new()
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(medium(12.5)).color(MUTED));
        });
}

fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> egui::Response {
    let fill = if enabled { EMERALD } else { SURFACE };
    let color = if enabled { ON_EMERALD } else { FAINT };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).font(strong(15.0)).color(color))
            .fill(fill)
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(170.0, 40.0)),
    )
}

fn secondary_button(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(text).font(medium(14.0)).color(MUTED))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, LINE))
            .corner_radius(CornerRadius::same(8))
            .min_size(vec2(0.0, 40.0)),
    )
}

/// A toggle pill with a hand-drawn tick.
fn chip(ui: &mut Ui, on: &mut bool, text: &str, hover: &str) -> bool {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), medium(13.5), TEXT);
    let size = vec2(galley.size().x + 44.0, 34.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let p = ui.painter();
    let (fill, stroke, text_color) = if *on {
        (EMERALD.gamma_multiply(0.14), Stroke::new(1.0, EMERALD.gamma_multiply(0.7)), TEXT)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, LINE), MUTED)
    };
    let fill = if resp.hovered() && enabled && !*on { SURFACE } else { fill };
    p.rect(rect, CornerRadius::same(17), fill, stroke, StrokeKind::Inside);
    let c = pos2(rect.left() + 19.0, rect.center().y);
    if *on {
        let s = Stroke::new(2.0, EMERALD);
        p.line_segment([c + vec2(-5.0, 0.0), c + vec2(-1.5, 3.5)], s);
        p.line_segment([c + vec2(-1.5, 3.5), c + vec2(5.0, -4.0)], s);
    } else {
        p.circle_stroke(c, 5.0, Stroke::new(1.5, FAINT));
    }
    let text_color = if enabled { text_color } else { text_color.gamma_multiply(0.6) };
    p.galley_with_override_text_color(pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0), galley, text_color);
    let clicked = resp.clicked() && enabled;
    if clicked {
        *on = !*on;
    }
    resp.on_hover_text(hover);
    clicked
}

fn status_color(s: &ModStatus) -> Color32 {
    match s {
        ModStatus::Updated => EMERALD,
        ModStatus::UpdatedNearby(_) => GOLD,
        ModStatus::AddedDependency => LAPIS,
        ModStatus::AlreadyThere => MUTED,
        ModStatus::NotUpdatedYet | ModStatus::NotOnModrinth | ModStatus::Failed(_) => REDSTONE,
    }
}

const SLOT_SIZE: f32 = 58.0;
const SLOT_GAP: f32 = 6.0;

/// Lay out `n` inventory slots, wrapping to the available width.
fn slot_rects(ui: &mut Ui, n: usize) -> Vec<Rect> {
    let width = ui.available_width();
    let per_row = (((width + SLOT_GAP) / (SLOT_SIZE + SLOT_GAP)).floor() as usize).max(1);
    let rows = n.div_ceil(per_row).max(1);
    let height = rows as f32 * (SLOT_SIZE + SLOT_GAP) - SLOT_GAP;
    let (area, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    (0..n)
        .map(|i| {
            let (r, c) = (i / per_row, i % per_row);
            Rect::from_min_size(
                area.left_top() + vec2(c as f32 * (SLOT_SIZE + SLOT_GAP), r as f32 * (SLOT_SIZE + SLOT_GAP)),
                vec2(SLOT_SIZE, SLOT_SIZE),
            )
        })
        .collect()
}

/// An empty inventory slot: sunken, with the classic darker top-left and lighter bottom-right edge.
fn paint_slot(p: &egui::Painter, rect: Rect) {
    p.rect_filled(rect, CornerRadius::same(4), SLOT);
    let r = rect.shrink(0.5);
    let dark = Stroke::new(1.0, Color32::from_rgb(0x0e, 0x10, 0x13));
    let light = Stroke::new(1.0, Color32::from_rgb(0x2c, 0x31, 0x39));
    p.line_segment([r.left_bottom() - vec2(0.0, 3.0), r.left_top() + vec2(0.0, 3.0)], dark);
    p.line_segment([r.left_top() + vec2(3.0, 0.0), r.right_top() - vec2(3.0, 0.0)], dark);
    p.line_segment([r.right_top() + vec2(0.0, 3.0), r.right_bottom() - vec2(0.0, 3.0)], light);
    p.line_segment([r.left_bottom() + vec2(3.0, 0.0), r.right_bottom() - vec2(3.0, 0.0)], light);
}

fn initials(name: &str) -> String {
    let words: Vec<&str> = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    match words.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect::<String>(),
        [a, b, ..] => format!("{}{}", a.chars().next().unwrap_or('?'), b.chars().next().unwrap_or('?')),
    }
    .to_uppercase()
}

/// Before checking: slots with the mods' initials (pulsing while Modrinth is being asked).
fn slot_grid_local(ui: &mut Ui, names: &[(String, Option<String>)], checking: bool, now: f64) {
    if names.is_empty() {
        ui.label(RichText::new("This instance has no mods yet.").font(body(13.5)).color(MUTED));
        return;
    }
    let rects = slot_rects(ui, names.len());
    for (i, (rect, (name, icon))) in rects.iter().zip(names).enumerate() {
        let resp = ui.interact(*rect, ui.scope_id().with(("local", i)), Sense::hover());
        let p = ui.painter().clone();
        paint_slot(&p, *rect);
        // Waiting on Modrinth: a slow shimmer across the slots.
        let alpha = if checking {
            0.35 + 0.4 * ((now * 3.0 - i as f64 * 0.35).sin() as f32 * 0.5 + 0.5)
        } else {
            0.8
        };
        match icon {
            Some(url) => {
                egui::Image::new(url.as_str())
                    .corner_radius(CornerRadius::same(4))
                    .tint(Color32::from_white_alpha((255.0 * alpha) as u8))
                    .paint_at(ui, Rect::from_center_size(rect.center() - vec2(0.0, 1.0), vec2(38.0, 38.0)));
            }
            None => {
                p.text(rect.center(), Align2::CENTER_CENTER, initials(name), display(17.0), FAINT.gamma_multiply(alpha));
            }
        }
        resp.on_hover_text(name);
    }
    if checking {
        ui.ctx().request_repaint();
    }
}

/// After checking: each slot shows the mod's icon and lights up in its ore colour, one after
/// another. Returns true while the reveal is still running.
fn slot_grid_report(ui: &mut Ui, mods: &[ModOutcome], mc: &str, older: bool, since: f64) -> bool {
    let rects = slot_rects(ui, mods.len());
    let mut animating = false;
    for (i, (rect, m)) in rects.iter().zip(mods).enumerate() {
        let t = ((since - i as f64 * 0.035) / 0.28).clamp(0.0, 1.0) as f32;
        animating |= t < 1.0;
        let color = status_color(&m.status);
        let resp = ui.interact(*rect, ui.scope_id().with(("mod", i)), Sense::hover());
        let p = ui.painter().clone();
        paint_slot(&p, *rect);
        if resp.hovered() {
            p.rect_filled(*rect, CornerRadius::same(4), Color32::from_white_alpha(10));
        }
        let icon_rect = Rect::from_center_size(rect.center() - vec2(0.0, 1.0), vec2(38.0, 38.0));
        let usable = matches!(
            m.status,
            ModStatus::Updated | ModStatus::UpdatedNearby(_) | ModStatus::AddedDependency | ModStatus::AlreadyThere
        );
        let strength = t * if usable { 1.0 } else { 0.35 };
        match &m.icon_url {
            Some(url) => {
                egui::Image::new(url.as_str())
                    .corner_radius(CornerRadius::same(4))
                    .tint(Color32::from_white_alpha((255.0 * strength) as u8))
                    .paint_at(ui, icon_rect);
            }
            None => {
                p.text(rect.center(), Align2::CENTER_CENTER, initials(&m.name), display(17.0), FAINT.gamma_multiply(t.max(0.3)));
            }
        }
        // Ore light: a coloured bar along the bottom of the slot.
        let bar = Rect::from_min_max(pos2(rect.left() + 7.0, rect.bottom() - 5.0), pos2(rect.right() - 7.0, rect.bottom() - 3.0));
        p.rect_filled(bar, CornerRadius::same(1), color.gamma_multiply(t * 0.9));
        if m.disabled {
            p.text(rect.right_top() + vec2(-5.0, 3.0), Align2::RIGHT_TOP, "off", body(10.0), MUTED);
        }
        resp.on_hover_ui(|ui| {
            ui.set_max_width(300.0);
            ui.label(RichText::new(&m.name).font(strong(14.0)).color(TEXT));
            ui.label(RichText::new(status_sentence(m, mc, older)).font(body(13.0)).color(color));
            if let Some(f) = &m.new_file {
                ui.label(RichText::new(format!("New: {f}")).font(body(12.0)).color(FAINT));
            }
            if let Some(f) = &m.old_file {
                ui.label(RichText::new(format!("Was: {f}")).font(body(12.0)).color(FAINT));
            }
        });
    }
    animating
}

fn status_sentence(m: &ModOutcome, mc: &str, older: bool) -> String {
    let off = if m.disabled { " Stays turned off, like before." } else { "" };
    match &m.status {
        ModStatus::Updated => format!("Ready, built for {mc}.{off}"),
        ModStatus::UpdatedNearby(v) => format!("Uses the {v} build. Hotfix releases rarely break mods.{off}"),
        ModStatus::AddedDependency => "Added because another mod needs it.".into(),
        ModStatus::AlreadyThere => "Already in the new instance.".into(),
        ModStatus::NotUpdatedYet if older => format!("No build for {mc} on Modrinth.{off}"),
        ModStatus::NotUpdatedYet => format!("No build for {mc} yet. Check back later.{off}"),
        ModStatus::NotOnModrinth => "Not on Modrinth. Move it yourself if it still works.".into(),
        ModStatus::Failed(e) => format!("Download failed: {e}"),
    }
}

fn summary_pills(ui: &mut Ui, r: &Report) {
    let count = |f: &dyn Fn(&ModStatus) -> bool| r.mods.iter().filter(|m| f(&m.status)).count();
    let ready = count(&|s| matches!(s, ModStatus::Updated | ModStatus::AlreadyThere));
    let nearby = count(&|s| matches!(s, ModStatus::UpdatedNearby(_)));
    let deps = count(&|s| *s == ModStatus::AddedDependency);
    let missing = count(&|s| matches!(s, ModStatus::NotUpdatedYet | ModStatus::NotOnModrinth | ModStatus::Failed(_)));
    for (n, label, color) in [
        (ready, "ready", EMERALD),
        (nearby, "on a nearby build", GOLD),
        (deps, "added", LAPIS),
        (missing, "missing", REDSTONE),
    ] {
        if n == 0 {
            continue;
        }
        Frame::new()
            .fill(color.gamma_multiply(0.13))
            .corner_radius(CornerRadius::same(20))
            .inner_margin(Margin::symmetric(9, 2))
            .show(ui, |ui| {
                ui.label(RichText::new(format!("{n} {label}")).font(medium(12.5)).color(color));
            });
    }
}

/// Mods that need a second look, spelled out under the grid.
fn attention_list(ui: &mut Ui, r: &Report) {
    let items: Vec<&ModOutcome> =
        r.mods.iter().filter(|m| !matches!(m.status, ModStatus::Updated | ModStatus::AlreadyThere)).collect();
    if items.is_empty() {
        return;
    }
    ui.add_space(14.0);
    for m in items {
        let color = status_color(&m.status);
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.0, color);
            ui.label(RichText::new(&m.name).font(medium(13.5)).color(TEXT));
            ui.label(RichText::new(status_sentence(m, &r.game_version, r.older)).font(body(13.0)).color(MUTED));
        });
    }
}

fn copy_label(category: &str) -> &'static str {
    match category {
        "settings" => "settings",
        "worlds" => "worlds",
        "packs" => "packs",
        _ => "map data",
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// "sodium-fabric-0.9.2+mc26.3.jar" -> "Sodium"
fn pretty_mod_name(file: &str) -> String {
    let stem = file.trim_end_matches(".disabled").trim_end_matches(".jar");
    let mut words = Vec::new();
    for part in stem.split(['-', '_', '+']) {
        let lower = part.to_lowercase();
        let is_mc = lower.starts_with("mc") && lower[2..].starts_with(|c: char| c.is_ascii_digit());
        if part.is_empty()
            || part.starts_with(|c: char| c.is_ascii_digit())
            || matches!(lower.as_str(), "fabric" | "forge" | "neoforge" | "quilt" | "mc" | "universal")
            || is_mc
        {
            if !words.is_empty() {
                break;
            }
            continue;
        }
        words.push(capitalize(part));
    }
    if words.is_empty() { stem.to_owned() } else { words.join(" ") }
}

/// The instance's mods with their Modrinth names and icons (one quick lookup, nothing downloaded).
fn preview_mods(client: &Client, inst: &Instance) -> anyhow::Result<Vec<(String, Option<String>)>> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(inst.mods_dir())?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".jar") || name.ends_with(".jar.disabled") {
            files.push((name.clone(), crate::modrinth::sha1_hex(&std::fs::read(e.path())?)));
        }
    }
    let hashes: Vec<String> = files.iter().map(|(_, h)| h.clone()).collect();
    let versions = client.identify(&hashes)?;
    let mut ids: Vec<String> = versions.values().map(|v| v.project_id.clone()).collect();
    ids.sort();
    ids.dedup();
    let projects: HashMap<String, (String, Option<String>)> =
        client.projects(&ids)?.into_iter().map(|p| (p.id, (p.title, p.icon_url))).collect();
    let mut out: Vec<(String, Option<String>)> = files
        .iter()
        .map(|(file, hash)| {
            versions
                .get(hash)
                .and_then(|v| projects.get(&v.project_id).cloned())
                .unwrap_or_else(|| (pretty_mod_name(file), None))
        })
        .collect();
    out.sort_by_key(|(n, _)| n.to_lowercase());
    Ok(out)
}

fn local_mod_names(inst: &Instance) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(inst.mods_dir())
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".jar") || n.ends_with(".jar.disabled"))
                .map(|n| pretty_mod_name(&n))
                .collect()
        })
        .unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

fn human(bytes: u64) -> String {
    let mb = bytes as f64 / 1_048_576.0;
    if mb >= 1.0 { format!("{mb:.0} MB") } else { format!("{:.0} KB", bytes as f64 / 1024.0) }
}

fn open_folder(path: &Path) {
    let cmd = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(cmd).arg(path).spawn();
}

/// Automatic screenshots for the README (built with --features screenshot):
/// MODBUMP_SCREENSHOT=out.png MODBUMP_SELECT="name" MODBUMP_STEP=select|picker|check|upgrade [MODBUMP_TO=26.1]
struct Shot {
    path: PathBuf,
    select: String,
    to: Option<String>,
    step: String,
    frames: u32,
    checked: bool,
}

impl Shot {
    fn from_env() -> Option<Self> {
        if !cfg!(feature = "screenshot") {
            return None;
        }
        Some(Self {
            path: std::env::var_os("MODBUMP_SCREENSHOT")?.into(),
            select: std::env::var("MODBUMP_SELECT").unwrap_or_default(),
            to: std::env::var("MODBUMP_TO").ok(),
            step: std::env::var("MODBUMP_STEP").unwrap_or_else(|_| "check".into()),
            frames: 0,
            checked: false,
        })
    }
}

fn save_png(path: &Path, image: &egui::ColorImage) {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
    if let Err(e) = image::save_buffer(path, &bytes, w as u32, h as u32, image::ColorType::Rgba8) {
        eprintln!("screenshot failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mod_names_from_files() {
        assert_eq!(pretty_mod_name("sodium-fabric-0.9.2+mc26.3.jar"), "Sodium");
        assert_eq!(pretty_mod_name("entity_model_features-3.3.12-26.3-fabric.jar"), "Entity Model Features");
        assert_eq!(pretty_mod_name("DistantHorizons-3.3.4-26.3-fabric-neoforge.jar.disabled"), "DistantHorizons");
        assert_eq!(initials("Entity Model Features"), "EM");
        assert_eq!(initials("Sodium"), "SO");
    }
}
