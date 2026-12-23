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
    /// Groups opened to show their largest items.
    expanded: HashSet<Category>,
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
            expanded: HashSet::new(),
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

    fn nothing_chosen(&self) -> bool {
        self.chosen_bytes() == 0 && self.docker_tasks().is_empty() && self.mac_tasks().is_empty() && !self.simulators_chosen()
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

/// One row per group in a grouped list: tick it as a whole, click the row to see its
/// largest items.
fn group_list(ui: &mut egui::Ui, english: bool, groups: &mut [Group], expanded: &mut HashSet<Category>) {
    list(ui, |list| {
        for group in groups.iter_mut() {
            let open = expanded.contains(&group.category);
            if list.row(|ui| group_row(ui, english, group, open)) && !expanded.remove(&group.category) {
                expanded.insert(group.category);
            }
            if open {
                list.detail(|ui| group_items(ui, english, group));
            }
        }
    });
}

/// Draws a group's row by hand so the whole row can be clicked; the checkbox sits on top
/// and keeps its own clicks. Returns whether the row (not the checkbox) was clicked.
fn group_row(ui: &mut egui::Ui, english: bool, group: &mut Group, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW_HEIGHT), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect.expand2(egui::vec2(14.0, 0.0)), CornerRadius::ZERO, Color32::from_black_alpha(6));
    }
    let check_rect = egui::Rect::from_min_size(rect.left_top(), egui::vec2(16.0, rect.height()));
    ui.put(check_rect, Check::new(&mut group.chosen, ""));
    let painter = ui.painter();
    let y = rect.center().y;
    chevron(painter, egui::pos2(rect.right() - 6.0, y), 4.0, open, TERTIARY);
    let size = painter.layout_no_wrap(format_size(group.bytes), egui::FontId::proportional(13.5), TEXT);
    let size_left = rect.right() - 22.0 - size.size().x;
    painter.galley(egui::pos2(size_left, y - size.size().y / 2.0), size, TEXT);
    let count = group.items.len();
    let count = painter.layout_no_wrap(
        if english { format!("{count} item{}", if count == 1 { "" } else { "s" }) } else { format!("{count} mục") },
        egui::FontId::proportional(12.5),
        MUTED,
    );
    let count_left = size_left - 14.0 - count.size().x;
    painter.galley(egui::pos2(count_left, y - count.size().y / 2.0), count, MUTED);
    let label = painter.layout_no_wrap(group.category.label(english).to_string(), egui::FontId::proportional(13.5), TEXT);
    let label_rect = egui::Rect::from_x_y_ranges(rect.left() + 24.0..=count_left - 10.0, rect.y_range());
    painter.with_clip_rect(label_rect).galley(egui::pos2(label_rect.left(), y - label.size().y / 2.0), label, TEXT);
    response.clicked()
}

/// The largest items of an expanded group.
fn group_items(ui: &mut egui::Ui, english: bool, group: &Group) {
    ui.spacing_mut().item_spacing.y = 2.0;
    for item in group.items.iter().take(PREVIEW_ROWS) {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.add_sized([72.0, 18.0], egui::Label::new(RichText::new(format_size(item.size)).small().color(TEXT)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if platform::CAN_REVEAL
                    && ui
                        .add(link_button(tr(english, "Hiện", "Show")).small())
                        .on_hover_text(tr(english, "Hiện trong Finder", "Show in Finder"))
                        .clicked()
                {
                    platform::reveal_in_finder(&item.path);
                }
                let path = display_path(&item.path);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(&path).small().color(MUTED)).truncate())
                        .on_hover_text(item.path.display().to_string());
                });
            });
        });
    }
    let more = group.items.len().saturating_sub(PREVIEW_ROWS);
    if more > 0 {
        ui.horizontal(|ui| {
            ui.add_space(24.0);
            ui.label(
                RichText::new(if english { format!("… and {more} more") } else { format!("… và {more} mục khác") }).small().color(MUTED),
            );
        });
    }
}

/// A caption with a colored dot, and optionally a "choose all" box on the right.
fn risk_header(ui: &mut egui::Ui, color: Color32, text: &str, choose_all: Option<(&mut bool, &str)>) -> bool {
    ui.add_space(10.0);
    let changed = ui
        .horizontal(|ui| {
            ui.add_space(4.0);
            dot(ui, color);
            ui.label(RichText::new(text).size(12.5).strong().color(MUTED));
            let mut changed = false;
            if let Some((all, label)) = choose_all {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(4.0);
                    changed = ui.add(Check::new(all, RichText::new(label).size(12.5).color(MUTED))).changed();
                });
            }
            changed
        })
        .inner;
    ui.add_space(2.0);
    changed
}

/// Safe groups, then groups to review with a box that ticks them all.
fn risk_sections(ui: &mut egui::Ui, english: bool, groups: &mut [Group], expanded: &mut HashSet<Category>) {
    let split = groups.iter().position(|group| group.risk() != Risk::Normal).unwrap_or(groups.len());
    let (safe, review) = groups.split_at_mut(split);
    if safe.is_empty() && review.is_empty() {
        ui.add_space(6.0);
        notice(ui, Tone::Success, tr(english, "Không tìm thấy gì cần dọn ở bước này.", "Nothing to clean in this step."));
        return;
    }
    if !safe.is_empty() {
        risk_header(ui, SUCCESS, tr(english, "An toàn — đã chọn sẵn", "Safe — chosen for you"), None);
        group_list(ui, english, safe, expanded);
        footnote(
            ui,
            tr(
                english,
                "Cache và tệp tạm được nhận diện rõ, ứng dụng tự tạo lại khi cần.",
                "Recognized caches and temporary files that apps rebuild when needed.",
            ),
        );
    }
    if !review.is_empty() {
        let mut all = review.iter().all(|group| group.chosen);
        let label = tr(english, "Chọn tất cả", "Choose all");
        if risk_header(ui, WARNING, tr(english, "Nên xem lại — chưa chọn", "Review — not chosen"), Some((&mut all, label))) {
            for group in review.iter_mut() {
                group.chosen = all;
            }
        }
        group_list(ui, english, review, expanded);
        footnote(
            ui,
            tr(
                english,
                "Thường xóa được, nhưng có thể chứa thứ bạn còn cần (bộ cài, log, bản lưu trữ Xcode, model AI, môi trường Python…). Bấm vào một dòng để xem trước khi chọn.",
                "Usually fine to delete, but may hold something you still need (installers, logs, Xcode archives, AI models, Python environments…). Click a row to look first.",
            ),
        );
    }
}

/// A path with the home folder written as "~".
fn display_path(path: &std::path::Path) -> String {
    match path.strip_prefix(platform::home()) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// A disk row: icon, name, second line, capacity bar, free space and an optional link on the
/// right. Returns whether the link was clicked.
pub(super) fn disk_row(
    ui: &mut egui::Ui,
    english: bool,
    name: &str,
    subtitle: &str,
    drive: Option<&DriveInfo>,
    action: Option<&str>,
) -> bool {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
    icon(ui.painter(), rect, Icon::Disk, ACCENT);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let clicked = action.is_some_and(|label| ui.add(link_button(label)).clicked());
        if let Some(drive) = drive {
            let used = if drive.total > 0 { 1.0 - drive.free as f32 / drive.total as f32 } else { 0.0 };
            let text = if english {
                format!("{} free of {}", format_size(drive.free), format_size(drive.total))
            } else {
                format!("trống {} / {}", format_size(drive.free), format_size(drive.total))
            };
            ui.add_sized([128.0, 18.0], egui::Label::new(RichText::new(text).small().color(if used > 0.9 { DANGER } else { MUTED })));
            capacity_bar(ui, used, 130.0, 6.0);
        }
        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(RichText::new(name).strong().color(TEXT));
            ui.label(RichText::new(subtitle).small().color(MUTED));
            ui.add_space(6.0);
        });
        clicked
    })
    .inner
}

impl CleanerApp {
    pub(super) fn wizard_page(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let (title, subtitle) = match self.wizard.step {
            Step::Start => (
                tr(english, "Dọn dẹp máy Mac", "Clean Up Your Mac"),
                tr(
                    english,
                    "Chọn những gì cần dọn. Chưa có gì bị xóa cho tới khi bạn xác nhận.",
                    "Choose what to clean. Nothing is deleted until you confirm.",
                ),
            ),
            Step::Scanning => (tr(english, "Đang quét…", "Scanning…"), ""),
            Step::Temp => (
                tr(english, "Tệp tạm & cache", "Temporary Files & Caches"),
                tr(
                    english,
                    "Mục an toàn đã được chọn sẵn. Bấm vào một dòng để xem bên trong.",
                    "Safe items are already chosen. Click a row to see what is inside.",
                ),
            ),
            Step::Dev => (
                tr(english, "Cho lập trình viên", "For Developers"),
                tr(
                    english,
                    "Build, cache và dữ liệu Xcode được tạo lại hoặc tải lại khi cần.",
                    "Builds, caches and Xcode data are rebuilt or downloaded again when needed.",
                ),
            ),
            Step::Mac => (
                tr(english, "Dọn macOS", "macOS Cleanup"),
                tr(
                    english,
                    "Log và cache của chính macOS. macOS hỏi mật khẩu quản trị một lần.",
                    "Logs and caches of macOS itself. macOS asks for an administrator password once.",
                ),
            ),
            Step::Confirm => (tr(english, "Sẵn sàng dọn", "Ready to Clean"), tr(english, "Kiểm tra lại lần cuối.", "One last look.")),
            Step::Running => (tr(english, "Đang dọn dẹp…", "Cleaning Up…"), ""),
            Step::Report => (tr(english, "Đã dọn xong", "All Done"), ""),
        };
        page_header(ui, title, subtitle);
        self.stepper(ui);
        ui.add_space(12.0);
        if matches!(self.wizard.step, Step::Scanning | Step::Running) {
            egui::ScrollArea::vertical().id_salt(("wizard", self.wizard.step)).auto_shrink([false; 2]).show(ui, |ui| self.wizard_step(ui));
            return;
        }
        // The action bar stays at the bottom, under long lists.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            self.wizard_actions(ui);
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                egui::ScrollArea::vertical().id_salt(("wizard", self.wizard.step)).auto_shrink([false; 2]).show(ui, |ui| {
                    ui.set_max_width(ui.available_width().min(860.0));
                    self.wizard_step(ui);
                    ui.add_space(8.0);
                });
            });
        });
    }

    fn wizard_step(&mut self, ui: &mut egui::Ui) {
        match self.wizard.step {
            Step::Start => self.wizard_start(ui),
            Step::Scanning => {
                let title = tr(self.english, "Đang tìm tệp có thể dọn…", "Looking for things to clean…");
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

    fn step_label(&self, step: Step) -> &'static str {
        let english = self.english;
        match step {
            Step::Start | Step::Scanning => tr(english, "Chọn", "Choose"),
            Step::Temp => tr(english, "Tệp tạm & cache", "Temp & cache"),
            Step::Dev => tr(english, "Lập trình viên", "Developer"),
            Step::Mac => "macOS",
            Step::Confirm | Step::Running => tr(english, "Xác nhận", "Confirm"),
            Step::Report => tr(english, "Báo cáo", "Report"),
        }
    }

    /// One thin segment per step with its name under it. Earlier steps can be clicked.
    fn stepper(&mut self, ui: &mut egui::Ui) {
        let steps = self.wizard.steps();
        let current = steps.iter().position(|step| *step == self.wizard.shown_step()).unwrap_or(0);
        let can_go_back = !matches!(self.wizard.step, Step::Scanning | Step::Running | Step::Report);
        let width = ui.available_width().min(860.0);
        let gap = 6.0;
        let segment = (width - gap * (steps.len() as f32 - 1.0)) / steps.len() as f32;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 26.0), egui::Sense::hover());
        let mut go_to = None;
        for (index, step) in steps.iter().enumerate() {
            let left = rect.left() + index as f32 * (segment + gap);
            let bar = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(segment, 4.0));
            let done = index < current;
            let color = if index <= current { ACCENT } else { Color32::from_rgb(222, 222, 228) };
            ui.painter().rect_filled(bar, CornerRadius::same(2), color);
            let text_color = match index.cmp(&current) {
                std::cmp::Ordering::Less => TEXT,
                std::cmp::Ordering::Equal => ACCENT,
                std::cmp::Ordering::Greater => TERTIARY,
            };
            let area = egui::Rect::from_min_size(egui::pos2(left, rect.top()), egui::vec2(segment, rect.height()));
            let clickable = done && can_go_back;
            let response = ui.interact(area, egui::Id::unique("wizard-step").with(index), egui::Sense::click());
            let underline = clickable && response.hovered();
            let galley = ui.painter().layout_no_wrap(self.step_label(*step).to_string(), egui::FontId::proportional(12.0), text_color);
            let pos = egui::pos2(left, rect.top() + 9.0);
            if underline {
                ui.painter().hline(pos.x..=pos.x + galley.size().x, pos.y + galley.size().y, Stroke::new(1.0, text_color));
            }
            ui.painter().with_clip_rect(area).galley(pos, galley, text_color);
            if clickable && response.clicked() {
                go_to = Some(*step);
            }
        }
        if let Some(step) = go_to {
            self.wizard.step = step;
        }
    }

    /// Buttons at the bottom of each step.
    fn wizard_actions(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let idle = self.idle();
        action_bar(ui, |ui| match self.wizard.step {
            Step::Start => {
                ui.label(RichText::new(tr(english, "Thường mất dưới một phút.", "Usually takes less than a minute.")).small().color(MUTED));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(idle, primary_button(tr(english, "Bắt đầu quét", "Start Scan"))).clicked() {
                        self.start_wizard_scan();
                    }
                });
            }
            Step::Temp | Step::Dev | Step::Mac => {
                if ui.add(secondary_button(tr(english, "Quay lại", "Back"))).clicked() {
                    self.wizard.move_by(-1);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(primary_button(tr(english, "Tiếp tục", "Continue"))).clicked() {
                        self.wizard.move_by(1);
                    }
                    let bytes = format_size(self.wizard.chosen_bytes());
                    ui.label(
                        RichText::new(if english { format!("Chosen: about {bytes}") } else { format!("Đã chọn: khoảng {bytes}") })
                            .color(MUTED),
                    );
                });
            }
            Step::Confirm => {
                if ui.add(secondary_button(tr(english, "Quay lại", "Back"))).clicked() {
                    self.wizard.move_by(-1);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let nothing = self.wizard.nothing_chosen();
                    let label = tr(english, "Dọn ngay", "Clean Now");
                    if ui.add_enabled(idle && !nothing, danger_button(label)).clicked() {
                        self.start_wizard_clean();
                    }
                });
            }
            Step::Report => {
                if ui.add(secondary_button(tr(english, "Xem lịch sử", "View History"))).clicked() {
                    self.page = Page::History;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(idle, primary_button(tr(english, "Dọn lại từ đầu", "Start Over"))).clicked() {
                        self.wizard.step = Step::Start;
                        self.wizard.outcome = None;
                    }
                });
            }
            Step::Scanning | Step::Running => {}
        });
    }

    // ------------------------------------------------------------------ start

    fn wizard_start(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let system = startup_disk();
        let drives = self.drives.clone();
        section_header(ui, tr(english, "Ổ đĩa", "Disks"));
        let mut ticked = false;
        list(ui, |list| {
            let info = drives.iter().find(|drive| drive.root == system);
            let name = info.map_or_else(|| "Macintosh HD".to_string(), DriveInfo::name);
            list.row(|ui| {
                disk_row(
                    ui,
                    english,
                    &name,
                    tr(english, "Ổ khởi động — quét thư mục người dùng của bạn", "Start-up disk — your home folder is scanned"),
                    info,
                    None,
                )
            });
            for (root, chosen) in &mut self.wizard.extra_drives {
                let info = drives.iter().find(|drive| drive.root == *root);
                let name = info.map_or_else(|| root.display().to_string(), DriveInfo::name);
                list.row(|ui| {
                    if ui.add(Check::new(chosen, "")).changed() && *chosen {
                        ticked = true;
                    }
                    disk_row(ui, english, &name, tr(english, "Chỉ tìm build của dự án cũ", "Old project builds only"), info, None);
                });
            }
        });
        if ticked {
            self.wizard.dev = true;
        }

        section_header(ui, tr(english, "Nội dung cần dọn", "What to Clean"));
        let wizard = &mut self.wizard;
        let mut dev_changed = false;
        list(ui, |list| {
            list.titled_row(
                RichText::new(tr(english, "Tệp tạm & cache", "Temporary files & caches")).color(TEXT),
                tr(
                    english,
                    "Cache trình duyệt và ứng dụng, tệp tạm, log và báo cáo lỗi cũ, tệp .dmg/.pkg cũ trong Downloads, Thùng rác.",
                    "Browser and app caches, temporary files, old logs and crash reports, old .dmg/.pkg files in Downloads, the Trash.",
                ),
                |ui| ui.label(RichText::new(tr(english, "Luôn bật", "Always on")).color(MUTED)),
            );
            list.titled_row(
                RichText::new(tr(english, "Cho lập trình viên", "For developers")).color(TEXT),
                tr(
                    english,
                    "Xcode, Homebrew, npm, pip, CocoaPods, Cargo, Go…; node_modules, target, Pods, .venv trong dự án lâu không sửa; model AI; Docker.",
                    "Xcode, Homebrew, npm, pip, CocoaPods, Cargo, Go…; node_modules, target, Pods, .venv in projects not changed for a while; AI models; Docker.",
                ),
                |ui| dev_changed = toggle(ui, &mut wizard.dev).changed(),
            );
            list.titled_row(
                RichText::new(tr(english, "Dọn macOS", "macOS cleanup")).color(TEXT),
                tr(
                    english,
                    "Log và báo cáo lỗi hệ thống, /Library/Caches, snapshot Time Machine trên máy, bộ cài macOS cũ. Cần mật khẩu quản trị.",
                    "System logs and crash reports, /Library/Caches, local Time Machine snapshots, old macOS installers. Needs an administrator password.",
                ),
                |ui| toggle(ui, &mut wizard.mac),
            );
        });
        if dev_changed && !wizard.dev {
            for (_, chosen) in &mut wizard.extra_drives {
                *chosen = false;
            }
        }

        section_header(ui, tr(english, "Tùy chọn", "Options"));
        list(ui, |list| {
            list.titled_row(
                RichText::new(tr(english, "Chỉ xóa tệp tạm không đổi trong", "Only temporary files unchanged for")).color(TEXT),
                "",
                |ui| {
                    let label = |days: u64| {
                        if english {
                            format!("{days} day{}", if days == 1 { "" } else { "s" })
                        } else {
                            format!("{days} ngày")
                        }
                    };
                    egui::ComboBox::from_id_salt("wizard-temp-age").icon(popup_icon).selected_text(label(wizard.temp_age)).show_ui(
                        ui,
                        |ui| {
                            for days in TEMP_AGE_CHOICES {
                                ui.selectable_value(&mut wizard.temp_age, days, label(days));
                            }
                        },
                    );
                },
            );
            list.titled_row(
                RichText::new(tr(english, "Dự án được coi là cũ khi không sửa trong", "A project is old when unchanged for")).color(TEXT),
                "",
                |ui| {
                    let label = |days: u64| if english { format!("{days}+ days") } else { format!("từ {days} ngày") };
                    egui::ComboBox::from_id_salt("wizard-project-age").icon(popup_icon).selected_text(label(wizard.project_age)).show_ui(
                        ui,
                        |ui| {
                            for days in PROJECT_AGE_CHOICES {
                                ui.selectable_value(&mut wizard.project_age, days, label(days));
                            }
                        },
                    );
                },
            );
        });
        footnote(
            ui,
            tr(
                english,
                "Luôn bỏ qua: /System, /Applications, Keychain, Mail, Tin nhắn, iCloud Drive, tệp chỉ có trên cloud, thư viện Ảnh, cookie, mật khẩu và lịch sử duyệt web.",
                "Always left alone: /System, /Applications, keychains, Mail, Messages, iCloud Drive, cloud-only files, the Photos library, cookies, passwords and browsing history.",
            ),
        );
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
        wizard.expanded.clear();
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
        // The review step itself says what was found; no extra message needed.
        self.status = Status::Welcome;
    }

    // ---------------------------------------------------------- review steps

    fn wizard_temp(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let wizard = &mut self.wizard;
        risk_sections(ui, english, &mut wizard.temp_groups, &mut wizard.expanded);
        match wizard.bin {
            None if platform::CAN_REVEAL => {
                section_header(ui, tr(english, "Thùng rác", "Trash"));
                notice(
                    ui,
                    Tone::Info,
                    tr(
                        english,
                        "Không đọc được Thùng rác. Cấp \"Toàn quyền truy cập ổ đĩa\" cho ứng dụng trong Cài đặt hệ thống › Quyền riêng tư & Bảo mật rồi quét lại.",
                        "The Trash could not be read. Give the app Full Disk Access in System Settings › Privacy & Security, then scan again.",
                    ),
                );
            }
            Some(bin) if bin.items > 0 => {
                risk_header(ui, WARNING, tr(english, "Thùng rác", "Trash"), None);
                let count = match (english, bin.items) {
                    (true, 1) => "1 item".to_string(),
                    (true, items) => format!("{items} items"),
                    (false, items) => format!("{items} mục"),
                };
                list(ui, |list| {
                    list.check_row(
                        &mut wizard.empty_bin,
                        tr(english, "Làm trống Thùng rác", "Empty the Trash"),
                        tr(
                            english,
                            "Những thứ bạn đã chuyển vào Thùng rác trên mọi ổ đĩa sẽ mất hẳn.",
                            "Things you moved to the Trash, on every disk, are gone for good.",
                        ),
                        RichText::new(format!("{count}   {}", format_size(bin.bytes))).color(TEXT),
                    );
                });
            }
            _ => {}
        }
        if wizard.skipped_cloud > 0 {
            let skipped = wizard.skipped_cloud;
            footnote(
                ui,
                &if english {
                    format!("{skipped} cloud-only files were left out.")
                } else {
                    format!("Đã bỏ qua {skipped} tệp chỉ có trên cloud.")
                },
            );
        }
    }

    fn wizard_dev(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        let wizard = &mut self.wizard;
        let roots: Vec<String> = project_roots(&wizard.extra_drives).iter().map(|root| display_path(root)).collect();
        let days = wizard.project_age;
        ui.label(
            RichText::new(if english {
                format!("Project build folders unchanged for {days}+ days in {}, plus global tool caches.", roots.join(", "))
            } else {
                format!("Thư mục build của dự án không sửa từ {days} ngày trong {}, cùng cache toàn cục của công cụ.", roots.join(", "))
            })
            .color(MUTED),
        );
        risk_sections(ui, english, &mut wizard.dev_groups, &mut wizard.expanded);
        if wizard.simulators {
            section_header(ui, "Xcode");
            list(ui, |list| {
                list.check_row(
                    &mut wizard.delete_simulators,
                    tr(english, "Xóa simulator không còn dùng được", "Delete simulators that can no longer run"),
                    tr(
                        english,
                        "xcrun simctl delete unavailable — chỉ xóa simulator của phiên bản iOS/watchOS đã gỡ khỏi Xcode.",
                        "xcrun simctl delete unavailable — only removes simulators whose runtime is no longer installed.",
                    ),
                    "",
                );
            });
        }
        section_header(ui, "Docker");
        match &wizard.docker {
            Some(Ok(usage)) => {
                list(ui, |list| {
                    for (index, task) in DockerTask::ALL.into_iter().enumerate() {
                        let title = RichText::new(task.title(english)).color(if task.risky() { DANGER } else { TEXT });
                        let right = if task.default_selected() {
                            RichText::new("")
                        } else {
                            RichText::new(risk_label(Risk::Warning, english)).small().color(WARNING)
                        };
                        list.check_row(&mut wizard.docker_selected[index], title, "", right).on_hover_text(task.description(english));
                    }
                });
                let summary: Vec<String> = usage
                    .iter()
                    .map(|row| {
                        if english {
                            format!("{} {} ({} reclaimable)", row.kind, row.size, row.reclaimable)
                        } else {
                            format!("{} {} (thu hồi được {})", row.kind, row.size, row.reclaimable)
                        }
                    })
                    .collect();
                footnote(
                    ui,
                    &format!(
                        "{} — {}",
                        summary.join(" • "),
                        tr(
                            english,
                            "dùng docker … prune, nên mọi thứ container còn dùng được giữ lại. Volume có thể chứa dữ liệu không tải lại được.",
                            "uses docker … prune, so anything a container still uses is kept. Volumes can hold data that cannot be downloaded again.",
                        )
                    ),
                );
            }
            Some(Err(DockerError::NotInstalled)) | None => {
                list(ui, |list| {
                    list.row(|ui| {
                        ui.label(
                            RichText::new(tr(english, "Không tìm thấy Docker trên máy này.", "Docker was not found on this Mac."))
                                .color(MUTED),
                        )
                    });
                });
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
    }

    fn wizard_mac(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        if !cfg!(target_os = "macos") {
            notice(ui, Tone::Warning, tr(english, "Chỉ chạy được trên macOS.", "Only works on macOS."));
        }
        let wizard = &mut self.wizard;
        for safe in [true, false] {
            if safe {
                risk_header(ui, SUCCESS, tr(english, "An toàn — đã chọn sẵn", "Safe — chosen for you"), None);
            } else {
                risk_header(ui, WARNING, tr(english, "Nên xem lại — chưa chọn", "Review — not chosen"), None);
            }
            list(ui, |list| {
                for (index, task) in MacTask::ALL.into_iter().enumerate() {
                    if task.default_selected() != safe {
                        continue;
                    }
                    let estimate = match wizard.estimates.as_ref().map(|list| list[index]) {
                        None => String::new(),
                        Some(Some(0)) => tr(english, "không có", "none").to_string(),
                        Some(Some(bytes)) => {
                            if english {
                                format!("about {}", format_size(bytes))
                            } else {
                                format!("khoảng {}", format_size(bytes))
                            }
                        }
                        Some(None) if task == MacTask::LocalSnapshots => match wizard.snapshots {
                            Some(count) if english => format!("{count} snapshot{}", if count == 1 { "" } else { "s" }),
                            Some(count) => format!("{count} snapshot"),
                            None => tr(english, "không rõ", "unknown").to_string(),
                        },
                        Some(None) => tr(english, "đo khi chạy", "measured when run").to_string(),
                    };
                    list.check_row(
                        &mut wizard.mac_selected[index],
                        RichText::new(task.title(english)).color(TEXT),
                        task.description(english),
                        RichText::new(estimate).color(MUTED),
                    );
                }
            });
            if !safe {
                footnote(
                    ui,
                    tr(
                        english,
                        "Có thể làm ứng dụng chậm lần đầu mở lại, xóa điểm khôi phục Time Machine cục bộ hoặc bộ cài macOS bạn định dùng.",
                        "May make apps slower the first time they open again, or remove local Time Machine restore points or a macOS installer you meant to use.",
                    ),
                );
            }
        }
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
        if wizard.simulators_chosen() {
            rows.push((
                tr(english, "Simulator Xcode", "Xcode simulators").into(),
                tr(english, "xóa simulator không còn dùng", "delete unavailable").into(),
            ));
        }
        let docker_tasks = wizard.docker_tasks();
        if !docker_tasks.is_empty() {
            let names: Vec<&str> = docker_tasks.iter().map(|task| task.title(english)).collect();
            rows.push(("Docker".into(), names.join(", ")));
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
        ui.horizontal(|ui| {
            ui.label(RichText::new(format_size(wizard.chosen_bytes())).size(30.0).strong().color(TEXT));
            ui.label(RichText::new(tr(english, "sẽ được giải phóng (ước tính)", "will be freed (estimate)")).color(MUTED));
        });
        ui.add_space(4.0);
        list(ui, |list| {
            for (label, value) in &rows {
                list.titled_row(RichText::new(label).color(TEXT), "", |ui| ui.label(RichText::new(value).color(MUTED)));
            }
        });
        ui.add_space(12.0);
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
                let current = self.progress.current.lock().map(|current| current.clone()).unwrap_or_default();
                ui.label(RichText::new(current).strong().color(TEXT));
            });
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

    // ---------------------------------------------------------------- report

    fn wizard_report(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        if let Some(outcome) = &self.wizard.outcome {
            let wizard = &self.wizard;
            ui.horizontal(|ui| {
                icon_badge(ui, if outcome.failed() > 0 { Tone::Warning } else { Tone::Success }, 18.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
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
                    let mut line = if english {
                        format!("{deleted} files and folders deleted")
                    } else {
                        format!("Đã xóa {deleted} tệp và thư mục")
                    };
                    if let (Some(before), Some(after)) = (wizard.free_before, wizard.free_after) {
                        line += &if english {
                            format!(" • Macintosh HD: {} free before, {} now", format_size(before), format_size(after))
                        } else {
                            format!(" • Macintosh HD: trống {} trước, giờ {}", format_size(before), format_size(after))
                        };
                    }
                    ui.label(RichText::new(line).color(MUTED));
                });
            });

            section_header(ui, tr(english, "Chi tiết", "Details"));
            let mut errors: Vec<String> = Vec::new();
            list(ui, |list| {
                let mut row = |label: &str, value: String| {
                    list.titled_row(RichText::new(label).color(TEXT), "", |ui| ui.label(RichText::new(value).color(MUTED)));
                };
                let deleted_text = |report: &DeleteReport| {
                    let count = report.deleted.len();
                    if english {
                        format!("{count} items • {}", format_size(report.freed))
                    } else {
                        format!("{count} mục • {}", format_size(report.freed))
                    }
                };
                row(tr(english, "Tệp tạm & cache", "Temporary files & caches"), deleted_text(&outcome.temp));
                if wizard.dev {
                    row(tr(english, "Cho lập trình viên", "For developers"), deleted_text(&outcome.dev));
                }
                if let Some((result, _)) = &outcome.bin {
                    let value = match result {
                        EmptyOutcome::Emptied => format_size(outcome.bin_freed()),
                        EmptyOutcome::Failed(error) => {
                            errors.push(format!("{}: {error}", tr(english, "Thùng rác", "Trash")));
                            tr(english, "lỗi", "failed").into()
                        }
                        EmptyOutcome::Unsupported => tr(english, "không hỗ trợ", "not supported").into(),
                    };
                    row(tr(english, "Thùng rác", "Trash"), value);
                }
                match &outcome.simulators {
                    None => {}
                    Some(Ok(())) => row(tr(english, "Simulator Xcode", "Xcode simulators"), tr(english, "đã dọn", "cleaned").into()),
                    Some(Err(error)) => {
                        errors.push(format!("{}: {error}", tr(english, "Simulator Xcode", "Xcode simulators")));
                        row(tr(english, "Simulator Xcode", "Xcode simulators"), tr(english, "lỗi", "failed").into());
                    }
                }
                if !outcome.docker.is_empty() {
                    row("Docker", format_size(outcome.docker_freed()));
                    for result in outcome.docker.iter().filter(|result| result.error.is_some()) {
                        errors.push(format!("Docker {}: {}", result.task.title(english), result.error.clone().unwrap_or_default()));
                    }
                }
                let mac = tr(english, "Dọn macOS", "macOS cleanup");
                match &outcome.mac {
                    None => {}
                    Some(Ok(results)) => {
                        row(mac, format_size(outcome.mac_freed()));
                        for result in results.iter().filter(|result| result.error.is_some()) {
                            errors.push(format!("{}: {}", result.task.title(english), result.error.clone().unwrap_or_default()));
                        }
                    }
                    Some(Err(admin::RunError::Cancelled)) => {
                        row(mac, tr(english, "bạn đã hủy hộp thoại mật khẩu", "the password prompt was cancelled").into())
                    }
                    Some(Err(admin::RunError::Failed(error))) => {
                        errors.push(format!("{mac}: {error}"));
                        row(mac, tr(english, "lỗi", "failed").into());
                    }
                }
            });
            let failed = outcome.failed();
            if failed > 0 {
                errors.insert(
                    0,
                    if english {
                        format!("{failed} files could not be deleted (in use or access denied). Quit the apps using them and run the cleanup again.")
                    } else {
                        format!("{failed} tệp không xóa được (đang được dùng hoặc không có quyền). Hãy thoát ứng dụng liên quan rồi dọn lại.")
                    },
                );
            }
            for error in errors {
                ui.add_space(6.0);
                notice(ui, Tone::Warning, error);
            }
        }

        section_header(ui, tr(english, "Muốn trống thêm?", "Want More Space?"));
        let mut go_to = None;
        let mut storage = false;
        list(ui, |list| {
            if list.link_row(
                tr(english, "Tìm tệp lớn & trùng lặp", "Find large & duplicate files"),
                tr(
                    english,
                    "Video, ảnh đĩa và bản sao giống hệt nhau trong thư mục bạn chọn.",
                    "Videos, disk images and identical copies in a folder you pick.",
                ),
            ) {
                go_to = Some(Page::Find);
            }
            if list.link_row(
                tr(english, "Xem ứng dụng chiếm nhiều chỗ", "See which apps take the most space"),
                tr(english, "Chuyển ứng dụng không dùng vào Thùng rác.", "Move apps you no longer use to the Trash."),
            ) {
                go_to = Some(Page::Apps);
            }
            if list.link_row(
                tr(english, "Xem thư mục nào lớn nhất", "See which folders are biggest"),
                tr(english, "Phân tích dung lượng theo thư mục, chỉ đọc.", "Folder-by-folder disk usage, read only."),
            ) {
                go_to = Some(Page::Space);
            }
            if platform::CAN_REVEAL
                && list.link_row(
                    tr(english, "Mở Cài đặt › Lưu trữ của macOS", "Open macOS Settings › Storage"),
                    tr(
                        english,
                        "Tối ưu hóa dung lượng, lưu trong iCloud, tệp đính kèm Mail, bản sao lưu iPhone.",
                        "Optimize Storage, Store in iCloud, Mail attachments, iPhone backups.",
                    ),
                )
            {
                storage = true;
            }
        });
        if let Some(page) = go_to {
            self.page = page;
        }
        if storage {
            platform::open("x-apple.systempreferences:com.apple.settings.Storage");
        }
    }

    pub(super) fn wizard_done(&mut self, outcome: Outcome) {
        self.drives = platform::drives();
        self.history_loaded = false;
        let wizard = &mut self.wizard;
        wizard.free_after = platform::free_space(&startup_disk());
        // Drop what was deleted so a second run does not offer it again.
        let deleted: HashSet<PathBuf> = outcome.temp.deleted.iter().chain(&outcome.dev.deleted).cloned().collect();
        for group in wizard.temp_groups.iter_mut().chain(&mut wizard.dev_groups) {
            group.items.retain(|item| !deleted.contains(&item.path));
        }
        wizard.outcome = Some(outcome);
        wizard.step = Step::Report;
        self.status = Status::Welcome;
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
