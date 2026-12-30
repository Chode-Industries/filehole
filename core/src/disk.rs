//! Files on disk: reading what's offered, and saving what arrives under safe names, never over anything that's already there.
use crate::guard::{validate_manifest_paths, validate_single_path, ManifestPathEntry};
use crate::engine::{hold, piece_count, piece_size, Bits, Kind, Trouble, PIECE};
use crate::pad::pad_for;
use crate::stage::{Meta, Root, Stage};
use unicode_normalization::UnicodeNormalization;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::SystemTime;

/// Most files and bytes in one transfer, the same as the page's.
pub const MOST_FILES: usize = 300_000;
pub const MOST_BYTES: u64 = 20_000_000_000_000;
/// Files kept open at once, for each transfer.
const HANDS: usize = 48;

/// Somewhere pieces can be read from to give to someone. Called on worker threads.
pub trait Shelf: Send + Sync {
    fn count(&self) -> u32;
    /// None: not here (yet).
    fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble>;
}

/// Where arriving pieces go. Called on worker threads.
pub trait Sink: Send + Sync {
    /// Looks at the place first. True if some of this may already be there.
    fn prepare(&self) -> Result<bool, Trouble>;
    /// A piece from an earlier time, unchecked.
    fn old(&self, i: u32) -> Option<Vec<u8>>;
    /// Bit i set: that piece is there and checked. `total` includes padding.
    fn begin(&self, have: &[u64], total: u64) -> Result<(), Trouble>;
    fn write(&self, i: u32, buf: &[u8]) -> Result<(), Trouble>;
}

// ---------- names ----------
/// Characters that can't be seen, or that reorder what's around them (Default_Ignorable_Code_Point and Cf).
#[rustfmt::skip]
const HIDDEN: &[(u32, u32)] = &[
    (0xad, 0xad), (0x34f, 0x34f), (0x600, 0x605), (0x61c, 0x61c), (0x6dd, 0x6dd), (0x70f, 0x70f), (0x890, 0x891), (0x8e2, 0x8e2), (0x115f, 0x1160), (0x17b4, 0x17b5),
    (0x180b, 0x180f), (0x200b, 0x200f), (0x2028, 0x202e), (0x2060, 0x206f), (0x2800, 0x2800), (0x3164, 0x3164), (0xfe00, 0xfe0f), (0xfeff, 0xfeff), (0xffa0, 0xffa0),
    (0xfff0, 0xfffb), (0x110bd, 0x110bd), (0x110cd, 0x110cd), (0x13430, 0x1343f), (0x1bca0, 0x1bca3), (0x1d173, 0x1d17a), (0xe0000, 0xe0fff),
];
pub(crate) fn hidden(c: char) -> bool {
    let c = c as u32;
    c >= 0xad && HIDDEN.binary_search_by(|&(a, b)| if b < c { std::cmp::Ordering::Less } else if a > c { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }).is_ok()
}

/// Text from someone else without characters that hide or reorder what it says.
pub fn plain(s: &str) -> String { s.chars().filter(|&c| !hidden(c)).collect() }

/// At most `max` bytes, cut between characters.
fn cut(s: &str, max: usize) -> &str { let mut n = max.min(s.len()); while !s.is_char_boundary(n) { n -= 1 } &s[..n] }

/// "photo.tar.gz" -> ("photo.tar", ".gz"). An ending longer than a real one isn't one.
fn split(name: &str) -> (&str, &str) { match name.rfind('.') { Some(d) if d > 0 && name.len() - d <= 32 => name.split_at(d), _ => (name, "") } }

/// Leaves room for " (99999)" and ".filehole" within the 255 bytes most disks allow.
const LONGEST: usize = 235;

/// One part of a path, safe on Windows, Mac and Linux alike.
fn safe_part(s: &str, max: usize) -> String {
    // One way to write é, or two names that look the same would be two files here and one on a Mac.
    let mut s: String = plain(s).nfc().map(|c| if c.is_control() || "<>:\"\\/|?*".contains(c) { '_' } else { c }).collect();
    let seen = s.trim_end_matches(['.', ' ']).len(); // Windows drops these at the end, so ".." and "a." would become something else
    let tail = s.len() - seen;
    s.truncate(seen); s.extend(std::iter::repeat_n('_', tail.min(LONGEST)));
    if s.is_empty() { s.push('_') }
    // "PROGRA~1" is another name for some other file on Windows.
    let end = s.find('.').unwrap_or(s.len());
    if let Some((a, n)) = s[..end].trim_end().rsplit_once('~') { if (1..=4).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()) { let at = a.len(); s.replace_range(at..at + 1, "-") } }
    // These mean a device on Windows, with any ending.
    let stem = s.split('.').next().unwrap_or("").trim_end().to_lowercase();
    let port = |p: &str| stem.strip_prefix(p).is_some_and(|r| r.chars().count() == 1 && r.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c)));
    if ["con", "prn", "aux", "nul", "conin$", "conout$", "clock$"].contains(&stem.as_str()) || port("com") || port("lpt") { s.insert(0, '_') }
    if s.len() > max {
        let (stem, ext) = split(&s);
        let short = format!("{}{ext}", cut(stem, max.saturating_sub(ext.len())).trim_end_matches(['.', ' ']));
        s = if short.is_empty() { "_".into() } else { short };
    }
    s
}

/// File names from another system, made safe for any disk. No two are alike, whatever the case, and none is also a folder.
pub fn safe_paths(paths: &[Vec<String>]) -> Vec<Vec<String>> {
    // Greek has two small sigmas, and disks that ignore case take them for one.
    let low = |p: &[String]| p.join("/").to_lowercase().nfc().map(|c| if c == 'ς' { 'σ' } else { c }).collect::<String>();
    let mut out: Vec<Vec<String>> = paths.iter().map(|p| {
        let long = p.len() > 60 || p.iter().map(|s| s.len() + 1).sum::<usize>() > 900;
        // Absurdly deep or long: keep the first folders and the name.
        let mut parts: Vec<String> = if long { p.iter().take(p.len().saturating_sub(1).min(8)).map(|s| safe_part(s, 40)).collect() } else { p.iter().take(p.len().saturating_sub(1)).map(|s| safe_part(s, LONGEST)).collect() };
        parts.push(safe_part(p.last().map_or("", |s| s), if long { 120 } else { LONGEST }));
        parts
    }).collect();
    let mut folders = HashSet::new();
    for p in &out { for k in 1..p.len() { folders.insert(low(&p[..k])); } }
    let mut used: HashSet<String> = HashSet::with_capacity(out.len());
    let mut next: HashMap<String, u32> = HashMap::new(); // so that 300,000 files of one name don't take for ever
    for p in &mut out {
        let mut key = low(p);
        if folders.contains(&key) || used.contains(&key) {
            let first = key.clone(); let name = p.pop().unwrap_or_default(); let (stem, ext) = split(&name);
            let n = next.entry(first).or_insert(2);
            p.push(String::new());
            loop {
                if let Some(l) = p.last_mut() { *l = format!("{stem} ({n}){ext}") }
                *n += 1; key = low(p);
                if !folders.contains(&key) && !used.contains(&key) { break }
            }
        }
        used.insert(key);
    }
    // Two sets of rules, written by two people. If the other one objects to anything, nothing of that name is kept.
    let entry = |p: &Vec<String>| ManifestPathEntry { raw_path: p.join("/"), is_dir: false, is_symlink: false, byte_len: 0 };
    if validate_manifest_paths(&out.iter().map(entry).collect::<Vec<_>>()).is_err() {
        let bad = |p: &Vec<String>| validate_single_path(&p.join("/")).is_err();
        if out.iter().any(bad) { for (k, p) in out.iter_mut().enumerate() { if bad(p) { *p = vec![format!("file {}", k + 1)] } } }
        if validate_manifest_paths(&out.iter().map(entry).collect::<Vec<_>>()).is_err() { for (k, p) in out.iter_mut().enumerate() { *p = vec![format!("file {}", k + 1)] } }
    }
    out
}

// ---------- which stretch of which file ----------
/// `size` bytes of the stream from `at` on.
struct Span { file: usize, from: u64, start: usize, end: usize, whole: bool }

/// Which stretches of which files are in bytes start..end? ends[k] is where file k ends in the stream.
fn spans(ends: &[u64], start: u64, end: u64) -> Vec<Span> {
    let mut out = Vec::new();
    for k in ends.partition_point(|&e| e <= start)..ends.len() {
        let first = if k == 0 { 0 } else { ends[k - 1] };
        if first >= end { break }
        let (a, b) = (first.max(start), ends[k].min(end));
        if b > a { out.push(Span { file: k, from: a - first, start: (a - start) as usize, end: (b - start) as usize, whole: a == first && b == ends[k] }) }
    }
    out
}

#[cfg(unix)]
fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<()> { std::os::unix::fs::FileExt::read_exact_at(f, buf, at) }
#[cfg(unix)]
fn write_at(f: &File, buf: &[u8], at: u64) -> io::Result<()> { std::os::unix::fs::FileExt::write_all_at(f, buf, at) }
#[cfg(windows)]
fn read_at(f: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(f, buf, at) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => { buf = &mut buf[n..]; at += n as u64 }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}
#[cfg(windows)]
fn write_at(f: &File, mut buf: &[u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_write(f, buf, at) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => { buf = &buf[n..]; at += n as u64 }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// A few open files, the ones used last.
#[derive(Default)]
struct Hands { list: Vec<(usize, bool, Arc<File>, u64)>, n: u64 }
impl Hands {
    fn get(&mut self, file: usize, w: bool) -> Option<Arc<File>> {
        self.n += 1; let n = self.n;
        self.list.iter_mut().find(|h| h.0 == file && h.1 == w).map(|h| { h.3 = n; h.2.clone() })
    }
    /// Returns one to let go of, outside the lock: closing a file can take a while.
    #[must_use]
    fn put(&mut self, file: usize, w: bool, f: Arc<File>) -> Option<Arc<File>> {
        self.n += 1; self.list.push((file, w, f, self.n));
        if self.list.len() <= HANDS { return None }
        let k = (0..self.list.len()).min_by_key(|&k| self.list[k].3)?;
        Some(self.list.swap_remove(k).2)
    }
    #[must_use]
    fn forget(&mut self, file: usize) -> Vec<Arc<File>> { let (a, b) = std::mem::take(&mut self.list).into_iter().partition(|h| h.0 != file); self.list = a; b.into_iter().map(|h: (usize, bool, Arc<File>, u64)| h.2).collect() }
}

/// Length and time of change: is it still the file we looked at?
type Stamp = (u64, Option<SystemTime>);
fn stamp(m: &fs::Metadata) -> Stamp { (m.len(), m.modified().ok()) }
fn seen(m: &Meta) -> Stamp { (m.len, m.when) }

// ---------- sending ----------
/// `path` as it goes in the offer; `mtime` in milliseconds, as a browser gives it.
#[derive(Clone, Debug)]
pub struct SrcFile { pub path: Vec<String>, pub size: u64, pub mtime: u64 }

/// Picked files as one stream: one after another, then the padding.
pub struct Source { pub name: String, pub files: Vec<SrcFile>, pub total: u64, pub pad: u64, /// A single file, not from a folder.
    pub one: bool, /// Links, devices and folders that couldn't be read, left out.
    pub skipped: usize, real: Vec<PathBuf>, stamps: Vec<Stamp>, ends: Vec<u64>, hands: Mutex<Hands> }

type Found = (Vec<String>, PathBuf, fs::Metadata);
/// Files a system leaves in folders for itself.
fn junk(name: &str) -> bool { name.starts_with("._") || [".ds_store", "thumbs.db", "desktop.ini"].contains(&name.to_lowercase().as_str()) }

impl Source {
    /// Walks folders, so not for a thread that draws. A link that was picked is followed; links inside folders aren't, so nothing outside is ever sent.
    pub fn gather(paths: &[PathBuf]) -> Result<Source, Trouble> {
        let mut found: Vec<Found> = Vec::new();
        let (mut tops, mut seen): (Vec<String>, HashSet<PathBuf>) = Default::default();
        let (mut skipped, mut folder, mut bytes) = (0, true, 0u64);
        for p in paths {
            let p = fs::canonicalize(p).map_err(|_| Trouble::new(Kind::CantRead))?;
            if !seen.insert(p.clone()) { continue }
            let m = fs::metadata(&p).map_err(|_| Trouble::new(Kind::CantRead))?;
            let top = p.file_name().map_or("Files".into(), |n| n.to_string_lossy().into_owned());
            if !tops.contains(&top) && tops.len() < 1000 { tops.push(top.clone()) }
            let mut todo = Vec::new();
            if m.is_dir() { todo.push((vec![top], p)) } else if !m.is_file() { skipped += 1 } else if !junk(&top) { folder = false; bytes = bytes.saturating_add(m.len()); found.push((vec![top], p, m)) }
            while let Some((at, dir)) = todo.pop() {
                let Ok(list) = fs::read_dir(&dir) else { skipped += 1; continue };
                for e in list {
                    let Ok(e) = e else { skipped += 1; continue };
                    let name = e.file_name().to_string_lossy().into_owned();
                    let (Ok(m), false) = (e.path().symlink_metadata(), at.len() >= 90) else { skipped += 1; continue };
                    if m.is_symlink() || (!m.is_dir() && !m.is_file()) { skipped += 1; continue }
                    if m.is_file() && junk(&name) { continue }
                    let path: Vec<String> = at.iter().cloned().chain([name]).collect();
                    if m.is_dir() { todo.push((path, e.path())) } else { bytes = bytes.saturating_add(m.len()); found.push((path, e.path(), m)) }
                    if found.len() > MOST_FILES || todo.len() > MOST_FILES || bytes > MOST_BYTES { return Err(Trouble::new(Kind::TooMany)) }
                }
            }
        }
        // However they were picked: whoever gets the offer would turn it down without a word.
        if found.len() > MOST_FILES || bytes > MOST_BYTES { return Err(Trouble::new(Kind::TooMany)) }
        if bytes == 0 || found.is_empty() { return Err(Trouble::new(Kind::Nothing)) }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let single = folder && tops.len() == 1; // the folder's own name goes in the title, not in every path
        let name = match tops.as_slice() { [one] => one.clone(), [first, rest @ ..] => format!("{first} and {} more", rest.len()), [] => "Files".into() };
        let mut s = Source { name, files: Vec::with_capacity(found.len()), total: 0, pad: 0, one: !folder && found.len() == 1, skipped, real: Vec::with_capacity(found.len()), stamps: Vec::new(), ends: Vec::new(), hands: Mutex::default() };
        for (mut path, real, m) in found {
            if single { path.remove(0); }
            let mtime = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
            s.total += m.len(); s.ends.push(s.total); s.stamps.push(stamp(&m)); s.real.push(real);
            s.files.push(SrcFile { path, size: m.len(), mtime });
        }
        if s.total == 0 { return Err(Trouble::new(Kind::Nothing)) }
        Ok(s)
    }

    /// Before it's offered: hide its size, or not.
    pub fn set_pad(&mut self, on: bool) { self.pad = if on { pad_for(self.total) } else { 0 } }

    fn open(&self, file: usize) -> Result<Arc<File>, Trouble> {
        if let Some(f) = hold(&self.hands).get(file, false) { return Ok(f) }
        File::open(&self.real[file]).map(Arc::new).map_err(|_| Trouble::at(Kind::CantRead, file))
    }
}

impl Shelf for Source {
    fn count(&self) -> u32 { piece_count(self.total + self.pad) }
    fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble> {
        if i >= self.count() { return Ok(None) }
        let start = i as u64 * PIECE as u64;
        let mut out = vec![0; piece_size(self.total + self.pad, i)];
        for s in spans(&self.ends, start, start + out.len() as u64) {
            let f = self.open(s.file)?;
            let read = read_at(&f, &mut out[s.start..s.end], s.from);
            // Looked at after reading, so a change while reading counts too.
            match f.metadata() { Ok(m) if stamp(&m) == self.stamps[s.file] => {} Ok(_) => return Err(Trouble::at(Kind::Changed, s.file)), Err(_) => return Err(Trouble::at(Kind::CantRead, s.file)) }
            read.map_err(|_| Trouble::at(Kind::CantRead, s.file))?;
            if !s.whole {
                let mut h = hold(&self.hands);
                let spare = if h.get(s.file, false).is_none() { h.put(s.file, false, f) } else { None };
                drop(h);
                drop(spare); // closing can take a while
            }
        }
        Ok(Some(out))
    }
}

// ---------- receiving ----------
/// What unfinished files end in. Not `.part`: browsers and other programs use that, and theirs are none of our business.
pub const UNFINISHED: &str = ".filehole";
#[derive(Clone, Debug, Default)]
enum Spot {
    #[default] Nowhere,
    /// Found there, the right size, under its own name, and what it looked like then. Never written to.
    Old(PathBuf, Stamp),
    /// Found there as an unfinished file.
    OldPart(PathBuf),
    /// Ours, unfinished.
    Part(PathBuf),
    /// All there, under its own name, and what it looked like then.
    Done(PathBuf, Stamp),
}

struct Table { base: Option<PathBuf>, spots: Vec<Spot>, left: Vec<u32>, busy: HashSet<usize>, hands: Hands, counted: Bits, made: Vec<PathBuf>, known: HashSet<PathBuf>, renamed: usize, dead: bool,
    /// Which files are encrypted now, how often each piece has been begun, who is reading or writing them, their per-span MACs, and those that got lost on the way back.
    sealed: Vec<bool>, turns: Vec<u16>, using: HashMap<usize, u32>, macs: HashMap<(usize, u32), [u8; 32]>, lost: HashSet<usize>, fails: u32,
    unfinished: usize }

/// Saves pieces into real files in the chosen folder. Until its last piece is in, a file is somewhere nobody can read it (see `Stage`),
/// or, saved straight to the folder, it's `name.filehole` and can be carried on with after a crash.
/// Memory: a few hundred bytes a file, whatever its size.
pub struct DiskSink { root: Root, stage: Option<Stage>, chosen: PathBuf, top: Option<String>, rel: Vec<PathBuf>, ends: Vec<u64>, real: u64, total: AtomicU64, taken: HashSet<String>, t: Mutex<Table>, bell: Condvar, stopped: AtomicBool }

fn trouble(e: &io::Error, file: usize) -> Trouble { Trouble::at(if matches!(e.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) { Kind::Full } else { Kind::CantWrite }, file) }
/// "a.txt", "a (2).txt", "a (3).txt"...
fn numbered(p: &Path, n: u32) -> PathBuf {
    if n < 2 { return p.to_path_buf() }
    let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, ext) = split(&name);
    p.with_file_name(format!("{stem} ({n}){ext}"))
}
fn part_of(p: &Path) -> PathBuf { let mut s = p.as_os_str().to_owned(); s.push(UNFINISHED); s.into() }

/// A file someone is reading or writing. While it's encrypted, it can't be turned back until they let go.
struct Grip<'a> { f: Arc<File>, turn: Option<u16>, k: usize, sink: &'a DiskSink }
impl Drop for Grip<'_> {
    fn drop(&mut self) {
        if self.turn.is_none() { return }
        let mut t = hold(&self.sink.t);
        if let Some(n) = t.using.get_mut(&self.k) { *n -= 1; if *n == 0 { t.using.remove(&self.k); } }
        self.sink.bell.notify_all();
    }
}

impl DiskSink {
    /// Names are made safe here, whatever they are. `one`: a single file, saved straight into `chosen`; anything else gets a folder called `name` in it.
    /// `straight`: unfinished files go straight into the folder too, readable, instead of being encrypted until they're whole.
    pub fn new(chosen: &Path, name: &str, one: bool, files: &[(Vec<String>, u64)], straight: bool) -> Arc<DiskSink> {
        let one = one && files.len() == 1;
        let safe = if one { vec![vec![safe_part(files[0].0.last().map_or("", |s| s), LONGEST)]] } else { safe_paths(&files.iter().map(|f| f.0.clone()).collect::<Vec<_>>()) };
        let mut real = 0u64;
        let ends: Vec<u64> = files.iter().map(|f| { real = real.saturating_add(f.1); real }).collect();
        let rel: Vec<PathBuf> = safe.iter().map(|p| p.iter().collect()).collect();
        let taken = rel.iter().map(|p| p.to_string_lossy().to_lowercase()).filter(|p| p.ends_with(UNFINISHED)).collect();
        let n = rel.len();
        Arc::new(DiskSink {
            root: Root::new(chosen), stage: (!straight).then(Stage::default), chosen: chosen.to_path_buf(), top: (!one).then(|| safe_part(name, LONGEST)), rel, ends, real, total: AtomicU64::new(real), taken, bell: Condvar::new(), stopped: AtomicBool::new(false),
            t: Mutex::new(Table { base: None, spots: vec![Spot::Nowhere; n], left: vec![0; n], busy: HashSet::new(), hands: Hands::default(), counted: Bits::default(), made: Vec::new(), known: HashSet::new(), renamed: 0, dead: false, sealed: vec![false; n], turns: Vec::new(), using: HashMap::new(), macs: HashMap::new(), lost: HashSet::new(), fails: 0, unfinished: n }),
        })
    }

    /// Where it's being saved, for the screen. Empty until that's settled.
    pub fn place(&self) -> String {
        let t = hold(&self.t);
        let p = match (&self.top, t.spots.first()) { (None, Some(Spot::Done(p, _))) => Some(p.clone()), (None, _) => t.base.as_ref().map(|b| b.join(&self.rel[0])), _ => t.base.clone() };
        p.map_or(String::new(), |p| p.display().to_string())
    }
    /// How many files got another name because theirs was taken.
    pub fn renamed(&self) -> usize { hold(&self.t).renamed }

    fn len(&self, k: usize) -> u64 { self.ends[k] - if k == 0 { 0 } else { self.ends[k - 1] } }

    /// First and last piece of a file that isn't empty.
    fn pieces(&self, k: usize) -> (u32, u32) { (((self.ends[k] - self.len(k)) / PIECE as u64) as u32, ((self.ends[k] - 1) / PIECE as u64) as u32) }

    /// Once nobody else is opening, copying or renaming this file.
    fn turn(&self, k: usize) -> Result<MutexGuard<'_, Table>, Trouble> {
        let mut t = hold(&self.t);
        while !t.dead && t.busy.contains(&k) { t = self.bell.wait(t).unwrap_or_else(|e| e.into_inner()) }
        if t.dead { Err(Trouble::new(Kind::Stopped)) } else { Ok(t) }
    }
    /// Once nobody is reading or writing it either.
    fn all_quiet(&self, k: usize) -> Result<MutexGuard<'_, Table>, Trouble> {
        let mut t = self.turn(k)?;
        while !t.dead && (t.busy.contains(&k) || t.using.contains_key(&k)) { t = self.bell.wait(t).unwrap_or_else(|e| e.into_inner()) }
        if t.dead { Err(Trouble::new(Kind::Stopped)) } else { Ok(t) }
    }
    fn grip(&self, t: &mut Table, k: usize, i: u32, f: Arc<File>) -> Grip<'_> {
        let turn = (t.sealed[k] && matches!(t.spots[k], Spot::Part(_))).then(|| t.turns.get(i as usize).copied().unwrap_or(0));
        if turn.is_some() { *t.using.entry(k).or_default() += 1 }
        Grip { f, turn, k, sink: self }
    }
    /// Does something slow with one file while others wait for it, without holding the lock.
    fn alone<T>(&self, mut t: MutexGuard<'_, Table>, k: usize, job: impl FnOnce() -> T) -> (MutexGuard<'_, Table>, T) {
        t.busy.insert(k); drop(t);
        let r = job();
        let mut t = hold(&self.t);
        t.busy.remove(&k); self.bell.notify_all();
        (t, r)
    }

    /// Makes the folders for a file, one by one. Refuses to go through a link.
    fn folders(&self, dir: &Path) -> io::Result<()> {
        if hold(&self.t).known.contains(dir) { return Ok(()) }
        if dir == self.chosen { self.root.make()? } else {
            if let Some(up) = dir.parent() { self.folders(up)? }
            match self.root.create_dir(dir) {
                Ok(()) => hold(&self.t).made.push(dir.to_path_buf()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => if !self.is_dir(dir) { return Err(e) },
                Err(e) => return Err(e),
            }
        }
        hold(&self.t).known.insert(dir.to_path_buf());
        Ok(())
    }

    /// A new file under the first free name. Never opens one that exists.
    fn fresh(&self, base: &Path, k: usize, part: bool) -> io::Result<(PathBuf, File, u32)> {
        let want = base.join(&self.rel[k]);
        let dir = want.parent().unwrap_or(base).to_path_buf();
        self.folders(&dir)?;
        let mut again = true;
        for n in 1..100_000 {
            let mut p = numbered(&want, n);
            if part {
                p = part_of(&p);
                if p.strip_prefix(base).is_ok_and(|r| self.taken.contains(&r.to_string_lossy().to_lowercase())) { continue } // someone's real file is called that
            }
            match self.root.create(&p) {
                Ok(f) => return Ok((p, f, n)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                // Windows says "denied" for a name that's a folder.
                Err(e) if e.kind() == ErrorKind::PermissionDenied && self.root.meta(&p).is_ok() => {}
                // The folder was deleted meanwhile: make it again, once.
                Err(e) if e.kind() == ErrorKind::NotFound && again => { again = false; hold(&self.t).known.clear(); self.folders(&dir)? }
                Err(e) => return Err(e),
            }
        }
        Err(ErrorKind::AlreadyExists.into())
    }

    /// A new unfinished file, prepared by `start`; gone again if that fails.
    fn made(&self, base: &Path, k: usize, start: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<(PathBuf, File)> {
        let (p, mut f) = match &self.stage {
            Some(s) => { self.root.make()?; s.create(&self.root, &self.chosen, k)? }
            None => { let (p, f, _) = self.fresh(base, k, true)?; (p, f) }
        };
        if let Err(e) = start(&mut f) { drop(f); let _ = self.root.remove_file(&p); return Err(e) }
        Ok((p, f))
    }

    /// Gives a finished one its real name. The name is claimed with an empty file first, so nothing can be overwritten.
    fn settle(&self, base: &Path, k: usize, part: &Path) -> io::Result<(PathBuf, Stamp, u32)> {
        let (p, f, n) = self.fresh(base, k, false)?;
        drop(f);
        let moved = match self.root.rename(part, &p) {
            // Another disk is mounted inside the folder.
            Err(e) if e.kind() == ErrorKind::CrossesDevices => (|| { io::copy(&mut self.root.read(part)?, &mut self.root.write(&p)?)?; self.root.remove_file(part) })(),
            r => r,
        };
        if let Err(e) = moved { let _ = self.root.remove_file(&p); return Err(e) }
        let s = seen(&self.root.meta(&p)?);
        Ok((p, s, n))
    }

    /// Encrypts file k piece by piece from `from` into `to`, returning authentication tags for each piece span.
    fn seal_all(&self, k: usize, from: &File, to: &File, turns: &[u16]) -> io::Result<Vec<(u32, [u8; 32])>> {
        let Some(stage) = &self.stage else { return Ok(Vec::new()) };
        let mut b = vec![0; PIECE];
        let begin = self.ends[k] - self.len(k);
        let (a, z) = self.pieces(k);
        let mut tags = Vec::with_capacity((z - a + 1) as usize);
        for i in a..=z {
            if self.stopped.load(Relaxed) { return Err(ErrorKind::Interrupted.into()) }
            let (x, y) = ((i as u64 * PIECE as u64).max(begin), ((i as u64 + 1) * PIECE as u64).min(self.ends[k]));
            let b = &mut b[..(y - x) as usize];
            read_at(from, b, x - begin)?;
            let turn = turns.get((i - a) as usize).copied().unwrap_or(0);
            let off = (x % PIECE as u64) as usize;
            stage.turn(i, turn, off, b);
            tags.push((i, stage.mac(k, i, turn, off, b)));
            write_at(to, b, x - begin)?;
        }
        Ok(tags)
    }

    /// Verifies every staged piece span of file k against its MAC, then decrypts in place.
    fn unseal_all(&self, k: usize, file: &File, turns: &[u16], expected: &[Option<[u8; 32]>]) -> io::Result<()> {
        let Some(stage) = &self.stage else { return Ok(()) };
        let mut b = vec![0; PIECE];
        let begin = self.ends[k] - self.len(k);
        let (a, z) = self.pieces(k);
        for i in a..=z {
            if self.stopped.load(Relaxed) { return Err(ErrorKind::Interrupted.into()) }
            let (x, y) = ((i as u64 * PIECE as u64).max(begin), ((i as u64 + 1) * PIECE as u64).min(self.ends[k]));
            let b = &mut b[..(y - x) as usize];
            read_at(file, b, x - begin)?;
            let turn = turns.get((i - a) as usize).copied().unwrap_or(0);
            let off = (x % PIECE as u64) as usize;
            let Some(tag) = expected.get((i - a) as usize).copied().flatten() else { return Err(ErrorKind::InvalidData.into()) };
            if !stage.verify_mac(&tag, k, i, turn, off, b) { return Err(ErrorKind::InvalidData.into()) }
            stage.turn(i, turn, off, b);
            write_at(file, b, x - begin)?;
        }
        Ok(())
    }
    fn turns(&self, t: &Table, k: usize) -> Vec<u16> { let (a, z) = self.pieces(k); t.turns.get(a as usize..=z as usize).map_or(Vec::new(), <[u16]>::to_vec) }
    fn is_dir(&self, p: &Path) -> bool { self.root.meta(p).is_ok_and(|m| m.dir) }

    /// Everything of file k is in and checked.
    fn finish(&self, k: usize) -> Result<(), Trouble> {
        let mut t = self.all_quiet(k)?;
        if t.lost.contains(&k) { return Err(Trouble::at(Kind::Moved, k)) }
        if matches!(t.spots[k], Spot::Done(..)) { return Ok(()) }
        self.whole(t, k)?;
        t = hold(&self.t);
        t.unfinished = t.unfinished.saturating_sub(1);
        if t.unfinished > 0 || t.dead { return Ok(()) }
        drop(t);
        if let Some(s) = &self.stage { s.close(&self.root) }
        self.root.let_go();
        Ok(())
    }
    fn whole<'a>(&'a self, mut t: MutexGuard<'a, Table>, k: usize) -> Result<(), Trouble> {
        let base = t.base.clone().unwrap_or_default();
        match std::mem::take(&mut t.spots[k]) {
            Spot::Part(p) | Spot::OldPart(p) => {
                let hands = t.hands.forget(k);
                t.spots[k] = Spot::Part(p.clone());
                if t.sealed[k] {
                    let turns = self.turns(&t, k);
                    let (a, z) = self.pieces(k);
                    let expected: Vec<Option<[u8; 32]>> = (a..=z).map(|i| t.macs.remove(&(k, i))).collect();
                    let r;
                    (t, r) = self.alone(t, k, || { drop(hands); let f = self.root.write(&p)?; self.unseal_all(k, &f, &turns, &expected) });
                    if let Err(e) = r {
                        if self.stopped.load(Relaxed) { return Err(Trouble::new(Kind::Stopped)) }
                        // Partly turned back, and nobody knows how far. It has to come again.
                        t.spots[k] = Spot::Nowhere; t.lost.insert(k); t.fails += 1;
                        let often = t.fails > 2;
                        drop(t);
                        let _ = self.root.remove_file(&p);
                        return Err(if often { trouble(&e, k) } else { Trouble::at(Kind::Moved, k) })
                    }
                    t.sealed[k] = false;
                }
                let (mut t, r) = self.alone(t, k, || self.settle(&base, k, &p));
                let (p, s, n) = r.map_err(|e| trouble(&e, k))?;
                t.spots[k] = Spot::Done(p, s); if n > 1 { t.renamed += 1 }
            }
            // Only if it's still the file that was read and compared.
            Spot::Old(p, was) => {
                if self.root.meta(&p).is_ok_and(|m| m.file && seen(&m) == was) { t.spots[k] = Spot::Done(p, was) } else { return Err(Trouble::at(Kind::Moved, k)) }
            }
            Spot::Nowhere if self.len(k) == 0 => {
                let (mut t, r) = self.alone(t, k, || self.fresh(&base, k, false));
                let (p, f, n) = r.map_err(|e| trouble(&e, k))?;
                if let Ok(m) = f.metadata() { t.spots[k] = Spot::Done(p, stamp(&m)) }
                if n > 1 { t.renamed += 1 }
            }
            other => t.spots[k] = other,
        }
        Ok(())
    }

    /// The unfinished file, open for writing; made if it isn't there. None: it's finished already.
    fn writable(&self, i: u32, s: &Span, data: &[u8]) -> Result<Option<Grip<'_>>, Trouble> {
        let k = s.file;
        loop {
            let mut t = self.turn(k)?;
            if t.lost.contains(&k) { return Err(Trouble::at(Kind::Moved, k)) }
            if let Some(f) = t.hands.get(k, true) { return Ok(Some(self.grip(&mut t, k, i, f))) }
            // Encrypt every staged file (including single-piece files) so crashes never leave plaintext in Stage.
            let mut seal = self.stage.is_some();
            let base = t.base.clone().unwrap_or_default();
            let (mut t, made) = match t.spots[k].clone() {
                Spot::Done(..) => return Ok(None),
                Spot::Part(p) => { seal = t.sealed[k]; let (t, r) = self.alone(t, k, || self.root.write(&p)); (t, r.map(|f| (p, f, Vec::new()))) }
                Spot::Old(p, was) => {
                    drop(t);
                    let still = |f: &File| f.metadata().is_ok_and(|m| stamp(&m) == was);
                    // A file that was there before: is this what it says already? If not, it stays as it is and we carry on in a copy.
                    let mut b = vec![0; data.len()];
                    match self.root.read(&p).and_then(|f| { read_at(&f, &mut b, s.from)?; Ok(still(&f)) }) { Ok(true) if b == data => return Ok(None), Ok(true) => {} _ => { hold(&self.t).spots[k] = Spot::Nowhere; return Err(Trouble::at(Kind::Moved, k)) } }
                    let t = self.turn(k)?;
                    if !matches!(t.spots[k], Spot::Old(..)) { continue }
                    // All of it goes along: others may have found their part of it right, and won't write that again.
                    let turns = self.turns(&t, k);
                    self.alone(t, k, || {
                        let mut tags = Vec::new();
                        let (p, f) = self.made(&base, k, |f| {
                            let mut old = self.root.read(&p)?;
                            if seal { tags = self.seal_all(k, &old, f, &turns)?; } else { io::copy(&mut old, f)?; }
                            if !still(&old) { return Err(ErrorKind::InvalidData.into()) }
                            f.set_len(self.len(k))
                        })?;
                        Ok((p, f, tags))
                    })
                }
                Spot::Nowhere | Spot::OldPart(_) => self.alone(t, k, || self.made(&base, k, |f| if s.whole { Ok(()) } else { f.set_len(self.len(k)) }).map(|(p, f)| (p, f, Vec::new()))),
            };
            let (p, f, tags) = match made {
                Ok(m) => m,
                Err(e) if e.kind() == ErrorKind::InvalidData => { t.spots[k] = Spot::Nowhere; return Err(Trouble::at(Kind::Moved, k)) }
                Err(e) => return Err(trouble(&e, k)),
            };
            for (piece_idx, tag) in tags { t.macs.insert((k, piece_idx), tag); }
            let f = Arc::new(f);
            t.sealed[k] = seal;
            t.spots[k] = Spot::Part(p); // even if we were stopped meanwhile: stop() waits for us, then removes it
            let _old = if s.whole { None } else { t.hands.put(k, true, f.clone()) };
            let g = self.grip(&mut t, k, i, f);
            drop(t);
            drop(_old);
            return Ok(Some(g));
        }
    }

    /// Reads piece i from wherever its files are now. `checked`: only from files that are ours or haven't changed since.
    fn read(&self, i: u32, checked: bool) -> Option<Vec<u8>> {
        let total = self.total.load(Relaxed);
        let start = i as u64 * PIECE as u64;
        let mut out = vec![0; piece_size(total, i)];
        for s in spans(&self.ends, start, start + out.len() as u64) {
            let (g, was, keep) = {
                let mut t = self.turn(s.file).ok()?;
                let was = match &t.spots[s.file] { Spot::Done(_, s) => Some((*s, checked)), Spot::Old(_, s) => Some((*s, true)), _ => None };
                if let Some(f) = t.hands.get(s.file, true).or_else(|| t.hands.get(s.file, false)) { (self.grip(&mut t, s.file, i, f), was, false) } else {
                    let p = match &t.spots[s.file] { Spot::Nowhere => return None, Spot::Old(p, _) | Spot::OldPart(p) | Spot::Part(p) | Spot::Done(p, _) => p.clone() };
                    // Open it while nobody can rename it.
                    let (mut t, f) = self.alone(t, s.file, || self.root.read(&p));
                    (self.grip(&mut t, s.file, i, Arc::new(f.ok()?)), was, !s.whole)
                }
            };
            read_at(&g.f, &mut out[s.start..s.end], s.from).ok()?;
            if let (Some(turn), Some(stage)) = (g.turn, &self.stage) {
                let expected = hold(&self.t).macs.get(&(s.file, i)).copied()?;
                if !stage.verify_mac(&expected, s.file, i, turn, s.start, &out[s.start..s.end]) { return None }
                stage.turn(i, turn, s.start, &mut out[s.start..s.end]);
            }
            let f = g.f.clone();
            drop(g);
            if let Some((was, true)) = was { if f.metadata().ok().map(|m| stamp(&m)) != Some(was) { return None } }
            if keep {
                let mut t = hold(&self.t);
                if t.dead { return None }
                let spare = if matches!(t.spots[s.file], Spot::Done(..)) && t.hands.get(s.file, false).is_none() { t.hands.put(s.file, false, f) } else { None };
                drop(t);
                drop(spare);
            }
        }
        Some(out)
    }

    /// What's under `base` from last time? None if nothing.
    fn look(&self, base: &Path) -> Option<Vec<Spot>> {
        let mut real: HashMap<PathBuf, bool> = HashMap::new();
        let mut any = false;
        let list = self.rel.iter().enumerate().map(|(k, r)| {
            let mut at = base.to_path_buf();
            for c in r.parent().into_iter().flat_map(|p| p.components()) { at.push(c); if !*real.entry(at.clone()).or_insert_with(|| self.is_dir(&at)) { return Spot::Nowhere } }
            let (p, n) = (base.join(r), self.len(k));
            let q = part_of(&p);
            let there = self.root.meta(&p).ok().filter(|m| m.file && m.len == n);
            let s = if let Some(m) = there { Spot::Old(p, seen(&m)) } else if n > 0 && !self.taken.contains(&part_of(r).to_string_lossy().to_lowercase()) && self.root.meta(&q).is_ok_and(|m| m.file && m.len == n) { Spot::OldPart(q) } else { Spot::Nowhere };
            any |= n > 0 && !matches!(s, Spot::Nowhere);
            s
        }).collect();
        any.then_some(list)
    }

    /// Stops and tidies up: finished files stay, unfinished ones and folders left empty go. Can take a moment.
    pub fn stop(&self) {
        if self.stopped.swap(true, Relaxed) { return }
        let (hands, spots, mut made) = {
            let mut t = hold(&self.t);
            t.dead = true; self.bell.notify_all();
            while !t.busy.is_empty() { t = self.bell.wait(t).unwrap_or_else(|e| e.into_inner()) }
            t.known.clear();
            t.macs.clear();
            (std::mem::take(&mut t.hands), std::mem::take(&mut t.spots), std::mem::take(&mut t.made))
        };
        drop(hands);
        for s in spots { if let Spot::Part(p) = s { let _ = self.root.remove_file(&p); } }
        if let Some(s) = &self.stage { s.close(&self.root) }
        made.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for p in made { let _ = self.root.remove_dir(&p); } // refuses unless empty
        self.root.let_go();
    }
}

impl Drop for DiskSink { fn drop(&mut self) { self.stop() } }

impl Sink for DiskSink {
    fn prepare(&self) -> Result<bool, Trouble> {
        {
            let t = hold(&self.t);
            if t.dead { return Err(Trouble::new(Kind::Stopped)) }
            if t.base.is_some() {
                let gone: Vec<(usize, PathBuf)> = t.spots.iter().enumerate().filter_map(|(k, s)| match s { Spot::Old(p, _) | Spot::Done(p, _) if self.len(k) > 0 => Some((k, p.clone())), _ => None }).collect();
                drop(t);
                // What those files look like now. What's in them is read and compared next.
                let now: Vec<_> = gone.into_iter().map(|(k, p)| { let s = self.root.meta(&p).ok().filter(|m| m.file && m.len == self.len(k)).map_or(Spot::Nowhere, |m| Spot::Old(p, seen(&m))); (k, s) }).collect();
                let mut t = hold(&self.t);
                let old: Vec<_> = now.into_iter().map(|(k, s)| { t.spots[k] = s; t.hands.forget(k) }).collect();
                let any = t.spots.iter().any(|s| !matches!(s, Spot::Nowhere));
                drop(t);
                drop(old);
                return Ok(any)
            }
        }
        if self.stage.is_some() { Stage::sweep(&self.root, &self.chosen) }
        let (base, spots) = match &self.top {
            None => (self.chosen.clone(), self.look(&self.chosen)),
            Some(top) => {
                let mut n = 1;
                loop {
                    let p = self.chosen.join(if n < 2 { top.clone() } else { format!("{top} ({n})") });
                    match self.root.meta(&p) {
                        Err(e) if e.kind() == ErrorKind::NotFound => break (p, None),
                        Err(_) => return Err(Trouble::new(Kind::CantWrite)),
                        Ok(m) if m.dir => {
                            if self.root.is_empty(&p) { break (p, None) }
                            if n <= 5 { if let Some(s) = self.look(&p) { break (p, Some(s)) } }
                        }
                        Ok(_) => {}
                    }
                    n += 1;
                    if n > 100_000 { return Err(Trouble::new(Kind::CantWrite)) }
                }
            }
        };
        let mut t = hold(&self.t);
        t.base = Some(base);
        let old = spots.is_some();
        if let (Some(s), false) = (spots, t.dead) { t.spots = s }
        Ok(old)
    }

    fn old(&self, i: u32) -> Option<Vec<u8>> { if i as u64 * PIECE as u64 >= self.real { return None } self.read(i, false) }

    fn begin(&self, have: &[u64], total: u64) -> Result<(), Trouble> {
        self.total.store(total.max(self.real), Relaxed);
        let mut bits = Bits::new(piece_count(total));
        for i in 0..piece_count(total) { if have.get(i as usize / 64).is_some_and(|w| w >> (i % 64) & 1 == 1) { bits.set(i); } }
        let mut ready = Vec::new();
        {
            let mut t = hold(&self.t);
            if t.dead { return Err(Trouble::new(Kind::Stopped)) }
            t.lost.clear();
            if self.stage.is_some() {
                // Whatever comes for these pieces now may not be what came before.
                t.turns.resize(piece_count(self.real) as usize, 0);
                for (i, n) in t.turns.iter_mut().enumerate() { if !bits.get(i as u32) { *n = n.wrapping_add(1) } }
            }
            for k in 0..self.rel.len() {
                let n = self.len(k);
                if n == 0 { if matches!(t.spots[k], Spot::Done(..)) { continue } t.left[k] = 0; ready.push(k); continue }
                let (a, b) = self.pieces(k);
                let left = (a..=b).filter(|&i| !bits.get(i)).count() as u32;
                let some = left < b - a + 1;
                t.left[k] = left;
                t.spots[k] = match std::mem::take(&mut t.spots[k]) {
                    s @ Spot::Done(..) if left == 0 => s,
                    Spot::Done(p, s) | Spot::Old(p, s) => Spot::Old(p, s), // compared with what arrives, never written to
                    Spot::OldPart(p) if some => Spot::Part(p),
                    s @ Spot::Part(_) => s,
                    _ => Spot::Nowhere, // nothing in it is what we want: it stays as it is, and we use another name
                };
                if left == 0 && !matches!(t.spots[k], Spot::Done(..)) { ready.push(k) }
            }
            t.counted = bits;
            t.unfinished = t.spots.iter().filter(|s| !matches!(s, Spot::Done(..))).count();
        }
        for k in ready { self.finish(k)? }
        Ok(())
    }

    fn write(&self, i: u32, buf: &[u8]) -> Result<(), Trouble> {
        let start = i as u64 * PIECE as u64;
        let list = spans(&self.ends, start, start + buf.len() as u64);
        for s in &list {
            let data = &buf[s.start..s.end];
            let Some(g) = self.writable(i, s, data)? else { continue };
            let done = match (g.turn, &self.stage) {
                (Some(turn), Some(stage)) => {
                    let mut b = data.to_vec();
                    stage.turn(i, turn, s.start, &mut b);
                    let tag = stage.mac(s.file, i, turn, s.start, &b);
                    let r = write_at(&g.f, &b, s.from);
                    if r.is_ok() { hold(&self.t).macs.insert((s.file, i), tag); }
                    r
                }
                _ => write_at(&g.f, data, s.from),
            };
            done.map_err(|e| trouble(&e, s.file))?
        }
        // Counted once per piece, however often it has to be written after trouble.
        let done: Vec<usize> = {
            let mut t = hold(&self.t);
            if t.dead { return Err(Trouble::new(Kind::Stopped)) }
            let first = t.counted.set(i);
            list.iter().filter(|s| { if first { t.left[s.file] = t.left[s.file].saturating_sub(1) } t.left[s.file] == 0 && !matches!(t.spots[s.file], Spot::Done(..)) }).map(|s| s.file).collect()
        };
        for k in done { self.finish(k)? }
        Ok(())
    }
}

/// Passing on what has arrived so far.
impl Shelf for DiskSink {
    fn count(&self) -> u32 { piece_count(self.total.load(Relaxed)) }
    fn load(&self, i: u32) -> Result<Option<Vec<u8>>, Trouble> { if !hold(&self.t).counted.get(i) { return Ok(None) } Ok(self.read(i, true)) }
}
