//! Where files wait until they're whole, and the one way to touch anything in the folder somebody chose.
//!
//! Unfinished files are kept under numbers instead of names, encrypted with a key that's only in memory: after a crash or a power cut,
//! what's left on the disk can't be read by anyone, us included. One big container would have to be copied out at the end; this
//! turns each file back in place, so nobody needs room for two copies.
use aes::cipher::{KeyIvInit, StreamCipher, StreamCipherSeek};
use cap_std::fs::{Dir, File as CapFile, OpenOptions};
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use zeroize::Zeroizing;

/// The chosen folder, held open. Everything goes through it, step by step, so a folder in it that's swapped for a link while we're at it
/// can't lead anywhere outside. Paths go in whole, as people see them.
pub struct Root { at: PathBuf, dir: Mutex<Option<Arc<Dir>>> }

pub struct Meta { pub file: bool, pub dir: bool, pub len: u64, pub when: Option<SystemTime> }

impl Root {
    pub fn new(at: &Path) -> Root { Root { at: at.to_path_buf(), dir: Mutex::new(None) } }

    fn dir(&self) -> io::Result<Arc<Dir>> {
        let mut d = self.dir.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = d.as_ref() { return Ok(d.clone()) }
        let new = Arc::new(Dir::open_ambient_dir(&self.at, cap_std::ambient_authority())?);
        *d = Some(new.clone());
        Ok(new)
    }
    /// Lets go of the folder, so it can be deleted or unplugged. The next one to need it opens it again.
    pub fn let_go(&self) { if let Ok(mut d) = self.dir.lock() { *d = None } }
    /// Makes the chosen folder itself if it isn't there.
    pub fn make(&self) -> io::Result<()> { if !self.at.is_dir() { std::fs::create_dir_all(&self.at)?; self.let_go() } self.dir().map(|_| ()) }

    fn rel<'a>(&self, p: &'a Path) -> io::Result<&'a Path> { p.strip_prefix(&self.at).ok().filter(|r| !r.as_os_str().is_empty()).ok_or(ErrorKind::InvalidInput.into()) }

    /// Of the thing itself, not of what a link points to.
    pub fn meta(&self, p: &Path) -> io::Result<Meta> {
        let m = self.dir()?.symlink_metadata(self.rel(p)?)?;
        Ok(Meta { file: m.is_file(), dir: m.is_dir(), len: m.len(), when: m.modified().ok().map(|t| t.into_std()) })
    }
    fn with(&self, p: &Path, o: &OpenOptions) -> io::Result<File> { Ok(CapFile::into_std(self.dir()?.open_with(self.rel(p)?, o)?)) }
    /// Only a real file. A link in its place isn't one.
    fn real(&self, p: &Path) -> io::Result<()> { if self.meta(p)?.file { Ok(()) } else { Err(ErrorKind::InvalidInput.into()) } }
    pub fn read(&self, p: &Path) -> io::Result<File> { self.real(p)?; self.with(p, OpenOptions::new().read(true)) }
    pub fn write(&self, p: &Path) -> io::Result<File> { self.real(p)?; self.with(p, OpenOptions::new().read(true).write(true)) }
    /// Never one that exists.
    pub fn create(&self, p: &Path) -> io::Result<File> { self.with(p, OpenOptions::new().read(true).write(true).create_new(true)) }
    pub fn create_dir(&self, p: &Path) -> io::Result<()> { self.dir()?.create_dir(self.rel(p)?) }
    pub fn rename(&self, from: &Path, to: &Path) -> io::Result<()> { let d = self.dir()?; d.rename(self.rel(from)?, &d, self.rel(to)?) }
    pub fn remove_file(&self, p: &Path) -> io::Result<()> { self.dir()?.remove_file(self.rel(p)?) }
    /// Refuses unless it's empty.
    pub fn remove_dir(&self, p: &Path) -> io::Result<()> { self.dir()?.remove_dir(self.rel(p)?) }
    pub fn list(&self, p: &Path) -> io::Result<Vec<String>> {
        let d = self.dir()?;
        let l = match self.rel(p) { Ok(r) => d.read_dir(r)?, Err(_) => d.entries()? };
        l.map(|e| Ok(e?.file_name().to_string_lossy().into_owned())).collect()
    }
    pub fn is_empty(&self, p: &Path) -> bool { self.rel(p).and_then(|r| self.dir()?.read_dir(r)).is_ok_and(|mut l| l.next().is_none()) }
}

const NAME: &str = "filehole-";
const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
fn ours(name: &str) -> bool { name.strip_prefix(NAME).is_some_and(|n| n.len() == 12 && n.bytes().all(|b| LETTERS.contains(&b))) }

/// The folder with the unfinished files. The lock on a file in it says that someone is still using it.
struct Room { dir: PathBuf, lock: File }

/// Unfinished files under numbers, and the key to them.
pub struct Stage { key: Zeroizing<[u8; 32]>, mac_key: Zeroizing<[u8; 32]>, room: Mutex<Option<Room>> }

impl Default for Stage {
    fn default() -> Stage {
        let key = Zeroizing::new(crate::crypto::random());
        let mac_key = Zeroizing::new(blake3::derive_key("file hole stage mac v1", &*key));
        Stage { key, mac_key, room: Mutex::new(None) }
    }
}

impl Stage {
    /// A new file in it for file number k. The folder is made if it isn't there.
    pub fn create(&self, root: &Root, at: &Path, k: usize) -> io::Result<(PathBuf, File)> {
        let mut r = self.room.lock().unwrap_or_else(|e| e.into_inner());
        for again in [true, false] {
            if r.is_none() { *r = Some(Room::new(root, at)?) }
            let Some(dir) = r.as_ref().map(|r| r.dir.clone()) else { break };
            for n in 0..1000 {
                let p = dir.join(format!("{k}-{n}"));
                match root.create(&p) {
                    Ok(f) => return Ok((p, f)),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                    // Somebody deleted it: make another, once.
                    Err(e) if e.kind() == ErrorKind::NotFound && again => { *r = None; break }
                    Err(e) => return Err(e),
                }
            }
        }
        Err(ErrorKind::NotFound.into())
    }

    /// Takes the folder away. Files still in it keep it there.
    pub fn close(&self, root: &Root) {
        let Some(r) = self.room.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        drop(r.lock); // Windows doesn't delete what's open
        let _ = root.remove_file(&r.dir.join("lock"));
        let _ = root.remove_dir(&r.dir);
    }

    /// Turns bytes of piece i, from `from` on, into what goes on the disk, or back. `turn` says how often this piece has been begun, so
    /// that no two different contents ever go under the same stretch of key.
    pub fn turn(&self, i: u32, turn: u16, from: usize, b: &mut [u8]) {
        let mut iv = [0u8; 16];
        iv[..4].copy_from_slice(&i.to_be_bytes());
        iv[4..6].copy_from_slice(&turn.to_be_bytes());
        let mut c = ctr::Ctr64BE::<aes::Aes256>::new((&*self.key).into(), &iv.into());
        c.seek(from as u64);
        c.apply_keystream(b);
    }

    /// Keyed BLAKE3 authentication tag over staged ciphertext, bound to file, piece, turn and byte offset.
    pub fn mac(&self, file: usize, i: u32, turn: u16, from: usize, ciphertext: &[u8]) -> [u8; 32] {
        let mut h = blake3::Hasher::new_keyed(&self.mac_key);
        h.update(&(file as u64).to_be_bytes());
        h.update(&i.to_be_bytes());
        h.update(&turn.to_be_bytes());
        h.update(&(from as u64).to_be_bytes());
        h.update(&(ciphertext.len() as u64).to_be_bytes());
        h.update(ciphertext);
        *h.finalize().as_bytes()
    }

    /// Constant-time verification of a staged span's authentication tag.
    pub fn verify_mac(&self, expected: &[u8; 32], file: usize, i: u32, turn: u16, from: usize, ciphertext: &[u8]) -> bool {
        let actual = self.mac(file, i, turn, from, ciphertext);
        crate::crypto::same(&actual, expected)
    }

    /// Clears away what others left behind in this folder when they crashed. Nobody can read it any more, so it only takes up room.
    pub fn sweep(root: &Root, at: &Path) {
        for name in root.list(at).unwrap_or_default().into_iter().filter(|n| ours(n)) {
            let dir = at.join(name);
            if !root.meta(&dir).is_ok_and(|m| m.dir) { continue }
            let (Ok(list), Ok(lock)) = (root.list(&dir), root.write(&dir.join("lock"))) else { continue };
            // Only what we would have put there, and only if nobody has it.
            if !list.iter().all(|n| n == "lock" || n.bytes().all(|b| b.is_ascii_digit() || b == b'-')) || lock.try_lock().is_err() { continue }
            for n in list.iter().filter(|n| *n != "lock") { let _ = root.remove_file(&dir.join(n)); }
            drop(lock);
            let _ = root.remove_file(&dir.join("lock"));
            let _ = root.remove_dir(&dir);
        }
    }
}

impl Room {
    fn new(root: &Root, at: &Path) -> io::Result<Room> {
        for _ in 0..20 {
            let name: String = crate::crypto::random::<12>().iter().map(|b| LETTERS[*b as usize % 32] as char).collect();
            let dir = at.join(format!("{NAME}{name}"));
            match root.create_dir(&dir) { Err(e) if e.kind() == ErrorKind::AlreadyExists => continue, r => r? }
            let lock = root.create(&dir.join("lock"))?;
            // Where a disk has no locks nobody can tell that we're gone, so nobody will clear up after us either.
            let _ = lock.try_lock();
            return Ok(Room { dir, lock });
        }
        Err(ErrorKind::AlreadyExists.into())
    }
}
