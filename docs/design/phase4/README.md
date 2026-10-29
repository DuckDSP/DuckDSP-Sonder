# Maquette de la phase 4 (É7)

Captures de la maquette des modules avancés, dessinées par le moteur de
rendu logiciel maison (comme en phase 2), à 100 % et 200 %. Elles se
régénèrent avec :

    SONDER_WRITE_CAPTURES=1 cargo test --release -p mastering-ui --test design

Code : `crates/mastering-ui/src/mock4.rs` (maquette seule, pas encore
branchée sur les paramètres ; c'est l'objet d'É8).

## Principes

- **Chaîne** : 7 cartes, les 6 modules réordonnables (poignée ⠿, ADR 0006)
  puis le limiteur, toujours en dernier et séparé par un trait. Chaque
  carte montre un résumé (bandes actives, GR, caractère, mono bass…).
- Une couleur par module : EQ bleu, EQ dynamique cyan, compresseur
  ambre, multibande orange, exciter vert-jaune, imager violet,
  limiteur rouge.
- Colonne de mesures (niveaux, loudness, corrélation) inchangée.

## Pages

| Page | Fichier | Contenu |
|---|---|---|
| EQ dynamique | `dynamic-eq-*.png` | Courbe statique (pointillés) et dynamique (pleine) par bande, calculées par le DSP ; puces de bandes ; Above/Below ; St/Mid/Side ; 7 réglages. |
| Multibande | `multiband-*.png` | Spectre teinté par bande avec réduction de gain ; fréquences de coupure déplaçables ; 3 ou 4 bandes ; une colonne par bande (Solo/Bypass, seuil, ratio, temps, makeup). |
| Imager | `imager-*.png` | Largeur par bande (0–200 %), zone mono bass hachurée, corrélation par bande, vectorscope, corrélation globale et perte en mono. |
| Exciter | `exciter-*.png` | Courbe de transfert du caractère (calculée par le DSP), spectre avec marqueur Tone, caractère Tape/Tube/Warm/Hard, Drive/Tone/Mix/Output, suréchantillonnage 1×/2×/4×. |
