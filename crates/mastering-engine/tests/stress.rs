//! Phase 6 robustness: every parameter set at random (bounds included)
//! while the engine runs hot material in blocks of random size, at every
//! supported sample rate. The output stays finite (with every gain at its maximum, a
//! legitimate level can reach far above 0 dBFS), and with
//! the limiter on (always last in the chain) the sample peak stays under
//! its ceiling, whatever the modules before it do.

use mastering_engine::Engine;
use mastering_protocol::{LimiterField, PARAM_COUNT, ParamId};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Bounds, middle values and random values, for every parameter.
fn randomize(e: &mut Engine, rng: &mut Rng, limiter_on: bool) {
    for i in 0..PARAM_COUNT {
        let id = ParamId::from_index(i).unwrap();
        let (lo, hi) = id.spec().kind.bounds();
        let v = match rng.below(4) {
            0 => lo,
            1 => hi,
            _ => lo + (hi - lo) * rng.unit(),
        };
        e.set_param(id, v);
    }
    e.set_param(ParamId::GLOBAL_BYPASS, 0.0);
    e.set_param(
        ParamId::limiter(LimiterField::Bypass),
        if limiter_on { 0.0 } else { 1.0 },
    );
}

/// Hot program-like input: full-scale square bursts, DC, noise, silence.
fn input(rng: &mut Rng, sr: f64, n: usize) -> (Vec<f32>, Vec<f32>) {
    let mut l = Vec::with_capacity(n);
    let mut r = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr;
        let section = (t * 4.0) as usize % 4;
        let noise = rng.unit() * 2.0 - 1.0;
        let (a, b) = match section {
            0 => {
                let sq = if (t * 60.0).fract() < 0.5 { 1.0 } else { -1.0 };
                (sq, -sq)
            }
            1 => (0.9, 0.9 * noise),
            2 => (noise, noise),
            _ => (0.0, 0.0),
        };
        l.push(a as f32);
        r.push(b as f32);
    }
    (l, r)
}

#[test]
fn random_settings_and_block_sizes_stay_finite_and_under_the_ceiling() {
    let mut rng = Rng(0x5eed_0006);
    let max_block = 1024;
    for sr in [44_100.0, 48_000.0, 88_200.0, 96_000.0, 192_000.0] {
        for round in 0..6 {
            let limiter_on = round % 2 == 0;
            let mut e = Engine::new();
            e.prepare(sr, max_block);
            randomize(&mut e, &mut rng, limiter_on);

            let n = (sr * 1.5) as usize;
            let (mut l, mut r) = input(&mut rng, sr, n);
            let mut pos = 0;
            let mut changes = 0;
            while pos < n {
                // 1..=2048: also above the prepared maximum (chunked).
                let len = (1 + rng.below(2048)).min(n - pos);
                e.process(&mut l[pos..pos + len], &mut r[pos..pos + len]);
                pos += len;
                // Automation in the middle of the run.
                if rng.below(8) == 0 && changes < 4 && pos < n - (sr * 0.5) as usize {
                    randomize(&mut e, &mut rng, limiter_on);
                    changes += 1;
                }
            }
            // The limiter's ceiling may have moved with the automation:
            // check the tail after the last change against the current one.
            let ceiling_now =
                10f64.powf(e.state().get(ParamId::limiter(LimiterField::Ceiling)) / 20.0) as f32;
            assert!(
                l.iter().chain(&r).all(|x| x.is_finite()),
                "{sr} Hz round {round}: non-finite output"
            );
            if limiter_on {
                // Last 0.25 s: no change in the last 0.5 s, every ramp has settled.
                let tail = n - (sr * 0.25) as usize;
                let tail_peak = l[tail..]
                    .iter()
                    .chain(&r[tail..])
                    .fold(0f32, |m, x| m.max(x.abs()));
                // Dither (TPDF, 16 bits at most) may add one LSB.
                let margin = 2.0 / 32_768.0;
                assert!(
                    tail_peak <= ceiling_now + margin,
                    "{sr} Hz round {round}: {tail_peak} over ceiling {ceiling_now}"
                );
            }
        }
    }
}
