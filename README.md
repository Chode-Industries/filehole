<p align="center">
  <img src="docs/mark.svg" width="112" alt="">
</p>

<h1 align="center">File Hole</h1>

<p align="center">A room for passing files straight between devices. Someone opens it, sends a link, the files go across, and it's gone.<br>Free and open source, by <b>Chode Industries</b>.</p>

<p align="center">
  <img src="docs/window.png" width="640" alt="The desktop window: two transfers, the people in the room, and the chat">
  &nbsp;
  <img src="docs/phone.png" width="205" alt="The Android app: a file being offered">
</p>

There's no server, no account and no upload. The room runs on the device of whoever opened it, and the files go directly from one device to the other, encrypted. When that person closes it, the room is over for everyone.

| | Get it |
|---|---|
| **Windows** | `file-hole.exe`, the window. `pump-wagon.exe`, for a terminal |
| **Linux** | `file-hole-linux`, the window. `pump-wagon-linux`, for a terminal. Make them executable first: `chmod +x` |
| **Android 10 and up** | `File-Hole.apk` |
| **macOS** | [Build it yourself](#build-it) for now |

They're all on the [releases page](../../releases), with checksums. There's nothing to install on a computer: it's one file. Everybody needs a copy, and any of them can join any other.

## Use it

1. **Open a room.** It makes up a name for you and for each person you invite. Change them if you like.
2. **Send each person their link.** It works for one person, once.
3. **They knock.** They read you the code on their screen, and you pick it out of four. A wrong pick keeps them out.
4. **Send files or folders.** Drop them on the window, or press the button. The other person chooses where they're saved.
5. **Close it.** That's the end of the room.

## Everything it does

### Sending

- **Files and whole folders**, up to 20 TB at a time, to one person or several at once
- **Nothing's saved until they say yes.** They see the name, the size and your note first
- **Every piece is checked** on arrival, 16 KB at a time, against a proof from the sender. A damaged or faked piece is thrown away and asked for again
- **More people, more speed.** When several people get the same thing, they pass on the pieces they already have
- **It carries on.** If someone drops out half way, what arrived is kept, and it continues when they're back or when someone else has the rest
- **Pause, stop, and a speed limit**
- **Ask for a file.** Say what you'd like, and they can send it or say no
- **Chat** in the room, which is never saved
- **Close when done.** One switch, and it closes by itself once everything has arrived. The person who opened the room stays until nobody needs them any more

### Who gets in

- **A link for each person.** Used once, it's used up. Make a new one and the old one is dead
- **A code at the door**, two words and a number. Both sides lock in their part before either is shown, so someone in the middle can't steer it to match. You pick from four, so you really have to listen
- **Shut the link** and nobody new can knock. Take someone off the list and they're out
- **Made-up names**, so nobody has to use a real one

### Keeping it private

- **Encrypted between the people in the room.** Direct connections are QUIC with TLS 1.3, and the key exchange is X25519 with ML-KEM-768, meant to hold up against future quantum computers too. Everyone gets new keys in every room
- **Locked until it's whole.** An unfinished file sits on the disk without its name, encrypted with a key that's only in memory. After a crash or a power cut, nobody can read what's left. For very big files you can choose to save straight into the folder instead, so a crash doesn't start them over
- **Hide the real size.** Rounds every transfer up to a common size, about 3% more usually and 12% at most
- **Find each other through Tor.** The tracker that introduces you doesn't see your address. Needs Tor Browser open, or Orbot on Android. The files still go straight across
- **Hide your address from the others.** Everything goes through a relay that somebody runs, and it can't read any of it
- **Stealth.** One switch: hidden address, made-up names only, padded sizes, no sound, no skins, and an empty window title. Esc twice blanks the screen
- **Careful with names.** Files can't land outside the folder you chose, whatever they're called, and names that are dangerous on Windows, Mac or Linux are made safe
- **Nothing left behind.** No logs, no history and no settings, except skins you've starred

### The desktop window

- Drag and drop, and your system's own windows for choosing files
- **Skins.** Wears classic Winamp skins (`.wsz`), and the player's buttons work: play, pause, stop, eject, and the volume slider is the speed limit. Star your favourites. A skin can come from anybody, so the reader takes nothing on trust: every size is limited and checked first, and nothing in a skin can run
- A llama hums when someone's at the door

### Pump Wagon, the terminal version

- The same rooms, in a terminal, with the keyboard
- Two looks: a quiet one, and a swamp at night where your files travel through the hoses of a pump wagon. `g` switches
- Themes, 16 to 16 million colours, and it works over SSH

### The Android app

- Open or join a room, send files or a folder, and what arrives goes to Downloads
- Keeps the room going with the screen off
- Tap or share a link to join. It asks for no access to your files, contacts or location

## How two devices find each other

1. Opening a room starts it inside your own program.
2. Both programs go to a public torrent tracker (`tracker.webtorrent.dev` and `open.ftorrent.com`, and two more if neither answers) under a random number that only the link gives away. The tracker passes on one sealed note each way, with the addresses in it.
3. They ask a STUN server what their address looks like from outside (Nextcloud's first; sipgate's, Cloudflare's or Google's if it doesn't answer), open the way through both routers, and connect directly. The tracker is out of it from then on. If that hasn't worked after six seconds, each asks its own router to let one port through (UPnP), and closes it again when the room ends. `FILEHOLE_NO_ROUTER=1` turns that off.
4. When whoever opened the room closes it, it's over. If they drop out, it ends after a minute, or once what the others are still sending each other has arrived.

## Who learns what

| | Learns | Never learns |
|---|---|---|
| **The tracker** | Both internet addresses, a random number that's new for each room, and when. With Tor, not the addresses | Names, files, chat, keys |
| **The STUN server** | That an address asked. Tor can't carry this question, so that's so with Tor too | What for |
| **Someone at the door with the link** | The address of the person who opened the room | Who else is in it, and what's in it |
| **The others in the room** | Your address, unless you hide it | |
| **A relay**, if you use one | The addresses in a room, when, and how much goes through | Names, files, chat, keys |
| **Your internet provider** | That you're connected to someone, and roughly how much moves | What it is |

## What it can't do

- Two very strict networks can't always connect directly, and there's nobody in between to fall back on. Then use a relay: `pump-wagon --relay https://...`, or under Privacy in the window and the app. Anyone can run one: [relay/README.md](relay/README.md)
- It can't protect you from the people you let in. They can keep what you send, and say who sent it
- It doesn't check files for viruses. Only take files from people you trust
- On Android, a file needs twice its size in free space while it's being saved
- There's no iPhone app

## Build it

    cargo build --release -p file-hole      # the window
    cargo build --release -p pump-wagon     # the terminal
    cargo build --release -p hole-relay     # a relay
    phone/build.sh                          # the Android app

Needs [Rust](https://rustup.rs), a C compiler and CMake. The top of `phone/build.sh` says what else the app needs. It doesn't use Google's SDK.

| Folder | What's in it |
|---|---|
| `core/` | The room: finding each other, keys, the door, transfers, saving |
| `window/` | The desktop window |
| `wagon/` | Pump Wagon |
| `phone/` | The Android app, and the engine it runs |
| `relay/` | The relay |

## Test it

    cargo test
    cargo build -p hole-relay -p hole-core --example room --example tracker --bin hole-relay
    node core/tests/room.mjs && WAY=relay node core/tests/room.mjs

`phone/test/` has the app's own tests. Speeds, and what they were measured on, are in [SPEED.md](SPEED.md).

Found a hole in it? Use **Report a vulnerability** under this repo's Security tab. For anything else, open an issue.

## Who made it

File Hole was built twice, by two people, and this is the best of both.

**[Amery Martinat](https://github.com/AmeryMartinat)** is behind a huge part of it. His code, close to word for word:

- the proof that checks every 16 KB as it arrives (`core/src/bao.rs`)
- the guard for dangerous file names (`core/src/guard.rs`)
- the hardened skin reader (`window/src/skin/wsz.rs` and `policy.rs`)

And his designs, which the rest is built on: both sides locking in the door code before either is shown, picking it out of four, unfinished files that nobody can read after a crash, the small relay that can't see anything, and a direct QUIC connection instead of a browser's.

He also took the first version apart and found 15 serious problems in it. That's why this one exists.

## Use it at your own risk

File Hole comes as it is, with no warranty of any kind. Nobody who made it is responsible for what you send or receive with it, or for lost files, leaked data, or any other damage. You're responsible for having the right to share what you share, and for following the law where you are. This is an alpha: don't bet anyone's safety on it. The full terms are in `LICENSE-MIT` and `LICENSE-APACHE`.

MIT or Apache 2.0, whichever you like.
