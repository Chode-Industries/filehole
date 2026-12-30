# The relay

You don't need this to use File Hole. Every room has its own relay inside the program of whoever opens it. Running one by itself is for people who want to hide their addresses from each other, or whose networks won't connect directly.

A person who opens a room and a person with its link both connect here, find each other, and then go direct whenever their networks allow it. When they can't, or when someone hides their address, the files go through here too, sealed.

Anyone can run one. The link says which relay a room is on, so the people you invite need to set nothing.

## What it can and can't see

| It sees | It can't see |
|---|---|
| The internet addresses that are in a room together, and when | Names, chat, file names, files |
| How many bytes pass through it | Who is who in the room |
| The room's name: random, new each time, and useless without the key | The room's key. It stays after the `#` in the link, which programs and browsers never send |

It keeps nothing on disk and writes no logs. Someone who takes over the server could still watch the left column from then on, stop messages, or turn people away. They can't read anything, and they can't pose as the host: links carry the host's fingerprint, and the four codes at the door catch the rest.

The proxy in front of it may write logs. Caddy doesn't unless told to. Your hosting company can always see which addresses connect to your server.

## Run one

You need a Linux server with a name that points to it, such as `relay.example.com`, with TCP 80 and 443 and UDP 3478 open.

    git clone https://github.com/Chode-Industries/filehole && cd filehole/relay
    RELAY_NAME=relay.example.com docker compose up -d --build

That's the relay with Caddy in front, which gets the https certificate and renews it. Open `https://relay.example.com` and you should see a short page about File Hole. Then:

    pump-wagon --relay https://relay.example.com

Without Docker: `cargo build --release -p hole-relay`, run `hole-relay --behind-proxy --stun 0.0.0.0:3478`, and point any https proxy that passes WebSockets on at `127.0.0.1:8787`. The proxy has to put the visitor's address last in `X-Forwarded-For`; Caddy and nginx's `$proxy_add_x_forwarded_for` both do. With another service in front of your proxy (Cloudflare, say), that address would be the service's and everyone would share one visitor's limits, so set the proxy up to pass on the real one.

Every file sent by someone who hides, or who can't connect directly, goes in and out of your server, so it uses twice its size in traffic. `--speed 20` keeps one room to 20 MB a second. `hole-relay --help` has the rest.

Restarting it doesn't end any rooms: everyone comes back by themselves within a few seconds, and those connected directly don't notice.

## Limits

| | |
|---|---|
| From one address (a whole /64 for IPv6) | 64 connections, 16 of them not proven yet, 16 rooms |
| In one room | 256 people let in, 64 at the door, 8 of those from one address |
| Someone at the door | can reach only the host, with 100 messages and 512 KB in all |
| Waiting for one person | 64 MB in all, 16 MB from any one other. Whoever goes over it for someone else is the one who's cut off |
| To prove you have the link | 10 seconds |

## What goes over the line

One WebSocket each, at `/r/NAME/ws`. `NAME` is the first 16 bytes of SHA-256(`file hole room|` + the host's 32-byte key), so nobody but the host can claim it. Bytes in JSON are base64url without padding.

1. The relay says `{"n": random, "relay": 1}`, with `"stun": port` if it answers STUN.
2. They answer `{"a": HMAC(door, "door|"+n)}`, where `door` = HMAC(room key, `relay door`). Someone who was let in before adds `"pass"`. The host adds `"h": HMAC(host key, "host|"+n)` and `"make": {"door", "token", "open", "passes"}`, which makes the room if the relay doesn't have it, and otherwise says who's in and whether the link is open.
3. The relay says `{"id", "peers", "host"}`, and after that `{"came": id}`, `{"gone": id}`, `{"host": id or 0}`. Someone at the door hears only of the host.
4. `{"to": id, "d": sealed}` arrives as `{"from": id, "d": sealed}`; `to: 0` is everyone who's in. In binary, the first four bytes are who it's for, and arrive as who it's from.
5. The host can say `{"cmd": "portal", "open": yes or no}`, `{"cmd": "let", "id", "pass"}`, `{"cmd": "drop", "pass"}` and `{"cmd": "quit"}`.

It hangs up with 4000 (the link is shut, or there's no such room), 4001 (the same host came in somewhere else), 4002 (the room is over), 4003 (no proof, or put out) or 4008 (too much, or too slow).

## Test it

    cargo test -p hole-relay
    cargo build -p hole-relay -p hole-core --example room --bin hole-relay && WAY=relay node core/tests/room.mjs
    ROOMS=2000 cargo test --release -p hole-relay -- --ignored --nocapture

The first is the relay by itself with people who behave badly, the second whole rooms of real programs meeting on it, the third thousands of rooms at once.
