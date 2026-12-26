//! One member of the network, apart from its sockets: messages and the time go
//! in, messages to send come out.
//!
//! Peers that share a beat form a session, which has a clock of its own. Each
//! peer works out how far its own clock is from that, by asking another peer
//! the time over and over. When two sessions meet, the one that's been going
//! longer wins and the peers of the other join it.

use crate::wire::{self, Alive, Id, Message, StartStop, Timeline};
use std::net::{SocketAddr, SocketAddrV4};

/// Seconds until others give up on us.
const TTL: u8 = 5;
/// How often we tell of ourselves, and the soonest after a change.
const ALIVE_EVERY: i64 = 250_000;
const ALIVE_SOONEST: i64 = 50_000;
/// Comparing clocks: samples to take, how long to wait for each answer, and
/// how often to ask before giving up.
const SAMPLES: usize = 101;
const ANSWER_WITHIN: i64 = 50_000;
const TRIES: u32 = 5;
/// Compare again this often, as clocks drift apart; sooner if it failed.
const MEASURE_EVERY: i64 = 30_000_000;
const MEASURE_AGAIN: i64 = 2_000_000;
/// Sessions whose clocks are closer than this are as old as each other.
const SAME_AGE: i64 = 500_000;
/// More peers than this are ignored.
const MAX_PEERS: usize = 256;

/// Beats per minute.
const TEMPO: std::ops::RangeInclusive<f64> = 20.0..=999.0;

/// To be sent: to everybody where there's no address.
pub(crate) type Outbox = Vec<(Option<SocketAddr>, Vec<u8>)>;

#[derive(Debug)]
struct Other {
    alive: Alive,
    gone_at: i64,
}

#[derive(Debug)]
struct Measurement {
    session: Id,
    whom: SocketAddrV4,
    /// When we last asked, how often without an answer, and the time in the
    /// last answer.
    asked: i64,
    tries: u32,
    before: Option<i64>,
    samples: Vec<i64>,
}

#[derive(Debug)]
pub(crate) struct Peer {
    id: Id,
    session: Id,
    timeline: Timeline,
    start_stop: StartStop,
    /// The session's clock less ours.
    offset: i64,
    /// Where we compare clocks.
    endpoint: Option<SocketAddrV4>,
    others: Vec<Other>,
    measuring: Option<Measurement>,
    /// Sessions, and when to compare clocks with them again.
    waits: Vec<(Id, i64)>,
    last_alive: i64,
    /// Something changed that the others should hear soon.
    news: bool,
}

/// Within what a tempo can be: others may send anything.
fn sane(mut t: Timeline) -> Timeline {
    let beat = |bpm: f64| (60e6 / bpm).round() as i64;
    t.beat_micros = t
        .beat_micros
        .clamp(beat(*TEMPO.end()), beat(*TEMPO.start()));
    t
}

impl Peer {
    pub fn new(id: Id, bpm: f64, now: i64) -> Self {
        let mut peer = Self {
            id,
            session: id,
            timeline: Timeline {
                beat_micros: 500_000,
                beat: 0,
                time: 0,
            },
            start_stop: StartStop::default(),
            offset: now.saturating_neg(),
            endpoint: None,
            others: Vec::new(),
            measuring: None,
            waits: Vec::new(),
            last_alive: now - ALIVE_EVERY,
            news: false,
        };
        peer.set_tempo(bpm, now);
        peer
    }

    /// Our address changed: everyone we knew was on the old network.
    pub fn set_endpoint(&mut self, endpoint: Option<SocketAddrV4>) {
        self.endpoint = endpoint;
        self.others.clear();
        self.measuring = None;
        self.waits.clear();
        self.news = true;
    }

    pub fn beat_micros(&self) -> i64 {
        self.timeline.beat_micros
    }

    /// When beat 0 was, by our clock.
    pub fn beat_zero(&self) -> i64 {
        self.timeline.time.saturating_sub(self.offset)
    }

    pub fn playing(&self) -> (bool, i64) {
        let since = self.start_stop.time.saturating_sub(self.offset);
        (self.start_stop.playing, since)
    }

    /// Others in our session.
    pub fn count(&self) -> usize {
        let ours = |o: &&Other| o.alive.session == self.session;
        self.others.iter().filter(ours).count()
    }

    pub fn set_tempo(&mut self, bpm: f64, now: i64) {
        if !bpm.is_finite() {
            return;
        }
        let bpm = bpm.clamp(*TEMPO.start(), *TEMPO.end());
        let beat_micros = (60e6 / bpm).round() as i64;
        if beat_micros == self.timeline.beat_micros {
            return;
        }
        // keep the beat we're at
        let beat = self.beats(now);
        self.change(beat_micros, beat, now);
    }

    /// Makes `beat` fall on `now`, for everyone.
    pub fn set_beat(&mut self, beat: f64, now: i64) {
        if beat.is_finite() {
            self.change(self.timeline.beat_micros, beat, now);
        }
    }

    pub fn set_playing(&mut self, playing: bool, now: i64) {
        if playing != self.start_stop.playing {
            let time = now.saturating_add(self.offset);
            self.start_stop = StartStop {
                playing,
                beat: (self.beats(now) * 1e6) as i64,
                // later than what it replaces, or others won't take it
                time: time.max(self.start_stop.time.saturating_add(1)),
            };
            self.news = true;
        }
    }

    /// Beats since beat 0.
    fn beats(&self, now: i64) -> f64 {
        now.saturating_sub(self.beat_zero()) as f64 / self.timeline.beat_micros as f64
    }

    fn change(&mut self, beat_micros: i64, beat: f64, now: i64) {
        let old = self.timeline;
        let now = now.saturating_add(self.offset);
        let since = now.saturating_sub(old.time) as f64 / old.beat_micros as f64;
        self.timeline = Timeline {
            beat_micros,
            // higher than any before it, which makes it count as newer
            beat: old
                .beat
                .saturating_add((since * 1e6) as i64)
                .max(old.beat.saturating_add(1)),
            time: now.saturating_sub((beat * beat_micros as f64).round() as i64),
        };
        self.news = true;
    }

    fn alive(&self, reply: bool) -> Vec<u8> {
        let alive = Alive {
            id: self.id,
            ttl: TTL,
            session: self.session,
            timeline: self.timeline,
            start_stop: Some(self.start_stop),
            endpoint: self.endpoint,
        };
        wire::alive(&alive, reply)
    }

    pub fn bye(&self) -> Vec<u8> {
        wire::bye(&self.id)
    }

    /// Does what's due. Call it every 50 ms at least.
    pub fn tick(&mut self, now: i64, out: &mut Outbox) {
        self.others.retain(|o| o.gone_at > now);
        self.waits.retain(|w| w.1 > now);
        if let Some(m) = &mut self.measuring {
            if now - m.asked >= ANSWER_WITHIN {
                m.tries += 1;
                if m.tries >= TRIES {
                    self.waits.push((m.session, now + MEASURE_AGAIN));
                    self.measuring = None;
                } else {
                    m.asked = now;
                    out.push((Some(m.whom.into()), wire::ping(now, m.before)));
                }
            }
        }
        if self.measuring.is_none() {
            self.measure(now, out);
        }
        let since = now - self.last_alive;
        if since >= ALIVE_EVERY || (self.news && since >= ALIVE_SOONEST) {
            self.last_alive = now;
            self.news = false;
            out.push((None, self.alive(false)));
        }
    }

    /// Starts comparing clocks with a session, if one is due.
    fn measure(&mut self, now: i64, out: &mut Outbox) {
        let due = |o: &&Other| {
            let s = o.alive.session;
            // our own clock is the one that counts in a session we started
            s != self.id && !self.waits.iter().any(|w| w.0 == s)
        };
        // whoever started a session knows its time best
        let founder = |o: &&Other| o.alive.session == o.alive.id;
        let others = || self.others.iter().filter(due);
        let Some(other) = others().find(founder).or_else(|| others().next()) else {
            return;
        };
        let Some(whom) = other.alive.endpoint else {
            return;
        };
        self.measuring = Some(Measurement {
            session: other.alive.session,
            whom,
            asked: now,
            tries: 0,
            before: None,
            samples: Vec::with_capacity(SAMPLES + 1),
        });
        out.push((Some(whom.into()), wire::ping(now, None)));
    }

    /// Takes a message that arrived at `now`.
    pub fn receive(&mut self, data: &[u8], from: SocketAddr, now: i64, out: &mut Outbox) {
        match wire::read(data) {
            Some(Message::Alive { alive, reply }) if alive.id != self.id => {
                if !reply {
                    out.push((Some(from), self.alive(true)));
                }
                self.heard(alive, from, now);
            }
            Some(Message::Bye(id)) => self.others.retain(|o| o.alive.id != id),
            Some(Message::Ping(entries)) => {
                let time = now.saturating_add(self.offset);
                out.push((Some(from), wire::pong(&self.session, time, &entries)));
            }
            Some(Message::Pong {
                session,
                time,
                asked,
                before,
            }) => self.answered(from, session, time, asked, before, now, out),
            _ => {}
        }
    }

    fn heard(&mut self, mut alive: Alive, from: SocketAddr, now: i64) {
        alive.timeline = sane(alive.timeline);
        // only ever ask the one who sent it: it could name anybody
        alive.endpoint = alive.endpoint.filter(|e| from.ip() == *e.ip());
        if alive.session == self.session {
            if alive.timeline.beat > self.timeline.beat {
                self.timeline = alive.timeline;
                self.news = true;
            }
            if let Some(s) = alive.start_stop.filter(|s| s.time > self.start_stop.time) {
                self.start_stop = s;
                self.news = true;
            }
        }
        let gone_at = now + i64::from(alive.ttl) * 1_000_000;
        let other = Other { alive, gone_at };
        let room = self.others.len() < MAX_PEERS;
        match self
            .others
            .iter_mut()
            .find(|o| o.alive.id == other.alive.id)
        {
            Some(known) => *known = other,
            None if room => self.others.push(other),
            None => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn answered(
        &mut self,
        from: SocketAddr,
        session: Id,
        time: i64,
        asked: i64,
        before: Option<i64>,
        now: i64,
        out: &mut Outbox,
    ) {
        let Some(m) = &mut self.measuring else {
            return;
        };
        if from != SocketAddr::from(m.whom) || asked != m.asked || before != m.before {
            return; // not ours, or too late
        }
        if session != m.session {
            // it has moved on
            self.measuring = None;
            return;
        }
        // Answered halfway between asking and now, if both ways take as long;
        // and asked halfway between two answers.
        let half = |a: i64, b: i64| ((i128::from(a) + i128::from(b)) / 2) as i64;
        m.samples.push(time.saturating_sub(half(asked, now)));
        if let Some(before) = before {
            m.samples.push(half(time, before).saturating_sub(asked));
        }
        if m.samples.len() < SAMPLES {
            m.before = Some(time);
            m.asked = now;
            m.tries = 0;
            out.push((Some(from), wire::ping(now, m.before)));
            return;
        }
        // the middle one, as a few always take a detour
        let middle = m.samples.len() / 2;
        let offset = *m.samples.select_nth_unstable(middle).1;
        self.measuring = None;
        self.waits.push((session, now + MEASURE_EVERY));
        self.measured(session, offset);
    }

    fn measured(&mut self, session: Id, offset: i64) {
        if session == self.session {
            self.offset = offset;
            return;
        }
        // how much longer it's been going than ours
        let older = offset.saturating_sub(self.offset);
        let wins = older > SAME_AGE || (older >= -SAME_AGE && session < self.session);
        // the newest it has
        let theirs = |o: &&Other| o.alive.session == session;
        let others = self.others.iter().filter(theirs);
        let Some(other) = others.max_by_key(|o| o.alive.timeline.beat) else {
            return;
        };
        if wins {
            log::info!("joined a Link session");
            self.session = session;
            self.offset = offset;
            self.timeline = other.alive.timeline;
            // joining neither starts nor stops anything, here or there
            let time = other.alive.start_stop.map_or(0, |s| s.time);
            self.start_stop.time = time;
            self.news = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    /// Peers with clocks of their own, and a network that takes its time.
    struct Net {
        now: i64,
        peers: Vec<(Peer, i64, f64)>,
        flying: Vec<(i64, usize, SocketAddr, Vec<u8>)>,
        seed: u32,
        lost: u32,
    }

    fn address(i: usize) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, i as u8 + 1), 5000)
    }

    impl Net {
        fn new() -> Self {
            Self {
                now: 1_000_000,
                peers: Vec::new(),
                flying: Vec::new(),
                seed: 7,
                lost: 0,
            }
        }

        fn clock(&self, i: usize) -> i64 {
            let (_, start, speed) = &self.peers[i];
            (self.now as f64 * speed) as i64 + start
        }

        /// `start`: its clock at 0. `speed`: how fast that runs.
        fn add(&mut self, bpm: f64, start: i64, speed: f64) -> usize {
            let i = self.peers.len();
            let now = (self.now as f64 * speed) as i64 + start;
            let mut peer = Peer::new([b'a' + i as u8; 8], bpm, now);
            peer.set_endpoint(Some(address(i)));
            self.peers.push((peer, start, speed));
            i
        }

        fn random(&mut self) -> u32 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            self.seed >> 8
        }

        fn send(&mut self, from: usize, out: Outbox) {
            for (to, data) in out {
                for i in 0..self.peers.len() {
                    if to.is_none_or(|to| to == address(i).into()) {
                        if self.random() % 100 < self.lost {
                            continue;
                        }
                        // Wi-Fi: 0.3 to 2.3 ms, sometimes 20 more
                        let late = 300 + self.random() % 2000;
                        let more = if self.random() % 10 == 0 { 20_000 } else { 0 };
                        let at = self.now + i64::from(late + more);
                        self.flying
                            .push((at, i, address(from).into(), data.clone()));
                    }
                }
            }
        }

        fn run(&mut self, seconds: f64) {
            let end = self.now + (seconds * 1e6) as i64;
            while self.now < end {
                self.now += 100;
                let now = self.now;
                for k in (0..self.flying.len()).rev() {
                    if self.flying[k].0 <= now {
                        let (_, to, from, data) = self.flying.swap_remove(k);
                        let (clock, mut out) = (self.clock(to), Vec::new());
                        self.peers[to].0.receive(&data, from, clock, &mut out);
                        self.send(to, out);
                    }
                }
                if now % 20_000 == 0 {
                    for i in 0..self.peers.len() {
                        let (clock, mut out) = (self.clock(i), Vec::new());
                        self.peers[i].0.tick(clock, &mut out);
                        self.send(i, out);
                    }
                }
            }
        }

        /// Where in a bar of four each one is, and its tempo.
        fn beats(&self) -> Vec<(f64, i64)> {
            (0..self.peers.len())
                .map(|i| {
                    let p = &self.peers[i].0;
                    (p.beats(self.clock(i)).rem_euclid(4.0), p.beat_micros())
                })
                .collect()
        }

        fn assert_together(&self, bpm: f64) {
            let beats = self.beats();
            for b in &beats {
                let apart = (b.0 - beats[0].0 + 2.0).rem_euclid(4.0) - 2.0;
                let ms = apart * 60_000.0 / bpm;
                assert!(ms.abs() < 1.0, "{ms} ms apart: {beats:?}");
                assert_eq!(b.1, (60e6 / bpm).round() as i64);
            }
            let others = self.peers.len() - 1;
            assert!(self.peers.iter().all(|p| p.0.count() == others));
        }
    }

    #[test]
    fn those_who_come_later_join_and_keep_the_beat() {
        let mut net = Net::new();
        net.add(97.0, 5_000_000, 1.0);
        net.run(3.0);
        let before = net.beats()[0].0;
        net.add(140.0, -90_000_000, 1.0);
        net.add(60.0, 1_234_567_890_123, 1.0);
        net.run(4.0);
        net.assert_together(97.0);
        // the first one's beat went on as it was
        let expected = (before + 4.0 * 97.0 / 60.0).rem_euclid(4.0);
        assert!((net.beats()[0].0 - expected).abs() < 1e-3);
    }

    #[test]
    fn anyone_can_change_the_tempo_and_start() {
        let mut net = Net::new();
        net.lost = 5;
        for (i, bpm) in [120.0, 121.0, 122.0].into_iter().enumerate() {
            net.add(bpm, i as i64 * 77_000_000, 1.0);
            net.run(2.0);
        }
        net.run(3.0);
        for (who, bpm) in [(2, 133.0), (0, 80.5), (1, 174.0)] {
            let (clock, beat) = (net.clock(who), net.beats()[who].0);
            net.peers[who].0.set_tempo(bpm, clock);
            assert!((net.beats()[who].0 - beat).abs() < 1e-4, "no jump");
            net.run(1.0);
            net.assert_together(bpm);
        }
        let clock = net.clock(2);
        net.peers[2].0.set_playing(true, clock);
        net.peers[2].0.set_beat(8.0, clock);
        net.run(1.0);
        net.assert_together(174.0);
        assert!((net.beats()[0].0 - 2.9).abs() < 0.01, "{:?}", net.beats());
        for i in 0..3 {
            let (playing, since) = net.peers[i].0.playing();
            let ago = net.clock(i) - since;
            assert!(playing && (ago - 1_000_000).abs() < 2_000, "{ago}");
        }
        // one who joins later doesn't start, but hears the next change
        let late = net.add(100.0, 0, 1.0);
        net.run(3.0);
        net.assert_together(174.0);
        assert!(!net.peers[late].0.playing().0);
        let clock = net.clock(0);
        net.peers[0].0.set_playing(false, clock);
        net.run(0.5);
        let clock = net.clock(0);
        net.peers[0].0.set_playing(true, clock);
        net.run(0.5);
        assert!(net.peers.iter().all(|p| p.0.playing().0));
    }

    #[test]
    fn those_who_start_at_once_agree_and_leaving_is_noticed() {
        let mut net = Net::new();
        for i in 0..4 {
            net.add(100.0 + f64::from(i), i64::from(i) * 1000, 1.0);
        }
        net.run(6.0);
        let bpm = 60e6 / net.beats()[0].1 as f64;
        net.assert_together((bpm * 10.0).round() / 10.0);

        let bye = net.peers[1].0.bye();
        let mut out = Vec::new();
        let clock = net.clock(0);
        net.peers[0]
            .0
            .receive(&bye, address(1).into(), clock, &mut out);
        assert_eq!(net.peers[0].0.count(), 2);
        // one that says nothing is gone after its time
        net.peers.pop();
        net.peers.pop();
        net.flying.clear();
        net.run(5.5);
        assert_eq!(net.peers[0].0.count(), 1);
    }

    #[test]
    fn drifting_clocks_are_kept_up_with() {
        // a bad one: 100 ms fast in 1000 s
        let mut net = Net::new();
        net.add(120.0, 0, 1.0);
        net.run(1.0);
        net.add(90.0, 50_000_000, 1.0001);
        net.run(31.0);
        net.run(3.0);
        net.assert_together(120.0);
    }

    #[test]
    fn nonsense_changes_nothing_much() {
        let mut p = Peer::new(*b"mememeee", 120.0, 0);
        let mut out = Vec::new();
        for n in [i64::MIN, -1, 0, 1, i64::MAX] {
            let alive = Alive {
                id: *b"strange!",
                ttl: 255,
                session: *b"mememeee",
                timeline: Timeline {
                    beat_micros: n,
                    beat: n,
                    time: n,
                },
                start_stop: Some(StartStop {
                    playing: true,
                    beat: n,
                    time: n,
                }),
                endpoint: Some(address(9)),
            };
            for now in [0, 5_000_000, 40_000_000] {
                // from another address than it says: never asked for the time
                p.receive(
                    &wire::alive(&alive, false),
                    address(3).into(),
                    now,
                    &mut out,
                );
                p.tick(now, &mut out);
                p.set_tempo(120.0 + now as f64 * 1e-6, now);
                p.set_playing(false, now);
                assert!((60_000..=3_000_000).contains(&p.beat_micros()));
                assert!(p.beats(now).is_finite());
            }
        }
        assert!(out.iter().all(|m| m.0 != Some(address(9).into())));
    }
}
