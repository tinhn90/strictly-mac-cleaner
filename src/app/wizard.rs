//! Cleanup wizard: choose drives and sections, review what was found one step at a time,
//! clean everything chosen in one go, then read a report that links to the other tools.
//!
//! Safe ("An toàn") groups are ticked by default. Groups to review ("Nên xem lại") start
//! unticked and can be added one by one or all at once. Files are deleted permanently.

use super::*;
use admin::MacTask;
use docker::{DockerError, DockerTask};
use scan::Category;

const PROJECT_AGE_CHOICES: [u64; 4] = [30, 90, 180, 365];
/// Rows shown when a group is expanded.
const PREVIEW_ROWS: usize = 30;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Step {
    Start,
    Scanning,
    Temp,
    Dev,
    Mac,
    Confirm,
    Running,
    Report,
}

/// Items of one category found by the wizard, chosen or not as a whole.
pub(super) struct Group {
    category: Category,
    items: Vec<Item>,
    bytes: u64,
    chosen: bool,
}

impl Group {
    fn risk(&self) -> Risk {
        self.category.risk()
    }
}

/// Splits items into one group per category: safe groups first, then the largest.
fn into_groups(items: Vec<Item>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    for item in items {
        match groups.iter_mut().find(|group| group.category == item.category) {
            Some(group) => {
                group.bytes += item.size;
                group.items.push(item);
            }
            None => {
                groups.push(Group { category: item.category, bytes: item.size, chosen: item.risk() == Risk::Normal, items: vec![item] })
            }
        }
    }
    for group in &mut groups {
        group.items.sort_by_key(|item| std::cmp::Reverse(item.size));
    }
    groups.sort_by(|a, b| risk_index(a.risk()).cmp(&risk_index(b.risk())).then(b.bytes.cmp(&a.bytes)));
    groups
}

fn chosen_targets(groups: &[Group]) -> Vec<DeleteTarget> {
    groups.iter().filter(|group| group.chosen).flat_map(|group| group.items.iter().map(DeleteTarget::from)).collect()
}

fn chosen_totals(groups: &[Group]) -> (usize, u64) {
    groups.iter().filter(|group| group.chosen).fold((0, 0), |(count, bytes), group| (count + group.items.len(), bytes + group.bytes))
}

/// Everything the wizard's scan found.
pub(super) struct Found {
    temp: Vec<Item>,
    dev: Vec<Item>,
    cancelled: bool,
    skipped_cloud: u64,
    bin: Option<TrashInfo>,
    docker: Option<Result<Vec<docker::Usage>, DockerError>>,
    simulators: bool,
    estimates: Option<Vec<Option<u64>>>,
    snapshots: Option<usize>,
}

/// What the wizard did.
pub(super) struct Outcome {
    temp: DeleteReport,
    dev: DeleteReport,
    bin: Option<(EmptyOutcome, u64)>,
    docker: Vec<docker::TaskResult>,
    simulators: Option<Result<(), String>>,
    mac: Option<Result<Vec<TaskResult>, admin::RunError>>,
}

impl Outcome {
    fn bin_freed(&self) -> u64 {
        match self.bin {
            Some((EmptyOutcome::Emptied, bytes)) => bytes,
            _ => 0,
        }
    }

    fn docker_freed(&self) -> u64 {
        self.docker.iter().map(|result| result.freed).sum()
    }

    fn mac_freed(&self) -> u64 {
        match &self.mac {
            Some(Ok(results)) => results.iter().map(|result| result.freed).sum(),
            _ => 0,
        }
    }

    fn freed(&self) -> u64 {
        self.temp.freed + self.dev.freed + self.bin_freed() + self.docker_freed() + self.mac_freed()
    }

    fn deleted(&self) -> usize {
        self.temp.deleted.len() + self.dev.deleted.len()
    }

    fn failed(&self) -> usize {
        self.temp.failed + self.dev.failed
    }
}

pub(super) struct Wizard {
    pub(super) step: Step,
    dev: bool,
    mac: bool,
    /// Volumes other than the start-up disk, searched for old project build folders.
    extra_drives: Vec<(PathBuf, bool)>,
    temp_age: u64,
    project_age: u64,
    temp_groups: Vec<Group>,
    dev_groups: Vec<Group>,
    skipped_cloud: u64,
    bin: Option<TrashInfo>,
    empty_bin: bool,
    docker: Option<Result<Vec<docker::Usage>, DockerError>>,
    docker_selected: [bool; DockerTask::ALL.len()],
    simulators: bool,
    delete_simulators: bool,
    estimates: Option<Vec<Option<u64>>>,
    snapshots: Option<usize>,
    mac_selected: [bool; MacTask::ALL.len()],
    free_before: Option<u64>,
    free_after: Option<u64>,
    outcome: Option<Outcome>,
}

/// The start-up disk; the wizard searches only the home folder on it.
fn startup_disk() -> PathBuf {
    PathBuf::from("/")
}

/// Folders searched for old project builds: the home folder plus each extra volume chosen.
fn project_roots(extra_drives: &[(PathBuf, bool)]) -> Vec<PathBuf> {
    let mut roots = vec![platform::home()];
    roots.extend(extra_drives.iter().filter(|(_, chosen)| *chosen).map(|(root, _)| root.clone()));
    roots
}

impl Wizard {
    pub(super) fn new(drives: &[DriveInfo]) -> Self {
        let system = startup_disk();
        Self {
            step: Step::Start,
            dev: false,
            mac: false,
            extra_drives: drives.iter().filter(|drive| drive.root != system).map(|drive| (drive.root.clone(), false)).collect(),
            temp_age: 1,
            project_age: 30,
            temp_groups: Vec::new(),
            dev_groups: Vec::new(),
            skipped_cloud: 0,
            bin: None,
            empty_bin: false,
            docker: None,
            docker_selected: DockerTask::ALL.map(DockerTask::default_selected),
            simulators: false,
            delete_simulators: false,
            estimates: None,
            snapshots: None,
            mac_selected: MacTask::ALL.map(MacTask::default_selected),
            free_before: None,
            free_after: None,
            outcome: None,
        }
    }

    /// Steps shown in the header, in order.
    fn steps(&self) -> Vec<Step> {
        let mut steps = vec![Step::Start, Step::Temp];
        if self.dev {
            steps.push(Step::Dev);
        }
        if self.mac {
            steps.push(Step::Mac);
        }
        steps.extend([Step::Confirm, Step::Report]);
        steps
    }

    /// The header step a transient step belongs to.
    fn shown_step(&self) -> Step {
        match self.step {
            Step::Scanning => Step::Start,
            Step::Running => Step::Confirm,
            step => step,
        }
    }

    fn move_by(&mut self, offset: isize) {
        let steps = self.steps();
        let current = steps.iter().position(|step| *step == self.shown_step()).unwrap_or(0) as isize;
        let next = (current + offset).clamp(0, steps.len() as isize - 1) as usize;
        self.step = steps[next];
    }

    fn docker_ready(&self) -> bool {
        self.dev && matches!(self.docker, Some(Ok(_)))
    }

    fn docker_tasks(&self) -> Vec<DockerTask> {
        if !self.docker_ready() {
            return Vec::new();
        }
        DockerTask::ALL.into_iter().zip(self.docker_selected).filter(|(_, chosen)| *chosen).map(|(task, _)| task).collect()
    }

    fn mac_tasks(&self) -> Vec<MacTask> {
        if !self.mac || self.estimates.is_none() {
            return Vec::new();
        }
        MacTask::ALL.into_iter().zip(self.mac_selected).filter(|(_, chosen)| *chosen).map(|(task, _)| task).collect()
    }

    fn simulators_chosen(&self) -> bool {
        self.dev && self.simulators && self.delete_simulators
    }

    fn bin_chosen(&self) -> bool {
        self.empty_bin && self.bin.is_some_and(|bin| bin.items > 0)
    }

    fn mac_estimate(&self) -> u64 {
        let Some(estimates) = &self.estimates else { return 0 };
        self.mac_selected.iter().zip(estimates).filter(|(chosen, _)| **chosen).filter_map(|(_, estimate)| *estimate).sum()
    }

    /// Bytes the chosen work is expected to free (Docker is not counted: its sizes are estimates).
    fn chosen_bytes(&self) -> u64 {
        let mut bytes = chosen_totals(&self.temp_groups).1;
        if self.dev {
            bytes += chosen_totals(&self.dev_groups).1;
        }
        if self.bin_chosen() {
            bytes += self.bin.map_or(0, |bin| bin.bytes);
        }
        if self.mac {
            bytes += self.mac_estimate();
        }
        bytes
    }
}

fn section_title(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).strong().color(color));
}

/// One row per group: tick it as a whole, expand it to see the largest items.
fn group_rows(ui: &mut egui::Ui, english: bool, groups: &mut [Group], salt: &str) {
    for group in groups.iter_mut() {
        egui::Frame::new()
            .fill(if group.chosen { ACCENT_SOFT } else { Color32::WHITE })
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.checkbox(&mut group.chosen, RichText::new(group.category.label(english)).strong().color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format_size(group.bytes)).strong().color(TEXT));
                        let count = group.items.len();
                        ui.label(RichText::new(if english { format!("{count} items") } else { format!("{count} mục") }).color(MUTED));
                    });
                });
                let label = if english { "Show the largest" } else { "Xem các mục lớn nhất" };
                egui::CollapsingHeader::new(RichText::new(label).small().color(ACCENT)).id_salt((salt, group.category.label(true))).show(
                    ui,
                    |ui| {
                        for item in group.items.iter().take(PREVIEW_ROWS) {
                            ui.horizontal(|ui| {
                                ui.add_sized([76.0, 18.0], egui::Label::new(RichText::new(format_size(item.size)).small().color(TEXT)));
                                if platform::CAN_REVEAL
                                    && ui
                                        .add(
                                            egui::Button::new(RichText::new(tr(english, "Hiện", "Show")).small().color(ACCENT))
                                                .frame(false),
                                        )
                                        .on_hover_text(tr(english, "Hiện trong Finder", "Show in Finder"))
                                        .clicked()
                                {
                                    platform::reveal_in_finder(&item.path);
                                }
                                let path = item.path.display().to_string();
                                ui.add(egui::Label::new(RichText::new(&path).small().color(MUTED)).truncate()).on_hover_text(&path);
                            });
                        }
                        let more = group.items.len().saturating_sub(PREVIEW_ROWS);
                        if more > 0 {
                            ui.label(
                                RichText::new(if english { format!("… and {more} more") } else { format!("… và {more} mục khác") })
                                    .small()
                                    .color(MUTED),
                            );
                        }
                    },
                );
            });
        ui.add_space(4.0);
    }
}

/// Safe groups, then groups to review with a switch that ticks them all.
fn risk_sections(ui: &mut egui::Ui, english: bool, groups: &mut [Group], salt: &str) {
    let split = groups.iter().position(|group| group.risk() != Risk::Normal).unwrap_or(groups.len());
    let (safe, review) = groups.split_at_mut(split);
    if !safe.is_empty() {
        section_title(ui, tr(english, "An toàn — đã chọn sẵn", "Safe — chosen for you"), SUCCESS);
        ui.label(
            RichText::new(tr(
                english,
                "Cache và tệp tạm được nhận diện rõ, ứng dụng sẽ tự tạo lại khi cần.",
                "Recognized caches and temporary files that apps rebuild when needed.",
            ))
            .small()
            .color(MUTED),
        );
        group_rows(ui, english, safe, salt);
    }
    if !review.is_empty() {
        let mut all = review.iter().all(|group| group.chosen);
        ui.horizontal(|ui| {
            section_title(ui, tr(english, "Nên xem lại — chưa chọn", "Review — not chosen"), risk_color(Risk::Warning));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.checkbox(&mut all, tr(english, "Dọn cả nhóm này", "Clean this whole group")).changed() {
                    for group in review.iter_mut() {
                        group.chosen = all;
                    }
                }
            });
        });
        ui.label(
            RichText::new(tr(
                english,
                "Thường xóa được, nhưng có thể chứa thứ bạn còn cần (bộ cài, log, bản lưu trữ Xcode, model AI, môi trường Python…). Hãy mở xem trước khi chọn.",
                "Usually fine to delete, but may hold something you still need (installers, logs, Xcode archives, AI models, Python environments…). Take a look first.",
            ))
            .small()
            .color(MUTED),
        );
        group_rows(ui, english, review, salt);
    }
    if groups_empty(safe, review) {
        notice(ui, Tone::Success, tr(english, "Không tìm thấy gì cần dọn ở bước này.", "Nothing to clean in this step."));
    }
}

fn groups_empty(safe: &[Group], review: &[Group]) -> bool {
    safe.is_empty() && review.is_empty()
}

impl CleanerApp {
    pub(super) fn wizard_page(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        page_header(
            ui,
            tr(english, "Dọn dẹp máy Mac", "Clean up your Mac"),
            tr(
                english,
                "Đi qua từng bước: mục an toàn đã được chọn sẵn, bạn chỉ cần xem lại rồi bấm Dọn.",
                "Go step by step: safe items are already chosen, just review them and press Clean.",
            ),
        );
        self.stepper(ui);
        ui.add_space(10.0);
        if matches!(self.wizard.step, Step::Temp | Step::Dev | Step::Mac) {
            // Keep Back / Next visible under long lists.
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                self.wizard_nav(ui);
                ui.add_space(6.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt(("wizard", self.wizard.step))
                        .auto_shrink([false; 2])
                        .show(ui, |ui| self.wizard_step(ui));
                });
            });
        } else {
            egui::ScrollArea::vertical().id_salt(("wizard", self.wizard.step)).auto_shrink([false; 2]).show(ui, |ui| self.wizard_step(ui));
        }
    }

    fn wizard_step(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        match self.wizard.step {
            Step::Start => self.wizard_start(ui),
            Step::Scanning => {
                let title = tr(english, "Đang quét ổ đĩa…", "Scanning your drives…");
                self.progress_card(ui, title);
            }
            Step::Temp => self.wizard_temp(ui),
            Step::Dev => self.wizard_dev(ui),
            Step::Mac => self.wizard_mac(ui),
            Step::Confirm => self.wizard_confirm(ui),
            Step::Running => self.wizard_running(ui),
            Step::Report => self.wizard_report(ui),
        }
    }

    fn stepper(&self, ui: &mut egui::Ui) {
        let english = self.english;
        let steps = self.wizard.steps();
        let current = steps.iter().position(|step| *step == self.wizard.shown_step()).unwrap_or(0);
        ui.horizontal_wrapped(|ui| {
            for (index, step) in steps.iter().enumerate() {
                if index > 0 {
                    ui.label(RichText::new("›").color(MUTED));
                }
                let label = match step {
                    Step::Start => tr(english, "Chọn ổ đĩa", "Drives"),
                    Step::Temp => tr(english, "Tệp tạm & cache", "Temp & cache"),
                    Step::Dev => tr(english, "Lập trình viên", "Developer"),
                    Step::Mac => tr(english, "macOS", "macOS"),
                    Step::Confirm => tr(english, "Xác nhận", "Confirm"),
                    _ => tr(english, "Báo cáo", "Report"),
                };
                let (fill, text) = match index.cmp(&current) {
                    std::cmp::Ordering::Less => (SUCCESS, Color32::WHITE),
                    std::cmp::Ordering::Equal => (ACCENT, Color32::WHITE),
                    std::cmp::Ordering::Greater => (Color32::from_rgb(226, 231, 241), MUTED),
                };
                // Number and label stay together when the row wraps.
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(7, 1)).show(
                        ui,
                        |ui| {
                            ui.label(RichText::new((index + 1).to_string()).small().strong().color(text));
                        },
                    );
                    ui.add(egui::Label::new(RichText::new(label).color(if index == current { TEXT } else { MUTED }).strong()).extend());
                });
            }
        });
    }

    /// Back / next buttons under a review step, with the running total.
    fn wizard_nav(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if ui.add(secondary_button(tr(english, "Quay lại", "Back"))).clicked() {
                        self.wizard.move_by(-1);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(primary_button(tr(english, "Tiếp tục", "Next"))).clicked() {
                            self.wizard.move_by(1);
                        }
                        let bytes = format_size(self.wizard.chosen_bytes());
                        ui.label(
                            RichText::new(if english {
                                format!("Chosen so far: about {bytes}")
                            } else {
                                format!("Đã chọn: khoảng {bytes}")
                            })
                            .strong()
                            .color(TEXT),
                        );
                    });
                });
            });
    }

    // ------------------------------------------------------------------ start

    fn wizard_start(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let idle = self.idle();
        let system = startup_disk();
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "1. Ổ đĩa cần quét", "1. Disks to scan")).size(18.0).strong().color(TEXT));
            let system_info = self.drives.iter().find(|drive| drive.root == system).cloned();
            ui.horizontal(|ui| {
                let name = system_info.as_ref().map_or_else(|| "Macintosh HD".to_string(), DriveInfo::name);
                ui.add_enabled(false, egui::Checkbox::new(&mut true, RichText::new(name).strong()));
                ui.label(RichText::new(tr(english, "Ổ khởi động — thư mục người dùng", "Start-up disk — your home folder")).color(MUTED));
                if let Some(drive) = system_info {
                    drive_usage(ui, english, &drive);
                }
            });
            let drives = self.drives.clone();
            let mut ticked = false;
            for (root, chosen) in &mut self.wizard.extra_drives {
                ui.horizontal(|ui| {
                    let drive = drives.iter().find(|drive| drive.root == *root);
                    let name = drive.map_or_else(|| root.display().to_string(), DriveInfo::name);
                    if ui.checkbox(chosen, RichText::new(name).strong()).changed() && *chosen {
                        ticked = true;
                    }
                    ui.label(RichText::new(tr(english, "Chỉ tìm build của dự án cũ", "Old project builds only")).color(MUTED));
                    if let Some(drive) = drive {
                        drive_usage(ui, english, drive);
                    }
                });
            }
            if ticked {
                self.wizard.dev = true;
            }
            if self.wizard.extra_drives.is_empty() {
                ui.label(
                    RichText::new(tr(english, "Không có ổ đĩa ngoài nào đang gắn.", "No other volumes are mounted.")).small().color(MUTED),
                );
            }
        });
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "2. Nội dung cần dọn", "2. What to clean")).size(18.0).strong().color(TEXT));
            ui.add_enabled(
                false,
                egui::Checkbox::new(&mut true, RichText::new(tr(english, "Tệp tạm & cache", "Temporary files & caches")).strong()),
            );
            ui.label(
                RichText::new(tr(
                    english,
                    "Cache trình duyệt và ứng dụng trong ~/Library/Caches, tệp tạm, log và báo cáo lỗi cũ, tệp .dmg/.pkg cũ trong Downloads, Thùng rác.",
                    "Browser and app caches in ~/Library/Caches, temporary files, old logs and crash reports, old .dmg/.pkg files in Downloads, the Trash.",
                ))
                .small()
                .color(MUTED),
            );
            if ui.checkbox(&mut self.wizard.dev, RichText::new(tr(english, "Cho lập trình viên", "For developers")).strong()).changed()
                && !self.wizard.dev
            {
                for (_, chosen) in &mut self.wizard.extra_drives {
                    *chosen = false;
                }
            }
            ui.label(
                RichText::new(tr(
                    english,
                    "Xcode DerivedData, Archives, simulator; Homebrew, npm, pip, CocoaPods, Gradle, Cargo, Go; node_modules, target, Pods, .venv… trong dự án lâu không sửa; model AI; Docker.",
                    "Xcode DerivedData, Archives, simulators; Homebrew, npm, pip, CocoaPods, Gradle, Cargo, Go; node_modules, target, Pods, .venv… in projects not changed for a while; AI models; Docker.",
                ))
                .small()
                .color(MUTED),
            );
            ui.checkbox(
                &mut self.wizard.mac,
                RichText::new(tr(english, "Dọn macOS (cần quyền quản trị)", "macOS cleanup (needs admin)")).strong(),
            );
            ui.label(
                RichText::new(tr(
                    english,
                    "Log và báo cáo lỗi hệ thống, /Library/Caches, ảnh chụp nhanh Time Machine cục bộ, bộ cài macOS cũ. macOS sẽ hỏi mật khẩu một lần.",
                    "System logs and crash reports, /Library/Caches, local Time Machine snapshots, old macOS installers. macOS asks for your password once.",
                ))
                .small()
                .color(MUTED),
            );
            ui.add_space(4.0);
            egui::CollapsingHeader::new(RichText::new(tr(english, "Tùy chọn nâng cao", "Advanced options")).color(ACCENT)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr(english, "Chỉ xóa tệp tạm không đổi trong ít nhất", "Only temp files unchanged for at least"));
                    let label = |days: u64| if english { format!("{days} day(s)") } else { format!("{days} ngày") };
                    egui::ComboBox::from_id_salt("wizard-temp-age").selected_text(label(self.wizard.temp_age)).show_ui(ui, |ui| {
                        for days in TEMP_AGE_CHOICES {
                            ui.selectable_value(&mut self.wizard.temp_age, days, label(days));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.label(tr(english, "Dự án được coi là cũ khi không sửa trong", "A project counts as old when unchanged for"));
                    let label = |days: u64| if english { format!("{days}+ days") } else { format!("từ {days} ngày") };
                    egui::ComboBox::from_id_salt("wizard-project-age").selected_text(label(self.wizard.project_age)).show_ui(ui, |ui| {
                        for days in PROJECT_AGE_CHOICES {
                            ui.selectable_value(&mut self.wizard.project_age, days, label(days));
                        }
                    });
                });
            });
        });
        ui.add_space(10.0);
        notice(
            ui,
            Tone::Info,
            tr(
                english,
                "Chưa có gì bị xóa ở bước này. Luôn bỏ qua: /System, /Applications, Keychain, Mail, Tin nhắn, iCloud Drive, tệp chỉ có trên cloud, thư viện Ảnh, cookie, mật khẩu và lịch sử duyệt web.",
                "Nothing is deleted yet. Always left alone: /System, /Applications, keychains, Mail, Messages, iCloud Drive, cloud-only files, the Photos library, cookies, passwords and browsing history.",
            ),
        );
        ui.add_space(10.0);
        if ui.add_enabled(idle, primary_button(tr(english, "Bắt đầu quét", "Start scan"))).clicked() {
            self.start_wizard_scan();
        }
    }

    fn start_wizard_scan(&mut self) {
        if !self.idle() {
            return;
        }
        let wizard = &mut self.wizard;
        let request = ScanRequest::Cleanup { temp_min_age_days: wizard.temp_age };
        let dev = wizard.dev;
        let mac = wizard.mac;
        let project_age = wizard.project_age;
        let roots = project_roots(&wizard.extra_drives);
        let english = self.english;
        wizard.step = Step::Scanning;
        wizard.outcome = None;
        self.progress.reset();
        let progress = self.progress.clone();
        self.spawn(Job::Wizard, move || {
            let cleanup = scan::run_scan(&request, &progress);
            let mut found = Found {
                temp: cleanup.items,
                dev: Vec::new(),
                cancelled: false,
                skipped_cloud: cleanup.skipped_cloud,
                bin: None,
                docker: None,
                simulators: false,
                estimates: None,
                snapshots: None,
            };
            if dev && !progress.cancelled() {
                found.dev = scan::run_scan(&ScanRequest::DevCaches, &progress).items;
                found.dev.extend(scan::wizard_dev_projects(&roots, project_age, &progress));
                if !progress.cancelled() {
                    found.docker = Some(docker::usage());
                    found.simulators = xcode::has_simulators();
                }
            }
            if mac && !progress.cancelled() {
                if let Ok(mut current) = progress.current.lock() {
                    *current = tr(english, "Đang đo dung lượng hệ thống…", "Measuring system folders…").to_string();
                }
                found.estimates = Some(MacTask::ALL.into_iter().map(admin::estimate).collect());
                found.snapshots = admin::local_snapshot_count();
            }
            found.bin = platform::query_trash();
            found.cancelled = progress.cancelled();
            WorkerMsg::WizardScanned(Box::new(found))
        });
    }

    pub(super) fn wizard_scanned(&mut self, found: Found) {
        let english = self.english;
        let wizard = &mut self.wizard;
        if found.cancelled {
            wizard.step = Step::Start;
            self.say(Tone::Info, tr(english, "Đã dừng quét. Chưa có gì bị xóa.", "Scan stopped. Nothing was deleted."));
            return;
        }
        wizard.temp_groups = into_groups(found.temp);
        wizard.dev_groups = into_groups(found.dev);
        wizard.skipped_cloud = found.skipped_cloud;
        wizard.bin = found.bin;
        wizard.empty_bin = false;
        wizard.docker = found.docker;
        wizard.docker_selected = DockerTask::ALL.map(DockerTask::default_selected);
        wizard.simulators = found.simulators;
        wizard.delete_simulators = found.simulators;
        wizard.estimates = found.estimates;
        wizard.snapshots = found.snapshots;
        wizard.mac_selected = MacTask::ALL.map(MacTask::default_selected);
        wizard.step = Step::Temp;
        let bytes = format_size(wizard.chosen_bytes());
        self.say(
            Tone::Success,
            if english {
                format!("Scan complete. Safe items are chosen: about {bytes}. Review each step, then clean.")
            } else {
                format!("Quét xong. Đã chọn sẵn mục an toàn: khoảng {bytes}. Hãy xem từng bước rồi dọn.")
            },
        );
    }

    // ---------------------------------------------------------- review steps

    fn wizard_temp(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "Tệp tạm & cache", "Temporary files & caches")).size(18.0).strong().color(TEXT));
            risk_sections(ui, english, &mut self.wizard.temp_groups, "wizard-temp");
            if self.wizard.bin.is_none() && platform::CAN_REVEAL {
                section_title(ui, tr(english, "Thùng rác", "Trash"), risk_color(Risk::Warning));
                ui.label(
                    RichText::new(tr(
                        english,
                        "Không đọc được Thùng rác. Cấp \"Toàn quyền truy cập ổ đĩa\" cho ứng dụng trong Cài đặt hệ thống › Quyền riêng tư & Bảo mật rồi quét lại.",
                        "The Trash could not be read. Give the app Full Disk Access in System Settings › Privacy & Security, then scan again.",
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            if let Some(bin) = self.wizard.bin.filter(|bin| bin.items > 0) {
                section_title(ui, tr(english, "Thùng rác", "Trash"), risk_color(Risk::Warning));
                let label = if english {
                    format!("Empty the Trash ({} items, {})", bin.items, format_size(bin.bytes))
                } else {
                    format!("Làm trống Thùng rác ({} mục, {})", bin.items, format_size(bin.bytes))
                };
                ui.checkbox(&mut self.wizard.empty_bin, label);
                ui.label(
                    RichText::new(tr(
                        english,
                        "Những thứ bạn đã chuyển vào Thùng rác trước đây trên mọi ổ đĩa sẽ mất hẳn.",
                        "Things you moved to the Trash earlier, on every disk, are gone for good.",
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            if self.wizard.skipped_cloud > 0 {
                let skipped = self.wizard.skipped_cloud;
                ui.label(
                    RichText::new(if english {
                        format!("{skipped} cloud-only or system files were left out.")
                    } else {
                        format!("Đã bỏ qua {skipped} tệp chỉ có trên cloud hoặc tệp hệ thống.")
                    })
                    .small()
                    .color(MUTED),
                );
            }
        });
    }

    fn wizard_dev(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "Cho lập trình viên", "For developers")).size(18.0).strong().color(TEXT));
            let drives: Vec<String> = project_roots(&self.wizard.extra_drives).iter().map(|root| root.display().to_string()).collect();
            let days = self.wizard.project_age;
            ui.label(
                RichText::new(if english {
                    format!(
                        "Build folders of projects not changed for {days}+ days on {}, plus global tool caches. They are rebuilt or downloaded again when needed.",
                        drives.join(", ")
                    )
                } else {
                    format!(
                        "Thư mục build của dự án không sửa từ {days} ngày trên {}, cùng cache toàn cục của công cụ. Chúng được tạo lại hoặc tải lại khi cần.",
                        drives.join(", ")
                    )
                })
                .small()
                .color(MUTED),
            );
            risk_sections(ui, english, &mut self.wizard.dev_groups, "wizard-dev");
        });
        if self.wizard.simulators {
            ui.add_space(10.0);
            card(ui, |ui| {
                ui.label(RichText::new(tr(english, "Simulator Xcode", "Xcode simulators")).size(18.0).strong().color(TEXT));
                ui.checkbox(
                    &mut self.wizard.delete_simulators,
                    tr(english, "Xóa simulator không còn dùng được", "Delete simulators that can no longer run"),
                );
                ui.label(
                    RichText::new(tr(
                        english,
                        "Dùng xcrun simctl delete unavailable: chỉ xóa simulator của phiên bản iOS/watchOS đã gỡ khỏi Xcode.",
                        "Uses xcrun simctl delete unavailable: only removes simulators whose iOS/watchOS runtime is no longer installed.",
                    ))
                    .small()
                    .color(MUTED),
                );
            });
        }
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new("Docker").size(18.0).strong().color(TEXT));
            match &self.wizard.docker {
                Some(Ok(usage)) => {
                    for row in usage {
                        ui.label(
                            RichText::new(if english {
                                format!("{}: {} ({} reclaimable)", row.kind, row.size, row.reclaimable)
                            } else {
                                format!("{}: {} (thu hồi được {})", row.kind, row.size, row.reclaimable)
                            })
                            .small()
                            .color(MUTED),
                        );
                    }
                    for (index, task) in DockerTask::ALL.into_iter().enumerate() {
                        let mut text = RichText::new(task.title(english)).color(TEXT);
                        if task.risky() {
                            text = text.color(DANGER);
                        }
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut self.wizard.docker_selected[index], text).on_hover_text(task.description(english));
                            if !task.default_selected() {
                                ui.label(RichText::new(risk_label(Risk::Warning, english)).small().color(risk_color(Risk::Warning)));
                            }
                        });
                    }
                    ui.label(
                        RichText::new(tr(
                            english,
                            "Dùng lệnh docker … prune, nên mọi thứ container còn dùng được giữ lại. Volume có thể chứa dữ liệu (ví dụ cơ sở dữ liệu) không tải lại được.",
                            "Uses docker … prune, so anything a container still uses is kept. Volumes can hold data (for example databases) that cannot be downloaded again.",
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
                Some(Err(DockerError::NotInstalled)) | None => {
                    ui.label(
                        RichText::new(tr(english, "Không tìm thấy Docker trên máy này.", "Docker was not found on this Mac.")).color(MUTED),
                    );
                }
                Some(Err(DockerError::Failed(_))) => {
                    notice(
                        ui,
                        Tone::Info,
                        tr(
                            english,
                            "Docker chưa chạy. Mở Docker Desktop rồi quét lại nếu muốn dọn Docker.",
                            "Docker is not running. Start Docker Desktop and scan again to clean Docker.",
                        ),
                    );
                }
            }
        });
    }

    fn wizard_mac(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "Dọn macOS (quản trị)", "macOS cleanup (admin)")).size(18.0).strong().color(TEXT));
            ui.label(
                RichText::new(tr(
                    english,
                    "Log, cache và tệp tạm của chính macOS. Khi dọn, macOS hỏi mật khẩu quản trị một lần cho mọi mục đã chọn.",
                    "Logs, caches and temporary files of macOS itself. When cleaning, macOS asks for an administrator password once for everything chosen.",
                ))
                .small()
                .color(MUTED),
            );
            if !cfg!(target_os = "macos") {
                notice(ui, Tone::Warning, tr(english, "Chỉ chạy được trên macOS.", "Only works on macOS."));
            }
            for safe in [true, false] {
                if safe {
                    section_title(ui, tr(english, "An toàn — đã chọn sẵn", "Safe — chosen for you"), SUCCESS);
                } else {
                    section_title(ui, tr(english, "Nên xem lại — chưa chọn", "Review — not chosen"), risk_color(Risk::Warning));
                    ui.label(
                        RichText::new(tr(
                            english,
                            "Có thể làm ứng dụng chậm lần đầu mở lại, xóa điểm khôi phục Time Machine cục bộ hoặc bộ cài macOS bạn định dùng. Đọc kỹ mô tả trước khi chọn.",
                            "May make apps slower the first time they open again, remove local Time Machine restore points or a macOS installer you meant to use. Read each description first.",
                        ))
                        .small()
                        .color(MUTED),
                    );
                }
                for (index, task) in MacTask::ALL.into_iter().enumerate() {
                    if task.default_selected() == safe {
                        self.mac_task_row(ui, index, task);
                        ui.add_space(4.0);
                    }
                }
            }
        });
    }

    fn mac_task_row(&mut self, ui: &mut egui::Ui, index: usize, task: MacTask) {
        let english = self.english;
        let wizard = &mut self.wizard;
        egui::Frame::new()
            .fill(if wizard.mac_selected[index] { ACCENT_SOFT } else { Color32::WHITE })
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut wizard.mac_selected[index], RichText::new(task.title(english)).strong().color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let estimate = match wizard.estimates.as_ref().map(|list| list[index]) {
                            None => String::new(),
                            Some(Some(bytes)) => {
                                if english {
                                    format!("About {}", format_size(bytes))
                                } else {
                                    format!("Khoảng {}", format_size(bytes))
                                }
                            }
                            Some(None) if task == MacTask::LocalSnapshots => match wizard.snapshots {
                                Some(count) if english => format!("{count} snapshot(s)"),
                                Some(count) => format!("{count} ảnh chụp"),
                                None => tr(english, "Không rõ", "Unknown").to_string(),
                            },
                            Some(None) => tr(english, "Đo khi có quyền quản trị", "Measured with admin rights").to_string(),
                        };
                        ui.label(RichText::new(estimate).color(MUTED));
                    });
                });
                ui.label(RichText::new(task.description(english)).small().color(MUTED));
            });
    }

    // --------------------------------------------------------------- confirm

    fn wizard_confirm(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let wizard = &self.wizard;
        let mut rows: Vec<(String, String)> = Vec::new();
        let count_text = |count: usize| if english { format!("{count} items") } else { format!("{count} mục") };
        let (count, bytes) = chosen_totals(&wizard.temp_groups);
        rows.push((
            tr(english, "Tệp tạm & cache", "Temporary files & caches").into(),
            format!("{} • {}", count_text(count), format_size(bytes)),
        ));
        if wizard.bin_chosen() {
            let bytes = wizard.bin.map_or(0, |bin| bin.bytes);
            rows.push((tr(english, "Làm trống Thùng rác", "Empty the Trash").into(), format_size(bytes)));
        }
        if wizard.dev {
            let (count, bytes) = chosen_totals(&wizard.dev_groups);
            rows.push((
                tr(english, "Cho lập trình viên", "For developers").into(),
                format!("{} • {}", count_text(count), format_size(bytes)),
            ));
        }
        let docker_tasks = wizard.docker_tasks();
        if !docker_tasks.is_empty() {
            let names: Vec<&str> = docker_tasks.iter().map(|task| task.title(english)).collect();
            rows.push(("Docker".into(), names.join(", ")));
        }
        if wizard.simulators_chosen() {
            rows.push((
                tr(english, "Simulator Xcode", "Xcode simulators").into(),
                tr(english, "xóa simulator không còn dùng được", "delete unavailable simulators").into(),
            ));
        }
        let mac_tasks = wizard.mac_tasks();
        if !mac_tasks.is_empty() {
            let estimate = wizard.mac_estimate();
            let text = match (english, estimate) {
                (true, 0) => format!("{} tasks", mac_tasks.len()),
                (false, 0) => format!("{} mục", mac_tasks.len()),
                (true, _) => format!("{} tasks • about {}", mac_tasks.len(), format_size(estimate)),
                (false, _) => format!("{} mục • khoảng {}", mac_tasks.len(), format_size(estimate)),
            };
            rows.push((tr(english, "Dọn macOS (quản trị)", "macOS cleanup (admin)").into(), text));
        }
        let total = wizard.chosen_bytes();
        let nothing = total == 0 && docker_tasks.is_empty() && mac_tasks.is_empty() && !wizard.simulators_chosen();
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "Sẵn sàng dọn", "Ready to clean")).size(18.0).strong().color(TEXT));
            ui.label(
                RichText::new(if english {
                    format!("About {} will be freed.", format_size(total))
                } else {
                    format!("Sẽ giải phóng khoảng {}.", format_size(total))
                })
                .size(16.0)
                .color(ACCENT),
            );
            ui.add_space(4.0);
            for (label, value) in &rows {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(value).color(MUTED));
                    });
                });
            }
        });
        ui.add_space(10.0);
        notice(
            ui,
            Tone::Warning,
            tr(
                english,
                "Tệp sẽ bị xóa vĩnh viễn, không chuyển vào Thùng rác. Hãy thoát trình duyệt, Xcode và ứng dụng chat trước để dọn được nhiều hơn và tránh lỗi.",
                "Files are deleted permanently, not moved to the Trash. Quit browsers, Xcode and chat apps first to free more and avoid errors.",
            ),
        );
        if !mac_tasks.is_empty() {
            ui.add_space(6.0);
            notice(
                ui,
                Tone::Info,
                tr(
                    english,
                    "macOS sẽ hỏi mật khẩu quản trị một lần. Ứng dụng chỉ chạy các lệnh cố định đã liệt kê ở bước macOS.",
                    "macOS asks for an administrator password once. The app only runs the fixed commands listed in the macOS step.",
                ),
            );
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add(secondary_button(tr(english, "Quay lại", "Back"))).clicked() {
                self.wizard.move_by(-1);
            }
            if ui.add_enabled(self.idle() && !nothing, danger_button(tr(english, "Dọn ngay", "Clean now"))).clicked() {
                self.start_wizard_clean();
            }
        });
    }

    fn start_wizard_clean(&mut self) {
        if !self.idle() {
            return;
        }
        let english = self.english;
        let wizard = &mut self.wizard;
        let temp = chosen_targets(&wizard.temp_groups);
        let dev = if wizard.dev { chosen_targets(&wizard.dev_groups) } else { Vec::new() };
        let bin = wizard.bin_chosen().then(|| wizard.bin.map_or(0, |bin| bin.bytes));
        let docker_tasks = wizard.docker_tasks();
        let simulators = wizard.simulators_chosen();
        let mac_tasks = wizard.mac_tasks();
        wizard.free_before = platform::free_space(&startup_disk());
        wizard.step = Step::Running;
        self.progress.reset();
        let progress = self.progress.clone();
        self.spawn(Job::Wizard, move || {
            let stage = |vi: &'static str, en: &'static str| {
                if let Ok(mut current) = progress.current.lock() {
                    *current = tr(english, vi, en).to_string();
                }
            };
            stage("Đang xóa tệp tạm và cache…", "Deleting temporary files and caches…");
            let temp = scan::delete_items(temp, false);
            let _ = history::append(&temp.history);
            stage("Đang xóa thư mục build và cache lập trình…", "Deleting build folders and developer caches…");
            let dev = scan::delete_items(dev, false);
            let _ = history::append(&dev.history);
            let bin = bin.map(|bytes| {
                stage("Đang làm trống Thùng rác…", "Emptying the Trash…");
                let outcome = platform::empty_trash();
                if outcome == EmptyOutcome::Emptied {
                    let _ = history::append(&[history::Entry::now(history::Action::Deleted, bytes, "Trash", "~/.Trash")]);
                }
                (outcome, bytes)
            });
            let docker = if docker_tasks.is_empty() {
                Vec::new()
            } else {
                stage("Đang dọn Docker…", "Cleaning Docker…");
                let results = docker::clean(&docker_tasks);
                let _ = history::append(&docker_entries(&results));
                results
            };
            let simulators = simulators.then(|| {
                stage("Đang xóa simulator không còn dùng…", "Deleting unavailable simulators…");
                let result = xcode::delete_unavailable();
                let error = result.as_ref().err().cloned().unwrap_or_default();
                let _ = history::append(&[history::Entry::now(history::Action::Simulators, 0, "xcrun simctl delete unavailable", error)]);
                result
            });
            let mac = (!mac_tasks.is_empty()).then(|| {
                stage("Đang dọn macOS với quyền quản trị…", "Cleaning macOS with administrator rights…");
                let result = admin::run_elevated(&mac_tasks);
                if let Ok(results) = &result {
                    let _ = history::append(&mac_entries(results));
                }
                result
            });
            WorkerMsg::WizardDone(Box::new(Outcome { temp, dev, bin, docker, simulators, mac }))
        });
    }

    fn wizard_running(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(tr(english, "Đang dọn dẹp…", "Cleaning up…")).size(17.0).strong().color(TEXT));
            });
            let current = self.progress.current.lock().map(|current| current.clone()).unwrap_or_default();
            ui.label(RichText::new(current).color(MUTED));
            ui.label(
                RichText::new(tr(
                    english,
                    "Đừng tắt máy. Nếu macOS hỏi mật khẩu hoặc Finder xin quyền điều khiển, hãy cho phép.",
                    "Keep your Mac on. If macOS asks for your password or for permission to control the Finder, allow it.",
                ))
                .small()
                .color(MUTED),
            );
        });
    }

    pub(super) fn wizard_done(&mut self, outcome: Outcome) {
        let english = self.english;
        self.drives = platform::drives();
        self.history_loaded = false;
        let wizard = &mut self.wizard;
        wizard.free_after = platform::free_space(&startup_disk());
        // Drop what was deleted so a second run does not offer it again.
        let deleted: HashSet<PathBuf> = outcome.temp.deleted.iter().chain(&outcome.dev.deleted).cloned().collect();
        for group in wizard.temp_groups.iter_mut().chain(&mut wizard.dev_groups) {
            group.items.retain(|item| !deleted.contains(&item.path));
        }
        let freed = format_size(outcome.freed());
        let tone = if outcome.failed() > 0 || matches!(outcome.mac, Some(Err(_))) { Tone::Warning } else { Tone::Success };
        wizard.outcome = Some(outcome);
        wizard.step = Step::Report;
        self.say(tone, if english { format!("Cleanup finished: {freed} freed.") } else { format!("Dọn xong: đã giải phóng {freed}.") });
    }

    // ---------------------------------------------------------------- report

    fn wizard_report(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        if let Some(outcome) = &self.wizard.outcome {
            let wizard = &self.wizard;
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    icon_badge(ui, Tone::Success, 20.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if english {
                                format!("{} freed", format_size(outcome.freed()))
                            } else {
                                format!("Đã giải phóng {}", format_size(outcome.freed()))
                            })
                            .size(24.0)
                            .strong()
                            .color(TEXT),
                        );
                        let deleted = outcome.deleted();
                        ui.label(
                            RichText::new(if english {
                                format!("{deleted} files and folders deleted")
                            } else {
                                format!("Đã xóa {deleted} tệp và thư mục")
                            })
                            .color(MUTED),
                        );
                    });
                });
                if let (Some(before), Some(after)) = (wizard.free_before, wizard.free_after) {
                    ui.label(
                        RichText::new(if english {
                            format!("Free space on Macintosh HD: {} before, {} now", format_size(before), format_size(after))
                        } else {
                            format!("Dung lượng trống Macintosh HD: trước {}, giờ {}", format_size(before), format_size(after))
                        })
                        .strong()
                        .color(SUCCESS),
                    );
                }
                ui.add_space(6.0);
                let row = |ui: &mut egui::Ui, label: &str, value: String| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(label).color(TEXT));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(value).color(MUTED));
                        });
                    });
                };
                let deleted_text = |report: &DeleteReport| {
                    let count = report.deleted.len();
                    if english {
                        format!("{count} items • {}", format_size(report.freed))
                    } else {
                        format!("{count} mục • {}", format_size(report.freed))
                    }
                };
                row(ui, tr(english, "Tệp tạm & cache", "Temporary files & caches"), deleted_text(&outcome.temp));
                if wizard.dev {
                    row(ui, tr(english, "Cho lập trình viên", "For developers"), deleted_text(&outcome.dev));
                }
                if let Some((result, _)) = &outcome.bin {
                    let value = match result {
                        EmptyOutcome::Emptied => format_size(outcome.bin_freed()),
                        EmptyOutcome::Failed(error) => format!("{} ({error})", tr(english, "lỗi", "error")),
                        EmptyOutcome::Unsupported => tr(english, "không hỗ trợ", "not supported").into(),
                    };
                    row(ui, tr(english, "Thùng rác", "Trash"), value);
                }
                match &outcome.simulators {
                    None => {}
                    Some(Ok(())) => row(ui, tr(english, "Simulator Xcode", "Xcode simulators"), tr(english, "đã dọn", "cleaned").into()),
                    Some(Err(error)) => {
                        row(ui, tr(english, "Simulator Xcode", "Xcode simulators"), format!("{} ({error})", tr(english, "lỗi", "error")))
                    }
                }
                if !outcome.docker.is_empty() {
                    row(ui, "Docker", format_size(outcome.docker_freed()));
                }
                match &outcome.mac {
                    None => {}
                    Some(Ok(results)) => {
                        row(ui, tr(english, "Dọn macOS", "macOS cleanup"), format_size(outcome.mac_freed()));
                        for result in results.iter().filter(|result| result.error.is_some()) {
                            let error = result.error.clone().unwrap_or_default();
                            ui.label(RichText::new(format!("• {}: {error}", result.task.title(english))).small().color(DANGER));
                        }
                    }
                    Some(Err(admin::RunError::Cancelled)) => row(
                        ui,
                        tr(english, "Dọn macOS", "macOS cleanup"),
                        tr(english, "bạn đã hủy hộp thoại mật khẩu", "the password prompt was cancelled").into(),
                    ),
                    Some(Err(admin::RunError::Failed(error))) => {
                        row(ui, tr(english, "Dọn macOS", "macOS cleanup"), format!("{} ({error})", tr(english, "lỗi", "error")))
                    }
                }
                for result in outcome.docker.iter().filter(|result| result.error.is_some()) {
                    let error = result.error.clone().unwrap_or_default();
                    ui.label(RichText::new(format!("• Docker {}: {error}", result.task.title(english))).small().color(DANGER));
                }
                let failed = outcome.failed();
                if failed > 0 {
                    ui.add_space(4.0);
                    notice(
                        ui,
                        Tone::Warning,
                        if english {
                            format!("{failed} files could not be deleted (in use or access denied). Quit the apps using them and run the cleanup again.")
                        } else {
                            format!("{failed} tệp không xóa được (đang được dùng hoặc không có quyền). Hãy đóng ứng dụng liên quan rồi dọn lại.")
                        },
                    );
                }
                ui.add_space(6.0);
            });
            ui.add_space(8.0);
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(self.idle(), primary_button(tr(english, "Dọn lại từ đầu", "Start over"))).clicked() {
                self.wizard.step = Step::Start;
                self.wizard.outcome = None;
            }
            if ui.add(secondary_button(tr(english, "Xem lịch sử dọn dẹp", "See cleanup history"))).clicked() {
                self.page = Page::History;
            }
        });
        ui.add_space(14.0);
        self.more_tools(ui);
    }

    /// Features outside the wizard, offered once it has finished.
    fn more_tools(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        ui.label(
            RichText::new(tr(english, "Muốn trống thêm? Dùng các công cụ khác", "Want more space? Try the other tools"))
                .size(18.0)
                .strong()
                .color(TEXT),
        );
        ui.label(
            RichText::new(tr(
                english,
                "Những việc này cần bạn tự quyết định từng mục, nên không nằm trong trình dọn tự động.",
                "These need you to decide item by item, so they are not part of the automatic cleanup.",
            ))
            .color(MUTED),
        );
        ui.add_space(6.0);
        let tools = [
            (
                Page::Find,
                tr(english, "Tệp lớn & tệp trùng lặp", "Large & duplicate files"),
                tr(
                    english,
                    "Tìm video, ảnh đĩa, bản sao giống hệt nhau trong thư mục bạn chọn.",
                    "Find videos, disk images and identical copies in a folder you pick.",
                ),
            ),
            (
                Page::Apps,
                tr(english, "Ứng dụng đã cài", "Installed apps"),
                tr(
                    english,
                    "Xếp ứng dụng theo dung lượng và chuyển app không dùng vào Thùng rác.",
                    "Sort apps by size and move the ones you no longer use to the Trash.",
                ),
            ),
            (
                Page::Space,
                tr(english, "Dung lượng ổ đĩa", "Disk usage"),
                tr(english, "Xem thư mục nào đang chiếm nhiều chỗ nhất.", "See which folders take the most space."),
            ),
            (
                Page::History,
                tr(english, "Lịch sử dọn dẹp", "Cleanup history"),
                tr(
                    english,
                    "Mọi thứ đã xóa hoặc chuyển vào Thùng rác, kèm dung lượng.",
                    "Everything deleted or moved to the Trash, with sizes.",
                ),
            ),
        ];
        for pair in tools.chunks(2) {
            ui.columns(2, |columns| {
                for (column, (page, title, text)) in columns.iter_mut().zip(pair) {
                    card(column, |ui| {
                        ui.label(RichText::new(*title).strong().color(TEXT));
                        ui.label(RichText::new(*text).small().color(MUTED));
                        ui.horizontal(|ui| {
                            if ui.add(secondary_button(tr(english, "Mở", "Open"))).clicked() {
                                self.page = *page;
                            }
                        });
                    });
                }
            });
            ui.add_space(8.0);
        }
        card(ui, |ui| {
            ui.label(RichText::new(tr(english, "Cài đặt Lưu trữ của macOS", "macOS Storage settings")).strong().color(TEXT));
            ui.label(
                RichText::new(tr(
                    english,
                    "Bật Tối ưu hóa dung lượng, lưu trong iCloud hoặc xem tệp đính kèm Mail, bản sao lưu iPhone và \"Dữ liệu hệ thống\".",
                    "Turn on Optimize Storage, Store in iCloud, or review Mail attachments, iPhone backups and \"System Data\".",
                ))
                .small()
                .color(MUTED),
            );
            if ui
                .add_enabled(platform::CAN_REVEAL, secondary_button(tr(english, "Mở Cài đặt › Lưu trữ", "Open Settings › Storage")))
                .clicked()
            {
                platform::open("x-apple.systempreferences:com.apple.settings.Storage");
            }
        });
    }
}

pub(super) fn docker_entries(results: &[docker::TaskResult]) -> Vec<history::Entry> {
    results
        .iter()
        .map(|r| history::Entry::now(history::Action::Docker, r.freed, r.task.title(true), r.error.clone().unwrap_or_default()))
        .collect()
}

fn mac_entries(results: &[TaskResult]) -> Vec<history::Entry> {
    results
        .iter()
        .map(|r| history::Entry::now(history::Action::MacCleanup, r.freed, r.task.title(true), r.error.clone().unwrap_or_default()))
        .collect()
}

/// A small usage bar with the free space of a drive.
fn drive_usage(ui: &mut egui::Ui, english: bool, drive: &DriveInfo) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let used = if drive.total > 0 { 1.0 - drive.free as f32 / drive.total as f32 } else { 0.0 };
        ui.label(
            RichText::new(if english {
                format!("{} free", format_size(drive.free))
            } else {
                format!("trống {}", format_size(drive.free))
            })
            .small()
            .color(MUTED),
        );
        space::usage_bar(ui, used, 120.0, space::fullness_color(used));
    });
}
