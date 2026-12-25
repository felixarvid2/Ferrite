//! Addresses on the home network, and finding a paired computer over UDP.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use anyhow::Result;
use blake2::digest::{KeyInit, Mac};
use blake2::Blake2sMac256;

use crate::engine::random;

const QUERY: &[u8; 4] = b"FSQ1";
const ANSWER: &[u8; 4] = b"FSA1";
const QUERY_LEN: usize = 4 + 16 + 8 + 32;
const ANSWER_LEN: usize = 4 + 16 + 2 + 32;

/// A query or reconnect made this much before or after our time is ignored.
pub(crate) const REPLAY_WINDOW_MS: u64 = 3600 * 1000;
/// Remembered at most, of each kind.
const SEEN_MAX: usize = 4096;

pub(crate) fn in_window(sent: u64, now: u64) -> bool {
    sent.abs_diff(now) <= REPLAY_WINDOW_MS
}

/// What has been answered already, so that a recording of it is not. Only
/// paired devices can add to it.
#[derive(Default)]
pub(crate) struct Seen(HashMap<[u8; 32], u64>);

impl Seen {
    /// Is this new and of about now? Then it is remembered until it is too old
    /// to be accepted anyway.
    pub fn take(&mut self, id: [u8; 32], sent: u64, now: u64) -> bool {
        self.0.retain(|_, until| *until >= now);
        if !in_window(sent, now) || self.0.contains_key(&id) {
            return false;
        }
        if self.0.len() >= SEEN_MAX {
            let oldest = self.0.iter().min_by_key(|(_, until)| **until);
            if let Some(oldest) = oldest.map(|(id, _)| *id) {
                self.0.remove(&oldest);
            }
        }
        self.0.insert(id, sent.saturating_add(REPLAY_WINDOW_MS));
        true
    }
}

/// Only the home network is spoken to.
pub(crate) fn allowed(ip: IpAddr, loopback: bool) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_link_local() || (loopback && a.is_loopback()),
        IpAddr::V6(a) => {
            if let Some(a) = a.to_ipv4_mapped() {
                return allowed(IpAddr::V4(a), loopback);
            }
            let first = a.segments()[0];
            first & 0xffc0 == 0xfe80 || first & 0xfe00 == 0xfc00 || (loopback && a.is_loopback())
        }
    }
}

/// Our IPv4 addresses on the home network, with each one's broadcast address.
#[cfg(unix)]
fn interfaces() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    /// Container and virtual machine bridges, and tunnels.
    const VIRTUAL: [&str; 8] = [
        "docker", "br-", "veth", "virbr", "vbox", "vmnet", "tun", "tap",
    ];
    let mut out = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that stays valid until
    // freeifaddrs; every pointer is checked before it is read, and an AF_INET
    // address is a sockaddr_in.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let v4 = |a: *const libc::sockaddr| -> Option<Ipv4Addr> {
            if a.is_null() || i32::from((*a).sa_family) != libc::AF_INET {
                return None;
            }
            let a = a.cast::<libc::sockaddr_in>().read_unaligned();
            Some(Ipv4Addr::from(a.sin_addr.s_addr.to_ne_bytes()))
        };
        let mut cur = list;
        while !cur.is_null() {
            let i = &*cur;
            cur = i.ifa_next;
            let flags = i.ifa_flags as i32;
            if flags & libc::IFF_UP == 0 || flags & libc::IFF_LOOPBACK != 0 {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(i.ifa_name).to_string_lossy();
            if VIRTUAL.iter().any(|v| name.starts_with(v)) {
                continue;
            }
            if let Some(ip) = v4(i.ifa_addr).filter(|&ip| allowed(ip.into(), false)) {
                let broadcast =
                    v4(i.ifa_netmask).map(|m| Ipv4Addr::from(u32::from(ip) | !u32::from(m)));
                out.push((ip, broadcast));
            }
        }
        libc::freeifaddrs(list);
    }
    out
}

#[cfg(not(unix))]
fn interfaces() -> Vec<(Ipv4Addr, Option<Ipv4Addr>)> {
    Vec::new()
}

/// The addresses to put in a pairing code.
pub(crate) fn lan_addrs(loopback: bool) -> Vec<Ipv4Addr> {
    if loopback {
        return vec![Ipv4Addr::LOCALHOST];
    }
    let mut out: Vec<Ipv4Addr> = interfaces().into_iter().map(|i| i.0).collect();
    if out.is_empty() {
        // The source address of a route to a private network; nothing is sent.
        let source = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
            s.connect("10.255.255.255:9")?;
            s.local_addr()
        });
        if let Ok(SocketAddr::V4(a)) = source {
            out.extend(Some(*a.ip()).filter(|&ip| allowed(ip.into(), false)));
        }
    }
    out.truncate(4);
    out
}

pub(crate) fn broadcast_targets(ports: &[u16]) -> Vec<SocketAddr> {
    let mut ips = vec![Ipv4Addr::BROADCAST];
    ips.extend(interfaces().into_iter().filter_map(|i| i.1));
    ips.iter()
        .flat_map(|&ip| ports.iter().map(move |&p| SocketAddr::from((ip, p))))
        .collect()
}

fn mac(key: &[u8; 32], parts: &[&[u8]]) -> Option<Blake2sMac256> {
    let mut mac = <Blake2sMac256 as KeyInit>::new_from_slice(key).ok()?;
    for p in parts {
        mac.update(p);
    }
    Some(mac)
}

/// The key two paired devices know each other by on the network.
pub(crate) fn pair_key(handshake_hash: &[u8]) -> Result<[u8; 32]> {
    let mut h = <Blake2sMac256 as KeyInit>::new_from_slice(b"ferrite-sync discovery")?;
    h.update(handshake_hash);
    Ok(h.finalize().into_bytes().into())
}

/// The answer to a query from one of our peers, if `packet` is one, made about
/// now and not seen before.
pub(crate) fn answer(
    packet: &[u8],
    keys: &[[u8; 32]],
    port: u16,
    seen: &mut Seen,
    now: u64,
) -> Option<Vec<u8>> {
    if packet.len() != QUERY_LEN || packet.get(..4)? != QUERY {
        return None;
    }
    let (nonce, time) = (packet.get(4..20)?, packet.get(20..28)?);
    let tag = packet.get(28..)?;
    // verify_slice compares in constant time.
    let key = keys
        .iter()
        .find(|k| mac(k, &[nonce, time]).is_some_and(|m| m.verify_slice(tag).is_ok()))?;
    let mut id = [0; 32];
    id.get_mut(..16)?.copy_from_slice(nonce);
    if !seen.take(id, u64::from_be_bytes(time.try_into().ok()?), now) {
        return None;
    }
    let port = port.to_be_bytes();
    let tag = mac(key, &[nonce, &port])?.finalize().into_bytes();
    Some([&ANSWER[..], nonce, &port[..], &tag[..]].concat())
}

fn check_answer(packet: &[u8], key: &[u8; 32], nonce: &[u8; 16]) -> Option<u16> {
    if packet.len() != ANSWER_LEN || packet.get(..4)? != ANSWER || packet.get(4..20)? != nonce {
        return None;
    }
    let port: [u8; 2] = packet.get(20..22)?.try_into().ok()?;
    mac(key, &[nonce, &port])?
        .verify_slice(packet.get(22..)?)
        .ok()?;
    Some(u16::from_be_bytes(port))
}

fn query(key: &[u8; 32], nonce: &[u8; 16], now: u64) -> Option<Vec<u8>> {
    let time = now.to_be_bytes();
    let tag = mac(key, &[nonce, &time])?.finalize().into_bytes();
    Some([&QUERY[..], nonce, &time, &tag[..]].concat())
}

/// Ask the network where the peer with this key is. Gives up after `wait`, or
/// when `stop` says so.
pub(crate) fn discover(
    key: &[u8; 32],
    targets: &[SocketAddr],
    wait: Duration,
    loopback: bool,
    now: u64,
    stop: impl Fn() -> bool,
) -> Result<Option<SocketAddr>> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(100)))?;
    let nonce = random::<16>()?;
    let Some(query) = query(key, &nonce, now) else {
        return Ok(None);
    };
    for target in targets {
        if let Err(e) = socket.send_to(&query, target) {
            tracing::debug!("sync: query to {target}: {e}");
        }
    }
    let deadline = Instant::now() + wait;
    let mut buf = [0; 128];
    while Instant::now() < deadline && !stop() {
        match socket.recv_from(&mut buf) {
            Ok((n, from)) => {
                let packet = buf.get(..n).unwrap_or_default();
                if let Some(port) = check_answer(packet, key, &nonce) {
                    if allowed(from.ip(), loopback) {
                        return Ok(Some(SocketAddr::new(from.ip(), port)));
                    }
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => tracing::debug!("sync: discovery: {e}"),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_only() {
        for ip in [
            "192.168.1.2",
            "10.0.0.1",
            "172.16.5.5",
            "169.254.1.1",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.0.1",
        ] {
            assert!(allowed(ip.parse().unwrap(), false), "{ip}");
        }
        for ip in [
            "8.8.8.8",
            "172.32.0.1",
            "127.0.0.1",
            "2001:db8::1",
            "::ffff:1.2.3.4",
            "0.0.0.0",
        ] {
            assert!(!allowed(ip.parse().unwrap(), false), "{ip}");
        }
        assert!(allowed("127.0.0.1".parse().unwrap(), true));
        assert!(lan_addrs(false).iter().all(|&a| allowed(a.into(), false)));
    }

    #[test]
    fn answers_only_peers() {
        let (key, other) = ([1; 32], [2; 32]);
        let nonce = [3; 16];
        let now = 1_800_000_000_000;
        let asked = query(&key, &nonce, now).unwrap();
        let mut seen = Seen::default();
        assert!(answer(&asked, &[other], 5, &mut seen, now).is_none());
        assert!(answer(&asked[..20], &[key], 5, &mut seen, now).is_none());
        let reply = answer(&asked, &[other, key], 4242, &mut seen, now).unwrap();
        assert_eq!(check_answer(&reply, &key, &nonce), Some(4242));
        assert_eq!(check_answer(&reply, &other, &nonce), None);
        let mut forged = reply.clone();
        forged[21] ^= 1;
        assert_eq!(check_answer(&forged, &key, &nonce), None);
    }

    #[test]
    fn old_and_repeated_queries_are_ignored() {
        let key = [1; 32];
        let now = 1_800_000_000_000;
        let mut seen = Seen::default();
        let mut ask = |nonce: u8, sent: u64, now: u64| {
            let asked = query(&key, &[nonce; 16], sent).unwrap();
            answer(&asked, &[key], 5, &mut seen, now).is_some()
        };
        assert!(ask(1, now, now));
        assert!(!ask(1, now, now), "a replay");
        assert!(!ask(1, now, now + REPLAY_WINDOW_MS + 1), "an old one");
        assert!(ask(2, now + REPLAY_WINDOW_MS, now));
        assert!(!ask(3, now + REPLAY_WINDOW_MS + 1, now));
        assert!(!ask(4, now - REPLAY_WINDOW_MS - 1, now));
        // The time cannot be changed without the key.
        let mut asked = query(&key, &[5; 16], 0).unwrap();
        asked[20..28].copy_from_slice(&now.to_be_bytes());
        assert!(answer(&asked, &[key], 5, &mut seen, now).is_none());
        // Bounded.
        for i in 0..SEEN_MAX as u32 + 10 {
            let mut id = [9; 32];
            id[..4].copy_from_slice(&i.to_be_bytes());
            assert!(seen.take(id, now, now));
        }
        assert_eq!(seen.0.len(), SEEN_MAX);
    }
}
