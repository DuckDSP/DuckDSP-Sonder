//! The compressor audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{Compressor, StereoProcessor};
use mastering_protocol::{CompressorSettings, Detection, EngineState};

struct Counting;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static MEASURING: Cell<bool> = const { Cell::new(false) };
}

fn count() {
    if MEASURING.try_with(Cell::get).unwrap_or(false) {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: forwards to the system allocator, only counting calls.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        count();
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn process_set_params_snap_and_reset_never_allocate() {
    let base = CompressorSettings::from_state(&EngineState::default());
    let mut c = Compressor::new();
    c.prepare(96_000.0, 512);
    let mut l: Vec<f32> = (0..512).map(|i| ((i as f32) * 0.05).sin() * 0.8).collect();
    let mut r = l.clone();

    MEASURING.with(|m| m.set(true));
    for i in 0..300usize {
        let s = CompressorSettings {
            bypass: i % 40 == 39,
            threshold_db: -((i % 50) as f64),
            ratio: 1.0 + (i % 19) as f64,
            attack_ms: 0.1 + (i % 7) as f64 * 10.0,
            release_ms: 10.0 + (i % 11) as f64 * 100.0,
            knee_db: (i % 25) as f64,
            makeup_db: (i % 13) as f64,
            detection: if i % 3 == 0 {
                Detection::Peak
            } else {
                Detection::Rms
            },
            stereo_link: (i % 5) as f64 / 4.0,
            sc_hpf_on: i % 2 == 0,
            sc_hpf_hz: 20.0 + (i % 9) as f64 * 50.0,
            mix: (i % 4) as f64 / 3.0,
            adaptive_release: i % 6 < 3,
            auto_gain: i % 8 < 4,
        };
        c.set_params(&s);
        c.process(&mut l, &mut r);
        let _ = c.gain_reduction_db();
        if i % 64 == 63 {
            c.snap(&base);
            c.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
