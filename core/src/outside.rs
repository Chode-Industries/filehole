//! What this device's system won't tell a program by itself. Android keeps names and network addresses from everything but
//! the app, so the app looks and tells. On a computer nobody calls `told_by_app`, and the system is asked as usual.
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::sync::{Mutex, OnceLock};

type Find = Box<dyn Fn(&str) -> Vec<IpAddr> + Send + Sync>;
static FIND: OnceLock<Find> = OnceLock::new();
static HERE: Mutex<Vec<IpAddr>> = Mutex::new(Vec::new());

/// Once, before the first room. `find` gives a name's addresses and may take a while.
pub fn told_by_app(find: impl Fn(&str) -> Vec<IpAddr> + Send + Sync + 'static) { let _ = FIND.set(Box::new(find)); }
/// This device's own addresses, again whenever they change.
pub fn we_are_at(list: Vec<IpAddr>) { if let Ok(mut h) = HERE.lock() { *h = list } }

/// None: ask the system.
pub(crate) fn here() -> Option<Vec<IpAddr>> { FIND.get()?; Some(HERE.lock().map(|h| h.clone()).unwrap_or_default()) }

pub(crate) fn find(host: &str, port: u16) -> Vec<SocketAddr> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() { return vec![(ip, port).into()] }
    match FIND.get() {
        Some(f) => f(host).into_iter().map(|ip| (ip, port).into()).collect(),
        None => (host, port).to_socket_addrs().map(Iterator::collect).unwrap_or_default(),
    }
}
/// The same for "name:port".
pub(crate) fn find_at(place: &str) -> Vec<SocketAddr> { place.rsplit_once(':').and_then(|(h, p)| Some(find(h, p.parse().ok()?))).unwrap_or_default() }

#[cfg(test)]
mod tests {
    #[test]
    fn numbers_need_no_asking() {
        assert_eq!(super::find_at("127.0.0.1:80"), ["127.0.0.1:80".parse().unwrap()]);
        assert_eq!(super::find_at("[::1]:80"), ["[::1]:80".parse().unwrap()]);
        assert!(super::find_at("nothing").is_empty() && super::find_at("a:b").is_empty());
    }
}
