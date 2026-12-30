//! Colours and small pieces.
use eframe::egui::{self, Color32, CornerRadius, FontId, Response, RichText, Sense, Stroke, TextStyle, Ui, Vec2};

pub const BG: Color32 = Color32::from_rgb(0x15, 0x17, 0x1a);
pub const CARD: Color32 = Color32::from_rgb(0x1e, 0x21, 0x25);
pub const LIFT: Color32 = Color32::from_rgb(0x2a, 0x2e, 0x33);
pub const EDGE: Color32 = Color32::from_rgb(0x3a, 0x3f, 0x46);
pub const INK: Color32 = Color32::from_rgb(0xe9, 0xe4, 0xda);
pub const SOFT: Color32 = Color32::from_rgb(0xa5, 0xa3, 0x9d);
/// What moves, and the one button that matters most on a screen.
pub const FLOW: Color32 = Color32::from_rgb(0xff, 0x6b, 0x1a);
/// What needs an answer.
pub const NEED: Color32 = Color32::from_rgb(0xff, 0xc2, 0x4b);
pub const FINE: Color32 = Color32::from_rgb(0x9a, 0xd1, 0x6b);

pub fn icon() -> Option<egui::IconData> {
    let mut r = png::Decoder::new(std::io::Cursor::new(include_bytes!("icon.png"))).read_info().ok()?;
    let mut rgba = vec![0; r.output_buffer_size()?];
    let i = r.next_frame(&mut rgba).ok()?;
    Some(egui::IconData { rgba, width: i.width, height: i.height })
}

pub fn dress(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [(TextStyle::Small, 13.0), (TextStyle::Body, 15.5), (TextStyle::Button, 15.5), (TextStyle::Heading, 23.0), (TextStyle::Monospace, 15.0)].map(|(t, n)| { let f = if t == TextStyle::Monospace { FontId::monospace(n) } else { FontId::proportional(n) }; (t, f) }).into();
        s.spacing.item_spacing = Vec2::new(8.0, 8.0);
        s.spacing.button_padding = Vec2::new(14.0, 8.0);
        s.spacing.interact_size.y = 34.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = BG; v.window_fill = CARD; v.extreme_bg_color = Color32::from_rgb(0x0f, 0x11, 0x13); v.faint_bg_color = CARD;
        v.override_text_color = Some(INK);
        v.hyperlink_color = FLOW;
        v.selection.bg_fill = FLOW.gamma_multiply(0.45); v.selection.stroke = Stroke::new(1.5_f32, FLOW);
        v.window_stroke = Stroke::new(1.0_f32, EDGE);
        for (w, fill, edge) in [(&mut v.widgets.noninteractive, BG, LIFT), (&mut v.widgets.inactive, LIFT, LIFT), (&mut v.widgets.hovered, EDGE, EDGE), (&mut v.widgets.active, EDGE, FLOW), (&mut v.widgets.open, LIFT, EDGE)] {
            (w.bg_fill, w.weak_bg_fill, w.bg_stroke, w.corner_radius) = (fill, fill, Stroke::new(1.0_f32, edge), CornerRadius::same(8));
        }
        for w in [&mut v.widgets.hovered, &mut v.widgets.active] { w.bg_stroke = Stroke::new(1.5_f32, FLOW) } // so the keyboard shows where it is
    });
}

pub fn card<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R { framed(ui, CARD, LIFT, f) }
pub fn framed<R>(ui: &mut Ui, fill: Color32, edge: Color32, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().fill(fill).stroke(Stroke::new(1.0_f32, edge)).corner_radius(CornerRadius::same(12)).inner_margin(16).show(ui, |ui| { ui.set_width(ui.available_width()); f(ui) }).inner
}
pub fn soft(ui: &mut Ui, s: impl Into<String>) -> Response { ui.label(RichText::new(s).color(SOFT)) }
pub fn small(ui: &mut Ui, s: impl Into<String>) -> Response { ui.label(RichText::new(s).color(SOFT).small()) }
pub fn hint(s: &str) -> RichText { RichText::new(s).color(Color32::from_rgb(0x86, 0x85, 0x80)) }
pub fn little(ui: &mut Ui, s: &str) -> Response { ui.add(egui::Button::new(RichText::new(s).small()).min_size(Vec2::new(0.0, 28.0))) }
/// Down for what comes to us, up for what goes out.
pub fn arrow(ui: &mut Ui, down: bool) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(18.0, 24.0), Sense::hover());
    let (c, d) = (r.center(), if down { 1.0 } else { -1.0 });
    let s = Stroke::new(2.0_f32, if down { FINE } else { FLOW });
    let at = |x: f32, y: f32| egui::pos2(c.x + x, c.y + y * d);
    ui.painter().line_segment([at(0.0, -7.0), at(0.0, 7.0)], s);
    ui.painter().line(vec![at(-5.0, 2.0), at(0.0, 7.0), at(5.0, 2.0)], s);
}
pub fn main_button(ui: &mut Ui, s: &str) -> Response { ui.add(egui::Button::new(RichText::new(s).color(BG).strong()).fill(FLOW)) }

/// A switch with its words. Everything to the right of it counts as the switch too.
pub fn switch(ui: &mut Ui, on: bool, label: &str) -> bool {
    let font = TextStyle::Body.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(label.into(), font, INK);
    let (r, resp) = ui.allocate_exact_size(Vec2::new(44.0 + 8.0 + text.size().x, 34.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label));
    let t = ui.ctx().animate_bool_responsive(resp.id, on);
    let track = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 11.0), Vec2::new(40.0, 22.0));
    let p = ui.painter();
    p.rect(track, 11.0, if on { FLOW } else { LIFT }, Stroke::new(1.5_f32, if resp.has_focus() || resp.hovered() { INK } else { EDGE }), egui::StrokeKind::Inside);
    p.circle_filled(egui::pos2(egui::lerp(track.left() + 11.0..=track.right() - 11.0, t), track.center().y), 7.5, INK);
    p.galley(egui::pos2(track.right() + 10.0, r.center().y - text.size().y / 2.0), text, INK);
    resp.clicked()
}

pub fn bar(ui: &mut Ui, part: f32, c: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(r, 3.0, LIFT);
    let mut f = r; f.set_width(r.width() * part.clamp(0.0, 1.0));
    ui.painter().rect_filled(f, 3.0, c);
}

pub fn size(n: u64) -> String {
    let (mut v, mut k) = (n as f64, 0);
    while v >= 999.5 && k < 5 { v /= 1000.0; k += 1 }
    if k == 0 { return format!("{n} bytes") }
    format!("{} {}", if v < 9.995 { format!("{v:.2}") } else if v < 99.95 { format!("{v:.1}") } else { format!("{v:.0}") }, ["", "KB", "MB", "GB", "TB", "PB"][k])
}
pub fn time(s: f64) -> String { let s = s.max(0.0) as u64; match s { 0..=59 => format!("{s} s left"), 60..=3599 => format!("{} min left", s.div_ceil(60)), _ => format!("{} h {} min left", s / 3600, s % 3600 / 60) } }
/// The middle goes, so the start and the ending stay readable.
pub fn short(s: &str, max: usize) -> String { let n = s.chars().count(); if n <= max { return s.into() } let a = max * 2 / 3; format!("{}…{}", s.chars().take(a).collect::<String>(), s.chars().skip(n - (max - a - 1)).collect::<String>()) }
