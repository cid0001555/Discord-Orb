use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, Stroke, Visuals};

pub const BG_BASE: Color32 = Color32::from_rgb(18, 20, 26);
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(23, 26, 34);
pub const BG_CARD: Color32 = Color32::from_rgb(28, 32, 43);
pub const BG_INSET: Color32 = Color32::from_rgb(20, 23, 31);
pub const BG_SELECTED: Color32 = Color32::from_rgb(42, 49, 71);
pub const BG_HOVER: Color32 = Color32::from_rgb(34, 39, 54);
pub const BORDER: Color32 = Color32::from_rgb(44, 50, 66);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(232, 235, 243);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(142, 150, 171);

pub const ACCENT: Color32 = Color32::from_rgb(88, 101, 242);
pub const SUCCESS: Color32 = Color32::from_rgb(35, 165, 90);
pub const WARNING: Color32 = Color32::from_rgb(240, 178, 50);
pub const DANGER: Color32 = Color32::from_rgb(218, 55, 60);
pub const STAR_GOLD: Color32 = Color32::from_rgb(245, 197, 66);

pub fn apply(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.panel_fill = BG_BASE;
    visuals.window_fill = BG_CARD;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.extreme_bg_color = BG_INSET;
    visuals.faint_bg_color = BG_SIDEBAR;
    visuals.selection.bg_fill = ACCENT;
    visuals.selection.stroke = Stroke::new(1.0_f32, Color32::WHITE);

    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_MUTED);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

    visuals.widgets.inactive.bg_fill = Color32::from_rgb(35, 40, 54);
    visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(35, 40, 54);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(46, 53, 72);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(46, 53, 72);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(76, 86, 115));
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

    visuals.widgets.active.bg_fill = Color32::from_rgb(54, 62, 84);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(54, 62, 84);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);

    visuals.widgets.open.bg_fill = Color32::from_rgb(40, 46, 62);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 5.0);
    style.spacing.interact_size.y = 28.0;
    ctx.set_style(style);
}

pub fn card_frame() -> Frame {
    Frame::new()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(14))
}

pub fn inset_frame() -> Frame {
    Frame::new()
        .fill(BG_INSET)
        .stroke(Stroke::new(1.0_f32, BORDER))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 7))
}

pub fn banner_frame(accent: Color32) -> Frame {
    let fill = Color32::from_rgb(
        accent.r() / 6 + 18,
        accent.g() / 6 + 20,
        accent.b() / 6 + 26,
    );
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, accent.gamma_multiply(0.7)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
}

pub fn draw_dot(ui: &mut egui::Ui, color: Color32, radius: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(radius * 2.0, radius * 2.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), radius, color);
}
