# ADR 0009 : snapshots A–D, Levels entrée/sortie, historique visible

Statut : **accepté le 2026-11-04** (cadre fixé par le coordinateur, lot 2 des idées d'ergonomie retenues par Vincent).

## Snapshots A–D

- Extension de l'A/B existant (`mastering-ui/src/snapshots.rs`), pas un deuxième mécanisme. Quatre slots ; le slot actif est l'état de l'hôte, les autres sont gardés dans une `SnapshotBank` (`mastering_protocol::snapshots`).
- Un slot contient tous les paramètres (`EngineState`). Les contrôles d'écoute (ADR 0008) n'en font pas partie : ce ne sont pas des paramètres.
- Un rappel passe par les changements de paramètres notifiés à l'hôte, en un seul geste (`apply_where`) : un seul pas dans l'undo de l'hôte, automatisation cohérente, lissage du moteur, rien côté audio.
- Le premier passage sur un slot vide en fait une copie du réglage courant. Le bouton « X→ » arme une copie : le slot cliqué ensuite reçoit le réglage courant, sans basculer.
- Sauvegarde : dans l'état de session (clé persist `snapshots`, JSON de la banque, chaque slot au format des fichiers d'état donc migré avec le schéma), pas dans les presets. Un projet antérieur n'a pas de banque. L'éditeur lit la banque à son ouverture et la renvoie à chaque changement.
- MCP : `LiveMeters.snapshot` (`A` à `D`) en lecture seule. Un rappel par l'agent pourra venir plus tard.

## Levels entrée/sortie

- Le panneau Loudness affiche côte à côte entrée et sortie : momentary, short-term, intégré, LRA et true peak max.
- Le moteur mesure l'entrée comme la sortie : un `LoudnessMeter` et deux `TruePeakDetector` (4×) de plus, préalloués, en lecture seule (la sortie n'en dépend pas). Le Match (`LevelMatch`) ne mesure qu'une moyenne K-pondérée à un pôle de 3 s : il ne donne ni momentary, ni short-term, ni intégré, ni LRA, donc il n'est pas réutilisable ici. Le Reset remet à zéro l'intégré des deux côtés.
- `MeterFrame` et `MeterCells` gagnent `in_true_peak`, `in_momentary_lufs`, `in_short_term_lufs`, `in_integrated_lufs`, `in_loudness_range_lu` ; `LiveMeters` gagne les champs `in_*` correspondants et `loudness_range_lu`.

## Historique visible

- Bouton « Hist. » dans l'en-tête : la liste des gestes de l'éditeur (100 au plus, plus récent en haut, les gestes annulés grisés, « Début » en bas). Un clic revient à ce point : les pas entre les deux sont annulés ou rétablis ensemble, en un seul geste hôte.
- Libellé d'un pas : le nom du paramètre changé (« +N » s'il y en a plusieurs), ou « Snapshot X » pour une bascule. Uniquement de l'UI, à partir de l'undo existant.

## Tests

`mastering-protocol` : aller-retour JSON de la banque. `mastering-ui` : slots, copie, chargement unique, historique et saut ; `ui.rs` : bascules A–D exactes, copie, sauvegarde de la banque. `mastering-plugin` (`adapter.rs`) : banque sauvegardée avec l'état, lue par le bridge, absente d'un projet ancien. `mastering-engine` : mesures d'entrée.
