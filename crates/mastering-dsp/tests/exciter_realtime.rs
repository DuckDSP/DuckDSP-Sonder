//! The exciter audio path never allocates. Own test binary: the counting
//! allocator is global. Only allocations made by the test thread while
//! measuring are counted: the test harness's own threads may allocate at
//! any time (seen on GitHub runners) and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_dsp::{Exciter, StereoProcessor};
use mastering_protocol::{EngineState, ExciterCharacter, ExciterOversampling, ExciterSettings};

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
    let defaults = ExciterSettings::from_state(&EngineState::default());
    let mut m = Exciter::new();
    m.prepare(48_000.0, 512);
    let mut l = vec![0.25f32; 512];
    let mut r = vec![-0.25f32; 512];

    MEASURING.with(|m| m.set(true));
    for i in 0..200usize {
        let mut s = defaults;
        s.bypass = i % 50 == 49;
        s.character = ExciterCharacter::ALL[(i / 3) % 4];
        s.oversampling = ExciterOversampling::ALL[(i / 7) % 3];
        s.drive_db = (i % 25) as f64;
        s.mix = (i % 11) as f64 / 10.0;
        s.tone_hz = 20.0 + 30.0 * i as f64;
        m.set_params(&s);
        m.process(&mut l, &mut r);
        if i % 64 == 63 {
            m.snap(&defaults);
            m.reset();
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
