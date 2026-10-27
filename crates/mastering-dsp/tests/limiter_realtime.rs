//! The limiter audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted (see compressor_realtime.rs).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{StereoProcessor, TruePeakLimiter};
use mastering_protocol::{EngineState, LimiterSettings, TpOversampling};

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
    let base = LimiterSettings::from_state(&EngineState::default());
    let mut lim = TruePeakLimiter::new();
    lim.prepare(192_000.0, 512);
    let mut l: Vec<f32> = (0..512).map(|i| ((i as f32) * 0.05).sin() * 1.8).collect();
    let mut r = l.clone();

    MEASURING.with(|m| m.set(true));
    for i in 0..300usize {
        let s = LimiterSettings {
            bypass: i % 40 == 39,
            input_db: (i % 25) as f64,
            ceiling_db: -((i % 13) as f64),
            release_ms: 1.0 + (i % 11) as f64 * 90.0,
            auto_release: i % 2 == 0,
            tp_oversampling: if i % 3 == 0 {
                TpOversampling::X8
            } else {
                TpOversampling::X4
            },
        };
        lim.set_params(&s);
        lim.process(&mut l, &mut r);
        let _ = lim.gain_reduction_db();
        if i % 64 == 63 {
            lim.snap(&base);
            lim.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
