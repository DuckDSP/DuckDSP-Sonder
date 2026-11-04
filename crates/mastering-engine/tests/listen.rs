//! Listening controls (ADR 0008): delta of one stage, faded in and out,
//! never heard by the meters.

use mastering_engine::Engine;
use mastering_protocol::{ChainModule, CompField, EngineState, Listen, ListenTap, ParamId};

const SR: f64 = 48_000.0;
const BLOCK: usize = 256;

fn signal(n: usize, amp: f64) -> (Vec<f32>, Vec<f32>) {
    let l = (0..n)
        .map(|i| (amp * (std::f64::consts::TAU * 110.0 * i as f64 / SR).sin()) as f32)
        .collect();
    let r = (0..n)
        .map(|i| (amp * (std::f64::consts::TAU * 330.0 * i as f64 / SR).cos()) as f32)
        .collect();
    (l, r)
}

fn engine(s: &EngineState) -> Engine {
    let mut e = Engine::new();
    e.prepare(SR, BLOCK);
    e.apply_state(s, true);
    e
}

fn squashing() -> EngineState {
    let mut s = EngineState::default();
    for (f, v) in [
        (CompField::Bypass, 0.0),
        (CompField::Threshold, -30.0),
        (CompField::Ratio, 8.0),
        (CompField::Attack, 1.0),
        (CompField::Release, 50.0),
    ] {
        s.set(ParamId::comp(f), v);
    }
    s
}

/// Render `input`, switching to `listen` at frame `at`.
fn render(e: &mut Engine, input: &(Vec<f32>, Vec<f32>), at: usize, listen: Listen) -> Vec<f32> {
    let (mut l, mut r) = input.clone();
    let mut start = 0;
    while start < l.len() {
        if start <= at && at < start + BLOCK {
            e.set_listen(listen);
        }
        let end = (start + BLOCK).min(l.len());
        e.process(&mut l[start..end], &mut r[start..end]);
        start = end;
    }
    l.into_iter().chain(r).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0.0f32, |m, v| m.max(v.abs()))
}

fn tail(x: &[f32], n: usize) -> Vec<f32> {
    // Last quarter of each channel.
    let (l, r) = x.split_at(n);
    l[3 * n / 4..]
        .iter()
        .chain(&r[3 * n / 4..])
        .copied()
        .collect()
}

const N: usize = 48_000;
/// −90 dBFS.
const SILENT: f32 = 3.2e-5;

#[test]
fn delta_of_a_neutral_stage_is_silent() {
    let input = signal(N, 0.3);
    for tap in [ListenTap::Module(ChainModule::Eq), ListenTap::Limiter] {
        let mut e = engine(&EngineState::default());
        let y = render(&mut e, &input, 0, Listen::Delta(tap));
        assert!(
            peak(&tail(&y, N)) < SILENT,
            "{tap:?}: {}",
            peak(&tail(&y, N))
        );
    }
}

#[test]
fn delta_of_a_working_compressor_is_what_it_removes() {
    let input = signal(N, 0.5);
    let s = squashing();
    let master = render(&mut engine(&s), &input, usize::MAX, Listen::Off);
    let mut e = engine(&s);
    let delta = render(
        &mut e,
        &input,
        0,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor)),
    );
    // Only the compressor works (the limiter idles at this level), so
    // master + delta = the input delayed by the chain latency.
    let d = e.latency_samples() as usize;
    let (dl, dr) = delta.split_at(N);
    let (ml, mr) = master.split_at(N);
    let mut worst = 0.0f32;
    for i in 3 * N / 4..N {
        worst = worst
            .max((ml[i] + dl[i] - input.0[i - d]).abs())
            .max((mr[i] + dr[i] - input.1[i - d]).abs());
    }
    assert!(
        peak(&tail(&delta, N)) > 0.05,
        "the compressor removes something"
    );
    assert!(worst < 1e-5, "{worst}");
}

#[test]
fn meters_never_hear_the_listening_signal() {
    let input = signal(N, 0.5);
    let s = squashing();
    let mut a = engine(&s);
    let mut b = engine(&s);
    render(&mut a, &input, usize::MAX, Listen::Off);
    render(
        &mut b,
        &input,
        0,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor)),
    );
    let (ma, mut mb) = (a.take_meters(), b.take_meters());
    assert_ne!(mb.listen, 0, "the frame says listening is on");
    mb.listen = 0;
    assert_eq!(format!("{ma:?}"), format!("{mb:?}"));
}

#[test]
fn switching_off_fades_back_to_the_master_bit_exact() {
    let input = signal(N, 0.5);
    let s = squashing();
    let master = render(&mut engine(&s), &input, usize::MAX, Listen::Off);
    let mut e = engine(&s);
    e.set_listen(Listen::Delta(ListenTap::Limiter));
    let y = render(&mut e, &input, N / 2, Listen::Off);
    let (a, b) = (tail(&y, N), tail(&master, N));
    let bad: Vec<_> = a
        .iter()
        .zip(&b)
        .enumerate()
        .filter(|(_, (x, y))| x != y)
        .take(3)
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(e.listen_target(), Listen::Off);
}

#[test]
fn switching_has_no_click() {
    // A tone the compressor leaves alone: master and delta ramps only.
    let input = signal(N, 0.5);
    let s = squashing();
    let mut e = engine(&s);
    let y = render(
        &mut e,
        &input,
        N / 2,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor)),
    );
    let (l, _) = y.split_at(N);
    let step = l
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    // The 110 Hz sine at 0.5 moves at most ~0.0072 per sample.
    assert!(step < 0.02, "{step}");
}

#[test]
fn solo_plays_the_module_alone() {
    use mastering_dsp::{Compressor, StereoProcessor};
    use mastering_protocol::{CompressorSettings, EqField, ExciterField};
    // Other modules work too (an EQ boost, the exciter): soloing the
    // compressor gives the input through a compressor alone, delayed by
    // the chain latency.
    let mut s = squashing();
    s.set(ParamId::EQ_BYPASS, 0.0);
    s.set(ParamId::eq(0, EqField::Enabled), 1.0);
    s.set(ParamId::eq(0, EqField::Gain), 6.0);
    s.set(ParamId::exciter(ExciterField::Bypass), 0.0);
    s.set(ParamId::exciter(ExciterField::Mix), 100.0);
    s.set(ParamId::exciter(ExciterField::Drive), 12.0);
    let input = signal(N, 0.5);
    let mut e = engine(&s);
    let y = render(&mut e, &input, 0, Listen::Solo(ChainModule::Compressor));
    let mut c = Compressor::new();
    c.prepare(SR, BLOCK);
    c.snap(&CompressorSettings::from_state(&s));
    let (mut l, mut r) = input.clone();
    for (a, b) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)) {
        c.process(a, b);
    }
    let d = e.latency_samples() as usize;
    let (yl, yr) = y.split_at(N);
    let mut worst = 0.0f32;
    for i in 3 * N / 4..N {
        worst = worst
            .max((yl[i] - l[i - d]).abs())
            .max((yr[i] - r[i - d]).abs());
    }
    assert!(worst < 1e-6, "{worst}");
    // A neutral module alone is the input.
    let y = render(
        &mut engine(&s),
        &input,
        0,
        Listen::Solo(ChainModule::Imager),
    );
    let (yl, _) = y.split_at(N);
    assert_eq!(yl[3 * N / 4..], input.0[3 * N / 4 - d..N - d]);
}

fn render_monitor(
    e: &mut Engine,
    input: &(Vec<f32>, Vec<f32>),
    m: mastering_protocol::Monitor,
) -> Vec<f32> {
    e.set_monitor(m);
    render(e, input, usize::MAX, Listen::Off)
}

#[test]
fn monitor_matrices_after_the_fade() {
    use mastering_protocol::{Monitor, MonitorMode};
    let input = signal(N, 0.3);
    let s = EngineState::default();
    let master = render(&mut engine(&s), &input, usize::MAX, Listen::Off);
    let (ml, mr) = master.split_at(N);
    for (mon, f) in [
        (
            Monitor {
                mode: MonitorMode::Mono,
                swap: false,
            },
            (|l: f32, r: f32| (0.5 * l + 0.5 * r, 0.5 * l + 0.5 * r)) as fn(f32, f32) -> (f32, f32),
        ),
        (
            Monitor {
                mode: MonitorMode::Side,
                swap: false,
            },
            |l, r| (0.5 * l - 0.5 * r, 0.5 * l - 0.5 * r),
        ),
        (
            Monitor {
                mode: MonitorMode::Stereo,
                swap: true,
            },
            |l, r| (r, l),
        ),
    ] {
        let mut e = engine(&s);
        let y = render_monitor(&mut e, &input, mon);
        let (yl, yr) = y.split_at(N);
        for i in N / 2..N {
            let (el, er) = f(ml[i], mr[i]);
            assert!(
                (yl[i] - el).abs() < 1e-6 && (yr[i] - er).abs() < 1e-6,
                "{mon:?} at {i}"
            );
        }
        assert_eq!(e.monitor(), mon);
        // Meters stay on the stereo master.
        let mut plain = engine(&s);
        render(&mut plain, &input, usize::MAX, Listen::Off);
        let (a, mut b) = (plain.take_meters(), e.take_meters());
        assert_ne!(b.monitor, 0);
        b.monitor = 0;
        assert_eq!(format!("{a:?}"), format!("{b:?}"));
    }
}

#[test]
fn monitor_switch_has_no_click_and_back_is_exact() {
    use mastering_protocol::{Monitor, MonitorMode};
    let input = signal(N, 0.5);
    let s = EngineState::default();
    let master = render(&mut engine(&s), &input, usize::MAX, Listen::Off);
    let mut e = engine(&s);
    let (mut l, mut r) = input.clone();
    let mut start = 0;
    while start < N {
        if start == 64 * BLOCK {
            e.set_monitor(Monitor {
                mode: MonitorMode::Side,
                swap: false,
            });
        }
        if start == 128 * BLOCK {
            e.set_monitor(Monitor::default());
        }
        let end = (start + BLOCK).min(N);
        e.process(&mut l[start..end], &mut r[start..end]);
        start = end;
    }
    let step = l
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    assert!(step < 0.05, "{step}");
    assert_eq!(&l[3 * N / 4..], &master[3 * N / 4..N]);
}

#[test]
fn hear_plays_the_compressor_sidechain() {
    // Filter off: the sidechain is the compressor's input (here the
    // input, the EQ before it being neutral), delayed by the chain.
    let input = signal(N, 0.5);
    let s = squashing();
    let mut e = engine(&s);
    let y = render(&mut e, &input, 0, Listen::Sidechain);
    let d = e.latency_samples() as usize;
    let (l, _) = y.split_at(N);
    assert_eq!(&l[3 * N / 4..], &input.0[3 * N / 4 - d..N - d]);
    // Filter on at its top (500 Hz): the 110 Hz left tone is cut
    // (12 dB/oct, about −13 dB).
    let mut f = s;
    f.set(ParamId::comp(CompField::ScHpfOn), 1.0);
    f.set(ParamId::comp(CompField::ScHpfFreq), 500.0);
    let mut e = engine(&f);
    let y = render(&mut e, &input, 0, Listen::Sidechain);
    let p = peak(&y[3 * N / 4..N]);
    assert!(p < 0.05 && p > 0.0, "{p}");
    assert_eq!(e.take_meters().listen, Listen::Sidechain.encode());
}

#[test]
fn delta_compensates_drive_and_makeup() {
    use mastering_protocol::LimiterField;
    // Limiter driven +6 dB, the signal staying under the ceiling: no
    // reduction, so nothing to hear (not the 6 dB level change).
    let input = signal(N, 0.2);
    let mut s = EngineState::default();
    s.set(ParamId::limiter(LimiterField::Bypass), 0.0);
    s.set(ParamId::limiter(LimiterField::Input), 6.0);
    let y = render(
        &mut engine(&s),
        &input,
        0,
        Listen::Delta(ListenTap::Limiter),
    );
    assert!(
        peak(&tail(&y, N)) < SILENT,
        "limiter: {}",
        peak(&tail(&y, N))
    );
    // Compressor with +6 dB makeup and a threshold above the signal.
    let mut s = EngineState::default();
    for (f, v) in [
        (CompField::Bypass, 0.0),
        (CompField::Threshold, 0.0),
        (CompField::Makeup, 6.0),
    ] {
        s.set(ParamId::comp(f), v);
    }
    let y = render(
        &mut engine(&s),
        &input,
        0,
        Listen::Delta(ListenTap::Module(ChainModule::Compressor)),
    );
    assert!(
        peak(&tail(&y, N)) < SILENT,
        "compressor: {}",
        peak(&tail(&y, N))
    );
    // Driven into the ceiling, the limiter's delta is what it takes off.
    let loud = signal(N, 0.9);
    let mut s = EngineState::default();
    s.set(ParamId::limiter(LimiterField::Bypass), 0.0);
    s.set(ParamId::limiter(LimiterField::Input), 6.0);
    let y = render(&mut engine(&s), &loud, 0, Listen::Delta(ListenTap::Limiter));
    assert!(peak(&tail(&y, N)) > 0.1);
}

#[test]
fn delta_of_neutral_phase_shifting_modules_is_silent() {
    use mastering_protocol::{ExciterField, ImagerField, MbBandField, MbField};
    // Crossovers (multiband, imager) and resampling (exciter) shift the
    // phase without processing anything: the Delta stays silent, makeup
    // and output gain included.
    let input = signal(N, 0.3);
    let mut mb = EngineState::default();
    mb.set(ParamId::mb(MbField::Bypass), 0.0);
    for b in 0..4 {
        mb.set(ParamId::mb_band(b, MbBandField::Threshold), 0.0);
        mb.set(ParamId::mb_band(b, MbBandField::Makeup), 2.0);
    }
    let mut im = EngineState::default();
    im.set(ParamId::imager(ImagerField::Bypass), 0.0);
    let mut ex = EngineState::default();
    for (f, v) in [
        (ExciterField::Bypass, 0.0),
        (ExciterField::Drive, 12.0),
        (ExciterField::Mix, 0.0),
        (ExciterField::Output, 3.0),
        (ExciterField::Oversampling, 2.0),
    ] {
        ex.set(ParamId::exciter(f), v);
    }
    for (s, m) in [
        (mb, ChainModule::Multiband),
        (im, ChainModule::Imager),
        (ex, ChainModule::Exciter),
    ] {
        let y = render(
            &mut engine(&s),
            &input,
            0,
            Listen::Delta(ListenTap::Module(m)),
        );
        assert!(peak(&tail(&y, N)) < SILENT, "{m:?}: {}", peak(&tail(&y, N)));
    }
    // At work, the Delta is what they change.
    let mut im = EngineState::default();
    im.set(ParamId::imager(ImagerField::Bypass), 0.0);
    im.set(ParamId::imager(ImagerField::Width1), 180.0);
    let y = render(
        &mut engine(&im),
        &input,
        0,
        Listen::Delta(ListenTap::Module(ChainModule::Imager)),
    );
    assert!(peak(&tail(&y, N)) > 0.01);
}
