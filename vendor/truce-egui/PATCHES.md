# truce-egui 6.3.0, patched for Sonder

Source : crates.io `truce-egui` 6.3.0 (copie intégrale, premier commit de ce
dossier) ; licence : voir `LICENSE` (Truce License 1.0, MIT ou Apache-2.0).
Utilisé via `[patch.crates-io]` dans le `Cargo.toml` du workspace.

## Patch 1 : prise en compte du `zoom_factor` d'egui (2026-10-26)

Fichier : `src/editor.rs`.

Le `zoom_factor` d'egui multiplie les pixels par point. L'intégration amont
passait à egui la taille de la fenêtre et la position du pointeur en points
de fenêtre, sans les diviser par le zoom. Effets constatés dans Logic par
Vincent : contenu rogné à 200 %, trop petit et mal calé à 75 %, clics
décalés par rapport aux boutons. Correctif : `screen_rect`, `PointerMoved`
et la molette divisés par `zoom_factor()`. Validé dans Logic le 26/10.

À proposer en amont (truce-audio/truce).
