//! "Disk usage" page: drive overview and a drill-down list of folder sizes.

use super::*;

/// A horizontal bar showing `fraction` (0–1) of the available width.
pub(super) fn usage_bar(ui: &mut egui::Ui, fraction: f32, width: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(232, 236, 244));
    let mut filled = rect;
    filled.set_width((rect.width() * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { 3.0 } else { 0.0 }));
    painter.rect_filled(filled, CornerRadius::same(4), color);
}

/// Bar color for how full a drive is.
pub(super) fn fullness_color(used: f32) -> Color32 {
    if used > 0.9 {
        DANGER
    } else if used > 0.75 {
        Color32::from_rgb(214, 140, 20)
    } else {
        ACCENT
    }
}

enum Row {
    Dir(usize),
    File(String, u64),
    Other(u64),
}

impl CleanerApp {
    fn start_analyze(&mut self, root: PathBuf) {
        if !self.idle() {
            return;
        }
        self.progress.reset();
        self.tree = None;
        self.page = Page::Space;
        let progress = self.progress.clone();
        self.spawn(Job::Analyze, move || WorkerMsg::Analyzed(analyzer::analyze(&root, &progress)));
    }

    pub(super) fn analyzed(&mut self, tree: analyzer::Tree) {
        let root = &tree.nodes[0];
        let mut text = if self.english {
            format!("{} holds {} in {} files.", tree.root_path.display(), format_size(root.size), root.files)
        } else {
            format!("{} chứa {} trong {} tệp.", tree.root_path.display(), format_size(root.size), root.files)
        };
        if tree.cancelled {
            text = if self.english { format!("Analysis stopped. {text}") } else { format!("Đã dừng phân tích. {text}") };
        }
        self.say(if tree.cancelled { Tone::Warning } else { Tone::Success }, text);
        self.space_current = 0;
        self.tree = Some(tree);
        self.drives = platform::drives();
    }

    /// Free space on each drive, shown at the top of the Overview and Disk usage pages.
    pub(super) fn drive_summary(&mut self, ui: &mut egui::Ui) {
        if self.drives.is_empty() {
            return;
        }
        let drives = self.drives.clone();
        let mut analyze = None;
        ui.horizontal_wrapped(|ui| {
            for drive in &drives {
                egui::Frame::new()
                    .fill(Color32::WHITE)
                    .stroke(Stroke::new(1.0, CARD_STROKE))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        ui.set_width(220.0);
                        let used = if drive.total > 0 { 1.0 - drive.free as f32 / drive.total as f32 } else { 0.0 };
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(drive.root.display().to_string()).strong().color(TEXT));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(self.t("Phân tích", "Analyze")).small().color(ACCENT)).frame(false),
                                    )
                                    .clicked()
                                {
                                    analyze = Some(drive.root.clone());
                                }
                            });
                        });
                        usage_bar(ui, used, 192.0, fullness_color(used));
                        let text = if self.english {
                            format!("{} free of {}", format_size(drive.free), format_size(drive.total))
                        } else {
                            format!("Còn trống {} / {}", format_size(drive.free), format_size(drive.total))
                        };
                        ui.label(RichText::new(text).small().color(if used > 0.9 { DANGER } else { MUTED }));
                    });
            }
        });
        ui.add_space(12.0);
        if let Some(root) = analyze {
            if self.idle() {
                self.start_analyze(root);
            }
        }
    }

    pub(super) fn space_page(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            self.t("Dung lượng ổ đĩa", "Disk usage"),
            self.t(
                "Xem thư mục nào đang chiếm nhiều chỗ nhất. Trang này chỉ đọc, không xóa gì.",
                "See which folders take the most space. This page only reads; nothing is deleted.",
            ),
        );
        self.drive_summary(ui);
        let idle = self.idle();
        ui.horizontal(|ui| {
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from) {
                if ui.add_enabled(idle, primary_button(self.t("Phân tích thư mục người dùng", "Analyze my user folder"))).clicked()
                {
                    self.start_analyze(home);
                }
            }
            if ui.add_enabled(idle, secondary_button(self.t("Chọn thư mục…", "Choose folder…"))).clicked() {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.start_analyze(folder);
                }
            }
        });
        ui.add_space(10.0);
        if self.job == Some(Job::Analyze) {
            let title = self.t("Đang phân tích…", "Analyzing…");
            self.progress_card(ui, title);
            return;
        }
        let Some(tree) = &self.tree else {
            notice(
                ui,
                Tone::Info,
                self.t(
                    "Chọn một ổ đĩa hoặc thư mục để bắt đầu. Phân tích cả Macintosh HD có thể mất vài phút.",
                    "Pick a drive or folder to start. Analyzing all of Macintosh HD can take a few minutes.",
                ),
            );
            return;
        };
        let english = self.english;
        let current = self.space_current.min(tree.nodes.len() - 1);
        let node = &tree.nodes[current];
        let current_path = tree.path_of(current);

        // Breadcrumb.
        let mut go_to = None;
        let mut large_here = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let chain = tree.ancestors(current);
            for (position, &index) in chain.iter().enumerate() {
                if position > 0 {
                    ui.label(RichText::new("›").color(MUTED));
                }
                let name = &tree.nodes[index].name;
                if index == current {
                    ui.label(RichText::new(name).strong().color(TEXT));
                } else if ui.link(name).clicked() {
                    go_to = Some(index);
                }
            }
        });
        ui.horizontal(|ui| {
            let summary = if english {
                format!("{} • {} files", format_size(node.size), node.files)
            } else {
                format!("{} • {} tệp", format_size(node.size), node.files)
            };
            ui.label(RichText::new(summary).size(16.0).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(idle, secondary_button(tr(english, "Tìm tệp lớn ở đây", "Find large files here"))).clicked() {
                    large_here = Some(current_path.clone());
                }
                if platform::CAN_REVEAL && ui.add(secondary_button(tr(english, "Hiện trong Finder", "Show in Finder"))).clicked() {
                    platform::reveal_in_finder(&current_path);
                }
                if let Some(parent) = node.parent {
                    if ui.add(secondary_button(tr(english, "Lên một cấp", "Up one level"))).clicked() {
                        go_to = Some(parent);
                    }
                }
            });
        });
        if tree.denied > 0 {
            notice(
                ui,
                Tone::Warning,
                if english {
                    format!(
                        "{} folders could not be read (macOS may need Full Disk Access for this app), so the real total can be larger.",
                        tree.denied
                    )
                } else {
                    format!("Không đọc được {} thư mục (có thể cần cấp Toàn quyền truy cập ổ đĩa cho ứng dụng), nên dung lượng thực có thể lớn hơn.", tree.denied)
                },
            );
        }
        ui.add_space(6.0);

        let mut rows: Vec<Row> = node.children.iter().map(|&child| Row::Dir(child)).collect();
        rows.extend(node.top_files.iter().map(|(name, size)| Row::File(name.clone(), *size)));
        if node.other_files > 0 {
            rows.push(Row::Other(node.other_files));
        }
        rows.sort_by_key(|row| {
            std::cmp::Reverse(match row {
                Row::Dir(index) => tree.nodes[*index].size,
                Row::File(_, size) | Row::Other(size) => *size,
            })
        });
        let total = node.size.max(1) as f32;
        let mut reveal = None;
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().auto_shrink([false; 2]).show_rows(ui, 30.0, rows.len(), |ui, range| {
                    for row in &rows[range] {
                        let (name, size, is_dir, denied) = match row {
                            Row::Dir(index) => (tree.nodes[*index].name.clone(), tree.nodes[*index].size, true, tree.nodes[*index].denied),
                            Row::File(name, size) => (name.clone(), *size, false, false),
                            Row::Other(size) => (tr(english, "(các tệp nhỏ khác)", "(other small files)").to_string(), *size, false, false),
                        };
                        ui.horizontal(|ui| {
                            ui.set_height(26.0);
                            let kind = if is_dir { tr(english, "Thư mục", "Folder") } else { tr(english, "Tệp", "File") };
                            ui.add_sized([64.0, 20.0], egui::Label::new(RichText::new(kind).small().color(MUTED)));
                            usage_bar(ui, size as f32 / total, 120.0, if is_dir { ACCENT } else { Color32::from_rgb(120, 140, 175) });
                            ui.add_sized([76.0, 20.0], egui::Label::new(RichText::new(format_size(size)).strong().color(TEXT)));
                            ui.add_sized(
                                [48.0, 20.0],
                                egui::Label::new(RichText::new(format!("{:.0}%", size as f32 * 100.0 / total)).small().color(MUTED)),
                            );
                            match row {
                                Row::Dir(index) => {
                                    let label = if denied {
                                        format!("{name}  ({})", tr(english, "không đọc được", "no access"))
                                    } else {
                                        name
                                    };
                                    if ui.link(RichText::new(label).color(ACCENT)).clicked() {
                                        go_to = Some(*index);
                                    }
                                }
                                Row::File(file, _) => {
                                    ui.add(egui::Label::new(RichText::new(name).color(TEXT)).truncate());
                                    if platform::CAN_REVEAL
                                        && ui
                                            .add(
                                                egui::Button::new(RichText::new(tr(english, "Mở", "Open")).small().color(ACCENT))
                                                    .frame(false),
                                            )
                                            .clicked()
                                    {
                                        reveal = Some(current_path.join(file));
                                    }
                                }
                                Row::Other(_) => {
                                    ui.label(RichText::new(name).italics().color(MUTED));
                                }
                            }
                        });
                    }
                });
            });
        if let Some(path) = reveal {
            platform::reveal_in_finder(&path);
        }
        if let Some(index) = go_to {
            self.space_current = index;
        }
        if let Some(folder) = large_here {
            self.folder = Some(folder.clone());
            self.start_scan(ScanRequest::LargeFiles { folder, min_size: self.large_min_size });
        }
    }
}
