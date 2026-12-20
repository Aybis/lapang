use crate::access;
use crate::git;
use crate::model::{self, Id, can_trash, human};
use crate::scan::{self, Node, Progress, Tag};
use crate::ssd;
use crate::treemap;
use eframe::egui::{self, Color32, RichText};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

const GREEN: Color32 = Color32::from_rgb(90, 190, 110);
const YELLOW: Color32 = Color32::from_rgb(220, 170, 60);

struct Scanning {
    progress: Arc<Progress>,
    result: Receiver<std::io::Result<Node>>,
}

struct Confirm {
    id: Id,
    path: PathBuf,
    /// Filled in the background: a fresh git check, or `None` while running.
    status: Option<git::Status>,
    pending: Option<Receiver<git::Status>>,
}

#[derive(PartialEq)]
enum Tab {
    Contents,
    Candidates,
}

#[derive(PartialEq)]
enum View {
    Disk,
    Ssd,
}

/// Figures for the volume that was scanned, refreshed after a scan or a delete.
#[derive(Clone, Copy)]
struct Space {
    /// What System Settings calls available: includes purgeable space.
    available: u64,
    total: u64,
}

pub struct App {
    /// Folders visited before this one, as paths so deletions cannot misdirect them.
    history: Vec<PathBuf>,
    full_access: bool,
    view: View,
    drives: Option<Result<Vec<ssd::Drive>, String>>,
    /// Folder to open once the running scan finishes.
    focus: Option<PathBuf>,
    space: Option<Space>,
    input: String,
    root_path: PathBuf,
    tree: Option<Node>,
    scanning: Option<Scanning>,
    current: Id,
    candidates: Vec<Id>,
    worktrees: HashMap<PathBuf, git::Status>,
    worktree_rx: Option<Receiver<(PathBuf, git::Status)>>,
    tab: Tab,
    hovered: Option<Id>,
    menu: Option<(Id, egui::Pos2)>,
    confirm: Option<Confirm>,
    message: String,
}

enum Action {
    Open(Id),
    Reveal(Id),
    Trash(Id),
}

impl App {
    pub fn new(path: Option<PathBuf>, ctx: &egui::Context) -> Self {
        // Larger, higher-contrast text. Cmd +/- still adjusts it.
        ctx.set_zoom_factor(1.35);
        ctx.set_theme(egui::Theme::Dark);
        ctx.all_styles_mut(|s| {
            s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(220);
        });
        let path = path.unwrap_or_else(|| "/".into());
        let mut app = App {
            history: Vec::new(),
            full_access: access::has_full_disk_access(),
            view: View::Disk,
            drives: None,
            focus: None,
            space: None,
            input: path.display().to_string(),
            root_path: PathBuf::new(),
            tree: None,
            scanning: None,
            current: Vec::new(),
            candidates: Vec::new(),
            worktrees: HashMap::new(),
            worktree_rx: None,
            tab: Tab::Contents,
            hovered: None,
            menu: None,
            confirm: None,
            message: String::new(),
        };
        app.go(path, ctx);
        app
    }

    /// Shows a folder. Anything inside the finished scan opens instantly; only a folder
    /// outside it (another volume, say) starts a new scan.
    fn go(&mut self, target: PathBuf, ctx: &egui::Context) {
        let target = match target.canonicalize() {
            Ok(p) => p,
            Err(e) => {
                self.message = format!("{}: {e}", target.display());
                return;
            }
        };
        self.view = View::Disk;
        if self.scanning.is_some() {
            self.focus = Some(target);
            return;
        }
        let other_volume =
            target.starts_with("/Volumes") && !self.root_path.starts_with("/Volumes");
        if let Some(tree) = &self.tree
            && target.starts_with(&self.root_path)
            && !other_volume
        {
            match model::find(tree, &self.root_path, &target) {
                Some(id) if model::get(tree, &id).is_dir => {
                    self.current = id;
                    self.tab = Tab::Contents;
                }
                _ => {
                    self.message = format!(
                        "{} tidak ada di hasil scan. Coba Scan ulang.",
                        target.display()
                    )
                }
            }
            return;
        }
        // Scan the whole startup disk, so every later jump is free.
        let root = if target.starts_with("/Volumes") || self.tree.is_none() && self.focus.is_none()
        {
            target.clone()
        } else {
            PathBuf::from("/")
        };
        self.start(root, ctx);
        self.focus = Some(target);
    }

    fn start(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.full_access = access::has_full_disk_access();
        let progress = Arc::new(Progress::default());
        let (tx, rx) = mpsc::channel();
        let (p, r, ctx) = (progress.clone(), path.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(scan::scan(&r, &p));
            ctx.request_repaint();
        });
        self.root_path = path;
        self.scanning = Some(Scanning {
            progress,
            result: rx,
        });
        self.tree = None;
        self.current.clear();
        self.history.clear();
        self.candidates.clear();
        self.worktrees.clear();
        self.worktree_rx = None;
        self.confirm = None;
        self.menu = None;
        self.focus = None;
        self.message.clear();
    }

    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(s) = &self.scanning {
            match s.result.try_recv() {
                Ok(result) => {
                    let cancelled = s.progress.cancel.load(Relaxed);
                    let errors = s.progress.errors.load(Relaxed);
                    let blocked = s.progress.blocked.load(Relaxed);
                    self.scanning = None;
                    match result {
                        Ok(mut tree) if !cancelled => {
                            self.refresh_space();
                            self.add_hidden(&mut tree);
                            if errors > 0 {
                                self.message = format!(
                                    "Tidak terbaca: {blocked} diblokir privasi macOS, {} milik sistem/root atau lainnya.",
                                    errors.saturating_sub(blocked)
                                );
                            }
                            self.candidates = model::candidates(&tree);
                            self.check_worktrees(&tree, ctx);
                            self.tree = Some(tree);
                            if let Some(target) = self.focus.take() {
                                self.go(target, ctx);
                            }
                        }
                        Ok(_) => self.message = "Scan dibatalkan.".into(),
                        Err(e) => self.message = format!("Gagal scan: {e}"),
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(100))
                }
                Err(_) => {
                    self.scanning = None;
                    self.message = "Scan berhenti tidak terduga.".into();
                }
            }
        }
        if let Some(rx) = &self.worktree_rx {
            self.worktrees.extend(rx.try_iter());
        }
    }

    fn refresh_space(&mut self) {
        self.space = model::disk_space(&self.root_path).map(|(free, total)| Space {
            available: model::available(&self.root_path).unwrap_or(free),
            total,
        });
    }

    /// Swap, the sealed system volumes and unreadable folders take space that no file
    /// walk can see. Show it, so the total matches what the disk really uses.
    fn add_hidden(&self, tree: &mut Node) {
        if self.root_path != std::path::Path::new("/") {
            return;
        }
        let Some((free, total)) = model::disk_space(&self.root_path) else {
            return;
        };
        model::add_hidden(tree, total.saturating_sub(free));
    }

    fn check_worktrees(&mut self, tree: &Node, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = self
            .candidates
            .iter()
            .filter(|id| model::get(tree, id).tag == Tag::Worktree)
            .map(|id| model::path_of(tree, &self.root_path, id))
            .collect();
        let (tx, rx): (Sender<_>, _) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for path in paths {
                let status = git::check(&path);
                if tx.send((path, status)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        self.worktree_rx = Some(rx);
    }

    fn apply(&mut self, action: Action, ctx: &egui::Context) {
        let Some(tree) = &self.tree else { return };
        match action {
            Action::Open(id) => {
                let node = model::get(tree, &id);
                if node.is_dir {
                    self.current = id;
                    self.tab = Tab::Contents;
                }
            }
            Action::Reveal(id) => {
                let path = model::path_of(tree, &self.root_path, &id);
                if let Err(e) = std::process::Command::new("open")
                    .arg("-R")
                    .arg(&path)
                    .spawn()
                {
                    self.message = e.to_string();
                }
            }
            Action::Trash(id) => {
                if model::get(tree, &id).synthetic {
                    return;
                }
                let path = model::path_of(tree, &self.root_path, &id);
                if let Err(why) = can_trash(&path, &self.root_path, &scan::home()) {
                    self.message = format!("Tidak bisa dihapus: {why}");
                    return;
                }
                // `.git` directory or file: check the state again, right before asking.
                let pending = path.join(".git").exists().then(|| {
                    let (tx, rx) = mpsc::channel();
                    let (p, ctx) = (path.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let _ = tx.send(git::check(&p));
                        ctx.request_repaint();
                    });
                    rx
                });
                self.confirm = Some(Confirm {
                    id,
                    path,
                    status: None,
                    pending,
                });
            }
        }
    }

    fn trash(&mut self, confirm: Confirm) {
        let Some(tree) = &mut self.tree else { return };
        let is_worktree = model::get(tree, &confirm.id).tag == Tag::Worktree;
        let common = is_worktree
            .then(|| git::common_dir(&confirm.path))
            .flatten();

        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        if let Err(e) = context.delete(&confirm.path) {
            self.message = format!("Gagal memindahkan ke Trash: {e}");
            return;
        }
        let size = human(model::get(tree, &confirm.id).size);
        self.message =
            format!("{size} dipindahkan ke Trash. Ruang baru lega setelah Trash dikosongkan.");
        if let Some(common) = common
            && let Err(e) = git::unregister(&common, &confirm.path)
        {
            self.message += &format!(" Catatan worktree belum dibersihkan: {e}");
        }
        // Indices after the removed node shift, so everything derived is rebuilt.
        model::remove(tree, &confirm.id);
        if self.current.starts_with(&confirm.id) {
            self.current.truncate(confirm.id.len() - 1);
        } else if let Some((&removed, parent)) = confirm.id.split_last()
            && self.current.starts_with(parent)
            && self.current.len() > parent.len()
        {
            let i = &mut self.current[parent.len()];
            if *i > removed {
                *i -= 1;
            }
        }
        self.candidates = model::candidates(tree);
        self.hovered = None;
        self.menu = None;
        self.refresh_space();
    }

    fn access_banner(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.colored_label(
            YELLOW,
            "Scan belum lengkap: Lapang belum punya Full Disk Access.",
        );
        ui.label("1. Buka pengaturan izin.  2. Nyalakan Lapang (kalau belum ada, klik + lalu pilih Lapang.app).  3. Buka ulang Lapang.");
        let mut result = Ok(());
        ui.horizontal(|ui| {
            if ui.button("Buka pengaturan izin").clicked() {
                result = access::open_settings();
            }
            if ui.button("Tampilkan Lapang.app").clicked() {
                result = access::reveal_app();
            }
            if ui.button("Buka ulang Lapang").clicked() {
                result = access::relaunch();
            }
        });
        if let Err(e) = result {
            self.message = e.to_string();
        }
        ui.add_space(4.0);
    }

    /// The folder on screen, if a scan is loaded.
    fn here(&self) -> Option<PathBuf> {
        self.tree
            .as_ref()
            .map(|t| model::path_of(t, &self.root_path, &self.current))
    }

    fn back(&mut self) {
        let Some(tree) = &self.tree else { return };
        // Skip entries that have since been deleted.
        while let Some(path) = self.history.pop() {
            if let Some(id) = model::find(tree, &self.root_path, &path) {
                self.current = id;
                self.tab = Tab::Contents;
                return;
            }
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.view, View::Disk, "Disk");
            if ui
                .selectable_value(&mut self.view, View::Ssd, "Kesehatan SSD")
                .clicked()
                && self.drives.is_none()
            {
                self.drives = Some(ssd::drives());
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(concat!("v", env!("CARGO_PKG_VERSION")));
                if let Some(space) = self.space {
                    ui.label(format!(
                        "Tersedia {} dari {}",
                        human(space.available),
                        human(space.total)
                    ))
                    .on_hover_text(
                        "Sama dengan System Settings: termasuk ruang yang bisa dibersihkan macOS.",
                    );
                }
            });
        });
        if self.view != View::Disk {
            return;
        }
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.input).desired_width(260.0));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button("Buka").clicked() || enter {
                let typed = self.input.trim().to_owned();
                let path = match typed.strip_prefix('~') {
                    Some(rest) => scan::home().join(rest.trim_start_matches('/')),
                    None => PathBuf::from(typed),
                };
                self.go(path, &ctx);
            }
            for (label, path) in [
                ("Seluruh disk", PathBuf::from("/")),
                ("Home", scan::home()),
                ("Library", scan::home().join("Library")),
            ] {
                if ui.button(label).clicked() {
                    self.go(path, &ctx);
                }
            }
            if ui
                .add_enabled(
                    self.scanning.is_none() && self.tree.is_some(),
                    egui::Button::new("Scan ulang"),
                )
                .clicked()
            {
                let here = self
                    .tree
                    .as_ref()
                    .map(|t| model::path_of(t, &self.root_path, &self.current));
                self.start(self.root_path.clone(), &ctx);
                self.focus = here;
            }
        });
        if let Some(tree) = &self.tree {
            let mut back = false;
            ui.horizontal_top(|ui| {
                // Outside the wrapping row, so a long path can never overlap the button.
                back = ui
                    .add_enabled(!self.history.is_empty(), egui::Button::new("⬅ Kembali"))
                    .clicked();
                ui.horizontal_wrapped(|ui| {
                    if ui.link(&tree.name).clicked() {
                        self.current.clear();
                    }
                    let mut node = tree;
                    for depth in 0..self.current.len() {
                        node = &node.children[self.current[depth]];
                        ui.label("›");
                        if ui.link(&node.name).clicked() {
                            self.current.truncate(depth + 1);
                            break;
                        }
                    }
                });
            });
            if back {
                self.back();
            }
        }
    }

    fn row(
        &self,
        ui: &mut egui::Ui,
        id: &Id,
        label: &str,
        of: u64,
        actions: &mut Vec<Action>,
        hovered: &mut Option<Id>,
    ) {
        let Some(tree) = &self.tree else { return };
        let node = model::get(tree, id);
        let fraction = if of == 0 {
            0.0
        } else {
            node.size as f32 / of as f32
        };
        let response = ui
            .scope_builder(egui::UiBuilder::new().sense(egui::Sense::click()), |ui| {
                ui.horizontal(|ui| {
                    // Laid out from the right so the button keeps its place under long names.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let allowed = if node.synthetic {
                            Err("bukan file")
                        } else {
                            let path = model::path_of(tree, &self.root_path, id);
                            can_trash(&path, &self.root_path, &scan::home())
                        };
                        let button =
                            ui.add_enabled(allowed.is_ok(), egui::Button::new("🗑").frame(false));
                        let button = match allowed {
                            Ok(()) => button.on_hover_text("Pindahkan ke Trash…"),
                            Err(why) => button.on_disabled_hover_text(why),
                        };
                        if button.clicked() {
                            actions.push(Action::Trash(id.clone()));
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            ui.add_sized(
                                [64.0, 16.0],
                                egui::Label::new(RichText::new(human(node.size)).monospace())
                                    .selectable(false),
                            );
                            let (bar, _) =
                                ui.allocate_exact_size([50.0, 6.0].into(), egui::Sense::hover());
                            ui.painter()
                                .rect_filled(bar, 2.0, ui.visuals().extreme_bg_color);
                            let mut fill = bar;
                            fill.set_width(bar.width() * fraction);
                            ui.painter()
                                .rect_filled(fill, 2.0, ui.visuals().selection.bg_fill);
                            if let Some((badge, color, tip)) = self.badge(node, id) {
                                ui.add(
                                    egui::Label::new(RichText::new(badge).small().color(color))
                                        .selectable(false),
                                )
                                .on_hover_text(tip);
                            }
                            let slash = if node.is_dir { "/" } else { "" };
                            ui.add(
                                egui::Label::new(format!("{label}{slash}"))
                                    .truncate()
                                    .selectable(false),
                            );
                        });
                    });
                });
            })
            .response;
        if response.hovered() {
            *hovered = Some(id.clone());
        }
        if response.clicked() {
            actions.push(Action::Open(id.clone()));
        }
        if !node.synthetic {
            response.context_menu(|ui| menu_items(ui, id, node.is_dir, actions));
        }
    }

    fn badge(&self, node: &Node, id: &Id) -> Option<(String, Color32, String)> {
        match node.tag {
            Tag::None => None,
            Tag::Safe(what) => Some((
                "AMAN".into(),
                GREEN,
                format!("{what}: dibuat ulang otomatis"),
            )),
            Tag::Check(what) => Some(("CEK".into(), YELLOW, format!("{what}: lihat isinya dulu"))),
            Tag::Worktree => {
                let path = model::path_of(self.tree.as_ref()?, &self.root_path, id);
                Some(match self.worktrees.get(&path) {
                    None => ("WORKTREE …".into(), Color32::GRAY, "sedang dicek".into()),
                    Some(s) if s.safe() => {
                        let mut tip = "bersih, merged, dan sudah di-push".to_owned();
                        if !s.ignored.is_empty() {
                            tip += &format!("\nHanya ada di sini: {}", s.ignored.join(", "));
                        }
                        ("WORKTREE AMAN".into(), GREEN, tip)
                    }
                    Some(s) => ("WORKTREE CEK".into(), YELLOW, s.problems.join("\n")),
                })
            }
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Contents, "Isi folder");
            let label = format!("Kandidat bersih ({})", self.candidates.len());
            ui.selectable_value(&mut self.tab, Tab::Candidates, label);
        });
        ui.separator();
        let Some(tree) = &self.tree else { return };
        let mut hovered = None;
        let row_height = ui.spacing().interact_size.y;
        let scroll = egui::ScrollArea::vertical().auto_shrink(false);
        match self.tab {
            Tab::Contents => {
                let node = model::get(tree, &self.current);
                scroll.show_rows(ui, row_height, node.children.len(), |ui, range| {
                    for i in range {
                        let mut id = self.current.clone();
                        id.push(i);
                        self.row(
                            ui,
                            &id,
                            &node.children[i].name,
                            node.size,
                            actions,
                            &mut hovered,
                        );
                    }
                });
            }
            Tab::Candidates => {
                let largest = self
                    .candidates
                    .first()
                    .map_or(0, |id| model::get(tree, id).size);
                scroll.show_rows(ui, row_height, self.candidates.len(), |ui, range| {
                    for id in &self.candidates[range] {
                        let path = model::path_of(tree, &self.root_path, id);
                        let short = path.strip_prefix(&self.root_path).unwrap_or(&path);
                        self.row(
                            ui,
                            id,
                            &short.display().to_string(),
                            largest,
                            actions,
                            &mut hovered,
                        );
                    }
                });
            }
        }
        self.hovered = hovered;
    }

    fn ssd_view(&mut self, ui: &mut egui::Ui) {
        if ui.button("Baca ulang").clicked() {
            self.drives = Some(ssd::drives());
        }
        ui.add_space(8.0);
        match &self.drives {
            None => {}
            Some(Err(e)) => {
                ui.colored_label(YELLOW, e);
            }
            Some(Ok(drives)) if drives.is_empty() => {
                ui.label(
                    "Tidak ada SSD NVMe dengan SMART. SSD lewat casing USB biasanya tidak terbaca.",
                );
            }
            Some(Ok(drives)) => {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, drive) in drives.iter().enumerate() {
                        drive_card(ui, i, drive);
                    }
                });
            }
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(confirm) = &mut self.confirm else {
            return;
        };
        if let Some(rx) = &confirm.pending
            && let Ok(status) = rx.try_recv()
        {
            confirm.status = Some(status);
            confirm.pending = None;
        }
        let Some(tree) = &self.tree else { return };
        let node = model::get(tree, &confirm.id);
        let (mut yes, mut no) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("confirm")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(format!("Pindahkan {} ke Trash?", human(node.size)));
            ui.label(RichText::new(confirm.path.display().to_string()).monospace());
            if confirm.pending.is_some() {
                ui.label("Mengecek git…");
            }
            if let Some(s) = &confirm.status {
                if s.safe() {
                    ui.colored_label(GREEN, "Git: bersih, merged, dan sudah di-push.");
                } else {
                    ui.colored_label(YELLOW, format!("Perhatian: {}", s.problems.join("; ")));
                }
                if !s.ignored.is_empty() {
                    ui.colored_label(
                        YELLOW,
                        format!("File yang hanya ada di sini: {}", s.ignored.join(", ")),
                    );
                }
            }
            if confirm.path.join(".git").is_dir() {
                ui.colored_label(
                    YELLOW,
                    "Ini repo utama: seluruh history dan worktree-nya ikut terdampak.",
                );
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                yes = ui
                    .add_enabled(
                        confirm.pending.is_none(),
                        egui::Button::new("Pindahkan ke Trash"),
                    )
                    .clicked();
                no = ui.button("Batal").clicked();
            });
        });
        if yes {
            if let Some(c) = self.confirm.take() {
                self.trash(c);
            }
        } else if no || modal.should_close() {
            self.confirm = None;
        }
    }
}

fn drive_card(ui: &mut egui::Ui, index: usize, drive: &ssd::Drive) {
    let h = &drive.health;
    let (word, color) = match h.verdict() {
        ssd::Verdict::Good => ("Baik", GREEN),
        ssd::Verdict::Worn => ("Hampir aus", YELLOW),
        ssd::Verdict::Warning => ("Peringatan", Color32::from_rgb(230, 90, 80)),
    };
    egui::Frame::group(ui.style())
        .inner_margin(16.0)
        .show(ui, |ui| {
            ui.heading(&drive.model);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}%", h.percent()))
                        .size(56.0)
                        .strong()
                        .color(color),
                );
                ui.vertical(|ui| {
                    ui.label(RichText::new(word).size(24.0).color(color));
                    ui.label(format!("Suhu {} °C", h.temperature_c));
                });
            });
            ui.add_space(8.0);
            egui::Grid::new(("smart", index))
                .num_columns(2)
                .striped(true)
                .spacing([48.0, 6.0])
                .show(ui, |ui| {
                    let tb = |b: u128| human(u64::try_from(b).unwrap_or(u64::MAX));
                    for (name, value) in [
                        ("Total data ditulis", tb(h.bytes_written)),
                        ("Total data dibaca", tb(h.bytes_read)),
                        ("Umur terpakai", format!("{}%", h.used_percent)),
                        (
                            "Spare tersisa",
                            format!("{}% (batas {}%)", h.spare, h.spare_threshold),
                        ),
                        ("Jam menyala", h.power_on_hours.to_string()),
                        ("Jumlah dinyalakan", h.power_cycles.to_string()),
                        ("Mati mendadak", h.unsafe_shutdowns.to_string()),
                        ("Error media", h.media_errors.to_string()),
                        ("Entri log error", h.error_log_entries.to_string()),
                        ("Critical warning", h.critical_warning.to_string()),
                        ("Firmware", drive.firmware.clone()),
                        ("Nomor seri", drive.serial.clone()),
                    ] {
                        ui.label(name);
                        ui.label(RichText::new(value).strong());
                        ui.end_row();
                    }
                });
        });
}

fn menu_items(ui: &mut egui::Ui, id: &Id, is_dir: bool, actions: &mut Vec<Action>) {
    if is_dir && ui.button("Buka").clicked() {
        actions.push(Action::Open(id.clone()));
        ui.close();
    }
    if ui.button("Tampilkan di Finder").clicked() {
        actions.push(Action::Reveal(id.clone()));
        ui.close();
    }
    if ui.button("Pindahkan ke Trash…").clicked() {
        actions.push(Action::Trash(id.clone()));
        ui.close();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx);
        let mut actions = Vec::new();
        let (before, depth) = (self.here(), self.history.len());

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        if self.view == View::Ssd {
            egui::CentralPanel::default().show(ui, |ui| self.ssd_view(ui));
            return;
        }
        if !self.full_access {
            egui::Panel::top("access").show(ui, |ui| self.access_banner(ui));
        }
        egui::Panel::bottom("status").show(ui, |ui| ui.label(&self.message));
        if self.tree.is_some() {
            egui::Panel::right("list")
                .default_size(400.0)
                .show(ui, |ui| self.side_panel(ui, &mut actions));
        }
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(s) = &self.scanning {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 3.0);
                    ui.spinner();
                    ui.heading(human(s.progress.bytes.load(Relaxed)));
                    ui.label(format!("{} file", s.progress.files.load(Relaxed)));
                    if ui.button("Batal").clicked() {
                        s.progress.cancel.store(true, Relaxed);
                    }
                });
            } else if let Some(tree) = &self.tree {
                let out = treemap::show(ui, tree, &self.current, self.hovered.as_ref());
                if out.up {
                    self.current.pop();
                }
                if let Some(id) = out.clicked {
                    actions.push(Action::Open(id));
                }
                if let Some(id) = out.secondary {
                    let pos = ui.input(|i| i.pointer.interact_pos()).unwrap_or_default();
                    self.menu = Some((id, pos));
                }
            } else {
                ui.centered_and_justified(|ui| ui.label("Pilih folder, lalu klik Scan."));
            }
        });

        // Right-click menu for a slice of the chart.
        if let (Some((id, pos)), Some(tree)) = (self.menu.clone(), &self.tree) {
            let node = model::get(tree, &id);
            let before = actions.len();
            let area = egui::Area::new(egui::Id::unique("arc-menu"))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(format!("{} · {}", node.name, human(node.size)));
                        if !node.synthetic {
                            menu_items(ui, &id, node.is_dir, &mut actions);
                        }
                    });
                });
            if actions.len() > before || area.response.clicked_elsewhere() {
                self.menu = None;
            }
        }

        if ctx.input(|i| i.key_pressed(egui::Key::Escape))
            && self.confirm.is_none()
            && self.menu.take().is_none()
        {
            self.current.pop();
        }
        // Any trash request invalidates ids, so apply one action per frame.
        if let Some(action) = actions.pop() {
            self.apply(action, &ctx);
        }
        self.confirm_dialog(&ctx);
        // A shorter history means this frame went back.
        if let Some(before) = before
            && self.history.len() >= depth
            && self.here().is_some_and(|now| now != before)
        {
            self.history.push(before);
        }
    }
}
