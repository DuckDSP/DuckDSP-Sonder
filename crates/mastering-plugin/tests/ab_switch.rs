//! A/B switch without a click (ADR 0004 É11): every parameter that
//! differs between the slots changes at the same frame, as the editor's
//! single gesture does, and the engine's smoothing and crossfades keep
//! the output free of steps.

use mastering_protocol::{EngineState, ParamId, Preset};
use mastering_renderer::{AutomationPoint, RenderOptions, StereoAudio, render};
use mastering_ui::presets::FACTORY_JSON;

const SR: f64 = 48_000.0;
const F: f64 = 997.0;

fn sine(frames: usize) -> StereoAudio {
    let mut a = StereoAudio::default();
    for i in 0..frames {
        let x = (0.5 * (2.0 * std::f64::consts::PI * F * i as f64 / SR).sin()) as f32;
        a.left.push(x);
        a.right.push(x);
    }
    a
}

/// Largest departure from a slowly varying sine: the residual of the
/// two-term sine recurrence. A step or a corner in the waveform (a
/// click) shows up here, a smooth level change barely does.
fn max_step(x: &[f32]) -> f32 {
    let c = (2.0 * (2.0 * std::f64::consts::PI * F / SR).cos()) as f32;
    x.windows(3)
        .map(|w| (w[2] + w[0] - c * w[1]).abs())
        .fold(0.0, f32::max)
}

fn preset(i: usize) -> EngineState {
    Preset::from_json(FACTORY_JSON[i].1).unwrap().preset.state
}

#[test]
fn switching_between_presets_makes_no_click() {
    let input = sine(96_000);
    let at = 48_000u64;
    // Init (everything off) against each preset that turns modules on.
    for (b, (stem, _)) in FACTORY_JSON.iter().enumerate().skip(1) {
        for (from, to) in [(preset(0), preset(b)), (preset(b), preset(0))] {
            let automation = ParamId::all()
                .filter(|&id| from.get(id) != to.get(id))
                .map(|id| AutomationPoint {
                    frame: at,
                    id,
                    plain: to.get(id),
                })
                .collect();
            let opts = RenderOptions {
                automation,
                ..RenderOptions::default()
            };
            let out = render(&input, SR, &from, &opts);
            // Steady state of each side, away from the switch.
            let settled = |s: &EngineState| {
                let o = render(&input, SR, s, &RenderOptions::default());
                max_step(&o.left[24_000..48_000]).max(max_step(&o.right[24_000..48_000]))
            };
            let bound = settled(&from).max(settled(&to));
            let a = at as usize;
            let around = max_step(&out.left[a - 4_800..a + 24_000])
                .max(max_step(&out.right[a - 4_800..a + 24_000]));
            // The same switch without smoothing: the two renders spliced.
            let hard = {
                let o = render(&input, SR, &to, &RenderOptions::default());
                let mut l = out.left[..a].to_vec();
                l.extend_from_slice(&o.left[a..]);
                max_step(&l[a - 4_800..a + 24_000])
            };
            // A click is a corner of about the size of the level change;
            // smoothed, the residual stays near the settled distortion.
            assert!(
                around <= bound + 1e-3 && around * 10.0 < hard,
                "{}: residual {around} around the switch, {bound} settled, {hard} unsmoothed",
                stem
            );
        }
    }
}
