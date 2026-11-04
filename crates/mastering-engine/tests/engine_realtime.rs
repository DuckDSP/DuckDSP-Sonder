//! The engine's real-time entry points never allocate. Own test binary:
//! the counting allocator is global. Only allocations made by the test
//! thread while measuring are counted: the harness's own threads may
//! allocate at any time and are not the code under test.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_engine::Engine;
use mastering_protocol::{
    CompField, EngineState, LimiterField, Listen, ListenTap, PARAM_COUNT, ParamId,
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
fn set_param_apply_state_process_and_reset_never_allocate() {
    let mut e = Engine::new();
    e.prepare(48_000.0, 256);
    let mut other = EngineState::default();
    other.set(ParamId::OUTPUT_GAIN, -4.0);
    let mut l = vec![0.25f32; 1000];
    let mut r = vec![-0.25f32; 1000];

    MEASURING.with(|m| m.set(true));
    for i in 0..300usize {
        let id = ParamId::from_index(i % PARAM_COUNT).unwrap();
        let (lo, hi) = id.spec().kind.bounds();
        e.set_param(id, lo + (hi - lo) * ((i * 37) % 100) as f64 / 99.0);
        // 1000 > max block 256: exercises chunking.
        e.process(&mut l, &mut r);
        let _ = e.take_meters();
        match i % 50 {
            // Keep the compressor running (its default is bypassed).
            5 => e.set_param(ParamId::comp(CompField::Bypass), 0.0),
            6 => e.set_param(ParamId::limiter(LimiterField::Bypass), 0.0),
            10 => e.apply_state(&other, false),
            20 => e.apply_state(&other, true),
            30 => e.reset(),
            40 => e.reset_integrated(),
            // Listening controls (ADR 0008), every tap in turn.
            45 => e.set_listen(Listen::Delta(
                ListenTap::ALL[(i / 50) % ListenTap::ALL.len()],
            )),
            47 => e.set_listen(Listen::Solo(
                mastering_protocol::ChainModule::ALL[(i / 50) % 6],
            )),
            49 => e.set_listen(Listen::Sidechain),
            48 => e.set_listen(Listen::Off),
            46 => e.set_monitor(mastering_protocol::Monitor::decode((i / 50) as u32 % 8)),
            _ => {}
        }
    }
    MEASURING.with(|m| m.set(false));
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
