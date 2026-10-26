//! The engine's real-time entry points never allocate. Own test binary:
//! the counting allocator is global, and this file holds a single test so
//! nothing else runs concurrently.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_engine::Engine;
use mastering_protocol::{EngineState, PARAM_COUNT, ParamId};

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
fn set_param_apply_state_process_and_reset_never_allocate() {
    let mut e = Engine::new();
    e.prepare(48_000.0, 256);
    let mut other = EngineState::default();
    other.set(ParamId::OUTPUT_GAIN, -4.0);
    let mut l = vec![0.25f32; 1000];
    let mut r = vec![-0.25f32; 1000];

    let before = ALLOCS.load(Ordering::Relaxed);
    for i in 0..300usize {
        let id = ParamId::from_index(i % PARAM_COUNT).unwrap();
        let (lo, hi) = id.spec().kind.bounds();
        e.set_param(id, lo + (hi - lo) * ((i * 37) % 100) as f64 / 99.0);
        // 1000 > max block 256: exercises chunking.
        e.process(&mut l, &mut r);
        match i % 50 {
            10 => e.apply_state(&other, false),
            20 => e.apply_state(&other, true),
            30 => e.reset(),
            _ => {}
        }
    }
    assert_eq!(ALLOCS.load(Ordering::Relaxed) - before, 0);
}
