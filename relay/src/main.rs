use hole_relay::{run, Limits, Setup};
use std::process::ExitCode;

const HELP: &str = "\
hole-relay: where File Hole rooms meet. It passes sealed messages on and can't read them.

  --listen ADDRESS     where to listen (default 127.0.0.1:8787)
  --behind-proxy       the program in front, which does https, says who is asking in X-Forwarded-For.
                       Only with a proxy in front: without one, anyone could claim any address
  --stun ADDRESS       also tell people what their address looks like from outside, over UDP (such as 0.0.0.0:3478)
  --speed MB           most megabytes a second through one room (default: no limit)
  --rooms N            most rooms at once (default 20000)
  -h, --help   -V, --version

It keeps nothing on disk and writes no logs. People need https in front of it: see README.md.
";

fn setup() -> Result<Option<Setup>, String> {
    let mut s = Setup { listen: ([127, 0, 0, 1], 8787).into(), only: None, carried: None, behind_proxy: false, stun: None, limits: Limits::default() };
    let mut v = std::env::args().skip(1);
    while let Some(a) = v.next() {
        let mut next = || v.next().ok_or(format!("{a} needs something after it. See --help."));
        let bad = |_| format!("{a} can't be that. See --help.");
        match a.as_str() {
            "-h" | "--help" => { print!("{HELP}"); return Ok(None) }
            "-V" | "--version" => { println!("hole-relay {}", env!("CARGO_PKG_VERSION")); return Ok(None) }
            "--listen" => s.listen = next()?.parse().map_err(|_| bad(()))?,
            "--stun" => s.stun = Some(next()?.parse().map_err(|_| bad(()))?),
            "--behind-proxy" => s.behind_proxy = true,
            "--speed" => s.limits.speed = next()?.parse::<u64>().ok().filter(|n| (1..=100_000).contains(n)).ok_or_else(|| bad(()))? * 1_000_000,
            "--rooms" => s.limits.rooms = next()?.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(()))?,
            _ => return Err("There's no such option. See --help.".into()),
        }
    }
    Ok(Some(s))
}

fn main() -> ExitCode {
    let done = setup().and_then(|s| match s { None => Ok(()), Some(s) => run(s, &false.into(), |a, stun| {
        println!("Listening on {a}{}", stun.map_or(String::new(), |s| format!(", and for STUN on {s}")));
    }).map_err(|e| format!("It couldn't start or carry on: {e}")) });
    match done { Ok(()) => ExitCode::SUCCESS, Err(e) => { eprintln!("{e}"); ExitCode::FAILURE } }
}
