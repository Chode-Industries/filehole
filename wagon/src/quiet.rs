//! The quiet look: no scenery, no boxes. One colour is progress, one is what needs you, the rest is text and space.
use crate::app::{App, Look, Row, Screen, HISTORY};
use crate::cells::{mix, Grid, Rgb};
use crate::text::{clip_name, width};
use crate::theme::Pal;
use crate::view::{self, Area};
use hole_core::api::*;

fn head(g: &mut Grid, p: &Pal, x: usize, y: usize, w: usize, title: &str, cols: &[(usize, &str)]) {
    g.text(x, y, w, title, p.ink, true);
    for (back, s) in cols { g.right(x + w - 1 - back, y, s, p.soft, false) }
    g.line(x, y + 1, w, p.faint);
}

/// One fine line, two dots across and four down in every cell.
fn trace(g: &mut Grid, x: usize, y: usize, w: usize, h: usize, v: &[f32], max: f32, from: Rgb, to: Rgb) {
    const BITS: [[u32; 4]; 2] = [[1, 2, 4, 64], [8, 16, 32, 128]];
    let mut dots = vec![0u32; w * h];
    let mut last: Option<usize> = None;
    for i in 0..w * 2 {
        let f = i as f32 / (w * 2 - 1) as f32 * (v.len() - 1) as f32;
        let k = (f as usize).min(v.len() - 2);
        let val = v[k] + (v[k + 1] - v[k]) * (f - k as f32);
        let row = ((1.0 - (val / max).clamp(0.0, 1.0)) * (h * 4 - 1) as f32).round() as usize;
        let was = last.unwrap_or(row);
        for r in was.min(row)..=was.max(row) { if r != was || was == row { dots[r / 4 * w + i / 2] |= BITS[i % 2][r % 4] } }
        last = Some(row);
    }
    for (i, d) in dots.iter().enumerate() { if *d > 0 { g.put(x + i % w, y + i / w, char::from_u32(0x2800 + d).unwrap_or(' '), mix(from, to, 0.35 + 0.65 * (i % w) as f32 / w as f32), None, false) } }
}

/// A round number a little above the highest, for the scale at the side.
fn ceiling(v: f32) -> f32 { for p in -1..6 { for k in [1.0, 2.0, 3.0, 4.0, 6.0, 8.0] { let n = k * 10f32.powi(p); if n >= v * 1.05 { return n } } } v }

pub fn frame(a: &App, w: usize, h: usize) -> Grid {
    let p = a.pal(Look::Quiet);
    let mut g = Grid::new(w, h, p.bg);
    if a.hidden { return g }
    let m = if w >= 118 { 3 } else { 2 };
    let lw = w - 2 * m;
    if a.demo { g.right(w - m - 1, 0, "invented data", mix(p.soft, p.bg, 0.35), false) }

    // Who you are on the left, how things stand on the right.
    let foot = h - 2;
    let mut top = 1;
    if a.live.is_some() || !matches!(a.top(), Screen::Start { .. } | Screen::Over { .. }) {
        let mut bits = view::status(a);
        if !a.inside() { bits.clear() }
        if a.is_stealth() { bits.insert(0, ("stealth".into(), false)) }
        let long: usize = bits.iter().map(|b| width(&b.0) + 3).sum();
        let x = g.text(m, 1, 30, "File Hole", p.ink, true);
        if a.inside() { g.text(x + 3, 1, (w - m).saturating_sub(x + 3 + long), &a.room.me, p.soft, false); }
        let mut x = (w - m + 3).saturating_sub(long);
        for (s, hot) in &bits { x = g.text(x, 1, 40, s, if *hot { p.need } else { p.soft }, false) + 3 }
        top = 3;
        if a.inside() && view::banner(&mut g, a, m, 3, lw, p) { top = 5 }
    }

    if a.inside() && matches!(a.top(), Screen::Room) { room(&mut g, a, p, Area { x: m, y: top, w: lw, h: foot - 1 - top }) }
    else {
        // Everything else is one column of a width that reads well.
        let mut r = Area { x: m, y: top, w: lw.min(104), h: foot.saturating_sub(top + 1) };
        if view::centred(a) {
            r.w = lw.min(84);
            r.x = (w - r.w) / 2;
            let want = view::wants(a, r.w) + 2;
            if r.h > want { r.y += (r.h - want) * 2 / 5; r.h = want }
        } else if w > 150 { r.w = (lw * 2 / 3).clamp(104, 150); r.x = (w - r.w) / 2 }
        let (title, note) = view::title(a);
        head(&mut g, p, r.x, r.y, r.w, &title, &[(0, &note)]);
        // The spec of a small window: give the list its row rather than keep it empty.
        view::body(&mut g, a, Area { y: r.y + 2, h: r.h.saturating_sub(2), ..r }, p);
    }

    if let Some((_, s)) = &a.toast { let y = foot - 1; g.fill(m, y, lw, 1, p.bg); g.text(m, y, lw, s, p.ink, false); }
    view::keys(&mut g, a, m, foot, lw, p.ink, p.soft);
    g
}

fn room(g: &mut Grid, a: &App, p: &Pal, r: Area) {
    let (w, end) = (r.w, r.y + r.h);
    let wide = g.w >= 118;
    a.wide.set(wide);
    let cw = if wide { (w * 27 / 100).clamp(36, 62) } else { 0 };
    let lw = if wide { w - cw - 6 } else { w };
    let e = r.x + lw - 1;
    let rows = a.rows();
    let others: Vec<&Person> = a.others().collect();

    // Share the height out: every person gets a row, files get the rest, and air goes in only when there's plenty.
    let height = r.h;
    let (people, files) = (others.len().max(1), rows.len().max(1));
    let tail = if wide { 0 } else { 2 };
    let fits = |f: usize, q: usize| files * f + 3 + people * q + 2 + tail <= height;
    let (fh, ph, files_n, people_n) = match [(3, 2), (3, 1), (2, 1), (1, 1)].into_iter().find(|&(f, q)| fits(f, q)) {
        Some((f, q)) => (f, q, files, people),
        None => {
            // Not enough: people get what files leave, but at least a third, and files keep their bars while three fit.
            let left = height.saturating_sub(5 + tail).max(2);
            let q = people.min((left / 3).max(left.saturating_sub(files)).max(1));
            let f = if (left - q) / 2 >= 3.min(files) && files < 12 { 2 } else { 1 };
            (f, 1, ((left - q) / f).clamp(1, files), q)
        }
    };
    a.page.set(files_n);

    let mut y = r.y;
    let from = view::window(a.row_at(&rows), rows.len(), files_n);
    head(g, p, r.x, y, lw, "Files", &[(0, "done"), (9, "left"), (19, "MB/s"), (28, "size")]);
    if rows.len() > files_n { let s = format!("{} to {} of {}", from + 1, from + files_n, rows.len()); g.text(r.x + 8, y, 20, &s, p.soft, false); }
    y += 2;
    if rows.is_empty() {
        let s = if others.iter().any(|p| p.id.is_some()) { "Nothing here yet. Press s to send something, or drop files on this window." } else if a.room.host { "Nothing here yet. Press i to invite someone, then s to send." } else { "Nothing here yet." };
        g.text(r.x, y, lw, s, p.soft, false);
        y += fh;
    }
    let chosen = a.row_at(&rows);
    for (i, row) in rows.iter().enumerate().skip(from).take(files_n) {
        let space = (e - 38).saturating_sub(r.x + 2);
        if i == chosen && rows.len() > 1 { g.strip(r.x - 1, y, lw + 2, p.sel) }
        // The name first; whom it's for gets what's left, but never less than a glimpse.
        let l = view::line(a, *row);
        let nw = width(l.name).min(space.saturating_sub(width(&l.whom) + 2).max(space * 6 / 10));
        g.text(r.x, y, 2, l.arrow, if l.hot { p.need } else { p.soft }, false);
        let x = g.text(r.x + 2, y, nw, &clip_name(l.name, nw), if l.over { mix(p.ink, p.soft, 0.55) } else { p.ink }, false);
        l.put_whom(g, x + 2, y, (r.x + 2 + space).saturating_sub(x + 2), p.soft);
        g.right(e - 28, y, &l.size, p.soft, false);
        if l.state.is_empty() { g.right(e - 19, y, &l.speed, p.ink, false); g.right(e - 9, y, &l.left, p.ink, false) } else { g.right(e - 9, y, l.state, if l.hot { p.need } else { p.soft }, false) }
        let done = matches!(row, Row::Load(i) if a.room.loads[*i].state == State::Done);
        if done { g.right(e, y, "done", p.flow, false) } else if let Some(d) = l.done { g.right(e, y, &view::percent(d), p.ink, !l.over) }
        if fh > 1 { view::thin(g, r.x, y + 1, lw, if done { 1.0 } else { l.done.unwrap_or(0.0) }, if l.over { mix(p.flow, p.bg, 0.55) } else { p.flow }, p.faint) }
        y += fh;
    }
    if fh < 3 || rows.is_empty() || files * fh + people * ph + 6 <= height { y += 1 }

    if y + 2 < end {
        head(g, p, r.x, y, lw, "People", &[(0, "has"), (9, "MB/s"), (19, "getting it")]);
        y += 2;
        let n = people_n.min(end.saturating_sub(y).div_ceil(ph)).max(1);
        if others.is_empty() { g.text(r.x, y, lw, if a.room.host { "Nobody else yet. Press i to invite someone." } else { "Nobody else is here." }, p.soft, false); y += 1 }
        let name_w = (lw / 5).clamp(17, 30);
        for q in others.iter().take(if others.len() > n { n - 1 } else { n }) {
            let here = q.id.is_some();
            g.text(r.x, y, name_w, &q.name, if here { p.ink } else { p.soft }, false);
            g.right(e - 19, y, view::standing(q), p.soft, false);
            let (v, has) = (q.up + q.down, a.has(&q.name));
            if v > 0.0 { g.right(e - 9, y, &view::speed(v), p.ink, false) }
            let x = r.x + name_w + 1; let bw = (e - 36).saturating_sub(x);
            if let Some(f) = has { g.right(e, y, &view::percent(f), p.ink, f < 1.0); view::thin(g, x, y, bw, f, if f >= 1.0 { mix(p.flow, p.bg, 0.55) } else { p.flow }, p.faint) }
            y += ph;
        }
        if others.len() > n { g.text(r.x, y, lw, &format!("and {} more, press tab", others.len() - n + 1), p.soft, false); y += ph }
        y += 1;
    }

    // Speed over the last while, when there's height to spare and something to show.
    let v = &a.motion.hist;
    if wide && y + 7 < end && v.len() == HISTORY && v.iter().any(|n| *n > 0.0) {
        // Averaged over about three seconds: how it's going, not every flicker.
        let v: Vec<f32> = (0..HISTORY).map(|k| { let n = &v[k.saturating_sub(5)..=k]; n.iter().sum::<f32>() / n.len() as f32 }).collect();
        let max = ceiling(v.iter().fold(0.0, |a: f32, b| a.max(*b))); let ch = (end - y - 3).min(g.h / 5);
        head(g, p, r.x, y, lw, "Speed", &[(0, &format!("↑ {}   ↓ {} MB/s", view::speed(a.room.up), view::speed(a.room.down)))]);
        let label = if max < 1.0 { format!("{max:.1}") } else { format!("{max:.0}") }; let s = width(&label).max(2);
        for (j, t) in [(0, label.as_str()), (ch - 1, "0")] { g.right(r.x + s - 1, y + 2 + j, t, p.soft, false) }
        trace(g, r.x + s + 2, y + 2, lw - s - 2, ch, &v, max, p.faint, p.flow);
        g.text(r.x + s + 2, y + 2 + ch, 20, "80 seconds ago", p.soft, false); g.right(e, y + 2 + ch, "now", p.soft, false);
        y = end;
    }

    // Chat: its own column when there's room, otherwise the last lines underneath.
    if wide {
        let x = r.x + w - cw;
        head(g, p, x, r.y, cw, "Chat", &[(0, "never saved")]);
        let page = a.page.get();
        view::chat(g, a, Area { x, y: r.y + 2, w: cw, h: r.h - 2 }, p, a.typing);
        a.page.set(page);
    } else {
        let said = &a.room.chat;
        let who = |l: &Line| if l.me { "you".to_string() } else { l.who.clone() };
        if y + 4 <= end && !said.is_empty() {
            head(g, p, r.x, y, lw, "Chat", &[(0, "never saved")]); y += 2;
            for l in said.iter().skip(said.len().saturating_sub(end - y)) { g.text(r.x, y, 17, &who(l), p.soft, false); g.text(r.x + 18, y, lw - 18, &l.text, p.ink, false); y += 1 }
        } else if y < end + 1 { if let Some(l) = said.last() { let y = end.min(y); let x = g.text(r.x, y, 17, &who(l), p.soft, false); g.text(x + 2, y, (e + 1).saturating_sub(x + 2), &l.text, p.ink, false); } }
    }
}
