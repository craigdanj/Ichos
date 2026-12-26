//! What's sent over the network: a header, then entries of a four-letter key,
//! a length and that many bytes, all big-endian.

use std::net::{Ipv4Addr, SocketAddrV4};

pub(crate) type Id = [u8; 8];

/// Starts the messages by which peers find each other.
const DISCOVERY: &[u8; 8] = b"_asdp_v\x01";
/// Starts those by which they compare clocks.
const MEASURE: &[u8; 8] = b"_link_v\x01";
/// Largest message that's read or sent.
pub(crate) const MAX_MESSAGE: usize = 512;
/// The entries of the longest ping.
const MAX_PING: usize = 32;

/// How the beat relates to the session's clock: `beat` was, or will be, at
/// `time`, and beats last `beat_micros` each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Timeline {
    pub beat_micros: i64,
    /// In millionths of a beat. Whoever changes the timeline raises it, which
    /// tells newer from older.
    pub beat: i64,
    /// In microseconds.
    pub time: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct StartStop {
    pub playing: bool,
    pub beat: i64,
    pub time: i64,
}

/// A peer telling of itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Alive {
    pub id: Id,
    /// Seconds until it's gone, unless it's heard from again.
    pub ttl: u8,
    pub session: Id,
    pub timeline: Timeline,
    pub start_stop: Option<StartStop>,
    /// Where it compares clocks.
    pub endpoint: Option<SocketAddrV4>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Message {
    /// `reply` if it answers one of ours.
    Alive {
        alive: Alive,
        reply: bool,
    },
    Bye(Id),
    /// The entries, to be sent back.
    Ping(Vec<u8>),
    Pong {
        session: Id,
        /// The session's time when it was answered.
        time: i64,
        /// Our time when we asked.
        asked: i64,
        /// The session's time in the answer before.
        before: Option<i64>,
    },
}

fn entry(out: &mut Vec<u8>, key: &[u8; 4], value: &[&[u8]]) {
    out.extend(key);
    let size: usize = value.iter().map(|v| v.len()).sum();
    out.extend((size as u32).to_be_bytes());
    value.iter().for_each(|v| out.extend(*v));
}

fn discovery(kind: u8, ttl: u8, id: &Id) -> Vec<u8> {
    let mut out = DISCOVERY.to_vec();
    // the two zeros are a group number, which nobody uses
    out.extend([kind, ttl, 0, 0]);
    out.extend(id);
    out
}

pub(crate) fn alive(a: &Alive, reply: bool) -> Vec<u8> {
    let mut out = discovery(if reply { 2 } else { 1 }, a.ttl, &a.id);
    let t = &a.timeline;
    let numbers = [t.beat_micros, t.beat, t.time].map(i64::to_be_bytes);
    entry(&mut out, b"tmln", &[numbers.as_flattened()]);
    entry(&mut out, b"sess", &[&a.session]);
    if let Some(s) = &a.start_stop {
        let numbers = [s.beat, s.time].map(i64::to_be_bytes);
        entry(
            &mut out,
            b"stst",
            &[&[s.playing.into()], numbers.as_flattened()],
        );
    }
    if let Some(e) = &a.endpoint {
        entry(
            &mut out,
            b"mep4",
            &[&e.ip().octets(), &e.port().to_be_bytes()],
        );
    }
    out
}

pub(crate) fn bye(id: &Id) -> Vec<u8> {
    discovery(3, 0, id)
}

pub(crate) fn ping(now: i64, before: Option<i64>) -> Vec<u8> {
    let mut out = MEASURE.to_vec();
    out.push(1);
    entry(&mut out, b"__ht", &[&now.to_be_bytes()]);
    if let Some(before) = before {
        entry(&mut out, b"_pgt", &[&before.to_be_bytes()]);
    }
    out
}

pub(crate) fn pong(session: &Id, time: i64, ping: &[u8]) -> Vec<u8> {
    let mut out = MEASURE.to_vec();
    out.push(2);
    entry(&mut out, b"sess", &[session]);
    entry(&mut out, b"__gt", &[&time.to_be_bytes()]);
    out.extend(ping);
    out
}

fn number(v: &[u8]) -> Option<i64> {
    v.try_into().ok().map(i64::from_be_bytes)
}

/// Calls `f` with each entry. `None` if they're cut short.
fn entries(mut data: &[u8], mut f: impl FnMut(&[u8], &[u8])) -> Option<()> {
    while !data.is_empty() {
        let (key, rest) = data.split_at_checked(4)?;
        let (size, rest) = rest.split_first_chunk::<4>()?;
        let (value, rest) = rest.split_at_checked(u32::from_be_bytes(*size) as usize)?;
        f(key, value);
        data = rest;
    }
    Some(())
}

/// `None` for anything that isn't a whole message of ours. Entries it doesn't
/// know are skipped, so newer versions can add some.
pub(crate) fn read(data: &[u8]) -> Option<Message> {
    let (header, rest) = data.split_first_chunk::<8>()?;
    if header == DISCOVERY {
        let ([kind, ttl, group @ ..], rest) = rest.split_first_chunk::<4>()?;
        let (id, rest) = rest.split_first_chunk::<8>()?;
        if *group != [0, 0] {
            return None;
        }
        return match kind {
            1 | 2 => Some(Message::Alive {
                alive: read_alive(*id, *ttl, rest)?,
                reply: *kind == 2,
            }),
            3 => Some(Message::Bye(*id)),
            _ => None,
        };
    }
    if header != MEASURE {
        return None;
    }
    let (kind, rest) = rest.split_first()?;
    match kind {
        1 if rest.len() <= MAX_PING => Some(Message::Ping(rest.to_vec())),
        2 => {
            let (mut session, mut time, mut asked, mut before) = (None, None, None, None);
            entries(rest, |key, v| match key {
                b"sess" => session = v.try_into().ok(),
                b"__gt" => time = number(v),
                b"__ht" => asked = number(v),
                b"_pgt" => before = number(v),
                _ => {}
            })?;
            Some(Message::Pong {
                session: session?,
                time: time?,
                asked: asked?,
                before,
            })
        }
        _ => None,
    }
}

fn read_alive(id: Id, ttl: u8, data: &[u8]) -> Option<Alive> {
    let (mut timeline, mut session, mut start_stop, mut endpoint) = (None, None, None, None);
    entries(data, |key, v| match (key, v.len()) {
        (b"tmln", 24) => {
            let n = |i: usize| number(&v[i * 8..][..8]).unwrap_or(0);
            timeline = Some(Timeline {
                beat_micros: n(0),
                beat: n(1),
                time: n(2),
            });
        }
        (b"sess", 8) => session = v.try_into().ok(),
        (b"stst", 17) => {
            start_stop = Some(StartStop {
                playing: v[0] != 0,
                beat: number(&v[1..9]).unwrap_or(0),
                time: number(&v[9..]).unwrap_or(0),
            });
        }
        (b"mep4", 6) => {
            let ip = Ipv4Addr::new(v[0], v[1], v[2], v[3]);
            endpoint = Some(SocketAddrV4::new(ip, u16::from_be_bytes([v[4], v[5]])));
        }
        _ => {}
    })?;
    Some(Alive {
        id,
        ttl,
        session: session?,
        timeline: timeline?,
        start_stop,
        endpoint,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace()
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect()
    }

    /// Captured from Ableton Live and published at
    /// github.com/westhom/AbletonLinkProtocol, as are the other two.
    const LIVE: &str = "5f 61 73 64 70 5f 76 01 01 05 00 00 52 7b 46 27 65 45 53 3a \
        74 6d 6c 6e 00 00 00 18 00 00 00 00 00 0c 35 00 00 00 00 00 4f 14 99 30 \
        00 00 00 00 06 2c 36 f4 73 65 73 73 00 00 00 08 52 7b 46 27 65 45 53 3a \
        6d 65 70 34 00 00 00 06 0a 00 01 21 fa f4";
    const IPAD: &str = "5f 61 73 64 70 5f 76 01 01 05 00 00 6a 5b 3e 5b 69 5c 6a 66 \
        74 6d 6c 6e 00 00 00 18 00 00 00 00 00 2d c6 c0 00 00 00 00 2b 5b 71 6b \
        00 00 00 01 9d ec ea 72 73 65 73 73 00 00 00 08 6a 5b 3e 5b 69 5c 6a 66 \
        6d 65 70 34 00 00 00 06 c0 a8 00 a2 f8 75";
    const GONE: &str = "5f 61 73 64 70 5f 76 01 03 00 00 00 23 66 75 58 5e 6b 28 2d";

    #[test]
    fn reads_and_writes_what_real_apps_send() {
        for (packet, bpm, address) in [
            (LIVE, 75, "10.0.1.33:64244"),
            (IPAD, 20, "192.168.0.162:63605"),
        ] {
            let data = hex(packet);
            let Some(Message::Alive {
                alive: a,
                reply: false,
            }) = read(&data)
            else {
                panic!("{packet}");
            };
            assert_eq!(60_000_000 / a.timeline.beat_micros, bpm);
            assert_eq!(a.endpoint, Some(address.parse().unwrap()));
            assert_eq!((a.session, a.ttl), (a.id, 5));
            assert_eq!(alive(&a, false), data, "the same bytes");
        }
        assert_eq!(read(&hex(GONE)), Some(Message::Bye(*b"#fuX^k(-")));
        assert_eq!(bye(b"#fuX^k(-"), hex(GONE));
    }

    #[test]
    fn everything_reads_back() {
        let a = Alive {
            id: *b"abcdefgh",
            ttl: 5,
            session: *b"ABCDEFGH",
            timeline: Timeline {
                beat_micros: 500_000,
                beat: -3,
                time: i64::MIN,
            },
            start_stop: Some(StartStop {
                playing: true,
                beat: 5,
                time: -6,
            }),
            endpoint: None,
        };
        let read_back = Message::Alive {
            alive: a.clone(),
            reply: true,
        };
        assert_eq!(read(&alive(&a, true)), Some(read_back));

        for before in [None, Some(77)] {
            let Some(Message::Ping(entries)) = read(&ping(55, before)) else {
                panic!();
            };
            let answer = Message::Pong {
                session: a.session,
                time: 66,
                asked: 55,
                before,
            };
            assert_eq!(read(&pong(&a.session, 66, &entries)), Some(answer));
        }
    }

    #[test]
    fn broken_messages_are_refused() {
        let whole = hex(LIVE);
        for end in 0..whole.len() {
            // only what's left out whole can be missing, and that's the address
            assert_eq!(read(&whole[..end]).is_some(), end == 68, "{end}");
        }
        for i in 0..whole.len() {
            for byte in [0, 1, 0x7f, 0xff] {
                let mut data = whole.clone();
                data[i] = byte;
                let _ = read(&data);
            }
        }
        assert_eq!(read(&[&b"_link_v\x01\x01"[..], &[0; 33]].concat()), None);
    }
}
