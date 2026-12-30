//! Smooth pictures out of half blocks: drawn finer than the screen, then averaged down.
//! Everything is given in scene units; `zoom` and `pan` say where that lands on the screen.
use crate::cells::{mix, Grid, Rgb};

pub struct Paint { pub w: usize, pub h: usize, pub zoom: f32, pub pan: f32, fine: usize, px: Vec<Rgb> }

impl Paint {
    pub fn new(w: usize, h: usize, zoom: f32, pan: f32) -> Self {
        // Four times finer each way, less on big screens, where nobody can see the difference.
        let fine = if w * h > 20_000 { 2 } else if w * h > 9_000 { 3 } else { 4 };
        Paint { w, h, zoom, pan, fine, px: vec![[0; 3]; w * h * fine * fine] }
    }

    /// How much of the scene is in view, in scene units.
    pub fn wide(&self) -> f32 { self.w as f32 / self.zoom }
    pub fn tall(&self) -> f32 { self.h as f32 / self.zoom }

    pub fn copy(&mut self, from: &Paint) { self.px.copy_from_slice(&from.px) }

    /// Colours every fine pixel in a box where `f` says how much (0 to 1) and which colour.
    pub fn each(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, f: impl Fn(f32, f32) -> Option<(Rgb, f32)>) {
        let s = self.fine as f32 * self.zoom;
        let (fw, fh) = (self.w * self.fine, self.h * self.fine);
        let (left, right) = (((x0 - self.pan) * s).max(0.0) as usize, (((x1 - self.pan) * s).ceil().max(0.0) as usize).min(fw));
        for j in (y0 * s).max(0.0) as usize..((y1 * s).ceil().max(0.0) as usize).min(fh) {
            for i in left..right {
                if let Some((c, a)) = f((i as f32 + 0.5) / s + self.pan, (j as f32 + 0.5) / s) { let p = &mut self.px[j * fw + i]; *p = if a >= 1.0 { c } else { mix(*p, c, a) } }
            }
        }
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: Rgb) {
        self.each(x, y, x + w, y + h, |px, py| {
            let (dx, dy) = ((x + r - px).max(px - (x + w - r)).max(0.0), (y + r - py).max(py - (y + h - r)).max(0.0));
            (dx * dx + dy * dy <= r * r).then_some((c, 1.0))
        });
    }

    pub fn oval(&mut self, x: f32, y: f32, rx: f32, ry: f32, c: Rgb, a: f32) {
        self.each(x - rx, y - ry, x + rx, y + ry, |px, py| (((px - x) / rx).powi(2) + ((py - y) / ry).powi(2) <= 1.0).then_some((c, a)));
    }

    pub fn glow(&mut self, x: f32, y: f32, r: f32, c: Rgb, a: f32) {
        self.each(x - r, y - r, x + r, y + r, |px, py| { let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt() / r; (d < 1.0).then(|| (c, a * (1.0 - d).powi(2))) });
    }

    pub fn line(&mut self, a: (f32, f32), b: (f32, f32), t: f32, c: Rgb) {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = (dx * dx + dy * dy).max(1e-6);
        self.each(a.0.min(b.0) - t, a.1.min(b.1) - t, a.0.max(b.0) + t, a.1.max(b.1) + t, |px, py| {
            let k = (((px - a.0) * dx + (py - a.1) * dy) / l).clamp(0.0, 1.0);
            ((px - a.0 - k * dx).powi(2) + (py - a.1 - k * dy).powi(2) <= t * t / 4.0).then_some((c, 1.0))
        });
    }

    fn at(&self, x: usize, y: usize) -> Rgb {
        let (s, row) = (self.fine, self.w * self.fine);
        let mut n = [0u32; 3];
        for j in 0..s { let from = (y * s + j) * row + x * s; for p in &self.px[from..from + s] { for k in 0..3 { n[k] += p[k] as u32 } } }
        n.map(|v| (v / (s * s) as u32) as u8)
    }

    pub fn show(&self, g: &mut Grid, x: usize, y: usize) {
        for j in 0..self.h / 2 { for i in 0..self.w { g.put(x + i, y + j, '▀', self.at(i, j * 2), Some(self.at(i, j * 2 + 1)), false) } }
    }
}
