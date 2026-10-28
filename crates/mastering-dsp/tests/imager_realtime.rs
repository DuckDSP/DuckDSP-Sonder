//! The imager audio path and the correlation meter never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{CorrelationMeter, StereoImager, StereoProcessor};
use mastering_protocol::{EngineState, ImagerSettings};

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
    let defaults = ImagerSettings::from_state(&EngineState::default());
    let mut m = StereoImager::new();
    m.prepare(48_000.0, 512);
    let mut meter = CorrelationMeter::new(48_000.0);
    let mut l = vec![0.25f32; 512];
    let mut r = vec![-0.25f32; 512];

    MEASURING.with(|m| m.set(true));
    for i in 0..200usize {
        let mut s = defaults;
        s.bypass = i % 50 == 49;
        s.xover_hz = [60.0 + i as f64, 900.0, 3_000.0 + 10.0 * i as f64];
        for (b, w) in s.width.iter_mut().enumerate() {
            *w = ((i + b) % 21) as f64 / 10.0;
        }
        s.mono_bass = i % 3 == 0;
        s.mono_freq_hz = 20.0 + i as f64;
        m.set_params(&s);
        m.process(&mut l, &mut r);
        for (&a, &b) in l.iter().zip(&r) {
            meter.push(f64::from(a), f64::from(b));
        }
        let _ = (meter.correlation(), meter.mono_loss_db());
        if i % 64 == 63 {
            m.snap(&defaults);
            m.reset();
            meter.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
