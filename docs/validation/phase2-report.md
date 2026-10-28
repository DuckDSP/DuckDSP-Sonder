# Phase 2 : rapport de validation (É12, 28/10/2026)

Plugin Sonder (AUv2 `aufx Sndr DKDS`), Mac Apple Silicon de Vincent,
Logic Pro, projet 48 kHz / 120 BPM. Protocole :
`docs/phase2-logic-checklist.md` (sections 1 à 5) ; outils :
`scripts/phase2-validation.sh` (`sonder-render`, `sonder-compare`,
`sonder-measure`). Signal : bruit blanc stéréo, 12 s, crête −12 dBFS.
Seuils fixés par le coordinateur : bounce hors ligne identique au bit
près, temps réel sous −120 dBFS, automatisation sous −60 dBFS, loudness
±0,1 LU, true peak +0,2 / −0,4 dB.

Le périmètre de la phase (ADR 0004) : compresseur, limiteur true peak,
mesures LUFS / TP, analyseur de spectre, éditeur restylé, presets, A/B,
annuler / rétablir. PR #14 à #34.

## Résultats

| Test | Résultat | Preuve |
|------|----------|--------|
| Build, tests, clippy, auval | OK | `validate-macos.sh` (É11, É12) |
| Projet de phase 1 rouvert | **Identique au bit près**, décalage 0 | `phase1-reopened` |
| Limiteur actif (entrée +12 dB) | **Identique au bit près**, décalage 0 (latence de 2 ms compensée exactement) | `limiter` |
| Plafond du limiteur | −1,0049 dBTP pour un plafond de −1 dBTP | `true-peak` (compteur 4× BS.1770) |
| Preset d'usine Loud & Modern, hors ligne | **Identique au bit près** | `loud-offline` |
| Même preset, bounce en temps réel | **Identique au bit près** (seuil −120 dBFS) | `loud-realtime` |
| Gentle Glue, projet enregistré, fermé, rouvert | **Identique au bit près** | `glue-reopened` |
| Automatisation du bypass du compresseur (mesure 4, trame 288 000) | Au point automatisé : aucun écart. Écart limité aux 8,6 premières ms du bounce (crête −31,4 dBFS, RMS global −72 dBFS), voir ci-dessous | `automation` |
| Loudness intégré (Loud & Modern) | Logic −3,9 LUFS, Sonder −3,85 LUFS : dans ±0,1 LU | `logic-multimeter-loud.png` |
| 20 instances avec Loud & Modern | Pas de surcharge : un fil ~15 %, les autres ~4 % | `cpu-20-instances.png` |
| Presets dans le menu de Logic, navigateur, presets utilisateur, A/B sans clic en lecture, Undo / Redo de l'éditeur | OK | contrôle de Vincent (É11) |

Captures : `docs/validation/phase2/`.

### Automatisation : écart au début du bounce

L'écart tient entre les trames 0 et 411 et ne vient pas de l'automatisation
elle-même : à la trame 288 000, le bounce suit la référence sous −60 dBFS.
Au début d'un bounce, Logic garde le dernier état du plugin (compresseur
en bypass après la lecture qui a servi à placer les points) puis applique
la valeur de la mesure 1 ; Sonder passe de l'un à l'autre par son fondu
sans clic (environ 8 ms), alors que la référence démarre directement dans
l'état de la mesure 1. C'est le comportement voulu (aucun saut de niveau
sur un changement d'état). Pour un bounce strictement reproductible,
placer la tête de lecture au début et laisser Logic appliquer
l'automatisation avant le bounce.

### True peak dans Logic

Le Multimeter de Logic affiche la crête courante, pas la true peak
maximale : la comparaison des true peaks repose sur la mesure du bounce
par `sonder-measure` (−1,0049 dBTP), dans la tolérance.

## Limites connues

- **Cmd+Z / Cmd+Maj+Z** ne remontent pas à Logic quand l'éditeur a le
  focus : les équivalents clavier passent par `performKeyEquivalent`, dans
  la vue de baseview (non vendorée). Les autres touches (barre d'espace)
  remontent depuis le patch 3 de truce-egui. Les boutons Undo de Logic et
  de Sonder restent disponibles.
- Redimensionnement par les bords de fenêtre impossible en AUv2 dans
  Logic (ADR 0003) ; zoom par le menu et la poignée.
- Le plafond est garanti au sens de BS.1770 (mesure suréchantillonnée 4×),
  pas pour des pics inter-échantillons au-delà de 0,45 fs.
- Automatisation : un changement peut s'appliquer jusqu'à 31 échantillons
  en avance (ADR 0002 §3.5).
- Automatisation : au début d'un bounce, le plugin part de l'état hérité
  de Logic (le dernier état joué), pas de la valeur automatisée à la
  mesure 1 ; le fondu sans clic occupe les ~8 premières ms (accepté par le
  coordinateur, pas de nouveau bounce).
- L'éditeur coûte environ 10 % d'instructions de plus par frame depuis
  É11b (boutons A/B et Undo de l'en-tête), accepté par le coordinateur.

## Suivis pour la phase 3

- Chemin AVX2 sans FMA.
- Détection 8× seulement près du plafond.
- Cmd+Z vers l'hôte (patch de baseview).
- Réglages des presets d'usine à affiner à l'écoute.
- `scripts/phase2-validation.sh check` : option pour ignorer les ~20
  premières ms du test d'automatisation.
