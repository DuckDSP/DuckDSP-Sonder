//! The EQ audio path never allocates. Own test binary: the counting
//! allocator is global, and this file holds a single test so nothing
//! else runs concurrently.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{ParametricEq, StereoProcessor};
use mastering_protocol::{EngineState, EqBand, FilterType, Slope};

struct Counting;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards to the system allocator, only counting calls.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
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

    let before = ALLOCS.load(Ordering::Relaxed);
    for i in 0..200usize {
        let b = EqBand {
            enabled: i % 7 != 0,
            kind: FilterType::ALL[i % 5],
            freq_hz: 30.0 * (1.0 + i as f64),
            gain_db: (i % 13) as f64 - 6.0,
            q: 0.3 + (i % 5) as f64,
            slope: Slope::ALL[i % 6],
        };
        eq.set_band(i % 8, &b);
        eq.set_bypass(i % 50 == 49);
        eq.process(&mut l, &mut r);
        if i % 64 == 63 {
            eq.snap(&defaults, false);
            eq.reset();
        }
    }
    assert_eq!(ALLOCS.load(Ordering::Relaxed) - before, 0);
}
