//! The sockets, and the threads that wait on them.

use crate::Inner;
use crate::peer::Outbox;
use crate::wire::MAX_MESSAGE;
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Where peers find each other.
const GROUP: Ipv4Addr = Ipv4Addr::new(224, 76, 78, 75);
pub(crate) const PORT: u16 = 20808;

/// How often to look whether the computer moved to another network.
const LOOK_EVERY: Duration = Duration::from_secs(3);
/// Waits are this long at most: what's due is done between them, and quitting
/// takes this long.
const WAIT: Duration = Duration::from_millis(20);

/// The address this computer has on its network, or its own if it's on none.
/// Sends nothing.
fn own_address() -> Ipv4Addr {
    let find = || {
        let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        s.connect((GROUP, PORT)).ok()?;
        match s.local_addr().ok()?.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
            _ => None,
        }
    };
    find().unwrap_or(Ipv4Addr::LOCALHOST)
}

struct Network {
    ip: Ipv4Addr,
    /// Sends everything, and gets what's sent to us alone.
    own: Arc<UdpSocket>,
    /// Hears what's sent to everybody.
    ears: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Network {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(ears) = self.ears.take() {
            let _ = ears.join();
        }
    }
}

fn open(inner: &Arc<Inner>, ip: Ipv4Addr, port: u16) -> io::Result<Network> {
    let own = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    own.bind(&SocketAddrV4::new(ip, 0).into())?;
    own.set_multicast_if_v4(&ip)?;
    // for other apps on this computer
    own.set_multicast_loop_v4(true)?;
    let own = Arc::new(UdpSocket::from(own));
    own.set_read_timeout(Some(WAIT))?;

    let all = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // they all listen at the same port
    all.set_reuse_address(true)?;
    // Windows can't listen at a group's address
    let at = if cfg!(windows) {
        Ipv4Addr::UNSPECIFIED
    } else {
        GROUP
    };
    all.bind(&SocketAddrV4::new(at, port).into())?;
    all.join_multicast_v4(&GROUP, &ip)?;
    let all = UdpSocket::from(all);
    all.set_read_timeout(Some(WAIT * 5))?;

    let SocketAddr::V4(endpoint) = own.local_addr()? else {
        return Err(io::ErrorKind::AddrNotAvailable.into());
    };
    inner.update(|peer, _| peer.set_endpoint(Some(endpoint)));

    let stop = Arc::new(AtomicBool::new(false));
    let ears = {
        let (inner, own, stop) = (inner.clone(), own.clone(), stop.clone());
        std::thread::Builder::new()
            .name("link discovery".into())
            .spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let out = hear(&inner, &all);
                    send(&own, port, out);
                }
            })?
    };
    Ok(Network {
        ip,
        own,
        ears: Some(ears),
        stop,
    })
}

/// Waits for a message, and gives what's to be sent for it.
fn hear(inner: &Inner, socket: &UdpSocket) -> Outbox {
    let mut data = [0; MAX_MESSAGE];
    match socket.recv_from(&mut data) {
        Ok((n, from)) => {
            // before waiting for the lock
            let now = inner.now();
            inner.update(|peer, out| peer.receive(&data[..n], from, now, out))
        }
        Err(e) => {
            use io::ErrorKind::*;
            // Windows says that an earlier message didn't arrive
            if !matches!(
                e.kind(),
                WouldBlock | TimedOut | ConnectionReset | Interrupted
            ) {
                std::thread::sleep(WAIT);
            }
            Vec::new()
        }
    }
}

fn send(own: &UdpSocket, port: u16, out: Outbox) {
    for (to, data) in out {
        // lost ones are sent again, and a dead network is looked at anew
        let _ = match to {
            Some(to) => own.send_to(&data, to),
            None => own.send_to(&data, (GROUP, port)),
        };
    }
}

/// Keeps going until told to stop.
pub(crate) fn run(inner: &Arc<Inner>, ip: Option<Ipv4Addr>, port: u16) {
    let mut network: Option<Network> = None;
    let mut look = Instant::now();
    while !inner.stop.load(Ordering::Relaxed) {
        if Instant::now() >= look {
            look = Instant::now() + LOOK_EVERY;
            let ip = ip.unwrap_or_else(own_address);
            if network.as_ref().is_none_or(|n| n.ip != ip) {
                network = None; // before opening the next
                match open(inner, ip, port) {
                    Ok(n) => {
                        log::info!("Link is on, at {ip}");
                        network = Some(n);
                    }
                    Err(e) => {
                        log::warn!("Link can't use the network at {ip}: {e}");
                        inner.update(|peer, _| peer.set_endpoint(None));
                    }
                }
            }
        }
        let now = inner.now();
        let mut out = inner.update(|peer, out| peer.tick(now, out));
        let Some(n) = &network else {
            std::thread::sleep(WAIT);
            continue;
        };
        send(&n.own, port, std::mem::take(&mut out));
        send(&n.own, port, hear(inner, &n.own));
    }
    if let Some(n) = &network {
        let bye = inner.update(|peer, out| out.push((None, peer.bye())));
        send(&n.own, port, bye);
    }
}
