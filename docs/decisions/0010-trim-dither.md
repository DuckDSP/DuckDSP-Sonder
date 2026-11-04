# ADR 0010 — Trim par module et dither (lot 3 des idées d'ergonomie)

Date : 04/11/2026. Statut : accepté (architecture validée par le coordinateur).

## Décision

- Schéma de paramètres v6. Nouveaux paramètres en fin de liste, ID stables,
  aucune renumérotation : trims 11 à 16 (ordre `ChainModule` : EQ, Dynamic
  EQ, Compressor, Multiband, Imager, Exciter), `output.dither` 17. Un état
  v5 se charge à l'identique (trims à 0, dither Off ; test de migration).
- Trim : −12..+12 dB, 0 par défaut, lissage 20 ms, appliqué après chaque
  module, sur la sortie et sur la référence du Delta (Δ silencieux avec un
  trim seul) et en Module seul. Trim à 0 et stabilisé : aucun calcul, sortie
  identique bit à bit.
- Dither : Off / 16 / 24 bits, Off par défaut, TPDF à graine fixe
  (reproductible), dernier étage après Match, avant le mélange du bypass
  global (le bypass n'est jamais dithéré). Code partagé avec l'export
  (`mastering_dsp::dither`).
- Export : un export entier met le dither du plugin à Off et dithere une
  seule fois ; un export float garde celui du plugin.
- Interface : champ Trim après le titre de l'éditeur de chaque module
  (glisser vertical, double-clic = 0), valeur reprise sur la carte de la
  chaîne quand elle n'est pas nulle ; pilule Dither après le titre du
  limiteur (clic = cycle).

## Compresseur : Learn, auto gain, release adaptative

- `comp.adaptive_release` (hôte 18) et `comp.auto_gain` (19), schéma 6,
  Off par défaut, en fin de liste.
- Auto gain : makeup ajoutée = moitié de la réduction statique à 0 dBFS
  (seuil, ratio, knee seulement : jamais d'après le signal, rien ne bouge
  tout seul). Incluse dans le gain statique de la référence du Delta.
- Release adaptative : un suivi de la réduction sur 300 ms ralentit la
  release jusqu'à 4 fois quand la réduction dure (6 dB et plus).
- Learn : bouton sous Threshold. Un premier clic propose le niveau que
  l'entrée du compresseur dépasse 20 % du temps sur l'historique (arrondi
  à 0,5 dB) ; un second clic l'applique (une seule édition hôte), un clic
  droit l'annule. Aucune modification sans action de l'utilisateur.

## Chaîne : retirer et ajouter des modules (« + Add »)

Architecture validée par le coordinateur le 04/11.

- Un booléen par module, qui suit le module et non sa position :
  `eq.in_chain`, `dyneq.in_chain`, `comp.in_chain`, `mb.in_chain`,
  `imager.in_chain`, `exciter.in_chain` (hôte 20 à 25, schéma 7, vrai par
  défaut ; un état v6 se charge avec tous les modules dans la chaîne).
- Le limiteur ne se retire pas : toujours présent, toujours dernier.
- Un module retiré est traité comme bypassé (même fondu, latence
  constante, réglages conservés) et son trim est ramené à 0 dB.
- Interface : les cartes retirées sont masquées ; « + Add » après la
  dernière carte remet le module choisi juste avant le limiteur ; clic
  droit sur une carte, « Retirer de la chaîne ». Retirer un module coupe
  son Delta ou son solo. Ajout et retrait passent par des changements de
  paramètres notifiés à l'hôte, donc les snapshots, l'A/B et le MCP les
  voient.
