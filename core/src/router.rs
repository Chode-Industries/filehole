//! Asking the router to let one port through, for when two networks won't connect any other way.
//!
//! Only then: most of the time it isn't needed, and nothing in anybody's router is touched. What it opens leads to one socket of this
//! program, which answers nobody who can't prove they have the link. It's taken back when the room ends, and if we crash the router
//! forgets it within the hour. FILEHOLE_NO_ROUTER=1 turns this off.
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

const LEASE: u32 = 3600; // seconds
const WAIT: Duration = Duration::from_secs(3);
const MOST: u64 = 200_000; // bytes of an answer
const EVERYONE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 1900);

/// One port that's let through. Dropping it closes it again.
pub struct Opening { at: SocketAddr, path: String, service: String, here: SocketAddrV4, pub outside: SocketAddrV4, pub renew: Instant }

/// Takes a few seconds, so not on a thread that matters. None: there's no such router, or it says no.
pub fn open(here: SocketAddrV4) -> Option<Opening> {
    if std::env::var_os("FILEHOLE_NO_ROUTER").is_some() || !here.ip().is_private() { return None }
    search(here, EVERYONE)
}

fn search(here: SocketAddrV4, to: SocketAddrV4) -> Option<Opening> {
    let s = UdpSocket::bind((*here.ip(), 0)).ok()?;
    let _ = s.set_multicast_ttl_v4(2);
    for v in [1, 2] {
        let _ = s.send_to(format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:{v}\r\n\r\n").as_bytes(), to);
    }
    let (t, mut b, mut asked) = (Instant::now(), [0; 2048], vec![]);
    while t.elapsed() < WAIT {
        s.set_read_timeout(Some((WAIT - t.elapsed().min(WAIT)).max(Duration::from_millis(10)))).ok()?;
        let (n, from) = match s.recv_from(&mut b) { Ok(x) => x, Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break, Err(_) => continue };
        let text = String::from_utf8_lossy(&b[..n]);
        let Some(url) = text.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.trim().eq_ignore_ascii_case("location")).map(|(_, v)| v.trim().to_string()) else { continue };
        // Only whoever answered. Anyone on the network could answer with the address of something else.
        let Some((at, path)) = place(&url).filter(|(a, _)| a.ip() == from.ip()) else { continue };
        if asked.contains(&at) { continue }
        asked.push(at);
        if let Some(o) = ask(here, at, &path) { return Some(o) }
    }
    None
}

/// "http://192.168.1.1:5000/root.xml", with a number for an address and nothing clever.
fn place(url: &str) -> Option<(SocketAddr, String)> {
    let rest = url.strip_prefix("http://")?;
    let (at, path) = rest.split_once('/').unwrap_or((rest, ""));
    let at: SocketAddr = at.parse().ok().or_else(|| Some(SocketAddr::new(at.parse::<IpAddr>().ok()?, 80)))?;
    let near = match at.ip() { IpAddr::V4(v) => v.is_private() || v.is_link_local() || v.is_loopback(), IpAddr::V6(_) => false };
    (near && path.len() < 500 && path.bytes().all(|b| b.is_ascii_graphic())).then(|| (at, format!("/{path}")))
}

fn http(at: SocketAddr, ask: &str) -> Option<(bool, String)> {
    let mut s = TcpStream::connect_timeout(&at, WAIT).ok()?;
    s.set_read_timeout(Some(WAIT)).ok()?;
    s.set_write_timeout(Some(WAIT)).ok()?;
    s.write_all(ask.as_bytes()).ok()?;
    let mut v = vec![];
    let _ = s.take(MOST).read_to_end(&mut v); // some don't hang up properly
    let text = String::from_utf8_lossy(&v).into_owned();
    Some((text.split(' ').nth(1) == Some("200"), text))
}

/// What's between <name> and </name>, first time.
fn inside<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let from = text.find(&format!("<{name}>"))? + name.len() + 2;
    Some(text[from..from + text[from..].find(&format!("</{name}>"))?].trim())
}

fn ask(here: SocketAddrV4, at: SocketAddr, path: &str) -> Option<Opening> {
    let (fine, text) = http(at, &format!("GET {path} HTTP/1.1\r\nHost: {at}\r\nConnection: close\r\n\r\n"))?;
    if !fine { return None }
    let (service, path) = text.split("<service>").skip(1).find_map(|s| {
        let kind = inside(s, "serviceType").filter(|k| ["WANIPConnection:1", "WANIPConnection:2", "WANPPPConnection:1"].iter().any(|w| *k == format!("urn:schemas-upnp-org:service:{w}")))?;
        let url = inside(s, "controlURL")?;
        // The same router, whatever the rest of the address says.
        let path = match place(url) { Some((a, p)) if a == at => p, Some(_) => return None, None if url.contains("://") => return None, None => format!("/{}", url.trim_start_matches('/')) };
        (path.len() < 500 && path.bytes().all(|b| b.is_ascii_graphic())).then(|| (kind.to_string(), path))
    })?;
    let mut o = Opening { at, path, service, here, outside: SocketAddrV4::new(*here.ip(), 0), renew: Instant::now() };
    let ip: Ipv4Addr = inside(&o.say("GetExternalIPAddress", "").ok()?, "NewExternalIPAddress")?.parse().ok()?;
    // Then there's another router behind this one, often the provider's, and opening this one leads nowhere.
    if !public(ip) { return None }
    let mut port = here.port();
    for _ in 0..4 {
        o.outside = SocketAddrV4::new(ip, port);
        match o.keep() {
            Ok(()) => return Some(o),
            Err(718) => port = 20_000 + u16::from_be_bytes(crate::crypto::random()) % 40_000, // somebody else has that one
            Err(_) => { o.renew = Instant::now(); o.outside.set_port(0); return None } // such as 725: it would only do it for good, and that's not wanted
        }
    }
    o.outside.set_port(0);
    None
}

fn public(ip: Ipv4Addr) -> bool { !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_broadcast() || ip.is_documentation() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64)) }

impl Opening {
    /// The router's answer, or its error number (0 if it didn't say).
    fn say(&self, what: &str, more: &str) -> Result<String, u16> {
        let body = format!("<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{what} xmlns:u=\"{0}\">{more}</u:{what}></s:Body></s:Envelope>", self.service);
        let (fine, text) = http(self.at, &format!("POST {} HTTP/1.1\r\nHost: {}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{}#{what}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", self.path, self.at, self.service, body.len())).ok_or(0u16)?;
        if fine { Ok(text) } else { Err(inside(&text, "errorCode").and_then(|c| c.parse().ok()).unwrap_or(0)) }
    }
    /// Asks for another hour.
    pub fn keep(&mut self) -> Result<(), u16> {
        self.say("AddPortMapping", &format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort><NewProtocol>UDP</NewProtocol><NewInternalPort>{}</NewInternalPort><NewInternalClient>{}</NewInternalClient><NewEnabled>1</NewEnabled><NewPortMappingDescription>p2p</NewPortMappingDescription><NewLeaseDuration>{LEASE}</NewLeaseDuration>", self.outside.port(), self.here.port(), self.here.ip()))?;
        self.renew = Instant::now() + Duration::from_secs(LEASE as u64 / 2);
        Ok(())
    }
}
impl Drop for Opening {
    fn drop(&mut self) {
        if self.outside.port() == 0 { return }
        let _ = self.say("DeletePortMapping", &format!("<NewRemoteHost></NewRemoteHost><NewExternalPort>{}</NewExternalPort><NewProtocol>UDP</NewProtocol>", self.outside.port()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A router that answers on this computer: `says` gives the status and body for each request.
    fn router(location: &'static str, says: impl Fn(&str) -> (u16, String) + Send + 'static) -> (SocketAddrV4, Arc<Mutex<Vec<String>>>) {
        let (u, l) = (UdpSocket::bind("127.0.0.1:0").unwrap(), TcpListener::bind("127.0.0.1:0").unwrap());
        let (SocketAddr::V4(at), web) = (u.local_addr().unwrap(), l.local_addr().unwrap()) else { panic!() };
        std::thread::spawn(move || { let mut b = [0; 2000]; while let Ok((_, from)) = u.recv_from(&mut b) { let url = if location.is_empty() { format!("http://{web}/root.xml") } else { location.into() }; let _ = u.send_to(format!("HTTP/1.1 200 OK\r\nLocation: {url}\r\n\r\n").as_bytes(), from); } });
        let heard = Arc::new(Mutex::new(vec![]));
        let h = heard.clone();
        std::thread::spawn(move || for s in l.incoming() {
            let mut s = s.unwrap();
            s.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
            let mut v = vec![]; let _ = s.read_to_end(&mut v);
            let t = String::from_utf8(v).unwrap();
            let (code, body) = says(&t);
            h.lock().unwrap().push(t);
            let _ = s.write_all(format!("HTTP/1.1 {code} X\r\n\r\n{body}").as_bytes());
        });
        (at, heard)
    }
    const ROOT: &str = "<root><service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType><controlURL>/no</controlURL></service><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/ctl</controlURL></service></root>";
    fn here() -> SocketAddrV4 { "127.0.0.1:40123".parse().unwrap() }

    #[test]
    fn opens_and_closes_again() {
        let taken = Mutex::new(true);
        let (at, heard) = router("", move |q| if q.starts_with("GET") { (200, ROOT.into()) } else if q.contains("GetExternal") { (200, "<NewExternalIPAddress>8.8.4.4</NewExternalIPAddress>".into()) } else if q.contains("AddPort") && std::mem::take(&mut *taken.lock().unwrap()) { (500, "<errorCode>718</errorCode>".into()) } else { (200, String::new()) });
        let mut o = search(here(), at).unwrap();
        assert!(o.outside.ip().to_string() == "8.8.4.4" && o.outside.port() != 40123 && o.outside.port() >= 20_000);
        o.keep().unwrap();
        let port = o.outside.port();
        drop(o);
        let h = heard.lock().unwrap();
        assert!(h.iter().all(|q| q.starts_with("GET /root.xml ") || q.starts_with("POST /ctl ")));
        assert!(h[2].contains("<NewInternalClient>127.0.0.1<") && h[2].contains("<NewLeaseDuration>3600<"));
        assert!(h.last().unwrap().contains("DeletePortMapping") && h.last().unwrap().contains(&format!("<NewExternalPort>{port}<")));
    }

    #[test]
    fn leaves_it_when_it_would_not_help() {
        // Another router behind it, one that only opens things for good, one that isn't one, and an answer that points elsewhere.
        for (ip, code, root) in [("100.64.1.1", 200, ROOT), ("192.168.0.2", 200, ROOT), ("8.8.4.4", 725, ROOT), ("8.8.4.4", 200, "<root>")] {
            let (at, heard) = router("", move |q| if q.starts_with("GET") { (200, root.into()) } else if q.contains("GetExternal") { (200, format!("<NewExternalIPAddress>{ip}</NewExternalIPAddress>")) } else if code == 200 { (200, String::new()) } else { (500, format!("<errorCode>{code}</errorCode>")) });
            assert!(search(here(), at).is_none(), "{ip} {code}");
            assert!(!heard.lock().unwrap().iter().any(|q| q.contains("DeletePort")));
        }
        for url in ["http://8.8.8.8/x", "http://example.com/x", "https://127.0.0.1/x", "http://192.168.7.7/x", "file:///etc/passwd"] { let (at, heard) = router(url, |_| (200, ROOT.into())); assert!(search(here(), at).is_none()); assert!(heard.lock().unwrap().is_empty()) }
    }
}
