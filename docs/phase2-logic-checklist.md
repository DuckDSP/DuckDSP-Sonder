# Phase 2 : contrôle dans Logic Pro (É8, environ 10 minutes ; É12 : section 5)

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

## 5. Validation de fin de phase (É12, environ 20 minutes)

Seuils (coordinateur, 28/10) : bounce hors ligne identique au bit près ;
bounce en temps réel sous −120 dBFS ; automatisation sous −60 dBFS (elle
peut arriver jusqu'à 31 échantillons en avance, ADR 0002 §3.5) ; loudness
±0,1 LU ; true peak +0,2 / −0,4 dB.

### 5.0 Terminal

```
source "$HOME/.cargo/env"
cd ~/AI/mastering/sonder
scripts/validate-macos.sh && scripts/phase2-validation.sh prepare
```

### 5.1 Projet

Nouveau projet vide, 48 kHz, 120 BPM, 4/4. Importer
`validation-logs/phase2/noise.wav` sur une piste stéréo, au début de la
mesure 1. Sonder en insert. Faders à 0 dB.

Tous les bounces : Fichier > Bounce > Projet ou section, mesures 1 à 7,
WAV 32 bits flottants, sans normalisation ni dither, « Inclure la queue
audio » décoché, dans `validation-logs/phase2/bounces/`.

### 5.2 Preset d'usine, hors ligne et en temps réel (4 min)

1. Charger **Loud & Modern** depuis le menu des presets de Logic.
2. Bounce **hors ligne** : `loud-offline.wav`.
3. Bounce **en temps réel** (mode « Temps réel ») : `loud-realtime.wav`.

### 5.3 Mesures de Logic (3 min)

1. Sur la sortie stéréo, insérer **Loudness Meter** (Metering).
2. Remettre le compteur à zéro, lire le projet en entier (mesures 1 à 7).
3. Noter **Integrated** (LUFS) et **True Peak** (dBTP).

### 5.4 Rappel d'état et de preset (4 min)

1. Charger **Gentle Glue** depuis le menu des presets de Logic.
2. Enregistrer le projet, le fermer, le rouvrir. Sonder doit afficher
   « Gentle Glue » dans son en-tête.
3. Bounce hors ligne : `glue-reopened.wav`.

### 5.5 Automatisation (4 min)

1. Afficher l'automatisation de la piste, paramètre **Comp Bypass**.
2. Point « Off » à la mesure 1, point « On » exactement à la mesure **4**
   (trame 288 000), mode **Read**.
3. Bounce hors ligne : `glue-auto.wav`. Puis supprimer l'automatisation.

### 5.6 CPU, relevé approximatif (3 min)

1. Charger **Loud & Modern**, lancer la lecture, noter la charge du
   moniteur CPU de Logic.
2. Dupliquer la piste jusqu'à 20 pistes (Cmd+D), relire, noter la charge
   et tout craquement éventuel.

### 5.7 Terminal

```
scripts/phase2-validation.sh check
```

Attendu : tout PASS. La dernière ligne donne le loudness et le true peak
de la référence, à comparer aux valeurs notées au 5.3.

### 5.8 Ce que je renvoie

La sortie de `check`, les deux valeurs du Loudness Meter, les deux
relevés CPU, et toute remarque.
