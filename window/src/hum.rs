//! A llama hums when someone's at the door. Made here from two plain waves, no recording. Never in stealth.
const RATE: f32 = 22050.0;

/// "mm-mmm?"
fn at_the_door() -> Vec<f32> {
    let mut out = vec![0.0; (RATE * 1.05) as usize];
    for (at, from, to, long, loud) in [(0.0, 165.0, 208.0, 0.34, 0.16), (0.42, 196.0, 262.0, 0.55, 0.18f32)] { hum(&mut out, at, from, to, long, loud) }
    out
}
// One "mm" through a closed mouth: a soft buzz, held back by two low filters, with a slow wobble.
fn hum(out: &mut [f32], at: f32, from: f32, to: f32, long: f32, loud: f32) {
    let (mut saw, mut tri, mut a, mut b) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    let start = (at * RATE) as usize;
    for (k, o) in out.iter_mut().skip(start).take((long * RATE) as usize).enumerate() {
        let t = k as f32 / RATE;
        let p = (t / (long * 0.55)).min(1.0);
        let pitch = from * (to / from).powf(p) * (1.0 - 0.07 * ((t / long - 0.55) / 0.45).max(0.0)) + 3.5 * (t * 6.5 * std::f32::consts::TAU).sin();
        saw = (saw + pitch / RATE).fract(); tri = (tri + pitch * 1.004 / RATE).fract();
        let x = 0.5 * (2.0 * saw - 1.0) + 0.8 * (4.0 * (tri - 0.5).abs() - 1.0);
        let c = 1.0 - (-std::f32::consts::TAU * (420.0 + 300.0 * (1.0 - (t / long - 0.4).abs() * 2.0)) / RATE).exp();
        a += c * (x - a); b += c * (a - b);
        *o += b * loud * (t / 0.07).min(1.0) * ((long - t) / (long * 0.4)).clamp(0.0, 1.0) * 1.6;
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub fn door() {
    std::thread::spawn(|| {
        let Ok(mut out) = rodio::OutputStreamBuilder::open_default_stream() else { return };
        out.log_on_drop(false);
        let sink = rodio::Sink::connect_new(out.mixer());
        sink.append(rodio::buffer::SamplesBuffer::new(1, RATE as u32, at_the_door()));
        sink.sleep_until_end();
    });
}
/// On Linux whichever of the usual players is there does it, so that nothing more has to be installed.
#[cfg(not(any(windows, target_os = "macos")))]
pub fn door() {
    use std::process::{Command, Stdio};
    std::thread::spawn(|| {
        let bytes: Vec<u8> = at_the_door().iter().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        for (player, args) in [("paplay", &["--raw", "--format=s16le", "--rate=22050", "--channels=1"][..]), ("aplay", &["-q", "-t", "raw", "-f", "S16_LE", "-r", "22050", "-c", "1", "-"])] {
            let Ok(mut p) = Command::new(player).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { continue };
            if let Some(mut i) = p.stdin.take() { let _ = std::io::Write::write_all(&mut i, &bytes); }
            if p.wait().is_ok_and(|s| s.success()) { return }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn soft_and_never_too_loud() { let h = super::at_the_door(); let most = h.iter().fold(0.0f32, |m, s| m.max(s.abs())); assert!(h.iter().all(|s| s.is_finite()) && (0.05..0.5).contains(&most), "{most}") }
}
