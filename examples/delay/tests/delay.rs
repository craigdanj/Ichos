use delay::Delay;
use ichos::params::validate;
use ichos::prelude::*;
use ichos::{OfflineRender, render_offline};

fn impulse_response(configure: impl FnOnce(&Delay)) -> Vec<Vec<f32>> {
    impulse_response_at(Transport::default(), configure)
}

fn impulse_response_at(transport: Transport, configure: impl FnOnce(&Delay)) -> Vec<Vec<f32>> {
    let mut d = Delay::default();
    configure(&d);
    let mut left = vec![0.0f32; 48_000];
    left[0] = 1.0;
    let input = vec![left, vec![0.0; 48_000]];
    render_offline(
        &mut d,
        &OfflineRender {
            sample_rate: 48_000.0,
            block_frames: 256,
            frames: 48_000,
            input: &input,
            transport,
            ..Default::default()
        },
    )
    .audio
}

#[test]
fn echoes_arrive_on_time_and_decay_by_the_feedback() {
    let out = impulse_response(|d| {
        d.params().time.set_plain(100.0); // 4800 samples
        d.params().feedback.set_plain(0.5);
        d.params().mix.set_plain(1.0);
    });
    let l = &out[0];
    assert!(
        l[..4790].iter().all(|s| s.abs() < 1e-6),
        "nothing before the first echo"
    );
    assert!((l[4800] - 1.0).abs() < 1e-3, "first echo {}", l[4800]);
    assert!((l[9600] - 0.5).abs() < 1e-3, "second echo {}", l[9600]);
    assert!((l[14_400] - 0.25).abs() < 1e-3);
    assert!(
        out[1].iter().all(|s| s.abs() < 1e-6),
        "no crosstalk without ping-pong"
    );
}

#[test]
fn ping_pong_alternates_sides() {
    let out = impulse_response(|d| {
        d.params().time.set_plain(100.0);
        d.params().feedback.set_plain(0.5);
        d.params().mix.set_plain(1.0);
        d.params().ping_pong.set(true);
    });
    assert!(
        out[0][4800] > 0.4 && out[1][4800].abs() < 1e-6,
        "first echo on the left"
    );
    assert!(
        out[1][9600] > 0.2 && out[0][9600].abs() < 1e-6,
        "second echo on the right"
    );
}

#[test]
fn declares_a_long_enough_tail_and_valid_params() {
    let mut d = Delay::default();
    d.prepare(&ProcessConfig {
        sample_rate: 48_000.0,
        max_block_frames: 512,
        input_channels: 2,
        output_channels: 2,
        realtime: false,
    });
    let Tail::Samples(n) = d.tail() else {
        panic!("expected a finite tail")
    };
    assert!(
        n > 48_000 * 200,
        "tail {n} too short for 2 s at 0.95 feedback"
    );
    validate(&*d.params()).unwrap();
}

#[test]
fn parameters_set_after_reset_apply_without_gliding() {
    // Hosts often activate first and set parameters just before playback.
    let mut d = Delay::default();
    d.prepare(&ProcessConfig {
        sample_rate: 48_000.0,
        max_block_frames: 64,
        input_channels: 2,
        output_channels: 2,
        realtime: true,
    });
    d.reset();
    d.params().mix.set_plain(1.0);
    let mut buffer = ichos::OwnedBuffer::new(2, 64);
    let mut out_events = ichos::EventOutput::with_capacity(4);
    buffer.channel_mut(0)[0] = 1.0;
    buffer.with_buffer(64, |b| {
        let mut ctx = ProcessContext {
            events: &[],
            output_events: &mut out_events,
            sidechain: &[],
            transport: Default::default(),
            sample_rate: 48_000.0,
        };
        d.process(b, &mut ctx);
    });
    assert_eq!(
        buffer.channel(0)[0],
        0.0,
        "a fully wet delay must not leak the dry signal"
    );
}

#[test]
fn synced_time_follows_the_host_tempo() {
    // 1/8 dotted at 90 bpm: 0.75 beats of 2/3 s = 0.5 s = 24000 samples
    let transport = Transport { playing: true, tempo: Some(90.0), position_beats: Some(0.0), ..Transport::default() };
    let out = impulse_response_at(transport, |d| {
        d.params().time.set_plain(100.0); // ignored while synced
        d.params().feedback.set_plain(0.0);
        d.params().mix.set_plain(1.0);
        d.params().sync.set(true);
    });
    let l = &out[0];
    assert!(l[..23_990].iter().all(|s| s.abs() < 1e-6), "nothing at the free time");
    assert!((l[24_000] - 1.0).abs() < 1e-3, "echo on the dotted eighth: {}", l[24_000]);
}
