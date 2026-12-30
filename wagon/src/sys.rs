//! Everything that needs `unsafe`: the terminal itself, a few questions for the system, and the Go part.
//! Whatever happens, `restore` runs: on a normal end, a panic, a signal, or a closed window. It works once and needs no locks.
#![allow(unsafe_code)]
use crate::keys::{Input, Parser};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

const ENTER: &str = "\x1b[?1049h\x1b[?25l\x1b[?2004h\x1b[?1007h\x1b[22;0t\x1b[2J";
/// Wipes the alternate screen before leaving it, so nothing is left even where a terminal keeps it.
const LEAVE: &str = "\x1b[?2026l\x1b[0m\x1b[2J\x1b[H\x1b[23;0t\x1b[?1007l\x1b[?2004l\x1b[?25h\x1b[?1049l";
/// How long an Esc may take to become an arrow key on a slow line.
const ESC_MS: u32 = 40;

static INSIDE: AtomicBool = AtomicBool::new(false);
static CLOSE: AtomicBool = AtomicBool::new(false);

pub struct Terminal { parser: Parser, os: os::Os }

impl Terminal {
    pub fn enter() -> Result<Self, String> {
        let os = os::Os::enter()?;
        std::panic::set_hook(Box::new(|info| {
            restore();
            // Only the place in our own code. A panic's message could hold a name or a path.
            let at = info.location().map(|l| format!(" ({}:{})", l.file().rsplit(['/', '\\']).next().unwrap_or(""), l.line())).unwrap_or_default();
            eprintln!("Pump Wagon hit a problem and had to stop{at}.");
            // Not an abort: that could write everything in memory to disk.
            os::end_now(101);
        }));
        let me = Terminal { parser: Parser::default(), os };
        me.write(ENTER);
        Ok(me)
    }

    pub fn size(&self) -> (usize, usize) { self.os.size() }

    /// A terminal that can't be written to any more shows up as `Close` from `wait`.
    pub fn write(&self, s: &str) { if INSIDE.load(SeqCst) { os::write(s) } }

    /// Waits up to `ms` for something to happen.
    pub fn wait(&mut self, ms: u32, out: &mut Vec<Input>) {
        if CLOSE.load(SeqCst) { out.push(Input::Close); return }
        let ms = if self.parser.waiting() { ESC_MS } else { ms };
        let mut bytes = Vec::new();
        if self.os.read(ms, &mut bytes, out) { self.parser.feed(&bytes, out) } else if self.parser.waiting() { self.parser.settle(out) }
        if CLOSE.load(SeqCst) { out.push(Input::Close) }
    }
}

impl Drop for Terminal { fn drop(&mut self) { restore() } }

pub fn restore() { if INSIDE.swap(false, SeqCst) { os::restore() } }

pub use os::{clear_clipboard, closing_done, copy, downloads, drives, free_space};

/// The Go program's own main, for the door and the temporary link. Returns its exit code.
#[cfg(go_inside)]
pub fn go_main() -> i32 {
    unsafe extern "C" { fn hole_go_main() -> std::ffi::c_int; }
    // SAFETY: exported by the archive build.rs links. It takes nothing and reads the command line itself.
    unsafe { hole_go_main() }
}

#[cfg(unix)]
mod os {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    static SAVED: OnceLock<libc::termios> = OnceLock::new();
    static AGAIN: AtomicBool = AtomicBool::new(false);
    static RESIZED: AtomicBool = AtomicBool::new(false);

    pub struct Os { size: (usize, usize) }

    extern "C" fn on_close(_: libc::c_int) { CLOSE.store(true, SeqCst) }
    extern "C" fn on_resize(_: libc::c_int) { RESIZED.store(true, SeqCst) }
    extern "C" fn on_again(_: libc::c_int) { AGAIN.store(true, SeqCst) }

    fn raw() -> bool {
        let Some(saved) = SAVED.get() else { return false };
        let mut t = *saved;
        t.c_lflag &= !(libc::ICANON | libc::ECHO | libc::IEXTEN | libc::ISIG);
        t.c_iflag &= !(libc::IXON | libc::ICRNL | libc::INLCR | libc::ISTRIP);
        t.c_cc[libc::VMIN] = 1;
        t.c_cc[libc::VTIME] = 0;
        // SAFETY: `t` is a complete copy of what tcgetattr gave for the same descriptor.
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &t) == 0 }
    }

    impl Os {
        pub fn enter() -> Result<Self, String> {
            // SAFETY: plain questions about two descriptors, and tcgetattr fills the struct it's given before it's read.
            unsafe {
                if libc::isatty(0) == 0 || libc::isatty(1) == 0 { return Err("Pump Wagon needs a terminal to draw in.".into()) }
                let mut t = std::mem::zeroed();
                if libc::tcgetattr(0, &mut t) != 0 { return Err("This terminal can’t be set up.".into()) }
                let _ = SAVED.set(t);
                // The handlers only set a flag. SA_ONSTACK because the Go part asks it of everyone; SA_RESTART so other threads don't notice.
                let handlers: [(libc::c_int, extern "C" fn(libc::c_int)); 6] = [(libc::SIGTERM, on_close), (libc::SIGHUP, on_close), (libc::SIGINT, on_close), (libc::SIGQUIT, on_close), (libc::SIGWINCH, on_resize), (libc::SIGCONT, on_again)];
                for (sig, f) in handlers {
                    let mut a: libc::sigaction = std::mem::zeroed();
                    a.sa_sigaction = f as *const () as usize;
                    a.sa_flags = libc::SA_ONSTACK | libc::SA_RESTART;
                    libc::sigaction(sig, &a, std::ptr::null_mut());
                }
                // No memory dumps on disk if the program is ever killed by a fault.
                libc::setrlimit(libc::RLIMIT_CORE, &libc::rlimit { rlim_cur: 0, rlim_max: 0 });
            }
            INSIDE.store(true, SeqCst);
            if !raw() { INSIDE.store(false, SeqCst); return Err("This terminal can’t be set up.".into()) }
            let mut me = Os { size: (80, 24) };
            me.size = me.size();
            Ok(me)
        }

        pub fn size(&self) -> (usize, usize) {
            // SAFETY: the call fills the winsize it's given; zeroes mean it didn't know.
            let s = unsafe { let mut s: libc::winsize = std::mem::zeroed(); libc::ioctl(1, libc::TIOCGWINSZ, &mut s); s };
            if s.ws_col == 0 || s.ws_row == 0 { return (80, 24) }
            ((s.ws_col as usize).min(500), (s.ws_row as usize).min(200))
        }

        /// True if bytes came.
        pub fn read(&mut self, ms: u32, bytes: &mut Vec<u8>, out: &mut Vec<Input>) -> bool {
            let mut p = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            let n = unsafe { libc::poll(&mut p, 1, ms as i32) };
            if AGAIN.swap(false, SeqCst) { raw(); write(ENTER); out.push(Input::Resize) }
            let size = self.size();
            if RESIZED.swap(false, SeqCst) || size != self.size { self.size = size; out.push(Input::Resize) }
            if n <= 0 { return false }
            let mut buf = [0u8; 4096];
            // SAFETY: a buffer with its own length.
            let n = unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 { bytes.extend_from_slice(&buf[..n as usize]); return true }
            // Nothing to read although poll said so: the terminal is gone.
            if n == 0 || !matches!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EINTR | libc::EAGAIN)) { CLOSE.store(true, SeqCst) }
            false
        }
    }

    pub fn write(s: &str) {
        let mut b = s.as_bytes();
        while !b.is_empty() {
            // SAFETY: a live slice with its own length. Used in the panic hook too, so no locks.
            let n = unsafe { libc::write(1, b.as_ptr().cast(), b.len()) };
            if n > 0 { b = &b[n as usize..]; continue }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => {}
                // A slow line on a non-blocking descriptor: wait until it takes more, but not for ever.
                Some(libc::EAGAIN) => {
                    let mut p = libc::pollfd { fd: 1, events: libc::POLLOUT, revents: 0 };
                    // SAFETY: one valid pollfd.
                    if unsafe { libc::poll(&mut p, 1, 1000) } <= 0 { return }
                }
                _ => return,
            }
        }
    }

    pub fn restore() {
        write(LEAVE);
        // SAFETY: SAVED came from tcgetattr. TCSAFLUSH also drops keys typed too late to matter.
        if let Some(t) = SAVED.get() { unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, t); } }
    }

    // SAFETY: ends the process without running anything else.
    pub fn end_now(code: i32) -> ! { unsafe { libc::_exit(code) } }
    pub fn closing_done() {}
    pub fn drives() -> Vec<PathBuf> { Vec::new() }

    /// Here the clipboard is reached with an escape sequence instead, which works over SSH as well.
    pub fn copy(_: &str) -> bool { false }
    /// A terminal doesn't say what's on the clipboard now, and it could be something of theirs. The link is dead once the room is over.
    pub fn clear_clipboard() {}

    pub fn downloads() -> Option<PathBuf> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or(home.join(".config"));
        let named = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|s| {
            let v = s.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?.trim().trim_matches('"').to_string();
            Some(match v.strip_prefix("$HOME") { Some(rest) => home.join(rest.trim_start_matches('/')), None => PathBuf::from(v) })
        });
        named.into_iter().chain([home.join("Downloads"), home]).find(|p| p.is_absolute() && p.is_dir())
    }

    pub fn free_space(p: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt;
        let p = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        // SAFETY: a valid C string, and a struct the call fills when it returns 0.
        let s = unsafe { let mut s: libc::statvfs = std::mem::zeroed(); if libc::statvfs(p.as_ptr(), &mut s) != 0 { return None } s };
        #[allow(clippy::unnecessary_cast)] // smaller types on a Mac
        Some(s.f_bavail as u64 * s.f_frsize as u64)
    }
}

#[cfg(windows)]
mod os {
    use super::*;
    use crate::keys::Key;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicU32;
    use windows_sys::Win32::Foundation::{GlobalFree, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetLogicalDrives};
    use windows_sys::Win32::System::{Com::CoTaskMemFree, Console::*, DataExchange::*, Memory::*, Threading::*};
    use windows_sys::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath};

    static MODES: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];
    static DONE: AtomicBool = AtomicBool::new(false);

    pub struct Os { input: HANDLE, output: HANDLE, size: (usize, usize), half: Option<u16>, vt: bool }

    /// Windows calls this on a thread of its own. When the window closes, the program lives only until this returns (5 seconds at most).
    unsafe extern "system" fn on_close(kind: u32) -> i32 {
        CLOSE.store(true, SeqCst);
        if matches!(kind, CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT) { for _ in 0..90 { if DONE.load(SeqCst) { break } std::thread::sleep(std::time::Duration::from_millis(50)) } }
        1
    }
    pub fn closing_done() { DONE.store(true, SeqCst) }

    impl Os {
        pub fn enter() -> Result<Self, String> {
            // SAFETY: standard handles, and modes read into live integers.
            unsafe {
                let (input, output) = (GetStdHandle(STD_INPUT_HANDLE), GetStdHandle(STD_OUTPUT_HANDLE));
                let (mut a, mut b) = (0, 0);
                if GetConsoleMode(input, &mut a) == 0 || GetConsoleMode(output, &mut b) == 0 { return Err("Pump Wagon needs a terminal to draw in. Start it from Windows Terminal, PowerShell or the command prompt.".into()) }
                MODES[0].store(a, SeqCst); MODES[1].store(b, SeqCst);
                if SetConsoleMode(output, b | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_WRAP_AT_EOL_OUTPUT | DISABLE_NEWLINE_AUTO_RETURN) == 0 { return Err("This console is too old. Pump Wagon needs Windows 10 or later.".into()) }
                // Selecting with the mouse stays as the person has it, so a link or a code can be copied by hand.
                let base = (a & (ENABLE_QUICK_EDIT_MODE | ENABLE_INSERT_MODE)) | ENABLE_EXTENDED_FLAGS | ENABLE_WINDOW_INPUT;
                let vt = SetConsoleMode(input, base | ENABLE_VIRTUAL_TERMINAL_INPUT) != 0;
                if !vt { SetConsoleMode(input, base); }
                SetConsoleCtrlHandler(Some(on_close), 1);
                INSIDE.store(true, SeqCst);
                let mut me = Os { input, output, size: (80, 24), half: None, vt };
                me.size = me.size();
                Ok(me)
            }
        }

        pub fn size(&self) -> (usize, usize) {
            // SAFETY: the call fills the struct when it succeeds.
            unsafe {
                let mut i: CONSOLE_SCREEN_BUFFER_INFO = std::mem::zeroed();
                if GetConsoleScreenBufferInfo(self.output, &mut i) == 0 { return self.size }
                (((i.srWindow.Right - i.srWindow.Left + 1).max(1) as usize).min(500), ((i.srWindow.Bottom - i.srWindow.Top + 1).max(1) as usize).min(200))
            }
        }

        /// True if bytes came. Keys that have no character go straight into `out`.
        pub fn read(&mut self, ms: u32, bytes: &mut Vec<u8>, out: &mut Vec<Input>) -> bool {
            // SAFETY: a console handle that can be waited on; the records are plain data, filled up to `n`, and each union is read as the kind its record says.
            unsafe {
                let woke = WaitForSingleObject(self.input, ms) == WAIT_OBJECT_0;
                let size = self.size();
                if size != self.size { self.size = size; out.push(Input::Resize) }
                if !woke { return false }
                let mut rec: [INPUT_RECORD; 256] = std::mem::zeroed();
                let mut n = 0;
                if ReadConsoleInputW(self.input, rec.as_mut_ptr(), 256, &mut n) == 0 { CLOSE.store(true, SeqCst); return false }
                for r in &rec[..n as usize] {
                    if r.EventType != KEY_EVENT as u16 { continue }
                    let k = r.Event.KeyEvent;
                    let (vk, c, held) = (k.wVirtualKeyCode, k.uChar.UnicodeChar, k.dwControlKeyState);
                    let (alt, ctrl, shift) = (held & LEFT_ALT_PRESSED != 0, held & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0, held & SHIFT_PRESSED != 0);
                    // A key coming up means nothing, except Alt after a character code typed on the number pad.
                    if k.bKeyDown == 0 && !(vk == 0x12 && c != 0) { continue }
                    if c == 0 || (vk == 9 && shift && c == 9) {
                        let key = match vk { 9 if shift => Key::BackTab, 0x21 => Key::PageUp, 0x22 => Key::PageDown, 0x23 => Key::End, 0x24 => Key::Home, 0x25 if ctrl => Key::WordLeft, 0x25 => Key::Left, 0x26 => Key::Up, 0x27 if ctrl => Key::WordRight, 0x27 => Key::Right, 0x28 => Key::Down, 0x2e => Key::Delete, 0x70..=0x7b => Key::F((vk - 0x6f) as u8), 0xbe if ctrl => Key::Ctrl('.'), 0x41..=0x5a if ctrl && !alt => Key::Ctrl((vk as u8 + 32) as char), _ => continue };
                        for _ in 0..k.wRepeatCount.clamp(1, 50) { out.push(Input::Key(key)) }
                        continue;
                    }
                    if alt && !ctrl && !self.vt && k.bKeyDown != 0 { bytes.push(27) }
                    let pair = [self.half.take().unwrap_or(0), c];
                    if (0xd800..0xdc00).contains(&c) { self.half = Some(c); continue }
                    let s = String::from_utf16_lossy(if pair[0] != 0 { &pair } else { &pair[1..] });
                    for _ in 0..k.wRepeatCount.clamp(1, 50) { bytes.extend_from_slice(s.as_bytes()) }
                }
                !bytes.is_empty()
            }
        }
    }

    pub fn write(s: &str) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        let mut rest = &wide[..];
        // SAFETY: a live slice with its own length. Used in the panic hook too, so no locks.
        unsafe {
            let out = GetStdHandle(STD_OUTPUT_HANDLE);
            while !rest.is_empty() {
                let mut n = rest.len().min(8000);
                if n < rest.len() && (0xd800..0xdc00).contains(&rest[n - 1]) { n -= 1 }
                let mut did = 0;
                if WriteConsoleW(out, rest.as_ptr(), n as u32, &mut did, std::ptr::null()) == 0 || did == 0 { return }
                rest = &rest[(did as usize).min(rest.len())..];
            }
        }
    }

    pub fn restore() {
        write(LEAVE);
        // SAFETY: the modes these same handles had at the start.
        unsafe { SetConsoleMode(GetStdHandle(STD_OUTPUT_HANDLE), MODES[1].load(SeqCst)); SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), MODES[0].load(SeqCst)); }
    }

    // SAFETY: ends this process without running anything else.
    pub fn end_now(code: i32) -> ! { unsafe { TerminateProcess(GetCurrentProcess(), code as u32); } loop { std::thread::sleep(std::time::Duration::from_secs(1)) } }

    // SAFETY: a plain question.
    pub fn drives() -> Vec<PathBuf> { let bits = unsafe { GetLogicalDrives() }; (0..26u8).filter(|i| bits >> i & 1 == 1).map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char))).collect() }

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> { s.encode_wide().chain([0]).collect() }

    pub fn copy(text: &str) -> bool {
        // SAFETY: each block is allocated with the size that's copied into it, and belongs to the clipboard once SetClipboardData takes it.
        unsafe {
            let give = |format: u32, data: &[u16]| {
                let m = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
                if m.is_null() { return false }
                let p = GlobalLock(m);
                if p.is_null() { GlobalFree(m); return false }
                std::ptr::copy_nonoverlapping(data.as_ptr(), p.cast(), data.len());
                GlobalUnlock(m);
                if SetClipboardData(format, m.cast()).is_null() { GlobalFree(m); return false }
                true
            };
            if OpenClipboard(std::ptr::null_mut()) == 0 { return false }
            EmptyClipboard();
            const UNICODE_TEXT: u32 = 13;
            let ok = give(UNICODE_TEXT, &wide(text.as_ref()));
            // Keeps the link out of Windows' clipboard history and its copies on other computers.
            give(RegisterClipboardFormatW(wide("ExcludeClipboardContentFromMonitorProcessing".as_ref()).as_ptr()), &[0, 0]);
            CloseClipboard();
            COPIED.store(GetClipboardSequenceNumber(), std::sync::atomic::Ordering::SeqCst);
            ok
        }
    }

    /// How often the clipboard had changed when we'd put something on it.
    static COPIED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Takes what we copied off again, unless something else has been copied since.
    pub fn clear_clipboard() {
        // SAFETY: standard Win32 clipboard open/empty/close sequence with null owner window.
        unsafe {
            if GetClipboardSequenceNumber() != COPIED.load(std::sync::atomic::Ordering::SeqCst) || OpenClipboard(std::ptr::null_mut()) == 0 { return }
            EmptyClipboard();
            CloseClipboard();
        }
    }

    pub fn downloads() -> Option<PathBuf> {
        // SAFETY: the call gives a zero-ended string that is copied and then freed the way it asks.
        let named = unsafe {
            let mut p = std::ptr::null_mut();
            let ok = SHGetKnownFolderPath(&FOLDERID_Downloads, 0, std::ptr::null_mut(), &mut p) == 0 && !p.is_null();
            let v = ok.then(|| { let n = (0..32_768).take_while(|&i| *p.add(i) != 0).count(); PathBuf::from(std::ffi::OsString::from_wide(std::slice::from_raw_parts(p, n))) });
            CoTaskMemFree(p.cast());
            v
        };
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
        named.into_iter().chain(home.iter().map(|h| h.join("Downloads"))).chain(home.clone()).find(|p| p.is_dir())
    }

    pub fn free_space(p: &Path) -> Option<u64> {
        let mut n = 0u64;
        // SAFETY: a zero-ended path and one live integer.
        (unsafe { GetDiskFreeSpaceExW(wide(p.as_os_str()).as_ptr(), &mut n, std::ptr::null_mut(), std::ptr::null_mut()) } != 0).then_some(n)
    }
}
