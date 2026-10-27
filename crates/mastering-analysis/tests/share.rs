//! Audio → UI ring under contention (ADR 0004 É4): a producer and a
//! consumer on two threads, numbered frames, blocks of 1 to 1024 frames.
//! Every window the reader declares valid must be one contiguous stretch
//! of the stream ending where it says.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use mastering_analysis::share::{MAX_PUSH, RING_CAPACITY, ReadResult, StereoRing};

/// Frame `k` is stored as the bits of `k` (left) and `!k` (right), so a
/// frame from another time or a mixed frame cannot pass for a good one.
fn frame(k: u64) -> (f32, f32) {
    #[allow(clippy::cast_possible_truncation)]
    let k = k as u32;
    (f32::from_bits(k), f32::from_bits(!k))
}

fn run(ring: StereoRing, total: u64, windows: &[usize]) -> (u64, u64) {
    let ring = Arc::new(ring);
    let done = Arc::new(AtomicBool::new(false));
    let producer = {
        let (ring, done) = (ring.clone(), done.clone());
        std::thread::spawn(move || {
            let mut l = vec![0.0f32; MAX_PUSH];
            let mut r = vec![0.0f32; MAX_PUSH];
            let mut k = 0u64;
            let mut seed = 0x2545_f491u32;
            while k < total {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = 1 + (seed as usize % MAX_PUSH);
                for i in 0..n {
                    (l[i], r[i]) = frame(k + i as u64);
                }
                ring.push(&l[..n], &r[..n]);
                k += n as u64;
            }
            done.store(true, Ordering::Release);
        })
    };

    let (mut ok, mut torn) = (0u64, 0u64);
    let mut bufs: Vec<(Vec<f32>, Vec<f32>)> = windows
        .iter()
        .map(|&n| (vec![0.0; n], vec![0.0; n]))
        .collect();
    let mut w = 0;
    while !done.load(Ordering::Acquire) {
        let (l, r) = &mut bufs[w % windows.len()];
        w += 1;
        match ring.read_latest(l, r) {
            ReadResult::Ok { end } => {
                let start = end - l.len() as u64;
                for (i, (&a, &b)) in l.iter().zip(r.iter()).enumerate() {
                    let (ea, eb) = frame(start + i as u64);
                    assert!(
                        a.to_bits() == ea.to_bits() && b.to_bits() == eb.to_bits(),
                        "window of {} ending at {end}: frame {i} is {:#x}/{:#x}",
                        l.len(),
                        a.to_bits(),
                        b.to_bits()
                    );
                }
                ok += 1;
            }
            ReadResult::Torn => torn += 1,
            ReadResult::NotEnough { written } => assert!(written < l.len() as u64),
        }
    }
    producer.join().unwrap();
    (ok, torn)
}

#[test]
fn valid_windows_are_contiguous() {
    // The plugin's ring, up to the longest window it allows.
    let (ok, torn) = run(
        StereoRing::new(),
        60_000_000,
        &[64, 1024, 8192, 32_768, RING_CAPACITY - MAX_PUSH],
    );
    assert!(ok > 0, "no valid read");
    eprintln!("full ring: valid reads {ok}, torn {torn}");
}

#[test]
fn small_ring_lapped_constantly_never_passes_a_torn_window() {
    // A 4096-frame ring: the writer laps the reader all the time, so the
    // reader's checks run often on both sides. The exact interleaving the
    // MAX_PUSH margin guards against (writer stalled mid-push while the
    // reader finishes) is too rare to hit here: the unit test
    // `in_flight_push_over_the_window_is_torn` replays it step by step.
    let ring = StereoRing::with_capacity(4096);
    let max = ring.max_window();
    let (ok, torn) = run(ring, 200_000_000, &[256, 1024, 2048, max]);
    assert!(ok > 0 && torn > 0, "valid {ok}, torn {torn}");
    eprintln!("small ring: valid reads {ok}, torn {torn}");
}

#[test]
#[should_panic(expected = "longer than the ring")]
fn window_longer_than_the_margin_is_refused() {
    let ring = StereoRing::new();
    let n = RING_CAPACITY - MAX_PUSH + 1;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    let _ = ring.read_latest(&mut l, &mut r);
}
