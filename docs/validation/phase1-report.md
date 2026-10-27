# Phase 1 : rapport de validation (É8, 26/10/2026)

Plugin Sonder (AUv2 `aufx Sndr DKDS`), Mac Apple Silicon de Vincent,
macOS 15.7.4, Logic Pro, projet 48 kHz / 120 BPM / buffer 256,
automatisation précise à l'échantillon active. Protocole :
`docs/phase1-logic-checklist.md` ; outils : `sonder-signal`,
`sonder-render --set`, `sonder-compare`, `sonder-bench`,
`scripts/phase1-validation.sh`. Signal : bruit blanc stéréo, 12 s, crête
-12 dBFS. Réglages : `crates/mastering-tests/corpus/states/phase1-reference.json`.

## Résultats

| Test | Résultat | Preuve |
|------|----------|--------|
| Build, tests, auval | OK | `validate-macos.sh` : 112 tests, clippy, « AU VALIDATION SUCCEEDED » (commits a392036 puis 1b39b0e) |
| Null test : bounce hors ligne ↔ `sonder-render` | **Identique au bit près** | bande 1 tapée à 80 Hz ; 576 000 trames, résidu nul, décalage 0 |
| Hors ligne ↔ temps réel | **Identique au bit près** | mêmes réglages |
| Sauvegarde, fermeture, réouverture | **Identique au bit près** | bounce après réouverture ↔ bounce hors ligne |
| Automatisation (EQ 2 On coupé en 3 2 1 1, trame 216 000) | **Identique au bit près** après correctif | avant : changement à la trame 215 040 (début du bloc hôte), crête -23 dBFS |
| Automatisation en écriture (Touch), lecture avec interface ouverte, changement de type, bypass, buffer 32 → 1024, 44,1 → 96 kHz | OK | contrôles à l'oreille et à l'œil (Vincent) |
| 20 instances | Pas de surcharge | indicateur de Logic : un fil ~12 %, les autres ~1-2 % |

## CPU du moteur (`sonder-bench`, Mac, une instance, meilleur de 3)

| Configuration | 48 kHz, blocs de 512 | 96 kHz, blocs de 64 |
|---------------|----------------------|---------------------|
| Défauts (EQ inactif) | 0,029 % d'un cœur | 0,045 % |
| Référence (3 bandes) | 0,055 % | 0,112 % |
| 8 bandes, passe-haut et passe-bas à 48 dB/oct | 0,124 % | 0,252 % |
| 8 bandes automatisées à chaque bloc | 0,923 % | 1,889 % |

Le recalcul des coefficients à chaque échantillon pendant les rampes
(ADR 0002 §3.2) multiplie le coût par 7 à 8 tant qu'une rampe est en
cours. Il reste sous 2 % d'un cœur au pire mesuré : pas d'optimisation
nécessaire en phase 1.

## Défauts trouvés et corrigés

1. **Affichage des fréquences arrondi au hertz.** Un pixel de glissement en
   cliquant sur la valeur avait réglé la bande 1 à 79,7 Hz, affichée
   « 80 Hz ». Le null test l'a révélé (résidu -69 dBFS, reproduit exactement
   par `sonder-render` à 79,7 Hz, puis bit-exact une fois 80 tapé). Les
   champs affichent maintenant la valeur au dixième de Hz sous 1 kHz
   (`format_hz_value`, commit 9677a4b).
2. **Automatisation AUv2 appliquée au début du bloc hôte.** truce-au
   écrivait la valeur avant le rendu en plus de la planifier. Patch 2 de
   `vendor/truce-au` (commit 1b39b0e, ADR 0003 avenant).

## Limites connues

- Un changement qui tombe à moins de 32 échantillons du début d'un
  sous-bloc s'applique au début de ce sous-bloc (ADR 0002 §3.5).
- Les bounces temps réel et réouverture ont été faits avant le correctif
  d'automatisation et avant la correction de la bande 1. Ils étaient
  identiques au bit près à l'offline fait aux mêmes réglages, ce qui suffit
  à établir le déterminisme et la restauration de l'état. Le correctif ne
  touche que les événements planifiés en cours de bloc.
- Redimensionnement par les bords de fenêtre impossible en AUv2 dans Logic
  (ADR 0003).
