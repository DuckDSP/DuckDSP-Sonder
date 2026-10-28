//! The multiband audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{MultibandDynamics, StereoProcessor};
use mastering_protocol::{Detection, EngineState, MbBandCount, MultibandSettings};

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
    let defaults = MultibandSettings::from_state(&EngineState::default());
    let mut m = MultibandDynamics::new();
    m.prepare(48_000.0, 512);
    let mut l = vec![0.25f32; 512];
    let mut r = vec![-0.25f32; 512];

    MEASURING.with(|m| m.set(true));
    for i in 0..200usize {
        let mut s = defaults;
        s.bypass = i % 50 == 49;
        s.band_count = MbBandCount::ALL[(i / 10) % 2];
        s.xover_hz = [60.0 + i as f64, 900.0, 3_000.0 + 10.0 * i as f64];
        s.detection = Detection::ALL[i % 2];
        for (b, p) in s.bands.iter_mut().enumerate() {
            p.threshold_db = -(((i + b) % 60) as f64);
            p.ratio = 1.0 + ((i + b) % 9) as f64;
            p.bypass = (i + b) % 7 == 0;
            p.solo = (i + b) % 11 == 0;
        }
        m.set_params(&s);
        m.process(&mut l, &mut r);
        let _ = m.gain_reduction_db();
        if i % 64 == 63 {
            m.snap(&defaults);
            m.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
