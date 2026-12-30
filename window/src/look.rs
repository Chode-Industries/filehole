//! Colours and small pieces.
use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Response, RichText, Sense, Stroke, TextStyle, Ui, Vec2};

/// The colours of everything. A skin brings its own.
#[derive(Clone, Copy, PartialEq)]
pub struct Paint { pub bg: Color32, pub ink: Color32, pub soft: Color32, pub line: Color32, /// What moves, and the one button that matters most on a screen.
    pub gold: Color32, /// On top of gold.
    pub on: Color32, pub bad: Color32, pub pane: Color32, pub well: Color32 }

pub const OURS: Paint = Paint { bg: rgb(0x1a1d21), ink: rgb(0xe9e4da), soft: rgb(0xb9b5ac), line: rgb(0x4a505a), gold: rgb(0xff6b1a), on: rgb(0x15171a), bad: rgb(0xffb4a0), pane: rgb(0x262a30), well: rgb(0x101215) };
const fn rgb(n: u32) -> Color32 { Color32::from_rgb((n >> 16) as u8, (n >> 8) as u8, n as u8) }
thread_local! { static NOW: std::cell::Cell<Paint> = const { std::cell::Cell::new(OURS) }; }
pub fn paint() -> Paint { NOW.with(|n| n.get()) }

fn part(a: Color32, b: Color32, t: f32) -> Color32 { let m = |x: u8, y: u8| (f32::from(x) * t + f32::from(y) * (1.0 - t)).round() as u8; Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b())) }
fn light(c: Color32) -> f32 { let f = |v: u8| { let v = f32::from(v) / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }; 0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b()) }
fn contrast(a: Color32, b: Color32) -> f32 { let (x, y) = (light(a), light(b)); (x.max(y) + 0.05) / (x.min(y) + 0.05) }
fn plain(bg: Color32) -> Color32 { if contrast(Color32::WHITE, bg) >= contrast(Color32::BLACK, bg) { Color32::WHITE } else { Color32::BLACK } }

/// The page takes its colours from the skin: what there's most of in its picture, and the two its playlist writes with. Whatever
/// it says, words stay readable.
pub fn from_skin(bg: [u8; 3], normal: [u8; 3], current: [u8; 3]) -> Paint {
    let c = |c: [u8; 3]| Color32::from_rgb(c[0], c[1], c[2]);
    let (bg, normal, current) = (c(bg), c(normal), c(current));
    let ink = if contrast(normal, bg) >= 7.0 { normal } else { plain(bg) };
    let soft = part(ink, bg, 0.8);
    let gold = if contrast(current, bg) >= 3.0 { current } else { ink };
    Paint { bg, ink, soft: if contrast(soft, bg) >= 4.5 { soft } else { ink }, line: part(ink, bg, 0.3), gold, on: plain(gold), bad: [rgb(0xb3261e), rgb(0xffb4ab)].into_iter().find(|b| contrast(*b, bg) >= 4.5).unwrap_or(ink), pane: part(ink, bg, 0.07), well: part(Color32::BLACK, bg, 0.28) }
}

pub fn icon() -> Option<egui::IconData> {
    let mut r = png::Decoder::new(std::io::Cursor::new(include_bytes!("icon.png"))).read_info().ok()?;
    let mut rgba = vec![0; r.output_buffer_size()?];
    let i = r.next_frame(&mut rgba).ok()?;
    Some(egui::IconData { rgba, width: i.width, height: i.height })
}

/// Fonts, once.
pub fn fonts(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    for (n, b) in [("inter", &include_bytes!("art/Inter-Regular.ttf")[..]), ("inter bold", &include_bytes!("art/Inter-Bold.ttf")[..])] { f.font_data.insert(n.into(), std::sync::Arc::new(egui::FontData::from_static(b))); }
    let rest = f.families[&FontFamily::Proportional].clone();
    for (family, first) in [(FontFamily::Proportional, "inter"), (bold(), "inter bold")] { f.families.insert(family, std::iter::once(first.to_string()).chain(rest.iter().cloned()).collect()); }
    ctx.set_fonts(f);
}
pub fn bold() -> FontFamily { FontFamily::Name("bold".into()) }

pub fn dress(ctx: &egui::Context, c: Paint) {
    NOW.with(|n| n.set(c));
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles = [(TextStyle::Small, FontId::proportional(14.0)), (TextStyle::Body, FontId::proportional(16.0)), (TextStyle::Button, FontId::new(15.5, bold())), (TextStyle::Heading, FontId::new(30.0, bold())), (TextStyle::Monospace, FontId::monospace(15.0))].into();
        s.spacing.item_spacing = Vec2::new(10.0, 8.0);
        s.spacing.button_padding = Vec2::new(18.0, 11.0);
        s.spacing.interact_size.y = 42.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = c.bg; v.window_fill = c.pane; v.extreme_bg_color = c.well; v.faint_bg_color = c.pane;
        v.override_text_color = Some(c.ink); v.hyperlink_color = c.gold;
        v.selection.bg_fill = c.gold.gamma_multiply(0.45); v.selection.stroke = Stroke::new(2.0_f32, c.gold);
        v.window_stroke = Stroke::new(1.0_f32, c.line); v.window_corner_radius = CornerRadius::same(18);
        let none = Color32::TRANSPARENT;
        for (w, fill, edge) in [(&mut v.widgets.noninteractive, c.bg, c.line), (&mut v.widgets.inactive, none, c.line), (&mut v.widgets.hovered, c.pane, c.ink), (&mut v.widgets.active, c.pane, c.gold), (&mut v.widgets.open, c.pane, c.line)] {
            (w.bg_fill, w.weak_bg_fill, w.bg_stroke, w.corner_radius, w.expansion) = (fill, fill, Stroke::new(2.0_f32, edge), CornerRadius::same(12), 0.0);
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, c.line);
    });
}

pub fn pane<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R { framed(ui, paint().pane, Color32::TRANSPARENT, f) }
/// Something waits for an answer.
pub fn asks<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R { framed(ui, paint().pane, paint().gold, f) }
pub fn framed<R>(ui: &mut Ui, fill: Color32, edge: Color32, f: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new().fill(fill).stroke(Stroke::new(2.0_f32, edge)).corner_radius(CornerRadius::same(18)).inner_margin(20).show(ui, |ui| { ui.set_width(ui.available_width()); f(ui) }).inner
}
pub fn strong(s: impl Into<String>, size: f32) -> RichText { RichText::new(s).font(FontId::new(size, bold())) }
pub fn title(ui: &mut Ui, s: impl Into<String>) -> Response { ui.label(strong(s, 19.0)) }
pub fn soft(ui: &mut Ui, s: impl Into<String>) -> Response { ui.label(RichText::new(s).color(paint().soft)) }
pub fn small(ui: &mut Ui, s: impl Into<String>) -> Response { ui.label(RichText::new(s).color(paint().soft).small()) }
pub fn hint(s: &str) -> RichText { RichText::new(s).color(paint().soft) }
pub fn little(ui: &mut Ui, s: &str) -> Response { ui.add(egui::Button::new(strong(s, 14.0)).min_size(Vec2::new(0.0, 36.0))) }
pub fn main_button(ui: &mut Ui, s: &str) -> Response { gold(ui, s, 15.5, 42.0) }
pub fn little_main(ui: &mut Ui, s: &str) -> Response { gold(ui, s, 14.0, 36.0) }
fn gold(ui: &mut Ui, s: &str, size: f32, high: f32) -> Response {
    let c = paint();
    let r = ui.scope(|ui| { let w = &mut ui.visuals_mut().widgets; for w in [&mut w.inactive, &mut w.hovered, &mut w.active] { w.weak_bg_fill = c.gold; } w.inactive.bg_stroke.color = c.gold; ui.add(egui::Button::new(strong(s, size).color(c.on)).min_size(Vec2::new(0.0, high))) }).inner;
    r
}
/// A name to press, with a dot that says whether they're here.
pub fn chip(ui: &mut Ui, name: &str, here: bool, on: bool) -> bool {
    let c = paint();
    let ink = if on { c.on } else { c.ink };
    let text = ui.painter().layout_no_wrap(name.into(), FontId::new(15.0, bold()), ink);
    let away = (!here).then(|| ui.painter().layout_no_wrap("not here".into(), FontId::proportional(13.5), ink));
    let w = 16.0 + 10.0 + 9.0 + text.size().x + away.as_ref().map_or(0.0, |a| a.size().x + 8.0) + 16.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, name));
    let p = ui.painter();
    p.rect(r, 20.0, if on { c.gold } else { Color32::TRANSPARENT }, Stroke::new(2.0_f32, if resp.has_focus() || resp.hovered() { c.ink } else if on { c.gold } else { c.line }), egui::StrokeKind::Inside);
    let dot = egui::pos2(r.left() + 21.0, r.center().y);
    if here { p.circle_filled(dot, 5.0, ink); } else { p.circle_stroke(dot, 4.0, Stroke::new(2.0_f32, ink)); }
    let mut x = r.left() + 35.0;
    let tw = text.size().x;
    p.galley(egui::pos2(x, r.center().y - text.size().y / 2.0), text, ink);
    x += tw + 8.0;
    if let Some(a) = away { p.galley(egui::pos2(x, r.center().y - a.size().y / 2.0), a, ink); }
    resp.clicked()
}
/// One of a few, side by side.
pub fn ways(ui: &mut Ui, all: &[&str], now: usize) -> Option<usize> {
    let c = paint();
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::hover());
    ui.painter().rect_filled(r, 14.0, c.well);
    let w = (r.width() - 8.0) / all.len() as f32;
    let mut to = None;
    for (k, s) in all.iter().enumerate() {
        let at = egui::Rect::from_min_size(r.min + Vec2::new(4.0 + w * k as f32, 4.0), Vec2::new(w, 40.0));
        let b = ui.interact(at, ui.id().with(("way", s)), Sense::click());
        b.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, k == now, *s));
        if k == now { ui.painter().rect_filled(at, 10.0, c.ink); }
        if b.has_focus() { ui.painter().rect_stroke(at, 10.0, Stroke::new(3.0_f32, c.gold), egui::StrokeKind::Outside); }
        ui.painter().text(at.center(), egui::Align2::CENTER_CENTER, *s, FontId::new(15.0, bold()), if k == now { c.bg } else { c.ink });
        if b.clicked() { to = Some(k) }
    }
    to
}

/// A switch with its words. Everything to the right of it counts as the switch too.
pub fn switch(ui: &mut Ui, on: bool, label: &str) -> bool {
    let c = paint();
    let text = ui.painter().layout(label.into(), TextStyle::Body.resolve(ui.style()), c.ink, (ui.available_width() - 56.0).max(60.0));
    let (r, resp) = ui.allocate_exact_size(Vec2::new(54.0 + text.size().x, text.size().y.max(36.0)), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, label));
    let t = ui.ctx().animate_bool_responsive(resp.id, on);
    let track = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - 12.0), Vec2::new(44.0, 24.0));
    let p = ui.painter();
    p.rect(track, 12.0, if on { c.gold } else { c.well }, Stroke::new(2.0_f32, if resp.has_focus() || resp.hovered() { c.ink } else { c.line }), egui::StrokeKind::Inside);
    p.circle_filled(egui::pos2(egui::lerp(track.left() + 12.0..=track.right() - 12.0, t), track.center().y), 7.0, if on { c.on } else { c.ink });
    p.galley(egui::pos2(track.right() + 10.0, r.center().y - text.size().y / 2.0), text, c.ink);
    resp.clicked()
}

pub fn bar(ui: &mut Ui, part: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), Sense::hover());
    ui.painter().rect_filled(r, 5.0, paint().well);
    let mut f = r; f.set_width(r.width() * part.clamp(0.0, 1.0));
    ui.painter().rect_filled(f, 5.0, paint().gold);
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
