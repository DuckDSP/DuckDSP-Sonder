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

## Patch 2 : rendu plus tôt après un redimensionnement sous macOS (2026-10-26)

Fichier : `src/editor.rs`, constante `RESIZE_SETTLE`.

Problème signalé par Vincent dans Logic (É7, 26/10) : après un zoom ou un
relâchement de la poignée, l'ancienne image reste affichée étirée environ
0,5 s (flou), puis le rendu net apparaît. Cause : après un
redimensionnement, truce-egui attend que la taille soit stable depuis
`RESIZE_SETTLE` (300 ms) avant de repeindre, pour éviter des blocages du
thread graphique de l'hôte pendant un redimensionnement continu (mesurés
sous Windows).

Correctif : 50 ms sous macOS, 300 ms ailleurs (inchangé). Dans Logic, une
fenêtre AUv2 n'est jamais redimensionnée en continu par l'hôte (bords
inopérants, ADR 0003) : chaque redimensionnement vient de l'éditeur
(boutons de zoom, poignée au relâchement), une seule fois. 50 ms laissent
à AppKit le temps de finir sa mise en page avant le premier rendu.

À valider dans Logic (ADR 0004, É1). À proposer en amont avec le patch 1.
