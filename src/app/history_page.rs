//! "Cleanup history" page.

use super::*;
use history::Action;

fn action_color(action: Action) -> Color32 {
    match action {
        Action::Deleted | Action::MacCleanup | Action::Docker | Action::Simulators => SUCCESS,
        Action::Trashed => ACCENT,
        Action::Failed => DANGER,
    }
}

impl CleanerApp {
    pub(super) fn history_page(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        page_header(
            ui,
            tr(english, "Lịch sử dọn dẹp", "Cleanup history"),
            tr(
                english,
                "Mọi thao tác xóa, chuyển vào Thùng rác và dọn macOS đều được ghi lại trên máy Mac của bạn.",
                "Every deletion, move to the Trash and macOS cleanup is recorded on your Mac.",
            ),
        );
        if !self.history_loaded {
            self.history_entries = history::read_recent(2000);
            self.history_loaded = true;
        }
        let freed: u64 = self
            .history_entries
            .iter()
            .filter(|e| matches!(e.action, Action::Deleted | Action::MacCleanup | Action::Docker | Action::Simulators))
            .map(|e| e.size)
            .sum();
        ui.horizontal(|ui| {
            let summary = if english {
                format!("{} entries • {} freed", self.history_entries.len(), format_size(freed))
            } else {
                format!("{} mục • đã giải phóng {}", self.history_entries.len(), format_size(freed))
            };
            ui.label(RichText::new(summary).size(16.0).strong().color(TEXT));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!self.history_entries.is_empty(), secondary_button(tr(english, "Xóa lịch sử…", "Clear history…")))
                    .clicked()
                {
                    self.dialog = Some(Dialog::ClearHistory);
                }
                if platform::CAN_REVEAL && ui.add(secondary_button(tr(english, "Mở tệp CSV", "Open CSV file"))).clicked() {
                    platform::reveal_in_finder(&history::file_path());
                }
            });
        });
        ui.label(RichText::new(history::file_path().display().to_string()).small().color(MUTED));
        ui.add_space(6.0);
        if self.history_entries.is_empty() {
            notice(ui, Tone::Info, tr(english, "Chưa có gì trong lịch sử.", "Nothing in the history yet."));
            return;
        }
        let entries = &self.history_entries;
        let header = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).strong().color(MUTED));
        };
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .auto_shrink([false; 2])
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(150.0))
                    .column(Column::exact(120.0))
                    .column(Column::exact(86.0))
                    .column(Column::initial(160.0).at_least(100.0).clip(true))
                    .column(Column::remainder().at_least(160.0).clip(true))
                    .header(26.0, |mut row| {
                        row.col(|ui| header(ui, tr(english, "Thời gian (UTC)", "Time (UTC)")));
                        row.col(|ui| header(ui, tr(english, "Thao tác", "Action")));
                        row.col(|ui| header(ui, tr(english, "Dung lượng", "Size")));
                        row.col(|ui| header(ui, tr(english, "Nhóm", "Group")));
                        row.col(|ui| header(ui, tr(english, "Vị trí", "Location")));
                    })
                    .body(|body| {
                        body.rows(26.0, entries.len(), |mut row| {
                            let entry = &entries[row.index()];
                            row.col(|ui| {
                                ui.label(RichText::new(&entry.time).small().color(MUTED));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(entry.action.label(english)).color(action_color(entry.action)));
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(format_size(entry.size)).color(TEXT));
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(&entry.group).color(MUTED)).truncate());
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(&entry.path).truncate()).on_hover_text(&entry.path);
                            });
                        });
                    });
            });
    }

    pub(super) fn history_dialog(&mut self, ctx: &egui::Context) {
        let english = self.english;
        let mut close = false;
        let mut confirmed = false;
        let response = egui::Modal::new(egui::Id::unique("confirm-clear-history")).frame(dialog_frame()).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(RichText::new(tr(english, "Xóa lịch sử dọn dẹp?", "Clear the cleanup history?")).size(20.0).strong().color(TEXT));
            ui.label(
                RichText::new(tr(
                    english,
                    "Chỉ xóa nhật ký, không ảnh hưởng tới tệp nào.",
                    "Only the log is removed; no other files are affected.",
                ))
                .color(MUTED),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(secondary_button(tr(english, "Hủy", "Cancel"))).clicked() {
                    close = true;
                }
                if ui.add(danger_button(tr(english, "Xóa lịch sử", "Clear history"))).clicked() {
                    confirmed = true;
                }
            });
        });
        if response.should_close() || close {
            self.dialog = None;
        }
        if confirmed {
            self.dialog = None;
            match history::clear() {
                Ok(()) => self.say(Tone::Success, tr(english, "Đã xóa lịch sử.", "History cleared.")),
                Err(error) => self.say(Tone::Error, error.to_string()),
            }
            self.history_loaded = false;
        }
    }
}
