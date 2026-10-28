//! ADR 0005 É9: every value the API stores is one the host (AU, Float32
//! plain values, set through the normalized range) gives back unchanged.

use mastering_protocol::{EngineState, ParamChange, ParamId, ParamKind, apply_changes, host_value};

#[test]
fn applied_values_survive_the_host_round_trip() {
    let mut seed: u64 = 7;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut worst = 0.0f64;
    for id in ParamId::all() {
        let spec = id.spec();
        let ParamKind::Float { min, max, .. } = spec.kind else {
            continue;
        };
        for i in 0..2000 {
            let v = match i {
                0 => min,
                1 => max,
                2 => spec.kind.default_plain(),
                _ => min + rnd() * (max - min),
            };
            let h = host_value(spec, v);
            assert_eq!(h, f64::from(h as f32), "{}: {v} -> {h} not f32", spec.key);
            assert!((min..=max).contains(&h), "{}: {h}", spec.key);
            assert_eq!(
                spec.kind.denormalize(spec.kind.normalize(h)).to_bits(),
                h.to_bits(),
                "{}: {h} moves in the normalized round trip",
                spec.key
            );
            let ulp = v.abs().max(1e-30) * f64::from(f32::EPSILON);
            worst = worst.max((h - v).abs() / ulp);
        }
    }
    // A few dozen f32 steps at most (about 1e-5 relative): inaudible.
    assert!(worst <= 128.0, "worst {worst} f32 steps");
    let mut s = EngineState::default();
    apply_changes(
        &mut s,
        &[
            ParamChange::new("comp.makeup_db", 1.6),
            ParamChange::new("eq.band2.q", 0.7072),
        ],
    )
    .unwrap();
    for key in ["comp.makeup_db", "eq.band2.q"] {
        let v = s.get(ParamId::from_key(key).unwrap());
        assert_eq!(v, f64::from(v as f32), "{key}");
    }
}
