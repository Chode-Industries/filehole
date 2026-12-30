//! The line between a screen and the room. A screen reads `Room` and sends `Do`; it never sees keys, addresses or sockets.
use std::path::PathBuf;
use std::sync::{mpsc::{Receiver, Sender}, Arc, Mutex};

pub type PersonId = String; // the page id from mesh.js, 12 characters
pub type LoadId = String;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Link { #[default] Shut, Opening, Open, Failed }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Route { #[default] None, Direct, Carried, Shared, DirectAndShared }

#[derive(Clone, Debug, Default)]
pub struct Person { pub id: Option<PersonId>, pub name: String, pub me: bool, pub host: bool, pub checked: bool, pub direct: bool, pub hides: bool, pub up: f64, pub down: f64, pub route: Route }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State { Offered, Asked, Checking, Moving, Paused, Waiting, Saving, Done, Refused, Stopped, Failed }

#[derive(Clone, Debug)]
pub struct LoadTo { pub name: String, pub state: State, pub done: u64, pub speed: f64 }

/// One thing being sent or received. `size` is the real size; padding is never counted here.
/// `files` holds at most the first 500, `count` says how many there really are.
#[derive(Clone, Debug)]
pub struct Load { pub id: LoadId, pub incoming: bool, pub name: String, pub from: String, pub to: Vec<LoadTo>, pub files: Vec<(String, u64)>, pub count: usize, pub size: u64, pub done: u64, pub speed: f64, pub left: Option<f64>, pub state: State, pub padded: bool, pub note: String, pub place: String, pub trouble: String }

#[derive(Clone, Debug)]
pub struct Line { pub who: String, pub me: bool, pub text: String }

#[derive(Clone, Debug)]
pub struct Knock { pub key: u64, pub name: String, /// Four, and only one is what they see. Nothing here says which: ask them.
    pub codes: [String; 4], pub listed: bool, pub taken: bool }

#[derive(Clone, Debug)]
pub struct Ask { pub id: String, pub who: String, pub note: String, pub mine: bool, pub refused: bool }

#[derive(Clone, Debug, Default)]
pub enum Stage { #[default] Connecting, /// Pick one of these names (listed, already here).
    PickName(Vec<(String, bool)>), /// At the door. Read this code to the person who invited you.
    AtTheDoor { name: String, code: String }, Inside, /// The room is over. Everything else in Room is empty by now.
    Over(String) }

/// A copy of everything there is to show. Cheap enough to take 30 times a second.
#[derive(Clone, Debug, Default)]
pub struct Room { pub stage: Stage, pub me: String, pub host: bool, pub people: Vec<Person>, pub loads: Vec<Load>, pub chat: Vec<Line>, pub knocks: Vec<Knock>, pub asks: Vec<Ask>, pub link: Link, pub link_error: String, pub stealth: bool, pub hiding: bool, pub padding: bool, pub checking: bool, /// Close by itself once everything has arrived, and the seconds left when it's about to.
    pub when_done: bool, pub closing: Option<u64>, pub all_direct: bool, pub up: f64, pub down: f64, pub limit: Option<u64>, pub notice: Option<(u64, String)> }

#[derive(Clone, Debug)]
pub enum Do {
    PickName(String), Send { paths: Vec<PathBuf>, to: Vec<String>, note: String }, /// `straight`: into the folder as it arrives, instead of encrypted until each file is whole.
    Accept { id: LoadId, folder: PathBuf, straight: bool }, Refuse(LoadId), Pause(LoadId, bool), Stop(LoadId),
    AskFor { from: String, note: String }, RefuseAsk(String), Say(String), Limit(Option<u64>), Padding(bool), /// Leave once everything we send and receive is done. `Event::AllDone` says when.
    WhenDone(bool), Hiding(bool), Stealth(bool),
    // Host only
    OpenLink, ShutLink, /// Who, and the code they read out. If it's not theirs, they're turned away.
    LetIn(u64, String), TurnAway(u64), AddPerson(String), Rename(String, String), Remove(String), Checking(bool), NewLinkFor(String), EndForEveryone,
    Leave,
}

/// Sounds and flashes, once each. Everything lasting is in `Room`.
#[derive(Clone, Debug)]
pub enum Event { SomeoneAtTheDoor, Arrived(LoadId), Offered(LoadId), Said, CameIn(String), Left(String), /// Gone without saying so: their connection broke.
    Fell(String), /// We've left because everything was done. The program can close.
    AllDone, Trouble(String) }

pub struct Handle { pub room: Arc<Mutex<Room>>, pub act: Sender<Do>, pub events: Receiver<Event> }

/// How to get in.
pub enum Start {
    /// `tor`: go to the trackers or the relay through Tor, or not at all.
    Join { link: String, hiding: bool, tor: bool },
    Host { me: String, people: Vec<String>, hiding: bool, stealth: bool, through: Through, tor: bool },
}
/// Where people meet the host: at the host's own computer, found through public torrent trackers; on a relay (its https address), or at a temporary address that the helper makes on this computer.
#[derive(Clone, Debug)]
pub enum Through { Here, Relay(String), Helper(Helper) }
/// The command that runs the Go part: this same program with a secret word, or a test build.
#[derive(Clone, Debug, Default)]
pub struct Helper { pub exe: PathBuf, pub args: Vec<String>, pub env: Vec<(String, String)> }

// Provided by lib.rs:
//   pub fn start(how: Start) -> Result<Handle, String>;
//   pub fn personal_link(handle: &Handle, name: &str) -> Option<String>;   // host: the full text link for one person, made on demand, never kept in Room
//   pub fn random_name(taken: &[String]) -> String;
