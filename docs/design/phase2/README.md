# Maquette de l'interface, phase 2 (É9)

Ces captures montrent la cible de l'interface avant d'écrire les panneaux
(É10). Elles sont dessinées par egui lui-même, avec le code de
`crates/mastering-ui/src/mock.rs` et les jetons de
`crates/mastering-ui/src/theme.rs`, sur des données inventées. Pour les
régénérer :

```sh
SONDER_WRITE_CAPTURES=1 cargo test -p mastering-ui --test design design_captures
```

| Page | 75 % | 100 % | 200 % |
|---|---|---|---|
| EQ | [eq-75](eq-75.png) | [eq-100](eq-100.png) | [eq-200](eq-200.png) |
| Compresseur | [compressor-75](compressor-75.png) | [compressor-100](compressor-100.png) | [compressor-200](compressor-200.png) |
| Limiteur | [limiter-75](limiter-75.png) | [limiter-100](limiter-100.png) | [limiter-200](limiter-200.png) |

## Disposition (1100 × 660 points à 100 %)

- **En-tête** : nom, navigateur de presets (précédent / suivant), A/B et
  copie A→B, annuler / rétablir (É11), bypass global, zoom.
- **Chaîne** : une carte par module, avec sa couleur, son état
  (pastille allumée = actif) et un résumé (réduction de gain, bandes
  actives). EQ et compresseur s'échangent par glisser-déposer ; le
  limiteur reste au bout. Cliquer une carte ouvre son éditeur. À droite,
  la fréquence d'échantillonnage et la latence.
- **Éditeur** du module choisi :
  - EQ : analyseur avant (gris) et après (bleu) traitement derrière la
    courbe, nœuds numérotés à la couleur de leur bande, valeurs de la
    bande choisie à côté du nœud, bandeau des 8 bandes en bas ;
  - compresseur : courbe de transfert (genou, seuil, point courant),
    historique de 6 s (niveau d'entrée, sortie, seuil, réduction de gain
    depuis le haut), boutons rotatifs, détection et filtre de sidechain ;
  - limiteur : historique de 6 s (niveau avant le limiteur en rose,
    visible seulement là où il agit, niveau après, plafond, réduction de
    gain), réglages et lectures (GR, GR max, true peak de sortie). Le
    sous-titre rappelle que le plafond est un true peak BS.1770 4×.
- **Colonne de mesures**, identique sur toutes les pages : crêtes
  entrée / sortie avec maintien, gain de sortie, intégré en grand,
  momentary, short-term, LRA, true peak, réinitialisation.

## Thème

- Fond `#0F1115`, panneaux `#171A20`, éléments en relief `#20242C`,
  zones de tracé `#0B0D10`.
- Une couleur par module : EQ bleu `#4FB3FF`, compresseur ambre
  `#F2A93B`, limiteur rose `#EE5D75`. La réduction de gain est toujours
  en ambre.
- Mesures : vert sous −6 dBFS, jaune jusqu'à −1, rouge au-delà.
- Textes : Inter pour les libellés, JetBrains Mono pour les valeurs.
  Chaque couleur de texte a un contraste d'au moins 4,5:1 sur chaque
  fond (WCAG AA), vérifié par `tests/design.rs`.
