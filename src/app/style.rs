//! A macOS-like look: system colors, compact type, grouped lists and a few controls
//! (checkbox, switch, disclosure rows, sidebar icons) drawn by hand so they look the same
//! on every platform and never depend on emoji or symbol fonts.

use eframe::egui::{self, pos2, vec2, Color32, CornerRadius, Margin, Rect, RichText, Sense, Stroke, StrokeKind};

// macOS light-mode system colors (text variants of green, orange and red are the
// darker "accessible" shades so they stay readable on white).
pub const ACCENT: Color32 = Color32::from_rgb(0, 122, 255);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(230, 241, 255);
pub const SIDEBAR: Color32 = Color32::from_rgb(234, 234, 238);
pub const BACKGROUND: Color32 = Color32::from_rgb(246, 246, 248);
pub const CARD_STROKE: Color32 = Color32::from_rgb(224, 224, 229);
pub const SEPARATOR: Color32 = Color32::from_rgb(232, 232, 236);
pub const CONTROL_STROKE: Color32 = Color32::from_rgb(200, 200, 206);
pub const TEXT: Color32 = Color32::from_rgb(29, 29, 31);
pub const MUTED: Color32 = Color32::from_rgb(110, 110, 115);
pub const TERTIARY: Color32 = Color32::from_rgb(150, 150, 156);
pub const DANGER: Color32 = Color32::from_rgb(215, 0, 21);
pub const SUCCESS: Color32 = Color32::from_rgb(36, 138, 61);
pub const WARNING: Color32 = Color32::from_rgb(178, 90, 0);

pub const ROW_HEIGHT: f32 = 36.0;
const RADIUS: u8 = 10;

pub fn setup(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("noto_sans".to_owned(), egui::FontData::from_static(include_bytes!("../../assets/NotoSans.ttf")).into());
    fonts.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "noto_sans".to_owned());
    fonts.families.entry(egui::FontFamily::Monospace).or_default().push("noto_sans".to_owned());
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::ThemePreference::Light);
    ctx.style_mut_of(egui::Theme::Light, |style| {
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = Color32::WHITE;
        visuals.window_corner_radius = CornerRadius::same(12);
        visuals.window_stroke = Stroke::new(1.0, CARD_STROKE);
        visuals.extreme_bg_color = Color32::WHITE;
        visuals.faint_bg_color = Color32::from_rgb(248, 248, 250);
        visuals.override_text_color = Some(TEXT);
        visuals.selection.bg_fill = ACCENT_SOFT;
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.hyperlink_color = ACCENT;
        visuals.menu_corner_radius = CornerRadius::same(8);
        for widget in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.open]
        {
            widget.corner_radius = CornerRadius::same(6);
            widget.expansion = 0.0;
        }
        // Text fields and pop-up buttons: white with a thin gray outline, like AppKit controls.
        visuals.widgets.inactive.bg_fill = Color32::WHITE;
        visuals.widgets.inactive.weak_bg_fill = Color32::WHITE;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, CONTROL_STROKE);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(250, 250, 252);
        visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(250, 250, 252);
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, Color32::from_rgb(176, 176, 184));
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.active.bg_fill = Color32::from_rgb(238, 238, 242);
        visuals.widgets.active.weak_bg_fill = Color32::from_rgb(238, 238, 242);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.open.weak_bg_fill = Color32::WHITE;
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, SEPARATOR);
        // Labels are not selectable, so whole rows can be made clickable.
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.button_padding = vec2(12.0, 4.0);
        style.spacing.interact_size.y = 24.0;
        style.spacing.combo_width = 120.0;
        style.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
        style.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
        style.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
        style.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(20.0));
    });
}

// ------------------------------------------------------------------ buttons

fn button(text: impl Into<String>, fill: Color32, color: Color32, stroke: Stroke) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(vec2(0.0, 28.0))
}

pub fn primary_button(text: impl Into<String>) -> egui::Button<'static> {
    button(text, ACCENT, Color32::WHITE, Stroke::NONE)
}

pub fn danger_button(text: impl Into<String>) -> egui::Button<'static> {
    button(text, DANGER, Color32::WHITE, Stroke::NONE)
}

pub fn secondary_button(text: impl Into<String>) -> egui::Button<'static> {
    button(text, Color32::WHITE, TEXT, Stroke::new(1.0, CONTROL_STROKE))
}

/// A borderless text button in the accent color, for "Show in Finder" and similar.
pub fn link_button(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.into()).color(ACCENT)).frame(false)
}

// ------------------------------------------------------------------- layout

pub fn page_header(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).size(22.0).strong().color(TEXT));
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(MUTED));
    }
    ui.add_space(12.0);
}

/// A white rounded box with padding, for free-form content.
pub fn card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// A grouped list like System Settings: a white rounded box whose rows are added with
/// [`List::row`] and separated by hairlines.
pub fn list<R>(ui: &mut egui::Ui, add_rows: impl FnOnce(&mut List) -> R) -> R {
    egui::Frame::new()
        .fill(Color32::WHITE)
        .stroke(Stroke::new(1.0, CARD_STROKE))
        .corner_radius(CornerRadius::same(RADIUS))
        .inner_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut list = List { ui, rows: 0 };
            add_rows(&mut list)
        })
        .inner
}

pub struct List<'a> {
    pub ui: &'a mut egui::Ui,
    rows: usize,
}

impl List<'_> {
    fn separator(&mut self) {
        if self.rows > 0 {
            let (rect, _) = self.ui.allocate_exact_size(vec2(self.ui.available_width(), 1.0), Sense::hover());
            self.ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, SEPARATOR));
        }
        self.rows += 1;
    }

    /// A row laid out left to right, at least [`ROW_HEIGHT`] tall.
    pub fn row<R>(&mut self, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        self.separator();
        self.ui
            .horizontal(|ui| {
                ui.set_min_height(ROW_HEIGHT);
                ui.spacing_mut().item_spacing.x = 8.0;
                add(ui)
            })
            .inner
    }

    /// A row with a title and an optional second line on the left, and controls on the right.
    pub fn titled_row<R>(&mut self, title: impl Into<RichText>, subtitle: &str, right: impl FnOnce(&mut egui::Ui) -> R) -> R {
        self.separator();
        self.ui
            .horizontal(|ui| {
                ui.set_min_height(ROW_HEIGHT + if subtitle.is_empty() { 0.0 } else { 12.0 });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let inner = right(ui);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.add_space(if subtitle.is_empty() { 9.0 } else { 7.0 });
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(title.into()).wrap());
                        if !subtitle.is_empty() {
                            ui.add(egui::Label::new(RichText::new(subtitle).small().color(MUTED)).wrap());
                        }
                        ui.add_space(7.0);
                    });
                    inner
                })
                .inner
            })
            .inner
    }

    /// A row with a checkbox and title, an optional second line, and text on the right.
    /// Clicking the title ticks the box too.
    pub fn check_row(
        &mut self,
        checked: &mut bool,
        title: impl Into<RichText>,
        subtitle: &str,
        right: impl Into<RichText>,
    ) -> egui::Response {
        self.separator();
        let title = title.into();
        let right = right.into();
        self.ui
            .horizontal(|ui| {
                ui.set_min_height(ROW_HEIGHT + if subtitle.is_empty() { 0.0 } else { 12.0 });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(right);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.add_space(if subtitle.is_empty() { 8.0 } else { 6.0 });
                        ui.spacing_mut().item_spacing.y = 0.0;
                        let response = ui.add(Check::new(checked, title));
                        if !subtitle.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add_space(21.0);
                                ui.add(egui::Label::new(RichText::new(subtitle).small().color(MUTED)).wrap());
                            });
                        }
                        ui.add_space(6.0);
                        response
                    })
                    .inner
                })
                .inner
            })
            .inner
    }

    /// A row that opens something: title, second line and a chevron; the whole row is clickable.
    pub fn link_row(&mut self, title: &str, subtitle: &str) -> bool {
        self.separator();
        let response = self.ui.horizontal(|ui| {
            ui.set_min_height(ROW_HEIGHT + if subtitle.is_empty() { 0.0 } else { 12.0 });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                chevron(ui.painter(), rect.center(), 4.0, false, TERTIARY);
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.add_space(if subtitle.is_empty() { 9.0 } else { 7.0 });
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).color(TEXT));
                    if !subtitle.is_empty() {
                        ui.add(egui::Label::new(RichText::new(subtitle).small().color(MUTED)).wrap());
                    }
                    ui.add_space(7.0);
                });
            });
        });
        let rect = response.response.rect;
        let id = self.ui.scope_id().with(("link-row", self.rows));
        let click = self.ui.interact(rect, id, Sense::click());
        if click.hovered() {
            self.ui.painter().rect_filled(rect.expand2(vec2(14.0, 0.0)), CornerRadius::ZERO, Color32::from_black_alpha(8));
        }
        click.clicked()
    }

    /// Free content below the previous row, without a separator (for expanded details).
    pub fn detail<R>(&mut self, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let inner = self.ui.vertical(add).inner;
        self.ui.add_space(6.0);
        inner
    }
}

/// Small gray caption above a grouped list.
pub fn section_header(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.label(RichText::new(text).size(12.5).strong().color(MUTED));
    });
    ui.add_space(2.0);
}

/// Small gray text under a grouped list.
pub fn footnote(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(4.0);
        ui.add(egui::Label::new(RichText::new(text).small().color(MUTED)).wrap());
    });
}

/// A thin bar at the bottom of a page for its main actions, separated by a hairline.
pub fn action_bar<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(8.0);
    let inner = ui
        .horizontal(|ui| {
            ui.set_min_height(32.0);
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    // Inside a bottom-up layout this hairline lands above the buttons.
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, Stroke::new(1.0, CARD_STROKE));
    inner
}

// ----------------------------------------------------------------- controls

/// A macOS checkbox: a small rounded square, filled with the accent color when ticked.
pub struct Check<'a> {
    checked: &'a mut bool,
    text: egui::WidgetText,
}

impl<'a> Check<'a> {
    pub fn new(checked: &'a mut bool, text: impl Into<egui::WidgetText>) -> Self {
        Self { checked, text: text.into() }
    }
}

impl egui::Widget for Check<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        const BOX: f32 = 14.0;
        const GAP: f32 = 7.0;
        let galley = self.text.into_galley(ui, Some(egui::TextWrapMode::Truncate), ui.available_width() - BOX - GAP, egui::TextStyle::Body);
        let has_text = galley.size().x > 0.0;
        let size = vec2(BOX + if has_text { GAP + galley.size().x } else { 0.0 }, galley.size().y.max(20.0));
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *self.checked = !*self.checked;
            response.mark_changed();
        }
        if ui.is_rect_visible(rect) {
            let enabled = ui.is_enabled();
            let painter = ui.painter();
            let square = Rect::from_center_size(pos2(rect.left() + BOX / 2.0, rect.center().y), vec2(BOX, BOX));
            if *self.checked {
                let fill = if enabled { ACCENT } else { ACCENT.gamma_multiply(0.35) };
                painter.rect_filled(square, CornerRadius::same(4), fill);
                check_mark(painter, square.center(), BOX * 0.36, Color32::WHITE);
            } else {
                let stroke = if response.hovered() && enabled { Color32::from_rgb(150, 150, 158) } else { CONTROL_STROKE };
                painter.rect(square, CornerRadius::same(4), Color32::WHITE, Stroke::new(1.0, stroke), StrokeKind::Inside);
            }
            if has_text {
                let color = if enabled { TEXT } else { TERTIARY };
                painter.galley(pos2(square.right() + GAP, rect.center().y - galley.size().y / 2.0), galley, color);
            }
        }
        response
    }
}

/// Shorthand for adding a [`Check`].
pub fn check(ui: &mut egui::Ui, checked: &mut bool, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(Check::new(checked, text))
}

/// A macOS switch.
pub fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let size = vec2(32.0, 18.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let off = Color32::from_rgb(218, 218, 222);
        let fill = off.lerp_to_gamma(ACCENT, t);
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(9), fill);
        let x = egui::lerp(rect.left() + 9.0..=rect.right() - 9.0, t);
        painter.circle(pos2(x, rect.center().y), 7.5, Color32::WHITE, Stroke::new(0.5, Color32::from_black_alpha(40)));
    }
    response
}

pub fn check_mark(painter: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let points = vec![center + vec2(-size, 0.0), center + vec2(-0.3 * size, 0.7 * size), center + vec2(size, -0.75 * size)];
    painter.add(egui::Shape::line(points, Stroke::new((size * 0.38).max(1.6), color)));
}

/// A chevron pointing right, or down when `open`.
pub fn chevron(painter: &egui::Painter, center: egui::Pos2, size: f32, open: bool, color: Color32) {
    let points = if open {
        vec![center + vec2(-size, -0.5 * size), center + vec2(0.0, 0.5 * size), center + vec2(size, -0.5 * size)]
    } else {
        vec![center + vec2(-0.5 * size, -size), center + vec2(0.5 * size, 0.0), center + vec2(-0.5 * size, size)]
    };
    painter.add(egui::Shape::line(points, Stroke::new(1.6, color)));
}

/// A rounded capacity bar like the one in About This Mac › Storage.
pub fn capacity_bar(ui: &mut egui::Ui, used: f32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter();
    let radius = CornerRadius::same((height / 2.0) as u8);
    painter.rect_filled(rect, radius, Color32::from_rgb(226, 226, 231));
    let used = used.clamp(0.0, 1.0);
    if used > 0.0 {
        let fill = rect.with_max_x(rect.left() + (rect.width() * used).max(height));
        let color = if used > 0.9 {
            DANGER
        } else if used > 0.75 {
            Color32::from_rgb(255, 149, 0)
        } else {
            ACCENT
        };
        painter.rect_filled(fill, radius, color);
    }
}

/// A small colored dot, used before section titles to show the review level.
pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

// ------------------------------------------------------------ sidebar icons

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Sparkle,
    Disk,
    Search,
    Apps,
    Clock,
}

/// Draws a 16-point line icon centered in `rect`.
pub fn icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let stroke = Stroke::new(1.5, color);
    match icon {
        Icon::Sparkle => {
            // A four-pointed star with a small one beside it.
            let star = |center: egui::Pos2, r: f32| {
                let k = r * 0.28;
                vec![
                    center + vec2(0.0, -r),
                    center + vec2(k, -k),
                    center + vec2(r, 0.0),
                    center + vec2(k, k),
                    center + vec2(0.0, r),
                    center + vec2(-k, k),
                    center + vec2(-r, 0.0),
                    center + vec2(-k, -k),
                ]
            };
            painter.add(egui::Shape::convex_polygon(star(c + vec2(-1.5, 1.0), 7.0), color, Stroke::NONE));
            painter.add(egui::Shape::convex_polygon(star(c + vec2(5.5, -5.0), 3.0), color, Stroke::NONE));
        }
        Icon::Disk => {
            let body = Rect::from_center_size(c, vec2(15.0, 10.0));
            painter.rect_stroke(body, CornerRadius::same(3), stroke, StrokeKind::Middle);
            painter.circle_filled(pos2(body.right() - 3.5, c.y + 1.5), 1.3, color);
            painter.hline(body.left() + 2.5..=body.right() - 2.5, c.y - 1.5, Stroke::new(1.0, color));
        }
        Icon::Search => {
            painter.circle_stroke(c + vec2(-1.5, -1.5), 5.0, stroke);
            painter.line_segment([c + vec2(2.2, 2.2), c + vec2(6.5, 6.5)], Stroke::new(2.0, color));
        }
        Icon::Apps => {
            for dx in [-3.8, 3.8] {
                for dy in [-3.8, 3.8] {
                    painter.rect_stroke(
                        Rect::from_center_size(c + vec2(dx, dy), vec2(5.6, 5.6)),
                        CornerRadius::same(2),
                        stroke,
                        StrokeKind::Middle,
                    );
                }
            }
        }
        Icon::Clock => {
            painter.circle_stroke(c, 7.0, stroke);
            painter.line_segment([c, c + vec2(0.0, -4.5)], stroke);
            painter.line_segment([c, c + vec2(3.2, 1.8)], stroke);
        }
    }
}

/// Pop-up button arrows: a small up and down chevron, as on AppKit pop-up buttons.
pub fn popup_icon(ui: &egui::Ui, rect: Rect, _visuals: &egui::style::WidgetVisuals, _open: bool) {
    let c = rect.center();
    let stroke = Stroke::new(1.3, MUTED);
    let painter = ui.painter();
    painter.add(egui::Shape::line(vec![c + vec2(-3.0, -1.5), c + vec2(0.0, -4.5), c + vec2(3.0, -1.5)], stroke));
    painter.add(egui::Shape::line(vec![c + vec2(-3.0, 1.5), c + vec2(0.0, 4.5), c + vec2(3.0, 1.5)], stroke));
}
