//! A graph's `process` makes no allocations, frees or blocking calls.

use ichos_core::audio_thread::{self, GuardedAllocator};
use ichos_core::{Event, EventKind, Transport};
use ichos_host::graph::{Graph, Port, Processor};
use ichos_host::{HostError, ProcessBuffers};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator(std::alloc::System);

/// Delays by `latency`, and echoes its events, without allocating.
struct Line {
    ring: Vec<f32>,
    pos: usize,
    events: Vec<Event>,
}

impl Line {
    fn new(latency: usize) -> Self {
        Self {
            ring: vec![0.0; latency],
            pos: 0,
            events: Vec::with_capacity(256),
        }
    }
}

impl Processor for Line {
    fn channels(&self) -> (usize, usize, usize) {
        (2, 2, 2)
    }
    fn latency(&self) -> u32 {
        self.ring.len() as u32
    }
    fn activate(&mut self, _: f64, _: usize) -> Result<(), HostError> {
        Ok(())
    }
    fn process(
        &mut self,
        b: ProcessBuffers<'_, '_>,
        events: &[Event],
        _: Transport,
    ) -> Result<(), HostError> {
        for c in 0..2 {
            for i in 0..b.frames {
                let x = b.inputs[c][i] + b.sidechain[c][i];
                b.outputs[c][i] = if self.ring.is_empty() {
                    x
                } else {
                    let y = self.ring[self.pos];
                    self.ring[self.pos] = x;
                    self.pos = (self.pos + 1) % self.ring.len();
                    y
                };
            }
        }
        self.events.clear();
        self.events
            .extend_from_slice(&events[..events.len().min(256)]);
        Ok(())
    }
    fn output_events(&self) -> &[Event] {
        &self.events
    }
}

#[test]
fn processing_a_graph_is_real_time_safe() {
    let mut g = Graph::new(2, 2);
    let a = g.add(Line::new(64));
    let b = g.add(Line::new(0));
    let c = g.add(Line::new(7));
    g.connect_all(Graph::INPUT, a).unwrap();
    g.connect_all(Graph::INPUT, b).unwrap();
    g.connect_all(a, c).unwrap();
    for ch in 0..2 {
        g.connect(b, ch, c, Port::Sidechain(ch)).unwrap();
    }
    g.connect_all(c, Graph::OUTPUT).unwrap();
    g.connect_events(Graph::INPUT, b).unwrap();
    g.connect_events(b, c).unwrap();
    g.connect_events(c, Graph::OUTPUT).unwrap();
    g.activate(48_000.0, 256).unwrap();
    assert_eq!(g.latency(), 71);

    let input = vec![0.25f32; 256];
    let (mut l, mut r) = (vec![0.0f32; 256], vec![0.0f32; 256]);
    let notes: Vec<Event> = (0..16)
        .map(|i| {
            Event::new(
                i * 16,
                EventKind::NoteOn {
                    channel: 0,
                    key: 60,
                    velocity: 1.0,
                    note_id: -1,
                },
            )
        })
        .collect();
    assert!(audio_thread::is_installed());
    // the guard is watching: an allocation in process would count
    {
        let _scope = audio_thread::enter();
        audio_thread::set_mode(audio_thread::GuardMode::Warn);
        let v = audio_thread::violations();
        drop(std::hint::black_box(vec![1u8; 8]));
        assert!(audio_thread::violations() > v);
    }
    let before = audio_thread::violations();
    {
        let _scope = audio_thread::enter();
        for block in 0..200 {
            let frames = [256, 64, 1, 200][block % 4];
            let events = if block % 3 == 0 { &notes[..] } else { &[] };
            g.process(
                &[&input[..frames], &input[..frames]],
                &mut [&mut l[..frames], &mut r[..frames]],
                events,
                Transport::default(),
            )
            .unwrap();
        }
    }
    assert_eq!(
        audio_thread::violations(),
        before,
        "process allocated or blocked"
    );
    // both paths of 0.25 meet in c, lined up
    assert_eq!(l[0], 0.5);
    assert!(!g.output_events().is_empty());
}
