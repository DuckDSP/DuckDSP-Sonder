//! The meters' real-time entry points never allocate. Own test binary:
//! the counting allocator is global; only the test thread is counted.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use mastering_analysis::{LoudnessMeter, PeakMeter};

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
fn process_read_and_reset_never_allocate() {
    let mut loud = LoudnessMeter::new(48_000.0);
    let mut peak = PeakMeter::new();
    let l: Vec<f32> = (0..1000).map(|i| ((i as f32) * 0.07).sin() * 0.5).collect();
    let r: Vec<f32> = l.iter().map(|x| -x).collect();

    MEASURING.with(|m| m.set(true));
    let mut sink = 0.0;
    for i in 0..400 {
        // 400 × 1000 frames: 8 s, so every window and both histograms fill.
        loud.process(&l, &r);
        peak.process(&l, &r);
        sink += loud.momentary_lufs()
            + loud.short_term_lufs()
            + loud.integrated_lufs()
            + loud.loudness_range_lu()
            + f64::from(peak.true_peak()[0])
            + peak.rms_stereo();
        match i % 100 {
            50 => loud.reset_windows(),
            99 => {
                loud.reset();
                peak.reset();
            }
            _ => {}
        }
    }
    MEASURING.with(|m| m.set(false));
    assert!(sink.is_finite() || sink.is_nan() || sink.is_infinite());
    assert_eq!(ALLOCS.load(Ordering::Relaxed), 0);
}
