<p align="center">
  <img src="docs/digging.gif" width="560" alt="He squats and smokes behind the wire, hops into the hole, and digs a pipe from yours to theirs. Your files go through it">
</p>

<h1 align="center">File Hole</h1>

<p align="center">You dig hole. Friend comes to hole. Files go through hole. Hole is gone.<br>There was never hole.<br><br>Free and open source, by <b>Chode Industries</b>.</p>

Hello, comrade. Sit. Not near window.

You want to give friend your recipe for bootleg vodka, and schematics for T-30. Is normal. But first you must give them to big company.

Big company has privacy page. Is Potemkin City Limit. Lovely sign, fresh paint, population zero. Walk behind sign, is secret police with clipboard. They inspect. They copy, for your convenience. They sell. Now AI knows how vodka is made, neighbour has tank, and babushka gets nothing.

I grew up with secret police. Ours at least wore coats. I made joke about coat, and got eleven years in gulag. Was good joke.

In gulag they teach you one thing, which is digging. So we made hole.

**No server. No account. No upload.** Room runs on device of person who opened it. Files go straight from one device to other, encrypted. When that person closes it, room is over for everyone. Ministry arrives, finds field. Very nice field.

<p align="center">
  <img src="docs/window.png" width="620" alt="The desktop window: he is digging a pipe to Comrade Turnip, with the people in the room beside him">
  &nbsp;
  <img src="docs/phone.png" width="200" alt="The Android app, getting a file">
</p>

## Get it

| | |
|---|---|
| **Windows** | `file-hole.exe`, the window. `pump-wagon.exe`, for a terminal |
| **Linux** | `file-hole-linux`, the window. `pump-wagon-linux`, for a terminal. Make them executable first: `chmod +x` |
| **Android 10 and up** | `File-Hole.apk` |
| **macOS** | [Build it yourself](#build-it) for now |

All on [releases page](../../releases), with checksums. Check them. Trust is for people who have not met people. `LICENCES.txt` there lists everything we built with, and who made it. We steal nothing. We have already seen that prison.

On computer there is nothing to install, is one file. Everybody needs a copy, and any of them can join any other.

## How to use hole

1. **Open it.** It makes up a name for you and for each person you invite. Everyone is some kind of comrade. Today you are Comrade Cabbage-Soup. You were always Comrade Cabbage-Soup.
2. **Send each person their link.** Works for one person, one time. They copy it and press **Paste**. It is not web link, on purpose: web link goes past somebody's website first, and somebody writes down that it did
3. **They knock.** They read you the code on their screen, and you pick it out of four. Wrong pick, they stay outside. Is like password at door of basement, but nobody must own basement.
4. **Send files or folders.** Drop them on window, or press button. Other person chooses where they are saved.
5. **Close it.** Go home by different street.

## Everything it does

### Moving goods

- **Files and whole folders**, up to 20 TB at a time, to one person or several. If you have 20 TB, I do not ask. This is point of program
- **Nothing is saved until they say yes.** First they see name, size and your note
- **Every piece is inspected** on arrival, 16 KB at a time, against proof from sender. Damaged or fake piece is thrown away and asked for again. No bribes
- **More people, more speed.** When several get same thing, they pass on pieces they already have. Finally, collective that works
- **It carries on.** If comrade falls out of window half way, what arrived is kept, and it continues when he is back, or when someone else has the rest. Always he was standing near window
- **Pause, stop, and speed limit.** In gulag was only one speed, and man with whistle
- **Ask for a file.** Say what you would like. They can send it or say no. Nobody writes down that you asked
- **Chat** in the room, never saved
- **Close when done.** One switch, and it closes by itself when everything has arrived. Person who opened room stays until nobody needs them any more

### Who gets in

- **A link for each person.** Used once, it is used up. Make a new one and old one is dead
- **A code at the door**, two words and a number. Both sides lock in their part before either is shown, so man in the middle cannot steer it to match. You pick from four, so you must really listen
- **Shut the portal** and nobody new can knock. Take someone off list and they are out. In gulag was other way: you are on list, you are in
- **Made-up names**, so nobody has to use real one

### Keeping it from neighbours

- **Encrypted between people in the room.** Direct connections are QUIC with TLS 1.3, and key exchange is X25519 with ML-KEM-768, meant to hold up against future quantum computers too. Everyone gets new keys in every room
- **Locked until it is whole.** Unfinished file sits on disk without its name, encrypted with key that is only in memory. After a crash or power cut, nobody can read what is left. For very big files you can choose to save straight into the folder instead, so a crash does not start them over
- **Hide the real size.** Rounds every transfer up to a common size, about 3% more usually and 12% at most. All coats have same bulge
- **Find each other through Tor.** Tracker that introduces you does not see your address. Tor is already inside, nothing to install, only starting takes up to a minute. It is just for hello: files still go straight across, at full speed
- **Hide your address from the others.** Everything goes through a relay that somebody runs, and it cannot read any of it. Best kind of courier
- **Stealth.** One switch, on the computer: hidden address, made-up names only, padded sizes, no sound, no skins, empty window title. Esc twice blanks the screen, for when supervisor walks past
- **Careful with names.** Files cannot land outside folder you chose, whatever they are called, and names that are dangerous on Windows, Mac or Linux are made safe
- **Nothing left behind.** No logs, no history and no settings, except skins you have starred. In gulag, logs was whole job. Never again logs

### The window

- Man with shovel is gas cap of Lada. Lada is gone. He does not talk about it, and you cannot prove it, because of balaclava. Balaclava is from grandmother, so has pompom. When there is nothing to dig, he squats in yard and smokes. When you send file, he hops in hole and digs pipe to whoever is getting it, and how far he has dug is how much has gone across. He learned in gulag. There he was also not paid, but here he likes it. Tracksuit has two stripes. Three stripes is lawyer
- Drag and drop, and your system's own windows for choosing files
- **Hardened Winamp skin parser.** Yes. Really. Wears classic Winamp skins (`.wsz`), and the buttons work: play, pause, stop, eject, and volume slider is the speed limit. Star your favourites. But skin is zip file from stranger on internet, and in my country we know about gifts. So every size is limited and checked before it is opened, every picture is inspected, and nothing in a skin can run. Other programs protect your bank. We protect you from 1998
- A llama hums when someone is at the door. Do not shoot llama. Llama is ours

### Pump Wagon, for terminal

- Same rooms, in a terminal, with keyboard
- Two looks: a quiet one, and a swamp at night where your files travel through hoses of a pump wagon. `g` switches
- Themes, 16 to 16 million colours, and it works over SSH
- **Needs terminal. Any terminal.** PowerShell is fine, if you like blue room with no chairs. Comrade Amery makes better one, [Pirogue](https://github.com/swamp-soft/pirogue): tabs, colours, and it leaves your own shell alone. In gulag, terminal was where train stopped

<p align="center">
  <img src="docs/pirogue.png" width="760" alt="Pump Wagon's quiet look, running inside Pirogue on Windows, with invented people and files">
</p>

### The Android app

- Open or join a room, send files or a folder, and what arrives goes to Downloads
- Keeps the room going with the screen off. Lights out, work continues. Is familiar
- **No screenshots.** Android refuses them in whole app, and recent apps shows nothing. Man with second phone is still problem
- Tap or share a link to join. It asks for no access to your files, contacts or location. Imagine, an app that does not ask

## How two devices find each other

1. Opening a room starts it inside your own program.
2. Both programs go to a public torrent tracker (`tracker.webtorrent.dev` and `open.ftorrent.com`, and two more if neither answers) under a random number that only the link gives away. Tracker is park bench. It passes on one sealed note each way, with the addresses in it.
3. They ask a STUN server what their address looks like from outside (Nextcloud's first; sipgate's, Cloudflare's or Google's if it does not answer), open the way through both routers, and connect directly. Bench is out of it from then on. If that has not worked after six seconds, each asks its own router to let one port through (UPnP), and closes it again when the room ends. `FILEHOLE_NO_ROUTER=1` turns that off.
4. When whoever opened the room closes it, it is over. If they drop out, it ends after a minute, or once what the others are still sending each other has arrived.

## What is in the file they keep on you

This part is serious. Every program says "private". Ask it: private from who?

| | Learns | Never learns |
|---|---|---|
| **The tracker** | Both internet addresses, a random number that's new for each room, and when. With Tor, not the addresses | Names, files, chat, keys |
| **The STUN server** | That an address asked. Tor can't carry this question, so that's so with Tor too | What for |
| **Someone at the door with the link** | The address of the person who opened the room | Who else is in it, and what's in it |
| **The others in the room** | Your address, unless you hide it | |
| **A relay**, if you use one | The addresses in a room, when, and how much goes through | Names, files, chat, keys |
| **Your internet provider** | That you're connected to someone, and roughly how much moves. With Tor, also that you use Tor | What it is |

## What it cannot do

Man who says his hole has no problems is selling hole.

- Two very strict networks can't always connect directly, and there's nobody in between to fall back on. Then use a relay: `pump-wagon --relay https://...`, or under Privacy in the window and the app. Anyone can run one: [relay/README.md](relay/README.md)
- It can't protect you from the people you let in. They can keep what you send, and say who sent it. Informant is never stranger. Is always cousin
- It doesn't check files for viruses. Only take files from people you trust
- On Android, a file needs twice its size in free space while it's being saved
- There's no iPhone app

## Build it

    cargo build --release -p file-hole      # the window
    cargo build --release -p pump-wagon     # the terminal
    cargo build --release -p hole-relay     # a relay
    phone/build.sh                          # the Android app

Needs [Rust](https://rustup.rs), a C compiler and CMake. The top of `phone/build.sh` says what else the app needs. It doesn't use Google's SDK. `python3 licences.py FILE` writes down the licences of everything built in.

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

Found a hole in hole? Do not write it on wall. Use **Report a vulnerability** under this repo's Security tab. For anything else, open an issue.

## Use it at your own risk

This part is lawyer. Lawyer has no jokes.

File Hole comes as it is, with no warranty of any kind. Nobody who made it is responsible for what you send or receive with it, or for lost files, leaked data, or any other damage. You're responsible for having the right to share what you share, and for following the law where you are. Don't bet anyone's safety on it. The full terms are in `LICENSE-MIT` and `LICENSE-APACHE`.

MIT or Apache 2.0, whichever you like.

<p align="center"><b>Glory to File Hole.</b></p>
