# ADR 0003 : patchs locaux de truce pour le redimensionnement AUv2

Statut : **accepté le 2026-10-26** (validation dans Logic par Vincent). Date : 2026-10-26.
Contexte : ADR 0001 §4 (« si le redimensionnement piloté par le plugin échoue : patch amont de truce »), ADR 0002 étape É1.

## Problème (constaté dans Logic Pro, Mac de Vincent)

Avec truce 6.3.0, l'éditeur egui de Sonder (zoom 75–200 % et poignée) :
1. agrandissait son contenu sans agrandir la fenêtre de Logic (contenu rogné) ;
2. à zoom ≠ 100 %, débordait ou sous-remplissait la fenêtre et décalait les clics ;
3. ne réagissait pas aux bords de la fenêtre de Logic.

Causes, établies en lisant les sources et avec des journaux temporaires dans Logic :
1. `truce-au/shim/au_v2_view.m` : le conteneur NSView remis à l'hôte est figé et ignore tout redimensionnement. De plus, Logic héberge les AUv2 hors processus (AUHostingServiceXPC) et ne voit que la vue parente du conteneur dans une fenêtre de service.
2. `truce-egui/src/editor.rs` : la taille de fenêtre et le pointeur ne sont pas divisés par le `zoom_factor` d'egui.
3. La fenêtre de service de Logic n'a pas le style « resizable » : tirer ses bords n'envoie aucun `setFrameSize:` au plugin.

## Décision

- Deux crates truce sont copiés **dans le dépôt** (`vendor/truce-au`, `vendor/truce-egui`) et branchés par `[patch.crates-io]`. Version épinglée 6.3.0, comme le reste de truce.
- Chaque copie est commitée d'abord **intacte** (sources crates.io + licences amont), puis patchée dans un commit séparé : le diff exact reste lisible avec `git diff` entre les deux. Chaque dossier a un `PATCHES.md` (problème, correctif, validation).
- Patchs minimaux : conteneur AUv2 qui suit la vue de l'éditeur et redimensionne une fois la fenêtre de service (comme le wrapper AUv2 de JUCE) ; zoom egui correctement pris en compte. Les éditeurs non redimensionnables gardent le comportement amont.
- **Limitation acceptée par Vincent** : en AUv2 dans Logic, on redimensionne par les boutons de zoom et la poignée interne, pas par les bords de la fenêtre (refus côté Logic, pas côté plugin). L'AUv3 reste la piste si ce point devient nécessaire.

## Conséquences

- Mise à jour de truce : refaire la copie intacte à la nouvelle version, réappliquer les patchs (ou les abandonner s'ils sont intégrés en amont), revalider dans Logic.
- Proposition à faire en amont (truce-audio/truce) pour les deux correctifs, afin de pouvoir supprimer `vendor/`.
- Rien ne dépend d'un chemin hors du dépôt.

## Preuves

- Linux : `cargo test --workspace --all-features` 28/28, clippy `-D warnings` propre.
- Mac (26/10, Remote Control) : version finale (sans journaux) : `validate-macos.sh` OK (28 tests, build AU, arch, signature, auval, auval répété), « AU VALIDATION SUCCEEDED ». Le `editor.rs` de truce-egui testé sur le Mac diffère du dépôt par la mise en forme seulement (mêmes trois corrections).
- Logic (Vincent, 26/10) : zoom 75–200 % et poignée OK (fenêtre ajustée, pas de rognage), souris juste, rendu Retina net, taille conservée à la réouverture, gain et bypass OK, pas de clignotement ; bords de fenêtre inopérants (limitation ci-dessus).
- Logic, contrôle final (Vincent, 26/10) : boutons de zoom OK ; poignée fonctionnelle mais pas fluide : pendant le glisser, la fenêtre précède le rendu egui (bandes noires d'une image) et l'échelle avance par paliers. Cause identifiée : truce-egui diffère volontairement la reconfiguration de la surface (`RESIZE_DEBOUNCE_CAP` 250 ms) et le rendu (`RESIZE_SETTLE` 300 ms) pendant un redimensionnement, réglages motivés par des blocages mesurés sous Windows mais actifs aussi sur macOS. Fluidité de la poignée reportée à É7 (GUI) par décision de Vincent ; pistes : délais réduits sous macOS, ou redimensionnement au relâchement.

## Avenant (É8, 26/10) : automatisation AUv2 au bon échantillon

Même mécanisme (copie dans `vendor/truce-au`, patch séparé, `PATCHES.md`
patch 2), pour un défaut trouvé par le null test d'automatisation d'É8 :
le shim AUv2 écrivait chaque événement de `ScheduleParameters` dans le
magasin de paramètres avant le rendu, en plus de le mettre en file pour le
découpeur, si bien que le changement s'appliquait au début du bloc hôte
(960 échantillons d'avance mesurés dans Logic). Le shim ne fait plus que
la mise en file, sauf si elle est pleine.

Preuves : Mac, `validate-macos.sh` OK (112 tests, auval) au commit
1b39b0e ; Logic, bounce hors ligne avec EQ 2 On coupé en 3 2 1 1 :
identique au bit près à `sonder-render --set 216000:eq.band2.enabled=0`
(avant le patch : écart à partir de la trame 215 040, crête -23 dBFS).
À proposer en amont avec les deux autres correctifs.

## Avenant (phase 2, É1, 26/10) : flou après redimensionnement sous macOS

`vendor/truce-egui`, `PATCHES.md` patch 2 : `RESIZE_SETTLE` (délai avant
le premier rendu net après un redimensionnement) passe de 300 ms à 50 ms
sous macOS ; les autres systèmes gardent 300 ms (réglage amont motivé par
des blocages mesurés sous Windows). Même occasion : le commentaire périmé
de `vendor/truce-au/src/lib.rs` (~l. 741) sur `param_events` est corrigé
(le shim v2 transmet bien l'automatisation du bloc avec ses décalages,
patch 2 de truce-au) ; aucun changement de code dans truce-au.

Preuves : Mac, `validate-macos.sh` OK (112 tests, auval 5/5) ; Logic
(Vincent, 26/10) : « il y a toujours un petit flash mais qui apparaît
beaucoup plus rapidement, pas gênant ». PR #15. À proposer en amont avec
les autres correctifs.
