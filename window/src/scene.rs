//! The picture. He squats in the yard, smokes, and looks at your mouse. When something moves he hops in the hole and digs the pipe, from
//! whoever sends it to whoever gets it: how far he has come is how much has gone across.
use crate::look::{bold, paint};
use eframe::egui::{self, pos2, vec2, Color32, ColorImage, FontId, Mesh, Pos2, Rect, Shape, Stroke, TextureHandle, TextureOptions, Ui, Vec2};
use std::{cell::Cell, f32::consts::PI, time::Instant};

const fn rgb(r: u8, g: u8, b: u8) -> Color32 { Color32::from_rgb(r, g, b) }
const ORANGE: Color32 = rgb(0xff, 0x6b, 0x1a);
const CREAM: Color32 = rgb(0xe9, 0xe4, 0xda);
const BLACK: Color32 = rgb(0x0a, 0x0b, 0x0d);
const GOLD: Color32 = rgb(0xff, 0xc2, 0x4b);
const ALL: Rect = Rect { min: Pos2::ZERO, max: pos2(1.0, 1.0) };

pub struct Scene { yard: TextureHandle, spade: TextureHandle, squat: TextureHandle, front: TextureHandle, ground: TextureHandle, guy: TextureHandle, shovel: TextureHandle, /// Since when he's been on his way into the hole.
    hop: Cell<Option<Instant>>, dug: Cell<bool> }
const HOP: f32 = 1.1; // seconds

/// What he's digging.
pub struct Dig<'a> { pub part: f32, pub from: &'a str, pub to: &'a str, /// Not when it's paused.
    pub busy: bool }

fn picture(ctx: &egui::Context, name: &str, b: &[u8]) -> Option<TextureHandle> {
    let mut r = png::Decoder::new(std::io::Cursor::new(b)).read_info().ok()?;
    let mut px = vec![0; r.output_buffer_size()?];
    let i = r.next_frame(&mut px).ok()?;
    if i.color_type != png::ColorType::Rgba { return None }
    Some(ctx.load_texture(name, ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &px), TextureOptions::LINEAR))
}

// The way of the pipe, in the picture's own measure of 640 by 450: down from the left hole, along, and up to the right one.
const LEFT: f32 = 92.0;
const RIGHT: f32 = 548.0;
const TOP: f32 = 150.0;
const LOW: f32 = 318.0;
const BEND: f32 = 46.0;
/// Where it is after `p` of the way, and which way it goes there.
fn way(p: f32) -> (Pos2, f32) {
    let (a, q, b) = (LOW - BEND - TOP, PI / 2.0 * BEND, RIGHT - LEFT - 2.0 * BEND);
    let mut d = p.clamp(0.0, 1.0) * (2.0 * a + 2.0 * q + b);
    if d < a { return (pos2(LEFT, TOP + d), PI / 2.0) }
    d -= a;
    if d < q { let f = d / BEND; return (pos2(LEFT + BEND - f.cos() * BEND, LOW - BEND + f.sin() * BEND), PI / 2.0 - f) }
    d -= q;
    if d < b { return (pos2(LEFT + BEND + d, LOW), 0.0) }
    d -= b;
    if d < q { let f = d / BEND; return (pos2(RIGHT - BEND + f.sin() * BEND, LOW - BEND + f.cos() * BEND), -f) }
    (pos2(RIGHT, LOW - BEND - (d - q)), -PI / 2.0)
}

impl Scene {
    pub fn new(ctx: &egui::Context) -> Option<Scene> {
        Some(Scene { yard: picture(ctx, "yard", include_bytes!("art/yard.png"))?, spade: picture(ctx, "spade", include_bytes!("art/spade.png"))?, squat: picture(ctx, "squat", include_bytes!("art/squat.png"))?, front: picture(ctx, "front", include_bytes!("art/front.png"))?, hop: Cell::new(None), dug: Cell::new(false), ground: picture(ctx, "ground", include_bytes!("art/ground.png"))?, guy: picture(ctx, "guy", include_bytes!("art/guy.png"))?, shovel: picture(ctx, "shovel", include_bytes!("art/shovel.png"))? })
    }

    pub fn show(&self, ui: &mut Ui, dig: Option<Dig>) {
        let w = ui.available_width().min(620.0);
        let k = w / 640.0;
        let r = ui.vertical_centered(|ui| ui.allocate_exact_size(vec2(w, 450.0 * k), egui::Sense::hover()).0).inner;
        if !ui.is_rect_visible(r) { return }
        if dig.is_some() && !self.dug.replace(dig.is_some()) { self.hop.set(Some(Instant::now())) }
        self.dug.set(dig.is_some());
        let hop = self.hop.get().map(|t| t.elapsed().as_secs_f32() / HOP).filter(|f| *f < 1.0 && dig.is_some());
        match (dig, hop) { (Some(_), Some(f)) => { ui.ctx().request_repaint(); self.sit(ui, r, k, f) } (Some(d), None) => { self.hop.set(None); self.dig(ui, r, k, &d) } _ => self.sit(ui, r, k, 0.0) }
    }

    /// Both his eyes: where they are, how big, and where they look, turned by `turn` around `middle`.
    fn eyes(&self, ui: &Ui, middle: Pos2, turn: f32, scale: f32, look: impl Fn(Pos2) -> Vec2) {
        let (sin, cos) = turn.sin_cos();
        for (x, y, r) in [(-66.0f32, -122.0f32, 56.0f32), (68.0, -128.0, 66.0)] {
            let eye = middle + vec2(x * cos - y * sin, x * sin + y * cos) * scale;
            let at = eye + look(eye) * r * 0.28 * scale;
            ui.painter().circle_filled(at, r * 0.58 * scale, BLACK);
            ui.painter().circle_filled(at - vec2(0.18, 0.2) * r * scale, r * 0.19 * scale, Color32::WHITE);
            ui.painter().circle_filled(at + vec2(0.2, 0.2) * r * scale, r * 0.09 * scale, Color32::WHITE);
        }
    }

    /// In the yard. `f`: how far he is into his hop, 0 while he just sits there.
    fn sit(&self, ui: &Ui, r: Rect, k: f32, f: f32) {
        let p = ui.painter();
        p.image(self.yard.id(), r, ALL, Color32::WHITE);
        // He ducks, goes up and over, and down the hole, which is only so wide.
        let d = ((f - 0.18) / 0.82).max(0.0);
        let (u, down) = ((d / 0.78).min(1.0), ((d - 0.78) / 0.22).max(0.0));
        let (big, bend) = (1.0 - 0.5 * u, if d > 0.0 { 1.0 } else { 1.0 - 0.09 * (f / 0.18 * PI).sin() });
        let foot = pos2(430.0 - 278.0 * u, 414.0 - 50.0 * u - 248.0 * u * (1.0 - u) + 175.0 * down * down);
        let at = |x: f32, y: f32| r.min + (foot.to_vec2() + vec2((x - 430.0) * big, (y - 408.0) * big * bend)) * k;
        if d == 0.0 { p.image(self.spade.id(), r, ALL, Color32::WHITE); }
        p.image(self.squat.id(), Rect::from_min_max(at(0.0, 0.0), at(640.0, 450.0)), ALL, Color32::WHITE);
        let mouse = ui.ctx().pointer_hover_pos();
        self.eyes(ui, at(430.0, 262.0), 0.0, 0.58 * big * k, |eye| if f > 0.0 { vec2(-0.3, 0.8) } else { match mouse { Some(m) if (m - eye).length() > 1.0 => (m - eye).normalized() * ((m - eye).length() / 140.0).min(1.0), _ => vec2(-0.55, 0.45) } });
        if down > 0.0 { p.image(self.front.id(), r, ALL, Color32::WHITE); }
        if f > 0.0 { return }
        // Smoke, for as long as somebody's looking.
        let t = ui.input(|i| i.time) as f32 % 1000.0;
        for i in 0..4 {
            let f = (t * 0.28 + i as f32 / 4.0).fract();
            let c = vec2(369.0 + (f * 7.0 + i as f32).sin() * 9.0 * f - 46.0 * f, 267.0 - f * 96.0);
            p.circle_filled(r.min + c * k, (4.0 + f * 13.0) * k, rgb(0xdc, 0xe4, 0xec).gamma_multiply(0.62 * (1.0 - f) * (f * 8.0).min(1.0)));
        }
        if ui.input(|i| i.focused) { ui.ctx().request_repaint_after(std::time::Duration::from_millis(70)) }
    }

    fn dig(&self, ui: &Ui, r: Rect, k: f32, d: &Dig) {
        let p = ui.painter();
        let on = |q: Pos2| r.min + q.to_vec2() * k;
        let t = if d.busy || d.part >= 1.0 { ui.input(|i| i.time) as f32 % 1000.0 } else { 0.0 };
        let done = d.part >= 1.0;
        let at = 0.05 + d.part.clamp(0.0, 1.0) * 0.86;
        let (here, turn) = way(at);
        p.image(self.ground.id(), r, ALL, Color32::WHITE);
        let name = |s: &str, end: bool| { let g = p.layout_no_wrap(crate::look::short(s, 22), FontId::new(21.0 * k.max(0.7), bold()), paint().ink); let x = if end { r.right() - 22.0 * k - g.size().x } else { r.left() + 22.0 * k }; p.galley(pos2(x, r.top() + 44.0 * k - g.size().y), g, paint().ink); };
        name(d.from, false); name(d.to, true);
        // The pipe so far.
        let line: Vec<Pos2> = (0..=90).map(|i| on(way(at * i as f32 / 90.0).0)).collect();
        for (w, c) in [(66.0, BLACK), (56.0, ORANGE), (38.0, rgb(0x3a, 0x1b, 0x08))] { p.add(Shape::line(line.clone(), Stroke::new(w * k, c))); }
        for i in 1..10 {
            let q = i as f32 / 10.0;
            if q > at - 0.02 { break }
            let (c, a) = way(q);
            let (along, across) = (Vec2::angled(a), Vec2::angled(a + PI / 2.0));
            for (l, h, colour) in [(8.0, 35.0, BLACK), (4.5, 31.5, GOLD)] { p.add(Shape::convex_polygon([(l, h), (-l, h), (-l, -h), (l, -h)].map(|(x, y)| on(c + along * x + across * y)).to_vec(), colour, Stroke::NONE)); }
        }
        // What's going through it.
        if d.busy || done { for i in 0..5 {
            let q = (t * 0.16 + i as f32 / 5.0).fract() * (at - 0.07);
            if q < 0.02 { continue }
            let (c, a) = way(q);
            let a = a + PI / 2.0 + (t * 3.0 + i as f32).sin() * 0.14;
            let (x, y) = (Vec2::angled(a), Vec2::angled(a + PI / 2.0));
            let to = |u: f32, v: f32| on(c + x * u + y * v);
            p.add(Shape::convex_polygon(vec![to(-9.0, -12.0), to(4.0, -12.0), to(10.0, -6.0), to(10.0, 12.0), to(-9.0, 12.0)], CREAM, Stroke::new(2.5 * k, BLACK)));
            p.line_segment([to(4.0, -12.0), to(4.0, -6.0)], Stroke::new(2.0 * k, BLACK)); p.line_segment([to(4.0, -6.0), to(10.0, -6.0)], Stroke::new(2.0 * k, BLACK));
        } }
        // Himself, and what he throws over his shoulder.
        let swing = if done { 0.0 } else { (t * 7.0).sin() };
        if !done { p.circle_filled(on(here), 50.0 * k, BLACK); }
        let middle = here + vec2(0.0, 8.0 + if done { -30.0 } else { swing.abs() * 2.0 });
        let lean = swing * 0.07;
        turned(p, &self.guy, on(middle), vec2(0.0, 125.0) * 0.33 * k, vec2(460.0, 530.0) * 0.33 * k, lean);
        let look = if done { vec2(0.0, 0.2) } else { let v = Vec2::angled(turn); vec2(v.x * 0.9 + 0.1, if v.y.abs() < 0.3 { 0.35 } else { v.y * 0.9 }) };
        self.eyes(ui, on(middle), lean, 0.33 * k, |_| look);
        if done { return }
        if d.busy { for i in 0..6 {
            let (f, wide) = ((t * 1.6 + i as f32 / 6.0).fract(), 30.0 + i as f32 * 9.0);
            let c = here + vec2(turn.cos() * (26.0 - wide * f * 1.6), -40.0 - (f * PI).sin() * (26.0 + i as f32 * 4.0) + if turn == 0.0 { 0.0 } else { 10.0 });
            p.circle(on(c), (3.0 + (i % 3) as f32 * 1.6) * k, rgb(0x8a, 0x6f, 0x50).gamma_multiply(1.0 - f * 0.7), Stroke::new(2.0 * k, BLACK.gamma_multiply(1.0 - f * 0.7)));
        } }
        let hand = here + vec2(turn.cos() * 40.0, 24.0 + turn.sin() * 26.0);
        turned(p, &self.shovel, on(hand), vec2(0.0, -10.0) * 0.5 * k, vec2(80.0, 230.0) * 0.5 * k, turn - PI / 2.0 + (34.0 + swing * 24.0).to_radians());
    }
}

/// A picture around `at`, `off` from its own middle, turned.
fn turned(p: &egui::Painter, t: &TextureHandle, at: Pos2, off: Vec2, size: Vec2, turn: f32) {
    let mut m = Mesh::with_texture(t.id());
    m.add_rect_with_uv(Rect::from_center_size(at - off, size), ALL, Color32::WHITE);
    m.rotate(egui::emath::Rot2::from_angle(turn), at);
    p.add(Shape::mesh(m));
}
