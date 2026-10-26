# Sonder (DuckDSP) — prototype phase 0

Plugin de mastering modulaire en Rust. Phase 0 : validation du framework
(voir `docs/decisions/0001-framework-phase0.md`).

```sh
cargo test --workspace --features mastering-plugin/rt-paranoid   # Linux ou macOS
scripts/validate-macos.sh                                         # Mac : AUv2 + auval
```
Puis la checklist manuelle `docs/phase0-logic-checklist.md` dans Logic Pro.
