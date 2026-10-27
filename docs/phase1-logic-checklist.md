# Phase 1 : protocole de validation dans Logic Pro (É8)

Plugin : **Sonder** (DuckDSP, AU `aufx Sndr DKDS`). Les étapes en ligne de
commande sont dans `scripts/phase1-validation.sh` ; les fichiers vont dans
`validation-logs/phase1/`. Noter pour chaque ligne : OK / KO, version de
Logic, macOS, taille de buffer, et toute anomalie (clic, CPU, crash).

## 0. Préparation (Terminal, dans le dépôt)

1. `scripts/validate-macos.sh` : tests, clippy, installation de l'AU, auval.
2. `scripts/phase1-validation.sh prepare` : écrit `noise.wav` (bruit blanc
   stéréo, 12 s, 48 kHz, crête -12 dBFS) et les deux rendus de référence.

## 1. Projet Logic

- Nouveau projet vide, **48 kHz**, **120 BPM**, 4/4, buffer 256.
- Réglages > Audio > Général : « Automatisation précise à l'échantillon »
  sur **Volume, Pan, Envois, Paramètres de plug-in**.
- Une piste audio **stéréo** ; importer `validation-logs/phase1/noise.wav`
  au début de la mesure 1. Fader de la piste et de la sortie stéréo à
  0 dB, balance au centre, aucun autre plug-in.
- Insert : Audio Units > DuckDSP > **Sonder**.

## 2. Réglages de référence (à saisir dans l'interface de Sonder)

Sélectionner la bande par son numéro, puis cliquer sur une valeur, taper
le nombre et valider par Entrée. Ne pas glisser : un pixel de glissement
décale la fréquence de 0,3 Hz (l'interface l'affiche au dixième de Hz). Ces réglages sont ceux de
`crates/mastering-tests/corpus/states/phase1-reference.json`.

| Bande | On | Type | Fréquence | Gain | Q | Pente |
|-------|----|------|-----------|------|---|-------|
| 1 | oui | High Pass | 80 Hz | – | 0,707 (défaut) | 24 dB/Oct |
| 2 | oui | Bell | 1000 Hz | +6 dB | 1 | – |
| 3 | oui | High Shelf | 8000 Hz | -3 dB | 0,707 (défaut) | – |
| 4 à 8 | non | (défaut) | | | | |

Sortie (Output) : **-3 dB**. EQ actif, bypass global désactivé.

## 3. Bounces

Réglages communs : Fichier > Bounce > Projet ou section, plage **mesure 1
à mesure 7** (12 s), PCM, **WAV, 32 bits flottants**, entrelacé, **pas de
normalisation, pas de dither**, « Inclure la queue audio » décoché.
Enregistrer dans `validation-logs/phase1/bounces/` sous le nom indiqué.

| # | Test | Méthode | Fichier |
|---|------|---------|---------|
| 1 | Null test | Bounce en mode **Hors ligne** | `logic-offline.wav` |
| 2 | Hors ligne = temps réel | Même bounce en mode **Temps réel** | `logic-realtime.wav` |
| 3 | Sauvegarde / restauration | Enregistrer le projet, quitter Logic, rouvrir le projet ; vérifier les valeurs dans l'interface (noter tout écart), puis bounce hors ligne | `logic-reopened.wav` |
| 4 | Automatisation (lecture, granularité) | Afficher l'automatisation de la piste, paramètre **EQ 2 On** ; un point « On » à la mesure 1 et un point « Off » exactement en **3 2 1 1** (mesure 3, temps 2 : trame 216 000), mode **Read** ; bounce hors ligne. Ensuite supprimer cette automatisation. | `logic-automation.wav` |

Puis dans le Terminal : `scripts/phase1-validation.sh check`.

Attendus :
- null-test : résidu sous **-90 dBFS** (PASS), décalage 0.
- offline-vs-realtime et save-restore : résidu sous -120 dBFS, en pratique
  identiques au bit près.
- automation : résidu sous -90 dBFS, changement à la trame 216 000. En cas
  d'échec, « above ... from frame N » donne la trame réelle, à 1
  échantillon près. Avant le patch 2 de truce-au, N valait 215 040 (début
  du bloc hôte) ; un écart de -31 à 0 reste possible quand le changement
  tombe à moins de 32 échantillons d'un début de sous-bloc (ADR 0002 §3.5).

## 4. Contrôles manuels

| # | Test | Méthode | Attendu |
|---|------|---------|---------|
| 5 | Automatisation (écriture) | Mode **Touch**, pendant la lecture faire glisser le point de la bande 2 dans le graphe, puis la valeur Q au panneau | Courbes EQ 2 Freq, Gain et Q enregistrées, une seule par geste, sans trou |
| 6 | Automatisation (lecture, interface) | Mode **Read**, rampe rapide sur EQ 2 Gain de -18 à +18 dB, interface ouverte | Pas de clic ; le point et la courbe suivent l'automatisation |
| 7 | Changement de type pendant la lecture | Bande 2 : Bell → Low Shelf → High Pass → Bell | Pas de clic (fondu de 10 ms) |
| 8 | Bypass | Bypass Logic de l'insert, puis EQ off dans Sonder, puis bypass global, pendant la lecture | Pas de clic, pas de décalage audible |
| 9 | Changement de buffer | 32 → 1024 pendant la lecture | Pas de crash, pas de glitch durable |
| 10 | Changement de fréquence | 44,1 → 96 kHz, le son et la courbe d'EQ restent cohérents | Pas de crash |
| 11 | CPU | Indicateur de performances de Logic (Fenêtre > Afficher l'indicateur de performances) : 1 instance, puis 20 pistes dupliquées avec Sonder | Noter la charge ; pas de surcharge |

Puis : `scripts/phase1-validation.sh bench` (mesure CPU hors Logic).

## 5. Ce que je renvoie

Le dossier `validation-logs/phase1/` (logs de `check` et `bench`), les
OK / KO des tests 3 et 5 à 11 avec les remarques, et les chiffres CPU de
Logic.
