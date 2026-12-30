//! The Wagon look: the scene on top, what's going on in boxes underneath. Falls back to Quiet when the window's too small for a picture.
use crate::app::{part, App, Llama, Look, Row, Screen, HISTORY};
use crate::cells::{mix, Grid, Rgb};
use crate::scene::{self, Barrel, Scene};
use crate::text::{clip_name, width};
use crate::theme::Pal;
use crate::view::{self, Area};
use hole_core::api::*;

pub const LEAST: (usize, usize) = (96, 28);
const UP: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const SIDE: [char; 9] = [' ', '▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];

fn bar(g: &mut Grid, x: usize, y: usize, w: usize, v: f32, c: Rgb, p: &Pal, t: Option<f32>) {
    let n = v.clamp(0.0, 1.0) * w as f32;
    let track = mix(p.card, c, 0.10);
    for i in 0..w {
        // A glint runs along while it moves.
        let shine = t.map_or(0.0, |t| (1.0 - ((i as f32 - (t * 14.0) % (w as f32 + 10.0)).abs() / 4.0)).max(0.0) * 0.4);
        let col = mix(mix(mix(c, p.card, 0.35), c, i as f32 / w as f32), [255; 3], shine);
        g.put(x + i, y, SIDE[((n - i as f32).clamp(0.0, 1.0) * 8.0) as usize], col, Some(track), false);
    }
}

fn panel(g: &mut Grid, r: Area, title: &str, note: &str, line: Rgb, p: &Pal) -> Area {
    let Area { x, y, w, h } = r;
    g.fill(x, y, w, h, p.card);
    g.line(x + 1, y, w - 2, line); g.line(x + 1, y + h - 1, w - 2, line);
    for j in y + 1..y + h - 1 { g.put(x, j, '│', line, None, false); g.put(x + w - 1, j, '│', line, None, false) }
    for (i, j, c) in [(x, y, '╭'), (x + w - 1, y, '╮'), (x, y + h - 1, '╰'), (x + w - 1, y + h - 1, '╯')] { g.put(i, j, c, line, None, false) }
    let e = if title.is_empty() { x + 2 } else { g.text(x + 2, y, w - 6, &format!(" {title} "), p.ink, true) };
    if !note.is_empty() && e + width(note) + 4 < x + w { g.right(x + w - 3, y, &format!(" {note} "), p.soft, false) }
    let pad = (h > 9) as usize;
    Area { x: x + 2, y: y + 1 + pad, w: w - 4, h: h.saturating_sub(2 + pad) }
}

fn colour(a: &App, p: &Pal, name: &str) -> Rgb { a.others().position(|q| q.name == name).map_or(p.need, |i| p.people[i % 12]) }
/// A load wears the colour of the one person it's about, or the wagon's own.
fn of_load(a: &App, p: &Pal, l: &Load) -> Rgb { if l.incoming { colour(a, p, &l.from) } else if let [one] = &l.to[..] { colour(a, p, &one.name) } else { p.flow } }

pub fn frame(a: &App, w: usize, h: usize) -> Grid {
    let p = a.pal(Look::Wagon);
    let mut g = Grid::new(w, h, p.bg);
    if a.hidden { return g }
    let main = a.inside() && matches!(a.top(), Screen::Room);
    let foot = h - 1;

    // The picture gets half the window in the room, less where there's something to read.
    let want = view::wants(a, w.min(100) - 8) + 4;
    // Never so tall that the wagon and the barrels don't fit side by side.
    let most = (w / 5).min(48);
    let sh = if main { (h * 48 / 100).clamp(13, most) } else { (h - 2).saturating_sub(want).min(if view::centred(a) { h * 60 / 100 } else { h * 40 / 100 }).clamp(9, most) };
    let others: Vec<&Person> = a.others().collect();
    let fit = scene::fit(w, sh * 2, others.len());
    let barrels = others.iter().enumerate().map(|(i, q)| Barrel { colour: p.people[i % 12], speed: (if q.up > 0.0 { q.up } else { -q.down }) as f32, flowed: a.motion.flow.get(&q.name).copied().unwrap_or(0.0), done: a.has(&q.name).unwrap_or(0.0), here: q.id.is_some() }).collect();
    let live: Vec<&Load> = a.room.loads.iter().filter(|l| l.state == State::Moving).collect();
    let done = if live.is_empty() { 0.15 } else { live.iter().map(|l| part(l)).sum::<f32>() / live.len() as f32 };
    let m = &a.motion;
    let llama = (m.llama != Llama::Gone).then_some((m.llama_x, m.llama == Llama::GoingAway, m.llama != Llama::Waiting));
    let sc = Scene { t: a.now, done, busy: a.room.up + a.room.down > 0.0, llama, barrels };
    // A box that doesn't need the whole width floats on the water.
    let deep = if view::centred(a) { foot - 1 } else { sh };
    scene::draw(&mut a.scene.borrow_mut(), w, deep * 2, &fit, &sc).show(&mut g, 0, 1);

    // The line along the top.
    g.fill(0, 0, w, 1, p.bar);
    let x = g.text(1, 0, 40, "PUMP WAGON", p.need, true);
    if a.inside() {
        let mut right = w - 2;
        for (v, arrow, c) in [(a.room.down, "↓", p.other), (a.room.up, "↑", p.flow)] { if v > 0.0 { let s = format!("{arrow} {} MB/s", view::speed(v)); g.right(right, 0, &s, c, true); right -= width(&s) + 3 } }
        // Your own name first, then as much of the rest as fits whole.
        let mut x = g.text(x + 2, 0, right.saturating_sub(x + 4).min(40), &format!("you’re {}", a.room.me), p.ink, false) + 3;
        let mut bits: Vec<(String, Rgb)> = view::status(a).into_iter().map(|(s, hot)| (s, if hot { p.need } else { p.soft })).collect();
        if a.is_stealth() { bits.insert(0, ("stealth".into(), p.other)) }
        if a.demo { bits.insert(0, ("invented data".into(), mix(p.soft, p.bar, 0.4))) }
        for (s, c) in &bits { if x + width(s) <= right { x = g.text(x, 0, 40, s, *c, false) + 3 } }
    } else if a.demo { g.right(w - 2, 0, "invented data", mix(p.soft, p.bar, 0.4), false) }

    if main { labels(&mut g, a, p, &fit, sh, &others) }
    let (y, ph) = (sh + 1, foot - sh - 1);
    if a.inside() { view::banner(&mut g, a, 1, 1, w - 2, p); }
    if main { room(&mut g, a, p, y, ph) }
    else {
        let (title, note) = view::title(a);
        let bw = if view::centred(a) { w.min(100) } else { w.min(150) };
        let bh = if view::centred(a) { ph.min(want) } else { ph };
        let r = panel(&mut g, Area { x: (w - bw) / 2, y: y + (ph - bh) * 2 / 5, w: bw, h: bh }, &title, &note, p.edge, p);
        view::body(&mut g, a, Area { x: r.x + 1, w: r.w - 2, ..r }, p);
    }

    g.fill(0, foot, w, 1, p.bar);
    view::keys(&mut g, a, 1, foot, w - 2, p.need, p.soft);
    if let Some((_, s)) = &a.toast { let n = (width(s) + 2).min(w - 4); let x = (w - n) / 2; g.fill(x, foot - 1, n, 1, p.lift); g.text(x + 1, foot - 1, n - 2, s, p.ink, false); }
    g
}

/// Names over the barrels, on as many levels as it takes for none to touch.
fn labels(g: &mut Grid, a: &App, p: &Pal, f: &scene::Fit, sh: usize, others: &[&Person]) {
    if others.is_empty() { return }
    let at = |x: f32| ((x - f.pan) * f.zoom) as usize;
    let step = if f.x.len() > 1 { (f.x[1] - f.x[0]) * f.zoom } else { 60.0 } as usize;
    let long = others.iter().map(|q| width(&q.name).min(20)).max().unwrap_or(1) + 2;
    let levels = long.div_ceil(step.max(1)).clamp(1, 3);
    let max = (step * levels).saturating_sub(2).max(3);
    // Text sits just above the hoses, whatever the size of the picture.
    let hose = 1 + ((33.0 - 20.5 * f.scale) * f.zoom / 2.0) as usize;
    let mut ends = vec![0; sh + 2];
    for (i, q) in others.iter().enumerate() {
        let cx = at(f.x[i]);
        // Kept off the one before it on the same row, and off the edge.
        let mut centre = |y: usize, s: &str, max: usize, c: Rgb, b: bool| {
            if y < 2 || y > sh { return }
            let n = width(s).min(max);
            let x = cx.saturating_sub(n / 2).min(g.w.saturating_sub(n + 1)).max(ends[y]);
            ends[y] = g.text(x, y, max.min(g.w.saturating_sub(x + 1)), s, c, b) + 1;
        };
        let c = if q.id.is_some() { p.people[i % 12] } else { p.soft };
        let v = q.up + q.down;
        if levels == 1 { centre(hose.saturating_sub(2), &q.name, max, c, true); centre(hose.saturating_sub(1), &if v > 0.0 { format!("{} MB/s", view::speed(v)) } else { view::standing(q).into() }, max, if v > 0.0 { p.ink } else { p.soft }, false) }
        else { centre(hose.saturating_sub(levels - i % levels).max(2), &q.name, max, c, true) }
        if let Some(d) = a.has(&q.name) { if step >= 5 { centre(1 + ((33.0 - 6.0 * f.scale) * f.zoom / 2.0) as usize, &view::percent(d), 5, [250, 250, 244], true) } }
    }
}

fn room(g: &mut Grid, a: &App, p: &Pal, y: usize, ph: usize) {
    let w = g.w;
    a.wide.set(true);
    let three = w >= 124;
    let (lw, mw) = if three { (w * 44 / 100, w * 27 / 100) } else { (w * 58 / 100, 0) };

    // What's moving.
    let rows = a.rows();
    let r = panel(g, Area { x: 0, y, w: lw, h: ph }, "Files", if rows.len() > 1 { "↑↓ choose" } else { "" }, p.edge, p);
    let each = if r.h >= rows.len() * 4 { 4 } else if r.h >= rows.len() * 3 || r.h >= 9 { 3 } else { 2 };
    let n = ((r.h + each - 3.min(each)) / each).max(1); let chosen = a.row_at(&rows); let from = view::window(chosen, rows.len(), n);
    a.page.set(n);
    if rows.is_empty() {
        let s = if a.others().any(|p| p.id.is_some()) { "Nothing on the hoses yet. Press s to send something, or drop files on this window." } else if a.room.host { "Nobody to pump to yet. Press i to invite someone." } else { "Nothing on the hoses yet." };
        for (i, l) in crate::text::wrap(s, r.w).iter().enumerate().take(r.h) { g.text(r.x, r.y + i, r.w, l, p.soft, false); }
    }
    let e = r.x + r.w - 1;
    for (i, row) in rows.iter().enumerate().skip(from).take(n) {
        let y = r.y + (i - from) * each;
        if i == chosen && rows.len() > 1 { g.strip(r.x - 1, y, r.w + 2, p.sel) }
        let l = view::line(a, *row);
        let c = match row { Row::Load(i) => of_load(a, p, &a.room.loads[*i]), Row::Ask(i) => colour(a, p, &a.room.asks[*i].who) };
        let space = r.w.saturating_sub(width(&l.size) + 4);
        let nw = width(l.name).min(space.saturating_sub(width(&l.whom) + 2).max(space * 6 / 10));
        g.text(r.x, y, 2, l.arrow, c, true);
        let x = g.text(r.x + 2, y, nw, &clip_name(l.name, nw), if l.over { p.soft } else { p.ink }, true);
        l.put_whom(g, x + 2, y, (r.x + 2 + space).saturating_sub(x + 2), p.soft);
        g.right(e, y, &l.size, p.soft, false);
        if y + 1 >= r.y + r.h { break }
        let words = if l.state.is_empty() { format!("{} MB/s   {} left", l.speed, l.left) } else if l.state == "checked" { "arrived, every piece checked".into() } else { l.state.to_string() };
        if let Some(d) = l.done { let d = if l.state == "checked" { 1.0 } else { d }; bar(g, r.x, y + 1, r.w.saturating_sub(7), d, if l.over { mix(c, p.card, 0.3) } else { c }, p, l.state.is_empty().then_some(a.now)); g.right(e, y + 1, &view::percent(d), if d >= 1.0 { c } else { p.ink }, true) }
        let y = if l.done.is_none() { y - 1 } else { y };
        if each > 2 && y + 2 < r.y + r.h { g.text(r.x, y + 2, r.w, &words, if l.hot { p.need } else { p.soft }, false); } else if l.done.is_none() { g.text(r.x, y + 1, r.w, &words, if l.hot { p.need } else { p.soft }, false); }
    }
    if rows.len() > n { let s = format!(" {} to {} of {} ", from + 1, from + n, rows.len()); g.right(lw - 3, y + ph - 1, &s, p.soft, false) }

    if three { pressure(g, a, p, Area { x: lw, y, w: mw, h: ph }) }

    let x = lw + mw;
    let r = panel(g, Area { x, y, w: w - x, h: ph }, "Chat", "never saved", if a.typing { p.need } else { p.edge }, p);
    let page = a.page.get();
    view::chat(g, a, Area { h: r.h, ..r }, p, a.typing);
    a.page.set(page);
}

/// Everyone's speed stacked, newest on the right, and how each of them is getting it.
fn pressure(g: &mut Grid, a: &App, p: &Pal, at: Area) {
    let total = (a.room.up + a.room.down) as f32 / 1e6;
    let r = panel(g, at, "Pressure", &if total > 0.0 { format!("{} MB/s", view::speed(a.room.up + a.room.down)) } else { String::new() }, p.edge, p);
    let others: Vec<&Person> = a.others().collect();
    let list = others.len().min(r.h.saturating_sub(4)).min(12);
    let gh = r.h.saturating_sub(list + 1);
    let hist: Vec<Option<&Vec<f32>>> = others.iter().map(|q| a.motion.by.get(&q.name)).collect();
    let max = (0..HISTORY).map(|k| hist.iter().flatten().map(|v| v.get(k).copied().unwrap_or(0.0)).sum::<f32>()).fold(0.1, f32::max) * 1.12;
    for i in 0..r.w {
        let k = HISTORY - 1 - (r.w - 1 - i).min(HISTORY - 1);
        let mut base = 0.0;
        for (n, v) in hist.iter().enumerate() {
            let v = v.and_then(|v| v.get(k)).copied().unwrap_or(0.0);
            let (lo, hi) = (base / max * gh as f32, (base + v) / max * gh as f32); base += v;
            for c in 0..gh {
                let f = c as f32; if hi <= f || lo >= f + 1.0 || v <= 0.0 { continue }
                let y = r.y + gh - 1 - c;
                let fade = mix(p.people[n % 12], p.card, 0.6 - 0.45 * i as f32 / r.w as f32);
                let under = g.cells[y * g.w + r.x + i].fg;
                g.put(r.x + i, y, UP[((hi - f).min(1.0) * 8.0).round() as usize], fade, Some(if lo > f { under } else { p.card }), false);
            }
        }
    }
    if max <= 0.12 && gh > 0 { g.text(r.x, r.y + gh / 2, r.w, "No pressure yet", p.soft, false); }
    for (i, q) in others.iter().take(list).enumerate() {
        let y = r.y + r.h - list + i;
        let s = view::standing(q);
        g.text(r.x, y, 1, "●", if q.id.is_some() { p.people[i % 12] } else { p.soft }, false);
        g.text(r.x + 2, y, r.w.saturating_sub(width(s) + 4), &q.name, if q.id.is_some() { p.ink } else { p.soft }, false);
        g.right(r.x + r.w - 1, y, s, p.soft, false);
    }
}
