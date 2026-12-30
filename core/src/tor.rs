//! Tor, for the hello through a tracker (or a relay): whoever runs it doesn't get to see from which address it came. The files don't go
//! this way. If Tor is running here already it's used, otherwise the one inside this program is, which is the Tor Project's own (Arti).
//! It keeps what it learned about the Tor network in a folder with a random name, which goes when the last room that needs it does.
use crate::socket::Place;
use arti_client::{DataStream, TorClient, config::TorClientConfigBuilder};
use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;
use tokio::runtime::Runtime;
use tor_rtcompat::PreferredRuntime;

const PATIENCE: Duration = Duration::from_secs(30); // finding a way can take a while
const FIRST: Duration = Duration::from_secs(120); // getting to know the network
const NAME: &str = "filehole-tor-";

#[derive(Clone)]
pub enum Tor { /// Listening at this address on this computer.
    Near(SocketAddr), Inside(Arc<Inside>) }
impl PartialEq for Tor { fn eq(&self, o: &Tor) -> bool { match (self, o) { (Tor::Near(a), Tor::Near(b)) => a == b, (Tor::Inside(a), Tor::Inside(b)) => Arc::ptr_eq(a, b), _ => false } } }
impl Eq for Tor {}

/// One for the whole program, for as long as anyone needs it.
static ONE: Mutex<Weak<Inside>> = Mutex::new(Weak::new());

impl Tor {
    /// Takes a while the first time. FILEHOLE_TOR=address names a Tor to use, and then there's no other.
    pub fn get() -> Result<Tor, String> {
        if let Ok(t) = std::env::var("FILEHOLE_TOR") { return t.parse().ok().filter(answers).map(Tor::Near).ok_or("Tor isn’t running at the address in FILEHOLE_TOR.".into()) }
        // Tor itself, or as part of an open Tor Browser.
        if let Some(a) = [9050, 9150].map(|p| SocketAddr::from((Ipv4Addr::LOCALHOST, p))).into_iter().find(answers) { return Ok(Tor::Near(a)) }
        let mut one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = one.upgrade().filter(|t| t.live().is_some()) { return Ok(Tor::Inside(t)) }
        let t = Arc::new(Inside::start(&std::env::temp_dir())?);
        *one = Arc::downgrade(&t);
        Ok(Tor::Inside(t))
    }

    /// For as long as a room needs it. When the last of these goes Tor stops, whoever else still has a line.
    pub fn stay(&self) -> Stay { Stay(match self { Tor::Inside(t) => { t.rooms.fetch_add(1, SeqCst); Some(t.clone()) } _ => None }) }

    /// A line to there. Every one takes a way of its own, so they can't be told to be the same person's.
    pub(crate) fn line(&self, place: &Place) -> Option<TcpStream> { match self { Tor::Near(a) => near(*a, place), Tor::Inside(t) => t.line(&place.host, place.port) } }
}

fn answers(a: &SocketAddr) -> bool {
    let Ok(mut s) = TcpStream::connect_timeout(a, Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(1)));
    let mut b = [0; 2];
    s.write_all(&[5, 1, 2]).is_ok() && s.read_exact(&mut b).is_ok() && b == [5, 2]
}

/// SOCKS, with a name and password of its own, which makes Tor take another way for each. It finds the address too, so nobody nearby sees the name.
fn near(tor: SocketAddr, place: &Place) -> Option<TcpStream> {
    let mut s = TcpStream::connect_timeout(&tor, PATIENCE / 6).ok()?;
    s.set_read_timeout(Some(PATIENCE)).ok()?;
    s.set_write_timeout(Some(PATIENCE / 3)).ok()?;
    let _ = s.set_nodelay(true);
    let (mut two, name) = ([0; 2], crate::crypto::new_id());
    s.write_all(&[5, 1, 2]).ok()?;
    s.read_exact(&mut two).ok()?;
    if two != [5, 2] { return None }
    let n = name.len() as u8;
    s.write_all(&[&[1, n], name.as_bytes(), &[n], name.as_bytes()].concat()).ok()?;
    s.read_exact(&mut two).ok()?;
    if two[1] != 0 { return None }
    s.write_all(&[&[5, 1, 0, 3, u8::try_from(place.host.len()).ok()?], place.host.as_bytes(), &place.port.to_be_bytes()].concat()).ok()?;
    let mut head = [0; 5];
    s.read_exact(&mut head).ok()?;
    if head[1] != 0 { return None }
    let rest = match head[3] { 1 => 5, 3 => head[4] as usize + 2, 4 => 17, _ => return None };
    s.read_exact(&mut vec![0; rest]).ok()?;
    s.set_read_timeout(Some(PATIENCE / 3)).ok()?;
    Some(s)
}

pub struct Stay(Option<Arc<Inside>>);
impl Drop for Stay { fn drop(&mut self) { if let Some(t) = self.0.take().filter(|t| t.rooms.fetch_sub(1, SeqCst) == 1) { t.stop() } } }

struct Live { client: Arc<TorClient<PreferredRuntime>>, rt: Runtime, home: Home }
pub struct Inside { live: Mutex<Option<Live>>, rooms: AtomicUsize }

/// For the end of the program: whatever still runs stops, and nothing of it stays on the disk.
pub fn finish() {
    if let Some(t) = ONE.try_lock().ok().and_then(|o| o.upgrade()) { t.stop() }
    let left: Vec<PathBuf> = HOMES.lock().map(|mut h| h.drain(..).collect()).unwrap_or_default();
    for d in left { clear(&d) }
}
/// The folders of this program.
static HOMES: Mutex<Vec<PathBuf>> = Mutex::new(vec![]);
fn clear(d: &Path) { for _ in 0..20 { if std::fs::remove_dir_all(d).is_ok() || !d.exists() { return } std::thread::sleep(Duration::from_millis(50)) } }

impl Inside {
    fn start(at: &Path) -> Result<Inside, String> {
        const NO: &str = "Tor couldn’t be started. ";
        sweep(at);
        let home = Home::new(at).map_err(|_| format!("{NO}There’s no room for its files."))?;
        // Its own connections use the same crypto library as ours.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("tor").enable_all().build().map_err(|_| NO)?;
        let mut c = TorClientConfigBuilder::from_directories(home.dir.join("state"), home.dir.join("cache"));
        c.storage().permissions().dangerously_trust_everyone(); // that's about who else could write there. We've just made it, for us alone
        let c = c.build().map_err(|_| NO)?;
        let client = rt.block_on(async { tokio::time::timeout(FIRST, TorClient::create_bootstrapped(c)).await });
        match client {
            Ok(Ok(client)) => Ok(Inside { live: Mutex::new(Some(Live { client, rt, home })), rooms: AtomicUsize::new(0) }),
            _ => { rt.shutdown_timeout(Duration::from_secs(1)); Err(format!("{NO}This network may be blocking it. Try again, or turn it off and find each other without it.")) }
        }
    }

    /// Our end is an ordinary socket on this computer, with Tor's stream behind it. Nobody else gets in between: only we know the number.
    fn line(&self, host: &str, port: u16) -> Option<TcpStream> {
        let (client, rt) = self.live().as_ref().map(|l| (l.client.isolated_client(), l.rt.handle().clone()))?;
        let to = (host.to_string(), port);
        // If Tor stops meanwhile, so does this.
        let (tx, rx) = std::sync::mpsc::channel();
        rt.spawn(async move { if let Ok(Ok(s)) = tokio::time::timeout(PATIENCE, client.connect(to)).await { let _ = tx.send(s); } });
        let far: DataStream = rx.recv().ok()?;
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let ours = TcpStream::connect(l.local_addr().ok()?).ok()?;
        let me = ours.local_addr().ok()?;
        let theirs = (0..8).find_map(|_| l.accept().ok().filter(|c| c.1 == me))?.0;
        for s in [&ours, &theirs] { let _ = s.set_nodelay(true); }
        ours.set_read_timeout(Some(PATIENCE / 3)).ok()?;
        ours.set_write_timeout(Some(PATIENCE / 3)).ok()?;
        theirs.set_nonblocking(true).ok()?;
        rt.spawn(async move {
            let (Ok(mut near), mut far) = (tokio::net::TcpStream::from_std(theirs), far) else { return };
            let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
        });
        Some(ours)
    }
}
impl Inside {
    fn live(&self) -> MutexGuard<'_, Option<Live>> { self.live.lock().unwrap_or_else(|e| e.into_inner()) }
    fn stop(&self) {
        let Some(Live { client, rt, home }) = self.live().take() else { return };
        drop(client);
        rt.shutdown_timeout(Duration::from_millis(700));
        drop(home);
    }
}
impl Drop for Inside { fn drop(&mut self) { self.stop() } }

/// Its folder. Whoever has the lock is using it.
struct Home { dir: PathBuf, lock: Option<File> }
impl Home {
    fn new(at: &Path) -> std::io::Result<Home> {
        let dir = at.join(format!("{NAME}{}", crate::crypto::new_id()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&dir)?;
        if let Ok(mut h) = HOMES.lock() { h.push(dir.clone()) }
        let lock = File::create(dir.join("lock"))?;
        let _ = lock.try_lock();
        Ok(Home { dir, lock: Some(lock) })
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        self.lock = None; // Windows keeps a file that's open
        clear(&self.dir);
        if let Ok(mut h) = HOMES.lock() { h.retain(|d| *d != self.dir) }
    }
}
/// What a crash left behind.
pub(crate) fn sweep(at: &Path) {
    for d in std::fs::read_dir(at).into_iter().flatten().flatten().filter(|d| d.file_name().to_str().is_some_and(|n| n.starts_with(NAME)) && d.file_type().is_ok_and(|t| t.is_dir())) {
        let free = match File::open(d.path().join("lock")) { Ok(f) => !matches!(f.try_lock(), Err(TryLockError::WouldBlock)), Err(_) => true };
        if free { let _ = std::fs::remove_dir_all(d.path()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_folder_goes_and_others_stay() {
        let at = std::env::temp_dir().join(format!("tor-test-{}", crate::crypto::new_id()));
        std::fs::create_dir(&at).unwrap();
        let (one, two) = (Home::new(&at).unwrap(), Home::new(&at).unwrap());
        std::fs::create_dir(at.join(format!("{NAME}crashed"))).unwrap();
        std::fs::write(at.join(format!("{NAME}crashed/lock")), "").unwrap();
        std::fs::create_dir(at.join("someone else's")).unwrap();
        std::fs::write(one.dir.join("cache"), "x").unwrap();
        sweep(&at);
        assert!(one.dir.exists() && two.dir.exists() && !at.join(format!("{NAME}crashed")).exists());
        drop(one); drop(two);
        assert_eq!(std::fs::read_dir(&at).unwrap().count(), 1);
        std::fs::remove_dir_all(&at).unwrap();
    }

    /// Needs the internet: `cargo test -p hole-core real_tor -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_tor() {
        let at = std::env::temp_dir().join(format!("tor-test-{}", crate::crypto::new_id()));
        std::fs::create_dir(&at).unwrap();
        let t = std::time::Instant::now();
        let tor = Tor::Inside(Arc::new(Inside::start(&at).unwrap()));
        println!("knows the network after {:?}", t.elapsed());
        for url in crate::door::trackers() {
            let t = std::time::Instant::now();
            let yes = crate::socket::reaches(&url, Some(tor.clone()));
            println!("{url}: {} after {:?}", if yes { "answers" } else { "no answer" }, t.elapsed());
        }
        let (one, two) = (tor.stay(), tor.stay());
        drop(one);
        assert_eq!(std::fs::read_dir(&at).unwrap().count(), 1, "someone still needs it");
        drop(two);
        assert_eq!(std::fs::read_dir(&at).unwrap().count(), 0, "nothing left behind, even with a line still open");
        assert!(!crate::socket::reaches("wss://tracker.webtorrent.dev/", Some(tor)));
        std::fs::remove_dir_all(&at).unwrap();
    }
}
