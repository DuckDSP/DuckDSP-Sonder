# Phase 2 : contrôle dans Logic Pro (É8, environ 10 minutes)

Ce contrôle vérifie trois choses dans Logic :
- la compensation de la latence de 2 ms ;
- le projet de phase 1 rouvert à l'identique ;
- le plafond du limiteur dans un bounce.

Les comparaisons sont faites par `scripts/phase2-validation.sh`. Les fichiers vont dans `validation-logs/phase2/`.

## 0. Terminal, dans `~/AI/mastering/sonder`

```
source "$HOME/.cargo/env"
scripts/validate-macos.sh && scripts/phase2-validation.sh prepare
```

## 1. Projet de phase 1 rouvert

1. Ouvrir le projet Logic enregistré au test 3 de la phase 1 : bruit blanc de 12 s, Sonder en insert, réglages de référence.
2. Sans rien toucher, faire un bounce **hors ligne**, mesures 1 à 7.
   - Format : WAV, 32 bits flottants, sans normalisation, sans dither, « Inclure la queue audio » décoché.
   - Fichier : `validation-logs/phase2/bounces/phase1-reopened.wav`.

Si le projet n'existe plus, refaire les sections 1 et 2 de `docs/phase1-logic-checklist.md`. Le signal de la phase 1 est identique à `validation-logs/phase2/noise.wav`.

## 2. Limiteur actif

1. Dans la fenêtre de Sonder, passer l'affichage de « Éditeur » à **« Commandes »** : c'est le menu en haut à gauche de la fenêtre du plug-in. Le panneau du limiteur arrive en É10.
2. Régler, en tapant les valeurs :

   | Paramètre | Valeur |
   |---|---|
   | Comp Bypass | Off |
   | Limiter Bypass | Off |
   | Limiter Input | 12 dB |
   | Output Gain | +2 dB (plafonné à 0 dB tant que le limiteur tourne) |

   Le reste ne change pas : EQ de référence, plafond −1 dB, release 100 ms auto, détection 4×.
3. Faire le bounce hors ligne, avec les mêmes réglages qu'au §1.
   - Fichier : `validation-logs/phase2/bounces/logic-limiter.wav`.

## 3. Terminal

```
scripts/phase2-validation.sh check
```

Résultats attendus :
- **phase1-reopened** : PASS, résidu sous −90 dBFS, décalage de 0 trame. C'est le projet de phase 1 rendu à l'identique, latence compensée.
- **limiter** : PASS, sous −90 dBFS, décalage de 0. Logic compense exactement les 96 échantillons de latence (2 ms à 48 kHz). Avec un décalage, même d'une trame, le résidu dépasse −90 dBFS.
- **true-peak** : PASS, true peak du bounce ≤ −1 dBTP, mesuré par `sonder-measure` (compteur 4× BS.1770).

## 4. Ce que je renvoie

- La sortie de `check`, ou le dossier `validation-logs/phase2/`.
- Toute remarque : clic, valeur rouverte différente, CPU.
