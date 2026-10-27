# Sonder (DuckDSP) — prototype phase 0

Plugin de mastering modulaire en Rust. Phase 0 : validation du framework
(voir `docs/decisions/0001-framework-phase0.md`).

```sh
cargo test --workspace --features mastering-plugin/rt-paranoid   # Linux ou macOS
scripts/validate-macos.sh                                         # Mac : AUv2 + auval
```
Puis la checklist manuelle `docs/phase0-logic-checklist.md` dans Logic Pro.

## Crédits

- [Inter](https://github.com/rsms/inter) 4.1, police des libellés de l'interface,
  © The Inter Project Authors, SIL Open Font License 1.1
  (`crates/mastering-ui/assets/Inter-OFL.txt`).
- JetBrains Mono, police des valeurs, fournie par `truce-font`
  (SIL Open Font License 1.1).
