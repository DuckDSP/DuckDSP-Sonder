//! The dynamic EQ audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{DynamicEq, StereoProcessor};
use mastering_protocol::{
    DYN_EQ_BAND_COUNT, DynEqBand, DynEqMode, DynEqType, EngineState, EqChannel,
};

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
fn process_set_band_snap_and_reset_never_allocate() {
    let state = EngineState::default();
    let defaults: [DynEqBand; DYN_EQ_BAND_COUNT] =
        std::array::from_fn(|i| DynEqBand::from_state(&state, i));
    let mut d = DynamicEq::new();
    d.prepare(48_000.0, 512);
    let mut l = vec![0.25f32; 512];
    let mut r = vec![-0.25f32; 512];

    MEASURING.with(|m| m.set(true));
    for i in 0..200usize {
        let b = DynEqBand {
            enabled: i % 7 != 0,
            kind: DynEqType::ALL[i % 3],
            freq_hz: 30.0 * (1.0 + i as f64),
            q: 0.3 + (i % 5) as f64,
            threshold_db: -((i % 60) as f64),
            ratio: 1.0 + (i % 9) as f64,
            range_db: (i % 13) as f64 - 6.0,
            mode: DynEqMode::ALL[i % 2],
            attack_ms: 1.0 + (i % 10) as f64,
            release_ms: 50.0 + (i % 10) as f64,
            channel: EqChannel::ALL[i % 3],
        };
        d.set_band(i % DYN_EQ_BAND_COUNT, &b);
        d.set_bypass(i % 50 == 49);
        d.process(&mut l, &mut r);
        let _ = d.gain_db();
        if i % 64 == 63 {
            d.snap(&defaults, false);
            d.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
