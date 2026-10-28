//! The EQ audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{ParametricEq, StereoProcessor};
use mastering_protocol::{EngineState, EqBand, EqChannel, FilterType, Slope};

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
    let defaults: [EqBand; 8] = std::array::from_fn(|i| EqBand::from_state(&state, i));
    let mut eq = ParametricEq::new();
    eq.prepare(48_000.0, 512);
    let mut l = vec![0.25f32; 512];
    let mut r = vec![-0.25f32; 512];

    MEASURING.with(|m| m.set(true));
    for i in 0..200usize {
        let b = EqBand {
            enabled: i % 7 != 0,
            kind: FilterType::ALL[i % 5],
            freq_hz: 30.0 * (1.0 + i as f64),
            gain_db: (i % 13) as f64 - 6.0,
            q: 0.3 + (i % 5) as f64,
            slope: Slope::ALL[i % 6],
            channel: EqChannel::ALL[i % 3],
        };
        eq.set_band(i % 8, &b);
        eq.set_bypass(i % 50 == 49);
        eq.process(&mut l, &mut r);
        if i % 64 == 63 {
            eq.snap(&defaults, false);
            eq.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
