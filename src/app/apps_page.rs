//! "Applications" page: apps sorted by size, removed by moving them to the Trash.

use super::*;
use crate::apps;

impl CleanerApp {
    fn load_apps(&mut self) {
        if self.idle() {
            self.spawn(Job::LoadApps, || WorkerMsg::AppsLoaded(apps::installed_apps()));
        }
    }

    pub(super) fn app_trashed(&mut self, app: InstalledApp, result: Result<(), String>) {
        let english = self.english;
        match result {
            Ok(()) => {
                let _ =
                    history::append(&[history::Entry::now(history::Action::Trashed, app.size, &app.name, app.path.display().to_string())]);
                self.history_loaded = false;
                if let Some(list) = &mut self.installed_apps {
                    list.retain(|candidate| candidate.path != app.path);
                }
                let text = if english {
                    format!("{} was moved to the Trash ({}). Empty the Trash to free the space.", app.name, format_size(app.size))
                } else {
                    format!(
                        "Đã chuyển {} vào Thùng rác ({}). Hãy làm trống Thùng rác để giải phóng dung lượng.",
                        app.name,
                        format_size(app.size)
                    )
                };
                self.say(Tone::Success, text);
            }
            Err(error) => {
                let text = if english {
                    format!("Could not move {} to the Trash: {error}", app.name)
                } else {
                    format!("Không chuyển được {} vào Thùng rác: {error}", app.name)
                };
                self.say(Tone::Error, text);
            }
        }
    }

    pub(super) fn apps_page(&mut self, ui: &mut egui::Ui) {
        let english = self.english;
        page_header(
            ui,
            tr(english, "Ứng dụng", "Applications"),
            tr(
                english,
                "Ứng dụng trong /Applications và ~/Applications, xếp theo dung lượng. Ứng dụng của Apple không được liệt kê.",
                "Apps in /Applications and ~/Applications, biggest first. Apple's own apps are not listed.",
            ),
        );
        if self.installed_apps.is_none() && self.idle() {
            self.load_apps();
        }
        let idle = self.idle();
        ui.horizontal(|ui| {
            let hint = tr(english, "Tìm theo tên…", "Search by name…");
            ui.add(egui::TextEdit::singleline(&mut self.apps_search).hint_text(hint).desired_width(280.0));
            if ui.add_enabled(idle, secondary_button(tr(english, "Làm mới", "Refresh"))).clicked() {
                self.installed_apps = None;
            }
        });
        ui.label(
            RichText::new(tr(
                english,
                "Xóa ứng dụng sẽ chuyển nó vào Thùng rác qua Finder, nên có thể khôi phục. Một số ứng dụng có trình gỡ riêng để xóa cả thành phần hệ thống — hãy dùng trình đó nếu có.",
                "Removing an app moves it to the Trash with the Finder, so it can be put back. Some apps ship their own uninstaller that also removes system parts — use it when there is one.",
            ))
            .small()
            .color(MUTED),
        );
        ui.add_space(6.0);
        let Some(list) = &self.installed_apps else {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(tr(english, "Đang đo dung lượng ứng dụng…", "Measuring your apps…")).color(MUTED));
                });
            });
            return;
        };
        if list.is_empty() {
            notice(ui, Tone::Info, tr(english, "Không tìm thấy ứng dụng nào.", "No apps found."));
            return;
        }
        let needle = self.apps_search.trim().to_lowercase();
        let shown: Vec<&InstalledApp> = list.iter().filter(|app| needle.is_empty() || app.name.to_lowercase().contains(&needle)).collect();
        let total: u64 = shown.iter().map(|app| app.size).sum();
        ui.label(
            RichText::new(if english {
                format!("{} apps • {} in total", shown.len(), format_size(total))
            } else {
                format!("{} ứng dụng • tổng {}", shown.len(), format_size(total))
            })
            .strong()
            .color(TEXT),
        );
        let mut remove: Option<InstalledApp> = None;
        egui::Frame::new()
            .fill(Color32::WHITE)
            .stroke(Stroke::new(1.0, CARD_STROKE))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(false)
                    .auto_shrink([false; 2])
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::exact(92.0))
                    .column(Column::remainder().at_least(220.0).clip(true))
                    .column(Column::initial(190.0).at_least(110.0).clip(true))
                    .column(Column::exact(if platform::CAN_REVEAL { 56.0 } else { 0.0 }))
                    .column(Column::exact(120.0))
                    .header(26.0, |mut row| {
                        for text in [
                            tr(english, "Dung lượng", "Size"),
                            tr(english, "Ứng dụng", "App"),
                            tr(english, "Mở lần cuối", "Last opened"),
                            "",
                            "",
                        ] {
                            row.col(|ui| {
                                ui.label(RichText::new(text).strong().color(MUTED));
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(30.0, shown.len(), |mut row| {
                            let app = shown[row.index()];
                            row.col(|ui| {
                                ui.label(RichText::new(format_size(app.size)).strong().color(TEXT));
                            });
                            row.col(|ui| {
                                ui.add(egui::Label::new(RichText::new(&app.name).color(TEXT)).truncate())
                                    .on_hover_text(app.path.display().to_string());
                            });
                            row.col(|ui| {
                                // "2026-11-02 08:14:00 +0000" → "2026-11-02"
                                let date = app.last_used.as_deref().map(|text| text.split(' ').next().unwrap_or(text)).unwrap_or("—");
                                ui.label(RichText::new(date).color(MUTED));
                            });
                            row.col(|ui| {
                                if platform::CAN_REVEAL
                                    && ui
                                        .add(
                                            egui::Button::new(RichText::new(tr(english, "Hiện", "Show")).small().color(ACCENT))
                                                .frame(false),
                                        )
                                        .on_hover_text(tr(english, "Hiện trong Finder", "Show in Finder"))
                                        .clicked()
                                {
                                    platform::reveal_in_finder(&app.path);
                                }
                            });
                            row.col(|ui| {
                                if ui
                                    .add_enabled(
                                        idle,
                                        egui::Button::new(
                                            RichText::new(tr(english, "Vào Thùng rác…", "Move to Trash…")).small().color(DANGER),
                                        ),
                                    )
                                    .clicked()
                                {
                                    remove = Some(app.clone());
                                }
                            });
                        });
                    });
            });
        if let Some(app) = remove {
            self.dialog = Some(Dialog::TrashApp(app));
        }
    }

    pub(super) fn apps_dialog(&mut self, ctx: &egui::Context) {
        let english = self.english;
        let Some(Dialog::TrashApp(app)) = &self.dialog else { return };
        let app = app.clone();
        let mut close = false;
        let mut confirmed = false;
        let response = egui::Modal::new(egui::Id::unique("confirm-trash-app")).frame(dialog_frame()).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(
                RichText::new(if english { format!("Move {} to the Trash?", app.name) } else { format!("Chuyển {} vào Thùng rác?", app.name) })
                    .size(20.0)
                    .strong()
                    .color(TEXT),
            );
            ui.label(RichText::new(app.path.display().to_string()).small().color(MUTED));
            ui.add_space(6.0);
            notice(
                ui,
                Tone::Info,
                tr(
                    english,
                    "Hãy thoát ứng dụng trước. Finder có thể hỏi mật khẩu nếu ứng dụng được cài cho mọi người dùng. Cài đặt và dữ liệu của ứng dụng trong ~/Library được giữ lại.",
                    "Quit the app first. The Finder may ask for your password if the app was installed for all users. The app's settings and data in ~/Library are kept.",
                ),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(secondary_button(tr(english, "Hủy", "Cancel"))).clicked() {
                    close = true;
                }
                if ui.add(danger_button(tr(english, "Chuyển vào Thùng rác", "Move to Trash"))).clicked() {
                    confirmed = true;
                }
            });
        });
        if response.should_close() || close {
            self.dialog = None;
        }
        if confirmed {
            self.dialog = None;
            self.spawn(Job::TrashApp, move || {
                let result = platform::move_to_trash(&app.path);
                WorkerMsg::AppTrashed(app, result)
            });
        }
    }
}
