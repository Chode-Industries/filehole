//! A swamp at night: the pump wagon, its hoses, a barrel for everyone in the room, a jar of fireflies and a frog who keeps an eye on it all.
//! Drawn in units of its own: 40 high, as wide as the window allows. Whatever stands still is painted once per window size.
use crate::cells::{mix, Rgb};
use crate::paint::Paint;
use std::f32::consts::{FRAC_PI_4, TAU};

/// Where the llama stops: between the wagon and the first barrel.
pub const DOOR: f32 = 74.0;
const DARK: Rgb = [8, 14, 14];
const RED: Rgb = [178, 62, 48];
const WOOD: Rgb = [112, 78, 50];
const BRASS: Rgb = [206, 164, 98];
const WATER: Rgb = [84, 170, 196];
const FIREFLY: Rgb = [226, 246, 140];

pub struct Barrel { pub colour: Rgb, /// Below zero when it's coming to us.
    pub speed: f32, pub flowed: f32, pub done: f32, pub here: bool }

pub struct Scene { pub t: f32, pub done: f32, pub busy: bool, pub llama: Option<(f32, bool, bool)>, pub barrels: Vec<Barrel> }

/// The painted backdrop, kept until the window or the view changes.
pub struct Still { key: (usize, usize, u32, u32), base: Paint, live: Paint }

/// How the scene fits: zoom, how far the view has moved right past the wagon, and where the barrels stand.
pub struct Fit { pub zoom: f32, pub pan: f32, pub x: Vec<f32>, pub scale: f32 }

pub fn fit(w: usize, h: usize, n: usize) -> Fit {
    let zoom = h as f32 / 40.0;
    let wide = w as f32 / zoom;
    // Many barrels in a narrow window: look further to the right rather than squeeze them flat.
    let need = 80.0 + n as f32 * 11.0 + 4.0;
    let pan = (need - wide).clamp(0.0, 42.0);
    let room = wide + pan - 80.0 - 3.0;
    let step = (room / n.max(1) as f32).min(24.0);
    let start = 80.0 + (room - step * n as f32) * 0.6;
    Fit { zoom, pan, x: (0..n).map(|i| start + step * (i as f32 + 0.5)).collect(), scale: (step / 17.5).clamp(0.3, 1.0) }
}

fn wheel(p: &mut Paint, x: f32, y: f32, r: f32, turn: f32) {
    p.oval(x, y, r, r, [24, 18, 14], 1.0);
    p.oval(x, y, r - 0.9, r - 0.9, BRASS, 1.0);
    p.oval(x, y, r - 1.9, r - 1.9, [18, 38, 34], 1.0);
    for i in 0..4 { let (s, c) = (turn + i as f32 * FRAC_PI_4).sin_cos(); let q = r - 1.4; p.line((x - c * q, y - s * q), (x + c * q, y + s * q), 0.8, BRASS) }
    p.oval(x, y, 1.6, 1.6, RED, 1.0);
}

/// Bare trunk, flared foot, flat crown, hanging moss.
fn cypress(p: &mut Paint, x: f32, foot: f32, s: f32, c: Rgb) {
    for (dy, half) in (0..=60).map(|i| { let k = i as f32 / 60.0; (k, (0.9 + 0.5 * k + 3.4 * ((k - 0.72) / 0.28).max(0.0).powf(1.8)) * s) }) { let y = foot - 26.0 * s * (1.0 - dy); p.rect(x - half, y, half * 2.0, 0.6 * s, 0.0, c) }
    for (dx, dy, rx, ry) in [(0.0, -26.0, 7.0, 2.6), (-5.5, -22.6, 5.5, 1.9), (5.0, -21.0, 6.0, 2.0), (-1.0, -28.4, 4.0, 1.8), (-4.5, -17.4, 3.4, 1.2)] { p.oval(x + dx * s, foot + dy * s, rx * s, ry * s, c, 1.0) }
    for (i, dx) in [-9.0f32, -6.6, -3.4, 2.6, 5.8, 8.6].iter().enumerate() { let y = foot - (21.0 - (i % 3) as f32) * s; p.line((x + dx * s, y), (x + dx * s, y + (3.0 + (i * 7 % 4) as f32) * s), 0.5 * s, c) }
}

fn reeds(p: &mut Paint, x: f32, foot: f32, n: usize, c: Rgb) {
    for i in 0..n {
        let k = i as f32; let dx = k * 1.7 - n as f32 * 0.85; let tall = 7.0 + (i * 5 % 7) as f32 * 0.9; let lean = (i * 3 % 5) as f32 * 0.5 - 1.0;
        p.line((x + dx, foot), (x + dx + lean, foot - tall), 0.5, c);
        if i % 3 == 1 { p.oval(x + dx + lean, foot - tall + 0.6, 0.7, 1.7, mix(WOOD, DARK, 0.35), 1.0) }
    }
}

fn backdrop(p: &mut Paint) {
    let (l, w, h) = (p.pan, p.wide() + p.pan, p.tall());
    p.each(l, 0.0, w, h, |_, y| Some((mix([7, 12, 20], [24, 50, 50], (y / 31.0).powf(1.5)), 1.0)));
    // A low moon behind the trees.
    let (mx, my) = (71.0, 7.4);
    p.glow(mx, my, 17.0, [120, 150, 140], 0.35); p.oval(mx, my, 3.2, 3.2, [206, 214, 192], 1.0); p.oval(mx + 1.1, my - 0.8, 0.8, 0.7, [180, 190, 170], 1.0); p.oval(mx - 1.0, my + 1.2, 0.6, 0.5, [180, 190, 170], 1.0);
    for i in 0..40u32 { let a = i.wrapping_mul(2654435761); let (x, y) = (l + (a % 1400) as f32 / 1400.0 * (w - l), (a >> 12) as f32 % 170.0 / 10.0); p.oval(x, y, 0.36, 0.36, [200, 214, 206], 0.25 + (i % 4) as f32 * 0.1) }
    for i in 0..((w / 23.0) as usize + 2) { let x = i as f32 * 23.0 + (i * 13 % 9) as f32 - 4.0; cypress(p, x, 32.0, 0.62 + (i * 5 % 4) as f32 * 0.07, [20, 42, 43]) }
    p.each(l, 25.0, w, 33.0, |x, y| Some(([84, 118, 112], 0.20 * (1.0 - ((y - 29.0) / 4.0).abs()).max(0.0) * (0.75 + 0.25 * (x * 0.13).sin()))));
    for i in 0..((w / 58.0) as usize + 2) { cypress(p, i as f32 * 58.0 + 1.0, 33.0, 1.06 + (i % 2) as f32 * 0.1, [12, 28, 29]) }
    // Mud where the wagon stands, still water in front of it.
    p.each(l, 31.0, w, h, |x, y| { let edge = 36.4 + 0.5 * (x * 0.11).sin(); Some((if y < edge { mix([38, 58, 46], [22, 38, 32], (y - 31.0) / 5.4) } else { mix([16, 36, 40], [10, 22, 27], (y - edge) / 4.0) }, 1.0)) });
    // Ripples, and more of them where the water goes on behind a box.
    for row in 0..((h - 37.0) / 5.0).ceil() as usize { for i in 0..((w / 17.0) as usize + 1) { let x = i as f32 * 17.0 + ((i * 7 + row * 5) % 11) as f32; let y = 38.5 + row as f32 * 5.0 + ((i + row) % 2) as f32 * 0.6; p.each(x, y - 0.9, x + 7.0, y + 0.9, |px, py| (((px - x) / 7.0 - 0.5).abs() * 2.0 + (py - y).abs() * 3.0 < 1.0).then_some(([70, 106, 104], 0.45 / (1.0 + row as f32 * 0.35)))) } }
}

/// The parts of the wagon that never move.
fn body(p: &mut Paint) {
    p.oval(34.0, 35.2, 30.0, 1.5, [12, 24, 22], 0.7);
    p.line((8.0, 24.6), (63.6, 24.6), 2.4, WOOD); p.line((0.0, 29.0), (9.0, 24.8), 1.4, WOOD);
    p.rect(13.0, 11.0, 34.0, 13.0, 3.0, RED); p.rect(13.0, 11.0, 34.0, 2.2, 1.0, mix(RED, [255, 200, 170], 0.25));
    p.rect(17.0, 14.4, 26.0, 6.8, 1.6, [10, 20, 26]);
    for x in [15.0, 45.0] { p.rect(x - 0.7, 11.0, 1.4, 13.0, 0.2, BRASS) }
    p.rect(46.0, 19.4, 4.4, 3.2, 0.8, BRASS);
    p.rect(29.0, 5.4, 2.4, 6.0, 0.4, BRASS);
    p.line((51.8, 24.6), (51.8, 3.6), 1.0, WOOD); p.line((51.8, 3.6), (59.4, 3.6), 1.0, WOOD);
}

fn jar(p: &mut Paint, x: f32, y: f32, swing: f32, t: f32) {
    let q = |dx: f32, dy: f32| (x + dx * swing.cos() - dy * swing.sin(), y + dx * swing.sin() + dy * swing.cos());
    let (lid, mid) = (q(0.0, 1.8), q(0.0, 6.4));
    p.glow(mid.0, mid.1, 13.0, FIREFLY, 0.34);
    p.line(q(0.0, -0.6), lid, 0.4, BRASS);
    // Glass: a pale rim, a glint, and the dark inside.
    let glass: Rgb = [146, 188, 178]; let (gx, gy) = (mid.0, mid.1);
    p.rect(gx - 4.5, gy - 4.0, 9.0, 9.0, 2.2, mix(glass, DARK, 0.25)); p.rect(gx - 3.5, gy - 3.6, 7.0, 7.6, 1.6, [30, 52, 44]);
    p.line((gx - 2.5, gy - 2.0), (gx - 2.5, gy + 1.0), 0.7, mix(glass, [30, 52, 44], 0.35));
    p.line(q(-3.0, 1.7), q(3.0, 1.7), 1.7, BRASS);
    for i in 0..5 {
        let k = i as f32; let (dx, dy) = ((t * (0.55 + k * 0.13) + k * 2.1).sin() * 2.3, (t * (0.43 + k * 0.17) + k * 1.3).cos() * 2.6);
        let on = 0.35 + 0.65 * ((t * (0.9 + k * 0.21) + k * 1.9).sin() * 0.5 + 0.5);
        p.glow(mid.0 + dx, mid.1 + dy + 0.4, 2.6, FIREFLY, 0.7 * on); p.oval(mid.0 + dx, mid.1 + dy + 0.4, 0.6, 0.6, mix(FIREFLY, [255; 3], 0.4 * on), 0.4 + 0.6 * on);
    }
}

/// Sits on the back of the wagon. `look` is where his eyes go, from -1 (left) to 1 (right).
fn frog(p: &mut Paint, x: f32, y: f32, look: f32, t: f32) {
    let (skin, dark, pale) = ([112, 152, 78], [74, 108, 58], [196, 206, 140]);
    let puff = ((t * 1.1).sin() * 0.5 + 0.5) * 0.5;
    for s in [-1.0, 1.0] { p.oval(x + s * 4.0, y - 1.5, 1.9, 1.5, dark, 1.0); p.rect(x + s * 4.4 - 1.3, y - 0.7, 2.6, 0.8, 0.3, dark) }
    p.oval(x, y - 2.8, 4.6, 2.9, skin, 1.0); p.oval(x, y - 1.6, 3.0 + puff, 1.6 + puff * 0.4, pale, 1.0);
    p.line((x - 3.0, y - 3.7), (x + 3.0, y - 3.7), 0.45, dark);
    let blink = if (t * 0.23).fract() > 0.965 { 0.12 } else { 1.0 };
    for (s, r) in [(-1.0, 2.0), (1.0, 2.3)] {
        let (ex, ey) = (x + s * 2.4, y - 6.5);
        p.oval(ex, ey, r + 0.45, r + 0.45, skin, 1.0);
        if blink < 1.0 { p.line((ex - r, ey), (ex + r, ey), 0.6, dark); continue }
        p.oval(ex, ey, r, r, [250, 250, 238], 1.0);
        p.oval(ex + look * (r - 1.0), ey + 0.25, 0.95, 1.05, DARK, 1.0);
    }
}

/// Faces right unless `back`. The legs move only while it walks.
fn llama(p: &mut Paint, x: f32, y: f32, back: bool, walking: bool, t: f32) {
    let (wool, shade): (Rgb, Rgb) = ([232, 222, 200], [186, 170, 144]);
    let f = if back { -1.0 } else { 1.0 };
    let step = |k: f32| if walking { (t * 8.0 + k * TAU * 0.5).sin() * 1.5 } else { 0.0 };
    let (bob, nod) = (if walking { (t * 16.0).sin().abs() * -0.5 } else { 0.0 }, if walking { (t * 8.0).sin() * 0.5 } else { (t * 1.6).sin() * 0.3 });
    let y = y + bob;
    p.oval(x, 33.0, 6.5, 0.9, [12, 24, 22], 0.6);
    for (i, dx) in [-3.5f32, -1.5, 2.5, 4.5].iter().enumerate() { p.line((x + f * dx, y + 3.0), (x + f * (dx + step(i as f32)), 32.6), 1.1, shade) }
    p.oval(x, y + 2.0, 6.0, 3.4, wool, 1.0); p.oval(x - f * 5.8, y + 0.6, 1.4, 1.7, wool, 1.0);
    p.line((x + f * 4.2, y + 1.0), (x + f * 5.8, y - 7.0 + nod), 3.0, wool);
    p.oval(x + f * 7.0, y - 8.2 + nod, 2.9, 1.9, wool, 1.0); p.oval(x + f * 9.2, y - 7.7 + nod, 1.3, 1.1, shade, 1.0);
    for dx in [4.9, 6.3] { p.line((x + f * dx, y - 9.4 + nod), (x + f * (dx - 0.3), y - 12.2 + nod), 1.1, wool) }
    p.oval(x + f * 7.2, y - 8.6 + nod, 0.55, 0.6, DARK, 1.0);
    p.rect(x - 3.2, y - 0.8, 6.4, 1.6, 0.6, [106, 150, 146]);
}

/// A hose from the wagon along the bank and up into one barrel, as points.
fn hose(i: usize, n: usize, bx: f32, s: f32) -> Vec<(f32, f32)> {
    let low = 34.2 + (i as f32 + 0.5) * (5.2 / n.max(3) as f32); let out = 57.0 + i as f32 * (9.0 / n.max(3) as f32);
    let curve = |a: (f32, f32), b: (f32, f32), c: (f32, f32), d: (f32, f32)| (0..=16).map(move |k| {
        let t = k as f32 / 16.0; let u = 1.0 - t;
        (u * u * u * a.0 + 3.0 * u * u * t * b.0 + 3.0 * u * t * t * c.0 + t * t * t * d.0, u * u * u * a.1 + 3.0 * u * u * t * b.1 + 3.0 * u * t * t * c.1 + t * t * t * d.1)
    });
    let (rise, top) = (bx - 14.0 * s, 33.0 - 18.0 * s);
    let mut v: Vec<_> = curve((49.0, 21.0), (54.0, 21.0), (50.0, low), (out, low)).collect();
    v.extend(curve((out, low), (out + 6.0, low), (rise - 8.0 * s, low), (rise, low)));
    v.extend(curve((rise, low), (rise + 7.0 * s, low), (bx - 13.0 * s, top - 1.0), (bx - 5.0 * s, top)));
    v
}

pub fn draw<'a>(kept: &'a mut Option<Still>, w: usize, h: usize, f: &Fit, sc: &Scene) -> &'a Paint {
    let key = (w, h, f.zoom.to_bits(), f.pan.to_bits());
    if kept.as_ref().is_none_or(|k| k.key != key) {
        let mut base = Paint::new(w, h, f.zoom, f.pan);
        backdrop(&mut base);
        *kept = Some(Still { key, live: Paint::new(w, h, f.zoom, f.pan), base });
    }
    let Some(Still { base, live: p, .. }) = kept else { unreachable!("filled in just above") };
    p.copy(base);
    let t = sc.t; let n = sc.barrels.len(); let s = f.scale;
    let behind = |x: f32| x < 58.0;
    if let Some((x, back, walks)) = sc.llama { if behind(x) { llama(p, x, 22.6, back, walks, t) } }

    // Hoses first, so the wagon and barrels sit on top. Bright slugs run at each person's real speed.
    for (i, b) in sc.barrels.iter().enumerate() {
        if !b.here { continue }
        let pts = hose(i, n, f.x[i], s); let m = pts.len() as f32; let thick = 0.5 + 0.5 * s;
        for q in pts.windows(2) { p.line(q[0], q[1], 1.9 * thick, [16, 22, 20]) }
        for (j, q) in pts.windows(2).enumerate() {
            let way = if b.speed < 0.0 { -1.0 } else { 1.0 };
            let wave = ((j as f32 / m * 7.0 - way * b.flowed) * TAU).sin() * 0.5 + 0.5;
            let c = if b.speed != 0.0 { mix(mix(b.colour, DARK, 0.55), mix(b.colour, [255; 3], 0.35), wave.powi(3)) } else { [62, 72, 68] };
            p.line(q[0], q[1], 1.1 * thick, c);
        }
    }

    body(p);
    let level = 14.8 + 6.2 * (1.0 - sc.done); let slosh = if sc.busy { 0.35 } else { 0.0 };
    p.each(17.6, 14.6, 42.4, 20.8, |x, y| { let top = level + (x * 0.9 + t * 5.0).sin() * slosh; (y > top).then(|| (mix(WATER, [22, 66, 96], (y - top) / 7.0), 1.0)) });
    let rock = if sc.busy { (t * 5.0).sin() * 0.2 } else { 0.06 }; let (sn, c) = rock.sin_cos();
    let (l, r) = ((30.2 - c * 17.0, 6.0 - sn * 17.0), (30.2 + c * 17.0, 6.0 + sn * 17.0));
    p.line(l, r, 1.5, WOOD); for e in [l, r] { p.line((e.0, e.1 - 1.8), (e.0, e.1 + 1.8), 1.3, BRASS) }
    let turn = if sc.busy { t * 0.4 } else { 0.0 };
    wheel(p, 18.0, 29.4, 6.2, turn); wheel(p, 43.0, 30.0, 5.4, turn * 1.15);
    jar(p, 58.4, 3.8, (t * 1.1).sin() * 0.07, t);

    // His eyes stay on whoever's getting something, a while each.
    let busy: Vec<usize> = (0..n).filter(|&i| sc.barrels[i].speed != 0.0).collect();
    let look = match sc.llama { Some((x, ..)) if x > 40.0 && x < 110.0 => (x - 60.0) / 14.0, _ if busy.is_empty() => (t * 0.2).sin().round() * 0.6, _ => { let i = busy[(t / 2.6) as usize % busy.len()]; 0.25 + 0.75 * (i + 1) as f32 / n as f32 } };
    frog(p, 58.8, 23.6, look.clamp(-1.0, 1.0), t);
    // A few that got out.
    for i in 0..6 { let k = i as f32; let (x, y) = (f.pan + (k * 37.0 + 20.0 + (t * 0.11 + k).sin() * 9.0) % p.wide().max(1.0), 14.0 + (k * 5.3) % 13.0 + (t * 0.17 + k * 2.0).cos() * 3.0); let on = ((t * (0.5 + k * 0.07) + k * 2.4).sin()).max(0.0); if on > 0.05 { p.glow(x, y, 2.6, FIREFLY, 0.5 * on); p.oval(x, y, 0.45, 0.45, FIREFLY, on) } }

    // A barrel each, filling as their files arrive.
    for (i, b) in sc.barrels.iter().enumerate() {
        let x = f.x[i]; let q = |dx: f32, up: f32| (x + dx * s, 33.0 - up * s);
        let wood = if b.here { WOOD } else { mix(WOOD, [20, 36, 34], 0.65) }; let brass = if b.here { BRASS } else { mix(BRASS, [20, 36, 34], 0.7) };
        if b.speed > 0.0 { for d in 0..9 { let k = (d as f32 / 9.0 + t * 1.9).fract(); let a = q(-4.6 + k * 6.0, 18.0 + 2.2 * (k * 3.0).sin().max(0.0) - k * k * 9.0); p.oval(a.0, a.1, 0.8 * s, 0.8 * s, mix(b.colour, [255; 3], 0.4), 1.0) } }
        if b.here { p.line(q(-6.4, 17.4), q(-3.8, 18.4), 2.0 * s, BRASS) }
        p.oval(x, 33.0, 9.0 * s, 1.3 * s, [12, 24, 22], 0.7);
        let c = q(-6.6, 13.0); p.rect(c.0, c.1, 13.2 * s, 13.0 * s, 1.6 * s, wood);
        for e in [-3.3, 0.0, 3.3] { p.line(q(e, 12.4), q(e, 0.6), 0.3 * s, mix(wood, DARK, 0.4)) }
        let (a, z) = (q(-5.2, 11.8), q(5.2, 1.4)); p.rect(a.0, a.1, z.0 - a.0, z.1 - a.1, 1.0 * s, [12, 22, 24]);
        if b.done > 0.0 { let top = 33.0 - (1.8 + 9.6 * b.done.min(1.0)) * s; let wob = if b.speed != 0.0 { 0.3 * s } else { 0.0 }; p.each(a.0, a.1, z.0, z.1, |px, py| { let e = top + (px * 1.3 / s + t * 6.0).sin() * wob; (py > e).then(|| (mix(mix(b.colour, [255; 3], 0.12), mix(b.colour, DARK, 0.5), (py - e) / (10.0 * s)), 1.0)) }) }
        for up in [10.4, 3.0] { p.line(q(-6.6, up), q(-5.4, up), 0.9 * s, brass); p.line(q(5.4, up), q(6.6, up), 0.9 * s, brass) }
    }
    if let Some((x, back, walks)) = sc.llama { if !behind(x) { llama(p, x, 22.6, back, walks, t) } }
    // Closest to us: reeds at both ends and a breath of mist over the water.
    let foot = p.tall().max(40.0);
    reeds(p, f.pan + 3.0, foot, 6, [44, 72, 56]); let far = f.pan + p.wide() - 5.0; reeds(p, far, foot, 7, [44, 72, 56]);
    p.each(f.pan, 33.0, f.pan + p.wide(), 40.0, |x, y| Some(([110, 142, 134], 0.10 * (1.0 - ((y - 36.0) / 3.6).abs()).max(0.0) * (0.6 + 0.4 * (x * 0.07 + t * 0.10).sin()))));
    p
}
