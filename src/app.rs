//! User interface. Each extra page lives in its own submodule.

mod apps_page;
mod history_page;
mod space;
mod wizard;

use crate::{
    admin::{self, TaskResult},
    analyzer,
    apps::InstalledApp,
    docker, history,
    platform::{self, DriveInfo, EmptyOutcome, TrashInfo},
    scan::{self, format_size, DeleteReport, DeleteTarget, Item, Progress, Risk, ScanRequest, ScanResult},
    xcode,
};
use eframe::egui::{self, Color32, CornerRadius, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::Ordering,
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::Duration,
};

const MB: u64 = 1024 * 1024;
const LARGE_FILE_THRESHOLDS: [u64; 5] = [100 * MB, 250 * MB, 500 * MB, 1024 * MB, 5 * 1024 * MB];
const TEMP_AGE_CHOICES: [u64; 4] = [1, 3, 7, 30];
const DUPLICATE_THRESHOLDS: [u64; 4] = [MB, 10 * MB, 100 * MB, 1024 * MB];

// Palette.
const ACCENT: Color32 = Color32::from_rgb(64, 104, 232);
const ACCENT_SOFT: Color32 = Color32::from_rgb(232, 239, 255);
const SIDEBAR: Color32 = Color32::from_rgb(24, 33, 52);
const SIDEBAR_HOVER: Color32 = Color32::from_rgb(42, 56, 84);
const SIDEBAR_TEXT: Color32 = Color32::from_rgb(226, 232, 243);
const SIDEBAR_MUTED: Color32 = Color32::from_rgb(146, 160, 186);
const BACKGROUND: Color32 = Color32::from_rgb(244, 246, 251);
const CARD_STROKE: Color32 = Color32::from_rgb(225, 230, 240);
const TEXT: Color32 = Color32::from_rgb(28, 36, 52);
const MUTED: Color32 = Color32::from_rgb(98, 110, 132);
const DANGER: Color32 = Color32::from_rgb(200, 52, 62);
const SUCCESS: Color32 = Color32::from_rgb(30, 135, 88);

fn tr(english: bool, vi: &'static str, en: &'static str) -> &'static str {
    if english {
        en
    } else {
        vi
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    /// The cleanup wizard, including its final report.
    Wizard,
    /// Large and duplicate files, with their results.
    Find,
    Space,
    Apps,
    History,
}

/// The single background task that may run at a time.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Scan,
    Delete,
    /// The cleanup wizard scanning or cleaning.
    Wizard,
    Analyze,
    LoadApps,
    TrashApp,
}

enum WorkerMsg {
    Scanned(ScanResult),
    Deleted(DeleteReport),
    WizardScanned(Box<wizard::Found>),
    WizardDone(Box<wizard::Outcome>),
    Analyzed(analyzer::Tree),
    AppsLoaded(Vec<InstalledApp>),
    AppTrashed(InstalledApp, Result<(), String>),
}

/// Last outcome shown in the status bar. Rendered in the current language.
enum Status {
    Welcome,
    ScanDone {
        found: usize,
        bytes: u64,
        cancelled: bool,
        skipped_cloud: u64,
    },
    Deleted {
        deleted: usize,
        freed: u64,
        failed: usize,
        missing: usize,
        trashed: bool,
    },
    /// A message already written in the language that was active when it happened.
    Text(Tone, String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tone {
    Info,
    Success,
    Warning,
    Error,
}

enum Dialog {
    Delete { acknowledged: bool, to_trash: bool },
    ClearHistory,
    TrashApp(InstalledApp),
}

pub struct CleanerApp {
    ctx: egui::Context,
    english: bool,
    page: Page,
    // Results.
    items: Vec<Item>,
    visible: Vec<usize>,
    filter_dirty: bool,
    search: String,
    show_risk: [bool; 3],
    last_scan: Option<ScanRequest>,
    // Cleanup wizard.
    wizard: wizard::Wizard,
    // Large and duplicate files.
    large_min_size: u64,
    folder: Option<PathBuf>,
    duplicate_min_size: u64,
    duplicate_folder: Option<PathBuf>,
    // Background work.
    job: Option<Job>,
    progress: Arc<Progress>,
    tx: Sender<WorkerMsg>,
    rx: Receiver<WorkerMsg>,
    status: Status,
    dialog: Option<Dialog>,
    drives: Vec<DriveInfo>,
    // Disk usage page.
    tree: Option<analyzer::Tree>,
    space_current: usize,
    // Installed apps page.
    installed_apps: Option<Vec<InstalledApp>>,
    apps_search: String,
    // History page.
    history_entries: Vec<history::Entry>,
    history_loaded: bool,
}

fn risk_index(risk: Risk) -> usize {
    match risk {
        Risk::Normal => 0,
        Risk::Warning => 1,
        Risk::Dangerous => 2,
    }
}

fn risk_label(risk: Risk, english: bool) -> &'static str {
    match risk {
        Risk::Normal => tr(english, "An toàn", "Safe"),
        Risk::Warning => tr(english, "Nên xem lại", "Review"),
        Risk::Dangerous => tr(english, "Cẩn thận", "Careful"),
    }
}

fn risk_color(risk: Risk) -> Color32 {
    match risk {
        Risk::Normal => Color32::from_rgb(30, 135, 88),
        Risk::Warning => Color32::from_rgb(170, 110, 10),
        Risk::Dangerous => Color32::from_rgb(196, 50, 60),
    }
}

fn risk_fill(risk: Risk) -> Color32 {
    match risk {
        Risk::Normal => Color32::from_rgb(226, 246, 235),
        Risk::Warning => Color32::from_rgb(255, 243, 214),
        Risk::Dangerous => Color32::from_rgb(253, 230, 232),
    }
}

/// Foreground and background colors for a message tone.
fn tone_colors(tone: Tone) -> (Color32, Color32) {
    match tone {
        Tone::Info => (ACCENT, ACCENT_SOFT),
        Tone::Success => (SUCCESS, Color32::from_rgb(226, 246, 235)),
        Tone::Warning => (Color32::from_rgb(150, 96, 8), Color32::from_rgb(255, 243, 214)),
        Tone::Error => (DANGER, Color32::from_rgb(253, 230, 232)),
    }
}

/// A round colored badge with a check mark, "i" or "!" drawn on it.
/// Drawn by hand so it never depends on emoji fonts being available.
fn icon_badge(ui: &mut egui::Ui, tone: Tone, radius: f32) {
    let (fg, _) = tone_colors(tone);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(radius * 2.0, radius * 2.0), egui::Sense::hover());
    let painter = ui.painter();
    let c = rect.center();
    painter.circle_filled(c, radius, fg);
    match tone {
        Tone::Success => {
            let r = radius;
            let points = vec![c + egui::vec2(-0.45 * r, 0.0), c + egui::vec2(-0.1 * r, 0.35 * r), c + egui::vec2(0.5 * r, -0.35 * r)];
            painter.add(egui::Shape::line(points, Stroke::new((r * 0.22).max(1.6), Color32::WHITE)));
        }
        Tone::Info | Tone::Warning | Tone::Error => {
            let glyph = if tone == Tone::Info { "i" } else { "!" };
            painter.text(c, egui::Align2::CENTER_CENTER, glyph, egui::FontId::proportional(radius * 1.35), Color32::WHITE);
        }
    }
}

fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

fn notice(ui: &mut egui::Ui, tone: Tone, text: impl Into<String>) {
    let (fg, bg) = tone_colors(tone);
    egui::Frame::new().fill(bg).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icon_badge(ui, tone, 8.0);
            ui.add(egui::Label::new(RichText::new(text.into()).color(fg)).wrap());
        });
    });
}

fn dialog_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(22))
        .shadow(egui::Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(40) })
}

fn primary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 34.0))
}

fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(Color32::WHITE).strong())
        .fill(DANGER)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 34.0))
}

fn secondary_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(TEXT))
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(8))
        .min_size(egui::vec2(0.0, 34.0))
}

fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(26.0).strong().color(TEXT));
    ui.label(RichText::new(subtitle).color(MUTED));
    ui.add_space(14.0);
}

pub fn setup_style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("noto_sans".to_owned(), egui::FontData::from_static(include_bytes!("../assets/NotoSans.ttf")).into());
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "noto_sans".to_owned());
    fonts.families.entry(egui::FontFamily::Monospace).or_default().push("noto_sans".to_owned());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::ThemePreference::Light);
    ctx.style_mut_of(egui::Theme::Light, |style| {
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = Color32::WHITE;
        visuals.window_corner_radius = CornerRadius::same(14);
        visuals.extreme_bg_color = Color32::WHITE;
        visuals.faint_bg_color = Color32::from_rgb(247, 249, 253);
        visuals.override_text_color = None;
        visuals.selection.bg_fill = ACCENT;
        visuals.hyperlink_color = ACCENT;
        for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active] {
            widget.corner_radius = CornerRadius::same(8);
        }
        visuals.widgets.inactive.bg_fill = Color32::from_rgb(236, 240, 248);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(236, 240, 248);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(222, 231, 250);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(222, 231, 250);
        visuals.widgets.active.bg_fill = ACCENT;
        // A visible outline makes checkboxes and drop-downs easy to spot on white cards.
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(178, 189, 210));
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(14.0, 6.0);
        style.spacing.interact_size.y = 28.0;
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(14.5));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(14.5));
        style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    });
}

impl CleanerApp {
    pub fn new(ctx: egui::Context) -> Self {
        let (tx, rx) = mpsc::channel();
        let drives = platform::drives();
        Self {
            ctx,
            english: platform::prefers_english(),
            page: Page::Wizard,
            items: Vec::new(),
            visible: Vec::new(),
            filter_dirty: true,
            search: String::new(),
            show_risk: [true; 3],
            last_scan: None,
            wizard: wizard::Wizard::new(&drives),
            large_min_size: 500 * MB,
            folder: None,
            duplicate_min_size: 10 * MB,
            duplicate_folder: None,
            job: None,
            progress: Arc::new(Progress::default()),
            tx,
            rx,
            status: Status::Welcome,
            dialog: None,
            drives,
            tree: None,
            space_current: 0,
            installed_apps: None,
            apps_search: String::new(),
            history_entries: Vec::new(),
            history_loaded: false,
        }
    }

    fn t(&self, vi: &'static str, en: &'static str) -> &'static str {
        tr(self.english, vi, en)
    }

    fn idle(&self) -> bool {
        self.job.is_none()
    }

    /// Runs `work` on a worker thread and wakes the UI when it finishes.
    fn spawn(&mut self, job: Job, work: impl FnOnce() -> WorkerMsg + Send + 'static) {
        self.job = Some(job);
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    fn start_scan(&mut self, request: ScanRequest) {
        if !self.idle() {
            return;
        }
        self.progress.reset();
        self.last_scan = Some(request.clone());
        let progress = self.progress.clone();
        self.spawn(Job::Scan, move || WorkerMsg::Scanned(scan::run_scan(&request, &progress)));
    }

    fn start_delete(&mut self, to_trash: bool) {
        if !self.idle() {
            return;
        }
        let chosen: Vec<DeleteTarget> = self.items.iter().filter(|item| item.selected).map(DeleteTarget::from).collect();
        if chosen.is_empty() {
            return;
        }
        self.spawn(Job::Delete, move || {
            let report = scan::delete_items(chosen, to_trash);
            let _ = history::append(&report.history);
            WorkerMsg::Deleted(report)
        });
    }

    /// Shows a message in the status bar.
    fn say(&mut self, tone: Tone, text: impl Into<String>) {
        self.status = Status::Text(tone, text.into());
    }

    fn handle_messages(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            self.job = None;
            match msg {
                WorkerMsg::Scanned(result) => {
                    self.status = Status::ScanDone {
                        found: result.items.len(),
                        bytes: result.items.iter().map(|item| item.size).sum(),
                        cancelled: result.cancelled,
                        skipped_cloud: result.skipped_cloud,
                    };
                    self.items = result.items;
                    self.search.clear();
                    self.show_risk = [true; 3];
                    self.filter_dirty = true;
                    self.page = Page::Find;
                }
                WorkerMsg::Deleted(report) => {
                    self.history_loaded = false;
                    self.drives = platform::drives();
                    let deleted: HashSet<PathBuf> = report.deleted.iter().cloned().collect();
                    self.items.retain(|item| !deleted.contains(&item.path));
                    for item in &mut self.items {
                        item.selected = false;
                    }
                    self.filter_dirty = true;
                    self.status = Status::Deleted {
                        deleted: report.deleted.len(),
                        freed: report.freed,
                        failed: report.failed,
                        missing: report.missing,
                        trashed: report.trashed,
                    };
                }
                WorkerMsg::Analyzed(tree) => self.analyzed(tree),
                WorkerMsg::WizardScanned(found) => self.wizard_scanned(*found),
                WorkerMsg::WizardDone(outcome) => self.wizard_done(*outcome),
                WorkerMsg::AppsLoaded(apps) => self.installed_apps = Some(apps),
                WorkerMsg::AppTrashed(app, result) => self.app_trashed(app, result),
            }
        }
    }

    fn status_text(&self) -> (Tone, String) {
        let en = self.english;
        match &self.status {
            Status::Welcome => (
                Tone::Info,
                tr(
                    en,
                    "Chọn ổ đĩa rồi bấm Bắt đầu quét. Không có tệp nào bị xóa cho đến khi bạn xem lại và xác nhận.",
                    "Pick your drives and press Start scan. Nothing is deleted until you review and confirm.",
                )
                .into(),
            ),
            Status::ScanDone { found, bytes, cancelled, skipped_cloud } => {
                let mut text = match (cancelled, en) {
                    (true, true) => format!("Scan stopped. Found {found} items ({}) before stopping.", format_size(*bytes)),
                    (true, false) => format!("Đã dừng quét. Tìm thấy {found} mục ({}) trước khi dừng.", format_size(*bytes)),
                    (false, true) => format!("Scan complete: {found} items, {} in total.", format_size(*bytes)),
                    (false, false) => format!("Quét xong: {found} mục, tổng {}.", format_size(*bytes)),
                };
                if *skipped_cloud > 0 {
                    text += &if en {
                        format!(" {skipped_cloud} cloud-only or system files were left out.")
                    } else {
                        format!(" Đã bỏ qua {skipped_cloud} tệp chỉ có trên cloud hoặc tệp hệ thống.")
                    };
                }
                (if *cancelled { Tone::Warning } else { Tone::Success }, text)
            }
            Status::Text(tone, text) => (*tone, text.clone()),
            Status::Deleted { deleted, freed, failed, missing, trashed } => {
                let mut text = match (trashed, en) {
                    (true, true) => format!(
                        "Moved {deleted} items ({}) to the Trash. The space is freed when you empty the Trash.",
                        format_size(*freed)
                    ),
                    (true, false) => format!(
                        "Đã chuyển {deleted} mục ({}) vào Thùng rác. Dung lượng được giải phóng khi bạn làm trống Thùng rác.",
                        format_size(*freed)
                    ),
                    (false, true) => format!("Freed {} by deleting {deleted} items.", format_size(*freed)),
                    (false, false) => format!("Đã giải phóng {} ({deleted} mục).", format_size(*freed)),
                };
                if *failed > 0 {
                    text += &if en {
                        format!(" {failed} files could not be deleted (locked or access denied) — close the apps using them and try again.")
                    } else {
                        format!(
                            " {failed} tệp không xóa được (đang được dùng hoặc không có quyền) — hãy đóng ứng dụng liên quan rồi thử lại."
                        )
                    };
                }
                if *missing > 0 {
                    text += &if en {
                        format!(" {missing} files no longer existed.")
                    } else {
                        format!(" {missing} tệp không còn tồn tại.")
                    };
                }
                (if *failed > 0 { Tone::Warning } else { Tone::Success }, text)
            }
        }
    }

    fn refresh_filter(&mut self) {
        if !self.filter_dirty {
            return;
        }
        let needle = self.search.trim().to_lowercase();
        let english = self.english;
        self.visible = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| self.show_risk[risk_index(item.risk())])
            .filter(|(_, item)| {
                needle.is_empty() || item.path_lower.contains(&needle) || item.category.label(english).to_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect();
        self.filter_dirty = false;
    }

    // ---------------------------------------------------------------- layout

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(SIDEBAR).inner_margin(Margin::symmetric(14, 18));
        egui::Panel::left("sidebar").resizable(false).exact_size(216.0).frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                egui::Frame::new().fill(ACCENT).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(9, 6)).show(
                    ui,
                    |ui| {
                        ui.label(RichText::new("SM").size(16.0).strong().color(Color32::WHITE));
                    },
                );
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("Strictly").size(17.0).strong().color(Color32::WHITE));
                    ui.label(RichText::new("Mac Cleaner").size(12.0).color(SIDEBAR_MUTED));
                });
            });
            ui.add_space(18.0);
            let find_label = if self.items.is_empty() {
                self.t("Tệp lớn & trùng lặp", "Large & duplicate files").to_string()
            } else {
                format!("{}  ({})", self.t("Tệp lớn & trùng lặp", "Large & duplicates"), self.items.len())
            };
            let nav = [
                (Some(self.t("DỌN DẸP", "CLEAN UP")), Page::Wizard, self.t("Dọn dẹp", "Clean up").to_string()),
                (Some(self.t("CÔNG CỤ", "TOOLS")), Page::Space, self.t("Dung lượng ổ đĩa", "Disk usage").to_string()),
                (None, Page::Find, find_label),
                (None, Page::Apps, self.t("Ứng dụng", "Applications").to_string()),
                (Some(self.t("NHẬT KÝ", "LOG")), Page::History, self.t("Lịch sử dọn dẹp", "Cleanup history").to_string()),
            ];
            for (group, page, label) in nav {
                if let Some(group) = group {
                    ui.add_space(6.0);
                    ui.label(RichText::new(group).size(11.0).strong().color(SIDEBAR_MUTED));
                }
                let active = self.page == page;
                let button = egui::Button::new(RichText::new(label).size(15.0).color(if active { Color32::WHITE } else { SIDEBAR_TEXT }))
                    .fill(if active { ACCENT } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(8))
                    .min_size(egui::vec2(ui.available_width(), 34.0));
                let response = ui.add(button);
                if response.hovered() && !active {
                    ui.painter().rect_filled(response.rect, CornerRadius::same(8), SIDEBAR_HOVER.gamma_multiply(0.35));
                }
                if response.clicked() {
                    self.page = page;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                ui.label(
                    RichText::new(self.t("Chạy hoàn toàn trên máy • Không telemetry", "Runs locally • No telemetry"))
                        .size(11.0)
                        .color(SIDEBAR_MUTED),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for (english, label) in [(false, "Tiếng Việt"), (true, "English")] {
                        let active = self.english == english;
                        let button =
                            egui::Button::new(RichText::new(label).size(13.0).color(if active { Color32::WHITE } else { SIDEBAR_MUTED }))
                                .fill(if active { SIDEBAR_HOVER } else { Color32::TRANSPARENT })
                                .stroke(Stroke::new(1.0, SIDEBAR_HOVER))
                                .corner_radius(CornerRadius::same(6));
                        if ui.add(button).clicked() && !active {
                            self.english = english;
                            self.filter_dirty = true;
                        }
                    }
                });
                ui.label(RichText::new(self.t("Ngôn ngữ", "Language")).size(11.0).color(SIDEBAR_MUTED));
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let frame = egui::Frame::new().fill(Color32::WHITE).stroke(Stroke::new(1.0, CARD_STROKE)).inner_margin(Margin::symmetric(18, 8));
        egui::Panel::bottom("status").resizable(false).frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| match self.job {
                Some(job) => {
                    ui.spinner();
                    let text = match job {
                        Job::Scan if self.progress.cancelled() => self.t("Đang dừng quét…", "Stopping scan…"),
                        Job::Scan => self.t("Đang quét…", "Scanning…"),
                        Job::Delete => self.t("Đang xóa các tệp đã chọn…", "Deleting selected files…"),
                        Job::Wizard if self.progress.cancelled() => self.t("Đang dừng…", "Stopping…"),
                        Job::Wizard => self.t("Đang dọn dẹp theo từng bước…", "Running the cleanup…"),
                        Job::Analyze => self.t("Đang phân tích dung lượng…", "Analyzing disk usage…"),
                        Job::LoadApps => self.t("Đang đọc danh sách ứng dụng…", "Reading your apps…"),
                        Job::TrashApp => self.t("Đang chuyển ứng dụng vào Thùng rác…", "Moving the app to the Trash…"),
                    };
                    ui.label(RichText::new(text).color(MUTED));
                }
                None => {
                    let (tone, text) = self.status_text();
                    icon_badge(ui, tone, 8.0);
                    ui.add(egui::Label::new(RichText::new(text).color(TEXT)).wrap());
                }
            });
        });
    }

    fn scan_progress(&mut self, ui: &mut egui::Ui) {
        let title = self.t("Đang quét…", "Scanning…");
        self.progress_card(ui, title);
    }

    /// Live progress of a scan, analysis or move, with a Stop button.
    fn progress_card(&mut self, ui: &mut egui::Ui, title: &str) {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(title).size(17.0).strong().color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let stopping = self.progress.cancelled();
                    if ui.add_enabled(!stopping, secondary_button(self.t("Dừng", "Stop"))).clicked() {
                        self.progress.cancel.store(true, Ordering::Relaxed);
                    }
                });
            });
            let files = self.progress.files.load(Ordering::Relaxed);
            let bytes = format_size(self.progress.bytes.load(Ordering::Relaxed));
            ui.label(
                RichText::new(if self.english {
                    format!("Found {files} files • {bytes}")
                } else {
                    format!("Đã tìm thấy {files} tệp • {bytes}")
                })
                .color(TEXT),
            );
            let current = self.progress.current.lock().map(|current| current.clone()).unwrap_or_default();
            if !current.is_empty() {
                ui.add(egui::Label::new(RichText::new(current).small().color(MUTED)).truncate());
            }
        });
        ui.add_space(12.0);
    }

    // ----------------------------------------------------------------- pages

    fn find_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            self.t("Tệp lớn & tệp trùng lặp", "Large & duplicate files"),
            self.t(
                "Tìm trong thư mục bạn chọn. Đây có thể là dữ liệu cá nhân, nên không mục nào được chọn sẵn.",
                "Searches a folder you pick. These may be personal files, so nothing is chosen for you.",
            ),
        );
        let idle = self.idle();
        ui.columns(2, |columns| {
            card(&mut columns[0], |ui| {
                ui.label(RichText::new(self.t("Tìm tệp lớn", "Find large files")).size(18.0).strong().color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(self.t(
                        "Liệt kê tệp lớn trong thư mục bạn chọn để bạn tự quyết định giữ hay xóa.",
                        "Lists big files in a folder you pick so you can decide what to keep.",
                    ))
                    .color(MUTED),
                );
                ui.horizontal(|ui| {
                    ui.label(self.t("Từ", "At least"));
                    egui::ComboBox::from_id_salt("threshold").selected_text(format_size(self.large_min_size)).show_ui(ui, |ui| {
                        for size in LARGE_FILE_THRESHOLDS {
                            ui.selectable_value(&mut self.large_min_size, size, format_size(size));
                        }
                    });
                });
                if let Some(folder) = &self.folder {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} {}", self.t("Thư mục:", "Folder:"), folder.display())).small().color(MUTED),
                        )
                        .truncate(),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(idle, primary_button(self.t("Chọn thư mục và quét…", "Choose folder & scan…"))).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            self.folder = Some(folder.clone());
                            self.start_scan(ScanRequest::LargeFiles { folder, min_size: self.large_min_size });
                        }
                    }
                    if let Some(folder) = self.folder.clone() {
                        if ui.add_enabled(idle, secondary_button(self.t("Quét lại", "Rescan"))).clicked() {
                            self.start_scan(ScanRequest::LargeFiles { folder, min_size: self.large_min_size });
                        }
                    }
                });
            });
            card(&mut columns[1], |ui| {
                ui.label(RichText::new(self.t("Tìm tệp trùng lặp", "Find duplicate files")).size(18.0).strong().color(TEXT));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(self.t(
                        "So sánh từng byte để tìm tệp giống hệt nhau. Mỗi nhóm giữ lại bản cũ nhất, chỉ liệt kê các bản thừa.",
                        "Compares every byte to find identical files. One copy (the oldest) is kept in each group; only the extra copies are listed.",
                    ))
                    .color(MUTED),
                );
                ui.horizontal(|ui| {
                    ui.label(self.t("Từ", "At least"));
                    egui::ComboBox::from_id_salt("duplicate-threshold").selected_text(format_size(self.duplicate_min_size)).show_ui(
                        ui,
                        |ui| {
                            for size in DUPLICATE_THRESHOLDS {
                                ui.selectable_value(&mut self.duplicate_min_size, size, format_size(size));
                            }
                        },
                    );
                });
                if let Some(folder) = &self.duplicate_folder {
                    ui.add(
                        egui::Label::new(
                            RichText::new(format!("{} {}", self.t("Thư mục:", "Folder:"), folder.display())).small().color(MUTED),
                        )
                        .truncate(),
                    );
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.add_enabled(idle, primary_button(self.t("Chọn thư mục và quét…", "Choose folder & scan…"))).clicked() {
                        if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                            self.duplicate_folder = Some(folder.clone());
                            self.start_scan(ScanRequest::Duplicates { folder, min_size: self.duplicate_min_size });
                        }
                    }
                    if let Some(folder) = self.duplicate_folder.clone() {
                        if ui.add_enabled(idle, secondary_button(self.t("Quét lại", "Rescan"))).clicked() {
                            self.start_scan(ScanRequest::Duplicates { folder, min_size: self.duplicate_min_size });
                        }
                    }
                });
            });
        });
        ui.add_space(12.0);
        self.results_section(ui);
    }

    fn results_section(&mut self, ui: &mut egui::Ui) {
        let subtitle = match &self.last_scan {
            Some(ScanRequest::LargeFiles { folder, min_size }) => {
                if self.english {
                    format!("Files of {} or more in {}", format_size(*min_size), folder.display())
                } else {
                    format!("Tệp từ {} trở lên trong {}", format_size(*min_size), folder.display())
                }
            }
            Some(ScanRequest::Cleanup { .. }) => {
                self.t("Tệp tạm và cache có thể xóa an toàn", "Temporary files and caches that can be removed").to_string()
            }
            Some(ScanRequest::Duplicates { folder, min_size }) => {
                if self.english {
                    format!("Extra copies of identical files of {} or more in {}", format_size(*min_size), folder.display())
                } else {
                    format!("Bản thừa của các tệp giống hệt nhau, từ {} trở lên, trong {}", format_size(*min_size), folder.display())
                }
            }
            Some(ScanRequest::DevCaches) => self
                .t("Cache của công cụ lập trình — sẽ tự tải lại khi cần", "Developer tool caches — downloaded again when needed")
                .to_string(),
            None => return,
        };
        if self.job == Some(Job::Scan) {
            self.scan_progress(ui);
            return;
        }
        ui.label(RichText::new(subtitle).strong().color(TEXT));
        if self.items.is_empty() {
            notice(ui, Tone::Success, self.t("Không còn gì ở đây.", "Nothing left here."));
            return;
        }

        // Toolbar: search and review-level filters.
        ui.horizontal_wrapped(|ui| {
            let hint = self.t("Tìm theo tên, thư mục hoặc nhóm…", "Search name, folder or group…");
            let search = ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(hint).desired_width(280.0));
            if search.changed() {
                self.filter_dirty = true;
            }
            ui.add_space(8.0);
            for risk in [Risk::Normal, Risk::Warning, Risk::Dangerous] {
                let count = self.items.iter().filter(|item| item.risk() == risk).count();
                if count == 0 {
                    continue;
                }
                let index = risk_index(risk);
                let shown = self.show_risk[index];
                let text = RichText::new(format!("{}  {count}", risk_label(risk, self.english))).color(if shown {
                    risk_color(risk)
                } else {
                    MUTED
                });
                let button = egui::Button::new(text)
                    .fill(if shown { risk_fill(risk) } else { Color32::WHITE })
                    .stroke(Stroke::new(1.0, if shown { risk_color(risk).gamma_multiply(0.4) } else { CARD_STROKE }))
                    .corner_radius(CornerRadius::same(14));
                if ui.add(button).on_hover_text(self.t("Hiện/ẩn nhóm này", "Show/hide this group")).clicked() {
                    self.show_risk[index] = !shown;
                    self.filter_dirty = true;
                }
            }
        });
        ui.label(
            RichText::new(self.t(
                "An toàn = cache đã nhận diện • Nên xem lại = tệp tạm, dump, bộ cài cũ, model AI • Cẩn thận = tệp lớn hoặc bản trùng lặp, có thể là dữ liệu cá nhân",
                "Safe = recognized cache • Review = temp file, crash dump, old installer, AI model • Careful = large file or duplicate copy that may be personal data",
            ))
            .small()
            .color(MUTED),
        );
        self.refresh_filter();
        ui.add_space(4.0);

        // Selection bar.
        let (selected_count, selected_bytes) =
            self.items.iter().filter(|item| item.selected).fold((0usize, 0u64), |(count, bytes), item| (count + 1, bytes + item.size));
        let visible_dangerous = self.visible.iter().any(|&index| self.items[index].risk() == Risk::Dangerous);
        let idle = self.idle();
        egui::Frame::new()
            .fill(if selected_count > 0 { ACCENT_SOFT } else { Color32::WHITE })
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let select_hint = if visible_dangerous {
                        self.t(
                            "Chọn các mục đang hiển thị, trừ nhóm Cẩn thận (tệp lớn, bản trùng lặp). Hãy tích từng tệp đó sau khi kiểm tra.",
                            "Selects shown items except Careful ones (large files, duplicates). Tick those one by one after checking them.",
                        )
                    } else {
                        self.t("Chọn tất cả các mục đang hiển thị", "Select every shown item")
                    };
                    if ui.add(secondary_button(self.t("Chọn mục đang hiển thị", "Select shown"))).on_hover_text(select_hint).clicked()
                    {
                        for &index in &self.visible {
                            let item = &mut self.items[index];
                            if item.risk() != Risk::Dangerous {
                                item.selected = true;
                            }
                        }
                    }
                    if ui.add_enabled(selected_count > 0, secondary_button(self.t("Bỏ chọn", "Clear"))).clicked() {
                        for item in &mut self.items {
                            item.selected = false;
                        }
                    }
                    if let Some(request) = self.last_scan.clone() {
                        if ui.add_enabled(idle, secondary_button(self.t("Quét lại", "Rescan"))).clicked() {
                            self.start_scan(request);
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if self.english {
                            format!("Delete {selected_count} items…")
                        } else {
                            format!("Xóa {selected_count} mục…")
                        };
                        if ui.add_enabled(idle && selected_count > 0, danger_button(label)).clicked() {
                            // Large personal files go to the Trash unless the user decides otherwise.
                            let to_trash = self.items.iter().any(|item| item.selected && item.risk() == Risk::Dangerous);
                            self.dialog = Some(Dialog::Delete { acknowledged: false, to_trash });
                        }
                        let summary = if self.english {
                            format!("{selected_count} selected • {}", format_size(selected_bytes))
                        } else {
                            format!("Đã chọn {selected_count} • {}", format_size(selected_bytes))
                        };
                        ui.label(RichText::new(summary).strong().color(TEXT));
                    });
                });
            });
        ui.add_space(6.0);

        if self.visible.is_empty() {
            notice(ui, Tone::Info, self.t("Không có mục nào khớp bộ lọc hiện tại.", "No items match the current filters."));
            return;
        }
        self.results_table(ui);
    }

    fn results_table(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let items = &mut self.items;
        let visible = &self.visible;
        let header = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).strong().color(MUTED));
        };
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                // Highlight selected rows softly so their text stays readable.
                ui.visuals_mut().selection.bg_fill = Color32::from_rgb(226, 234, 255);
                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(false)
                    .auto_shrink([false; 2])
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(30.0))
                    .column(Column::exact(86.0))
                    .column(Column::exact(104.0))
                    .column(Column::initial(150.0).at_least(90.0).clip(true))
                    .column(Column::remainder().at_least(160.0).clip(true))
                    .column(Column::exact(if platform::CAN_REVEAL { 44.0 } else { 0.0 }))
                    .header(26.0, |mut row| {
                        row.col(|_| {});
                        row.col(|ui| header(ui, tr(english, "Dung lượng", "Size")));
                        row.col(|ui| header(ui, tr(english, "Đánh giá", "Review")));
                        row.col(|ui| header(ui, tr(english, "Nhóm", "Group")));
                        row.col(|ui| header(ui, tr(english, "Vị trí", "Location")));
                        row.col(|_| {});
                    })
                    .body(|body| {
                        body.rows(28.0, visible.len(), |mut row| {
                            let item = &mut items[visible[row.index()]];
                            let risk = item.risk();
                            row.set_selected(item.selected);
                            row.col(|ui| {
                                ui.checkbox(&mut item.selected, "");
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format_size(item.size)).strong().color(TEXT));
                            });
                            row.col(|ui| {
                                egui::Frame::new()
                                    .fill(risk_fill(risk))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(8, 2))
                                    .show(ui, |ui| {
                                        ui.label(RichText::new(risk_label(risk, english)).small().color(risk_color(risk)));
                                    });
                            });
                            row.col(|ui| {
                                let mut group = item.category.label(english).to_string();
                                if let Some(days) = item.modified.and_then(|time| time.elapsed().ok()).map(|age| age.as_secs() / 86_400) {
                                    group += &if english { format!(" • {days}d ago") } else { format!(" • {days} ngày") };
                                }
                                let label = ui.add(egui::Label::new(RichText::new(group).color(MUTED)).truncate());
                                if let Some(keep) = &item.keep {
                                    let kept = keep.display();
                                    label.on_hover_text(if english {
                                        format!("Same as the kept copy: {kept}")
                                    } else {
                                        format!("Giống hệt bản được giữ lại: {kept}")
                                    });
                                }
                            });
                            row.col(|ui| {
                                // File name first, then its folder: the part people recognize stays visible.
                                let name = item.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                                let folder = item.path.parent().map(|parent| parent.display().to_string()).unwrap_or_default();
                                let full = item.path.display().to_string();
                                ui.add(egui::Label::new(RichText::new(name).color(TEXT))).on_hover_text(&full);
                                ui.add(egui::Label::new(RichText::new(folder).small().color(MUTED)).truncate()).on_hover_text(&full);
                            });
                            row.col(|ui| {
                                if platform::CAN_REVEAL
                                    && ui
                                        .add(egui::Button::new(RichText::new(tr(english, "Mở", "Open")).small().color(ACCENT)).frame(false))
                                        .on_hover_text(tr(english, "Hiện trong Finder", "Show in Finder"))
                                        .clicked()
                                {
                                    platform::reveal_in_finder(&item.path);
                                }
                            });
                        });
                    });
            });
    }

    // --------------------------------------------------------------- dialogs

    fn dialogs(&mut self, ctx: &egui::Context) {
        match &self.dialog {
            Some(Dialog::ClearHistory) => return self.history_dialog(ctx),
            Some(Dialog::TrashApp(_)) => return self.apps_dialog(ctx),
            _ => {}
        }
        let Some(dialog) = &mut self.dialog else { return };
        let english = self.english;
        let mut close = false;
        let mut confirmed = false;
        if let Dialog::Delete { acknowledged, to_trash } = dialog {
            {
                let selected: Vec<&Item> = self.items.iter().filter(|item| item.selected).collect();
                let bytes: u64 = selected.iter().map(|item| item.size).sum();
                let dangerous = selected.iter().filter(|item| item.risk() == Risk::Dangerous).count();
                let mut groups: BTreeMap<&'static str, (usize, u64)> = BTreeMap::new();
                for item in &selected {
                    let entry = groups.entry(item.category.label(english)).or_default();
                    entry.0 += 1;
                    entry.1 += item.size;
                }
                let response = egui::Modal::new(egui::Id::unique("confirm-delete")).frame(dialog_frame()).show(ctx, |ui| {
                    ui.set_width(440.0);
                    let title = match (*to_trash, english) {
                        (true, true) => format!("Move {} items to the Trash?", selected.len()),
                        (true, false) => format!("Chuyển {} mục vào Thùng rác?", selected.len()),
                        (false, true) => format!("Permanently delete {} items?", selected.len()),
                        (false, false) => format!("Xóa vĩnh viễn {} mục?", selected.len()),
                    };
                    ui.label(RichText::new(title).size(20.0).strong().color(TEXT));
                    ui.label(
                        RichText::new(if english {
                            format!("This frees about {}.", format_size(bytes))
                        } else {
                            format!("Sẽ giải phóng khoảng {}.", format_size(bytes))
                        })
                        .color(MUTED),
                    );
                    ui.add_space(6.0);
                    for (label, (count, size)) in groups.iter().take(8) {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(*label).color(TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{count} • {}", format_size(*size))).color(MUTED));
                            });
                        });
                    }
                    if groups.len() > 8 {
                        ui.label(RichText::new("…").color(MUTED));
                    }
                    ui.add_space(6.0);
                    ui.checkbox(to_trash, tr(english, "Chuyển vào Thùng rác (có thể khôi phục)", "Move to the Trash (can be restored)"));
                    if *to_trash {
                        notice(
                            ui,
                            Tone::Info,
                            tr(
                                english,
                                "Có thể khôi phục từ Thùng rác. Dung lượng chỉ được giải phóng khi bạn làm trống Thùng rác.",
                                "You can restore them from the Trash. The space is only freed once you empty it.",
                            ),
                        );
                    } else {
                        notice(
                            ui,
                            Tone::Warning,
                            tr(
                                english,
                                "Mục sẽ bị xóa hẳn, không chuyển vào Thùng rác và không thể khôi phục.",
                                "Items are removed for good. They do not go to the Trash and cannot be restored.",
                            ),
                        );
                    }
                    if dangerous > 0 && !*to_trash {
                        ui.add_space(4.0);
                        notice(
                            ui,
                            Tone::Error,
                            if english {
                                format!("{dangerous} of these are large files or duplicate copies that may be your personal data.")
                            } else {
                                format!("Có {dangerous} tệp lớn hoặc bản trùng lặp có thể là dữ liệu cá nhân của bạn.")
                            },
                        );
                        ui.checkbox(
                            acknowledged,
                            tr(
                                english,
                                "Tôi đã kiểm tra các tệp này và chắc chắn muốn xóa",
                                "I have checked these files and want to delete them",
                            ),
                        );
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.add(secondary_button(tr(english, "Hủy", "Cancel"))).clicked() {
                            close = true;
                        }
                        let allowed = dangerous == 0 || *acknowledged || *to_trash;
                        let label = if *to_trash {
                            tr(english, "Chuyển vào Thùng rác", "Move to Trash")
                        } else {
                            tr(english, "Xóa vĩnh viễn", "Delete permanently")
                        };
                        if ui.add_enabled(allowed, danger_button(label)).clicked() {
                            confirmed = true;
                        }
                    });
                });
                if response.should_close() {
                    close = true;
                }
                if confirmed {
                    let to_trash = *to_trash;
                    self.dialog = None;
                    self.start_delete(to_trash);
                    return;
                }
            }
        }
        if close {
            self.dialog = None;
        }
    }
}

impl eframe::App for CleanerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.handle_messages();
        let ctx = ui.ctx().clone();
        self.sidebar(ui);
        self.status_bar(ui);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BACKGROUND).inner_margin(Margin::symmetric(28, 22))).show(ui, |ui| {
            match self.page {
                Page::Wizard => self.wizard_page(ui),
                Page::Find => self.find_page(ui),
                Page::Space => self.space_page(ui),
                Page::History => self.history_page(ui),
                Page::Apps => self.apps_page(ui),
            }
        });
        self.dialogs(&ctx);
        if self.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}
