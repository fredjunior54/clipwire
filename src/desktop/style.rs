use eframe::egui::{self, Color32, FontFamily, RichText, Stroke};

pub(super) const BASE: Color32 = Color32::from_rgb(30, 30, 46);
pub(super) const MANTLE: Color32 = Color32::from_rgb(24, 24, 37);
const SURFACE: Color32 = Color32::from_rgb(49, 50, 68);
const OVERLAY: Color32 = Color32::from_rgb(108, 112, 134);
const TEXT: Color32 = Color32::from_rgb(205, 214, 244);
const MUTED: Color32 = Color32::from_rgb(166, 173, 200);
const BLUE: Color32 = Color32::from_rgb(137, 180, 250);
pub(super) const MAUVE: Color32 = Color32::from_rgb(203, 166, 247);
pub(super) const GREEN: Color32 = Color32::from_rgb(166, 227, 161);
const RED: Color32 = Color32::from_rgb(243, 139, 168);
pub(super) const GAP: f32 = 16.0;

fn symbols() -> FontFamily {
    FontFamily::Name("clipwire-symbols".into())
}

pub(super) fn install(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BASE;
    visuals.window_fill = BASE;
    visuals.extreme_bg_color = MANTLE;
    visuals.override_text_color = Some(TEXT);
    visuals.hyperlink_color = MAUVE;
    visuals.error_fg_color = RED;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, OVERLAY);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
    ] {
        widget.bg_fill = SURFACE;
        widget.weak_bg_fill = SURFACE;
    }
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, MAUVE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, MAUVE);
    visuals.selection.bg_fill = SURFACE;
    visuals.selection.stroke = Stroke::new(1.0, MAUVE);
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);

    let mut fonts = egui::FontDefinitions::default();
    for (name, bytes) in [
        (
            "caskaydia",
            include_bytes!("../../assets/fonts/CaskaydiaCove-UI.ttf").as_slice(),
        ),
        (
            "symbols",
            include_bytes!("../../assets/fonts/Symbols-Nerd-UI.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
    }
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .insert(0, "caskaydia".into());
    }
    fonts.families.insert(symbols(), vec!["symbols".into()]);
    ctx.set_fonts(fonts);
    ctx.style_mut_of(egui::Theme::Dark, |style| {
        for (kind, font) in &mut style.text_styles {
            font.size = if *kind == egui::TextStyle::Heading {
                16.0
            } else {
                14.0
            };
        }
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
        style.spacing.button_padding = egui::vec2(12.0, 6.0);
        style.spacing.window_margin = egui::Margin::same(16);
    });
}

pub(super) fn wordmark(ui: &mut egui::Ui) {
    let mut text = egui::text::LayoutJob::default();
    let font = egui::FontId::proportional(24.0);
    text.append(
        "Clip",
        0.0,
        egui::TextFormat::simple(font.clone(), Color32::WHITE),
    );
    text.append("Wire", 0.0, egui::TextFormat::simple(font, BLUE));
    ui.label(text);
}

pub(super) fn section(ui: &mut egui::Ui, icon: char, title: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(icon.to_string())
                .family(symbols())
                .size(16.0)
                .color(MAUVE),
        );
        ui.heading(RichText::new(title).color(MAUVE));
    });
}

pub(super) fn surface(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(MANTLE)
        .corner_radius(8)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui);
        });
}

pub(super) fn mode_switch(ui: &mut egui::Ui, server: &mut bool) -> egui::Response {
    let (track, mut response) =
        ui.allocate_exact_size(egui::vec2(42.0, 24.0), egui::Sense::click());
    if response.clicked() {
        *server = !*server;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *server,
            "Server mode",
        )
    });
    let radius = track.height() / 2.0;
    let border = if response.hovered() || response.has_focus() {
        MAUVE
    } else {
        OVERLAY
    };
    ui.painter().rect(
        track,
        radius,
        if *server { MAUVE } else { SURFACE },
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let x = if *server {
        track.right() - radius
    } else {
        track.left() + radius
    };
    ui.painter().circle_filled(
        egui::pos2(x, track.center().y),
        radius - 4.0,
        if *server { BASE } else { TEXT },
    );
    response
}

pub(super) fn mode_label(ui: &mut egui::Ui, name: &str, selected: bool) {
    ui.label(RichText::new(name).color(if selected { MAUVE } else { MUTED }));
}

pub(super) fn action(
    ui: &mut egui::Ui,
    icon: char,
    label: &str,
    enabled: bool,
    destructive: bool,
) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(action_text(icon, label, destructive)).min_size(egui::vec2(0.0, 32.0)),
    )
}

pub(super) fn action_width(ui: &egui::Ui, icon: char, label: &str) -> f32 {
    let width = ui.fonts_mut(|fonts| fonts.layout_job(action_text(icon, label, false)).size().x);
    width + 2.0 * ui.spacing().button_padding.x
}

fn action_text(icon: char, label: &str, destructive: bool) -> egui::text::LayoutJob {
    let accent = if destructive { RED } else { MAUVE };
    let mut text = egui::text::LayoutJob::default();
    text.append(
        &icon.to_string(),
        0.0,
        egui::TextFormat::simple(egui::FontId::new(14.0, symbols()), accent),
    );
    text.append(
        label,
        8.0,
        egui::TextFormat::simple(
            egui::FontId::proportional(14.0),
            if destructive { RED } else { TEXT },
        ),
    );
    text
}

pub(super) fn icon_action(ui: &mut egui::Ui, icon: char, label: &str) -> egui::Response {
    let icon = RichText::new(icon.to_string())
        .family(symbols())
        .size(16.0)
        .color(MAUVE);
    let response = ui.add(egui::Button::new(icon).min_size(egui::vec2(32.0, 32.0)));
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
    });
    response.on_hover_text(label)
}

pub(super) fn status(ui: &mut egui::Ui, text: &str, error: bool) {
    ui.horizontal_top(|ui| {
        let color = if error { RED } else { MAUVE };
        ui.label(RichText::new("\u{f080}").family(symbols()).color(color));
        ui.add(egui::Label::new(RichText::new(text).color(if error { RED } else { TEXT })).wrap());
    });
}
