# Journal des limitations et problèmes

- 2026-10-26 — truce-driver 6.3.0 : `Script::set_param` documenté
  « normalized » mais appliqué en valeur plaine. Contourné dans les tests.
- 2026-10-26 — truce 6.3.0 : automatisation AU appliquée par bloc
  (offset 0). À mesurer dans Logic.
- 2026-10-26 — Mac de Vincent (macOS 15.7.4, Xcode 26.2, arm64, Rust 1.97.0) :
  `scripts/validate-macos.sh` OK. 27/27 tests (dont la glue AU sans
  allocation), AUv2 arm64 signé ad hoc, `auval -strict` réussi + 5/5
  passes. Logs : ~/AI/mastering/plugin-rs/validation-logs/20261026-100949/.
  Logic Pro pas encore testé (checklist manuelle).
- 2026-10-26 — Signature ad hoc : distribution = Developer ID + notarisation
  à prévoir.
- 2026-10-26 — `assert_editor_lifecycle` instancie l'éditeur sans fenêtre
  réelle : l'ouverture/fermeture dans Logic reste à tester.
- 2026-10-26 — Vincent : ouverture et fonctionnement dans Logic OK (Stereo
  Out). Renommage : plugin « Sonder », éditeur « DuckDSP », AU
  `aufx Sndr Duck` (ancien `aufx MsP0 Vncn` désinstallé). Codes définitifs
  dès la première distribution.
