//! The Go part: the door and the temporary link. It ends by itself when its stdin closes, so it can't outlive us.
use zeroize::Zeroize;
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

pub struct Running { child: Child, pub port: u16, pub token: Vec<u8>, pub key: Vec<u8> }

const BROKEN: &str = "The part that makes the link didn’t start.";

impl Running {
    /// Starts it and waits for its first line.
    pub fn start(how: &crate::api::Helper) -> Result<Running, String> {
        let mut c = Command::new(&how.exe);
        c.args(&how.args).envs(how.env.iter().map(|(k, v)| (k, v))).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // no console window of its own
        let mut child = c.spawn().map_err(|_| BROKEN)?;
        let out = child.stdout.take().ok_or(BROKEN)?;
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(out);
            let mut line = String::new();
            let _ = r.by_ref().take(4096).read_line(&mut line);
            let _ = tx.send(line);
            // Nothing should follow. If something does it's thrown away, so the helper never blocks on it.
            let _ = std::io::copy(&mut r, &mut std::io::sink());
        });
        let mut me = Running { child, port: 0, token: vec![], key: vec![] };
        let line = rx.recv_timeout(Duration::from_secs(20)).map_err(|_| BROKEN)?;
        let v: serde_json::Value = serde_json::from_str(&line).map_err(|_| BROKEN)?;
        let secret = |k: &str| v[k].as_str().and_then(crate::crypto::unb64).filter(|b| b.len() == 32);
        me.port = v["port"].as_u64().and_then(|p| u16::try_from(p).ok()).filter(|p| *p != 0).ok_or(BROKEN)?;
        me.token = secret("token").ok_or(BROKEN)?;
        me.key = secret("key").ok_or(BROKEN)?;
        Ok(me)
    }
    pub fn gone(&mut self) -> bool { !matches!(self.child.try_wait(), Ok(None)) }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.token.zeroize();
        self.key.zeroize();
        drop(self.child.stdin.take());
        let t = Instant::now();
        while !self.gone() {
            if t.elapsed() > Duration::from_secs(8) { let _ = self.child.kill(); let _ = self.child.wait(); return }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
