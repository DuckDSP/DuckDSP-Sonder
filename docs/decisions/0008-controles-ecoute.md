# ADR 0008 : contrôles d'écoute (Delta, solo de module, Mono/Swap/Side, Hear)

Statut : **accepté le 2026-11-04** (interfaces fixées par le coordinateur ; Vincent a retenu les idées d'ergonomie le même jour).

## Décisions

- Delta, solo de module, Mono/Swap/Side et Hear sont des **contrôles d'écoute**, pas des paramètres hôte. Ils ne sont pas automatisables, pas sauvegardés dans l'état ni dans les presets, et sont à off à l'ouverture. Ils passent de l'éditeur au thread audio par un atomique `u32` (`mastering_protocol::Listen::encode`, `CommandCells::set_listen`), lu une fois par bloc.
- Ils agissent sur la sortie réelle, donc aussi sur un bounce s'ils restent actifs. En compensation, une pastille bien visible apparaît à côté du titre du module affiché (déplacée depuis l'en-tête, où elle chevauchait les boutons) tant qu'un contrôle est actif, et un clic dessus l'arrête.
- Delta, solo et Hear sont exclusifs (un seul à la fois). Mono, Swap et Side pourront se combiner avec eux.
- Ils forment un étage unique en fin de chaîne, après le limiteur, les mesures, le match et le bypass global. Les vumètres, la loudness et les captures MCP lisent toujours le master.
- **Delta** = entrée du module − sortie du module, alignées en latence. Pour un module de la section (latence nulle), la différence est retardée de la latence de la chaîne. Pour le limiteur, son entrée est retardée de sa lookahead avant la soustraction. Le gain statique est compensé (drive d'entrée du limiteur ; makeup du compresseur, à travers le mix parallèle) : le Delta fait entendre ce que le module enlève, pas l'écart de volume, et un module qui ne réduit rien donne du silence (retour de Vincent, 04/11). Le multibande, l'imager et l'exciter déphasent le signal même neutres (crossovers Linkwitz-Riley, rééchantillonnage) : chacun fournit sa propre référence (`process_with_reference`), c'est-à-dire sa sortie neutre avec le même déphasage et ses gains statiques (makeup par bande, Output), sans deuxième instance complète du module. Cette référence ne tourne que pour le module en Delta, avec des états préalloués recopiés depuis ceux du module au début de l'écoute (`start_reference`) ; la sortie normale reste identique bit à bit. **Solo** (modules de la section, pas le limiteur) = l'entrée du plugin passée par ce module seul, sans les autres modules ni le limiteur, retardée de la latence de la chaîne (choix de Vincent, 04/11, à la place de « la chaîne jusqu'au module »). Le master continue de passer par la vraie chaîne : le solo utilise une instance de réserve du module (préallouée dans `prepare`, une par module de la section), réglée sur l'état courant au début du solo puis suivie à chaque changement de paramètre. Seule l'instance soloée tourne. **Hear** (`Listen::Sidechain`) = ce qu'entend le détecteur du compresseur : son entrée, passée par le filtre sidechain quand il est actif (`Compressor::process_with_sidechain`). Le bouton se trouve sur la page du compresseur, à côté de « Sidechain HPF ». Le multibande et l'EQ dynamique n'ont pas de filtre de détection réglable, donc pas de Hear pour eux.
- **Mono / Side / Swap** : une matrice de canaux appliquée en tout dernier, combinable avec Delta ou Solo, transmise par un second atomique (`Monitor::encode`, `CommandCells::set_monitor`). Mono = (L+R)/2, Side = (L−R)/2 sur les deux canaux, Swap échange L et R (sans effet en mono ou en side). Les boutons se trouvent en bas du panneau Levels. La pastille de l'en-tête affiche aussi MONO, SIDE ou SWAP. Fondu de 10 ms d'une matrice à l'autre.
- Temps réel : zéro allocation (tampons dimensionnés dans `prepare`). Chaque bascule fait un fondu de sortie de 10 ms, change de prise, attend la latence de la chaîne (le temps que la ligne à retard se remplisse), puis fait un fondu d'entrée de 10 ms. La latence du plugin ne change pas. La bascule tombe en début de bloc : sa position exacte dépend de la taille de bloc, ce qui est acceptable pour une écoute.
- MCP : `LiveMeters.listening` (par exemple `delta:compressor`, `solo:eq`, `sidechain:compressor`) et `LiveMeters.monitor` (`mono`, `side`, `swap`), en lecture seule. Aucune commande d'écriture.

## Tests

`crates/mastering-engine/tests/listen.rs` :
- le Delta d'un étage neutre est sous −90 dBFS ;
- master + Delta du compresseur = entrée retardée ;
- les mesures sont identiques avec et sans écoute ;
- le retour à off rend exactement le master ;
- une bascule ne produit pas de clic ;
- le Delta du multibande, de l'imager et de l'exciter neutres est sous −90 dBFS.

`crates/mastering-dsp/tests/delta_reference.rs` : avec référence, la sortie de ces trois modules est identique bit à bit à `process` ; neutres, référence = sortie.

`engine_realtime` : aucune allocation. `ui.rs` : les boutons Δ ne touchent pas l'hôte.
