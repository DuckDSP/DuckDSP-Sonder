//! Factory presets for the hosts (ADR 0004 §3.6, point 11): the JSON
//! files of `mastering-ui` are the only source; `presets/Factory/*.preset`
//! (truce's authored format, turned into `.trucepreset` files by
//! `cargo truce install`) are generated from them.
//!
//! After changing a factory preset, regenerate with
//! `SONDER_BLESS_PRESETS=1 cargo test -p mastering-plugin --test factory_presets`.

use std::fmt::Write as _;
use std::path::PathBuf;

use mastering_protocol::{ParamId, Preset};
use mastering_ui::presets::FACTORY_JSON;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("presets/Factory")
}

/// Stable identity from the file stem (FNV-1a, shaped like a UUID): a
/// rename of the display name keeps it.
fn uuid(stem: &str) -> String {
    let mut h: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    for b in format!("com.duckdsp.sonder/{stem}").bytes() {
        h ^= u128::from(b);
        h = h.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013B);
    }
    let x = format!("{h:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &x[..8],
        &x[8..12],
        &x[12..16],
        &x[16..20],
        &x[20..]
    )
}

fn render(index: usize, stem: &str, preset: &Preset) -> String {
    let quote = |s: &str| format!("{s:?}");
    let mut out = format!(
        "# Generated from crates/mastering-ui/factory-presets/{stem}.json. Do not edit:\n\
         # SONDER_BLESS_PRESETS=1 cargo test -p mastering-plugin --test factory_presets\n\
         name = {}\nuuid = \"{}\"\ncategory = \"Factory\"\nauthor = {}\ncomment = {}\n",
        quote(&preset.name),
        uuid(stem),
        quote(&preset.author),
        quote(&preset.description),
    );
    if index == 0 {
        out.push_str("default = true\n");
    }
    out.push_str("\n[params]\n");
    for id in ParamId::all() {
        let spec = id.spec();
        writeln!(
            out,
            "{} = {:?}  # {}",
            spec.host_id,
            preset.state.get(id),
            spec.key
        )
        .unwrap();
    }
    out
}

#[test]
fn generated_presets_match_their_json() {
    let bless = std::env::var_os("SONDER_BLESS_PRESETS").is_some();
    if bless {
        let _ = std::fs::remove_dir_all(dir());
        std::fs::create_dir_all(dir()).unwrap();
    }
    for (i, (stem, json)) in FACTORY_JSON.iter().enumerate() {
        let preset = Preset::from_json(json).unwrap().preset;
        let want = render(i, stem, &preset);
        let path = dir().join(format!("{stem}.preset"));
        if bless {
            std::fs::write(&path, &want).unwrap();
        }
        let got = std::fs::read_to_string(&path).unwrap_or_default();
        assert_eq!(
            got,
            want,
            "{} is stale: regenerate (see the file header)",
            path.display()
        );
    }
    let files = std::fs::read_dir(dir()).unwrap().count();
    assert_eq!(
        files,
        FACTORY_JSON.len(),
        "stray files in {}",
        dir().display()
    );
}

/// truce's own reader (the one `cargo truce install` runs) gets every
/// parameter of every preset, at the plain value of the JSON.
#[test]
fn truce_reads_the_generated_presets() {
    let read =
        truce_build::presets::read_presets_dir(dir().parent().unwrap(), false, None).unwrap();
    assert_eq!(read.len(), FACTORY_JSON.len());
    for (stem, json) in FACTORY_JSON {
        let preset = Preset::from_json(json).unwrap().preset;
        let got = read.iter().find(|p| p.stem == stem).expect(stem);
        assert_eq!(got.meta.name, preset.name);
        assert_eq!(got.meta.category, "Factory");
        assert_eq!(got.meta.default, stem == FACTORY_JSON[0].0);
        assert_eq!(got.params.len(), ParamId::all().count(), "{stem}");
        for id in ParamId::all() {
            let (_, v) = got
                .params
                .iter()
                .find(|(h, _)| *h == id.spec().host_id)
                .unwrap();
            assert_eq!(*v, preset.state.get(id), "{stem} {}", id.spec().key);
        }
    }
}
