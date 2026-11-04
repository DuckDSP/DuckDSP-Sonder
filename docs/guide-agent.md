# Piloter Sonder avec un agent IA : guide d'utilisation

Ce guide explique ce que l'agent (Claude Code, Codex ou tout client MCP)
analyse réellement, à quel moment lancer la lecture dans Logic, et comment
se déroulent les propositions de réglages. L'installation du serveur est
décrite dans [mcp-install.md](mcp-install.md).

## 1. Deux façons de travailler

| | Mode A : fichier | Mode B : en direct dans Logic |
|---|---|---|
| Outils | `open_session`, `analyze_audio`, `render_preview`… | `live_*` |
| Ce qui est analysé | un fichier WAV entier, sur disque | les dernières secondes jouées par Logic à travers Sonder |
| Lecture nécessaire | non | **oui** |
| Où vont les réglages | une session (dossier), puis export WAV ou preset | directement dans le plugin ouvert, à écouter puis garder ou annuler |

Les deux se combinent : `live_pull_to_session` copie les réglages du plugin
dans une session pour les essayer hors ligne, `live_push_session` les
renvoie au plugin.

## 2. Prérequis du mode B

1. Sonder est inséré sur une piste dans Logic (en général la sortie stéréo,
   pour masteriser le mix). Chaque instance s'annonce dans
   `~/Library/Application Support/DuckDSP/Sonder/bridge/`.
2. Le serveur `sonder-mcp` a été **relancé** après la dernière mise à jour
   (sinon les nouveaux outils n'apparaissent pas ; dans Claude Code : `/mcp`).
3. Pour **lire** (paramètres, mesures, analyse) : rien d'autre.
   Pour **modifier** : activer **Agent control** dans la fenêtre du plugin
   (bouton **AI** dans l'en-tête). C'est désactivé par défaut et enregistré
   avec le projet. Sans cela, l'agent reçoit un refus explicite.

Plusieurs instances ouvertes (une par piste) : l'agent doit en choisir une.
`live_list_instances` indique pour chacune si le transport joue et son pic de
sortie sur la dernière seconde ; le master est en général l'instance la plus
forte pendant la lecture. En cas de doute, dites-lui laquelle.

## 3. Quand lancer la lecture

C'est le point le plus important. **Le plugin n'enregistre rien tant que
l'agent ne s'est pas connecté** (`live_connect`). À partir de ce moment, il
garde en mémoire, en continu, l'audio qui passe à travers lui :

- **l'entrée** (ce qui arrive dans Sonder, avant tout traitement) ;
- **la sortie** (après toute la chaîne de Sonder).

Cette mémoire est un tampon circulaire d'environ **43 s à 48 kHz** (47 s à
44,1 kHz, 21 s à 96 kHz) : seules les dernières secondes sont conservées.

Déroulé conseillé :

1. Demandez à l'agent de se connecter (« connecte-toi à Sonder »).
2. **Ensuite**, lancez la lecture du passage à analyser (refrain, partie la
   plus dense…) et laissez jouer au moins 20 s.
3. Demandez l'analyse **pendant la lecture ou juste après l'arrêt**.

`live_analyze` prend les `seconds` dernières secondes (20 par défaut). S'il
n'y en a pas encore assez, il attend tant que la lecture continue (jusqu'à la
durée demandée plus 3 s), puis échoue avec un message si rien n'arrive.

Pièges à connaître :

- **Ce qui est analysé, c'est ce que Logic a fait passer dans le plugin**,
  pas un morceau entier. Si vous arrêtez la lecture puis attendez, Logic peut
  continuer à envoyer du silence au plugin : ce silence entre dans le tampon
  et fausse les mesures (loudness plus basse, sections vides). Analysez juste
  après avoir joué. Chaque analyse indique la part de la fenêtre qui
  contenait du son (`window.played_share`, blocs de 100 ms au-dessus de
  −70 dBFS) et ajoute un avertissement (`warning`) sous 90 % : l'agent doit
  alors vous demander de rejouer.
- Le point du bouton **AI** dans l'en-tête s'allume quand un agent est
  connecté ; le panneau IA affiche alors « connected … · recording what
  plays » : c'est le signal pour lancer la lecture.
- Si vous rejouez un autre passage, l'analyse suivante porte sur les
  dernières secondes, donc sur ce nouveau passage.
- Lors de l'écoute de la **référence** (bouton REF), l'analyse et les
  vumètres restent sur votre mix, pas sur la référence.
- Sous 20 s, chaque analyse le signale (`stability`) : deux captures
  courtes ne portent pas sur la même musique et leurs chiffres varient.
  Pour comparer des réglages, mettez le passage en boucle (cycle) et
  analysez 20 à 40 s.
- Avec 20 s, la loudness intégrée et le LRA décrivent ce passage, pas le
  morceau. Pour des chiffres sur tout le morceau, utilisez le mode A sur un
  bounce (`open_session` puis `analyze_audio`).

## 4. Que mesure chaque outil

### Lecture seule, mode B

| Outil | Signal | Fenêtre | Contenu |
|---|---|---|---|
| `live_list_instances` | sortie | dernière seconde | instances, fréquence, agent control, lecture en cours, pic de sortie |
| `live_get_parameters` | aucun | instantané | tous les réglages du plugin (unités réelles) |
| `live_get_meters` | sortie (correlation, loudness, true peak) et modules | **depuis l'appel précédent** | loudness momentanée, court terme, intégrée ; true peak ; réduction de gain du limiteur, du compresseur, de chaque bande du multibande et de l'EQ dynamique (maxima) ; corrélation ; lecture en cours ; bypass global et gain de compensation ; secondes déjà enregistrées pour `live_analyze` (`captured_seconds`) |
| `live_analyze` | sortie par défaut, ou `tap: "input"` | `seconds` dernières secondes (20 par défaut) | même analyse que `analyze_audio`, plus des observations, la part jouée de la fenêtre et un avertissement si elle est surtout silencieuse |
| `live_compare_reference` | sortie par défaut, ou `tap: "input"` | idem | comparaison à loudness égale avec la référence du plugin (ou des fichiers donnés) |
| `live_get_history` | aucun | journal | propositions et décisions (voir §6) |
| `live_get_reference` | aucun | instantané | la référence chargée, seulement si vous l'avez partagée (bouton Share) ou si l'agent l'a chargée |

Comparer `tap: "input"` et `tap: "output"` sur le même passage montre ce que
Sonder change. Comme les deux tampons sont remplis en même temps, il suffit
d'avoir joué une fois.

### Bypass global à volume égal

`global.bypass` court-circuite toute la chaîne (fondu sans clic, latence
inchangée) et joue l'entrée telle quelle. Avec `global.bypass_match`
(désactivé par défaut, bouton **Match** de l'en-tête), la sortie de la
chaîne est ramenée à la loudness de l'entrée (pondération K, moyenne sur
environ 3 s, jamais remontée) : la comparaison avec / sans Sonder porte sur
le traitement, pas sur le volume, sans écrêtage. L'agent peut basculer les
deux comme n'importe quel paramètre (`live_set_parameters` ou une
proposition). Les mesures, le spectre et `tap: "output"` lisent toujours
le vrai master, avant Match et avant le bypass : ce que l'utilisateur
écoute pendant la comparaison ne fausse pas l'analyse.

### Trim par module et dither

Chaque module de la chaîne (hors limiteur) a un trim de sortie de −12 à
+12 dB (0 par défaut, lissé sur 20 ms) : `trim.eq_db`, `trim.dyn_eq_db`,
`trim.comp_db`, `trim.mb_db`, `trim.imager_db`, `trim.exciter_db`. Le trim
s'applique aussi à la référence du Delta : un trim seul laisse le Δ
silencieux. `output.dither` (0 Off, 1 = 16 bits, 2 = 24 bits ; Off par
défaut) ajoute un dither TPDF tout à la fin, après le plafond du limiteur ;
jamais en bypass global. Un export entier (16 ou 24 bits) dithere une seule
fois lui-même et ignore celui du plugin ; un export float le garde.

Compresseur : `comp.auto_gain` ajoute à la makeup la moitié de la
réduction statique à 0 dBFS (calculée d'après seuil, ratio et knee, pas
d'après le signal) ; `comp.adaptive_release` ralentit la release jusqu'à
4 fois quand la réduction dure. Les deux sont désactivés par défaut. Le
bouton Learn de l'interface ne fait que proposer un seuil à l'utilisateur.

Chaîne : `eq.in_chain`, `dyneq.in_chain`, `comp.in_chain`, `mb.in_chain`,
`imager.in_chain` et `exciter.in_chain` (vrai par défaut) disent si le
module est dans la chaîne. Retiré, il est masqué dans l'interface et
traité comme bypassé, trim compris ; ses réglages restent. Le limiteur ne
se retire pas.

### Analyse complète (`analyze_audio`, `live_analyze`, `measure_render`)

- Loudness BS.1770 : intégrée, court terme, LRA.
- True peak (suréchantillonné 4×) et sample peak, PLR, facteur de crête,
  détection d'écrêtage.
- Spectre moyen en bandes de 1/6 d'octave (un bruit rose apparaît plat) et
  énergie dans cinq grandes bandes.
- Stéréo : corrélation globale et par bande, rapport mid/side, perte de
  loudness en mono.
- Dynamique par bande (`band_dynamics`) : pour chacune des cinq bandes,
  combien son niveau varie sur des blocs de 0,4 s, et surtout combien elle
  « sort » du reste du spectre dans ses moments forts (`relative_peak_db`).
  Au-delà de 6 dB, l'observation `band_moves` suggère un EQ dynamique ou le
  multibande (heuristique : à confirmer à l'oreille).
- **Crêtes** (`peaks`) : pour chacune des cinq bandes, crête, RMS, facteur
  de crête et les 3 moments les plus forts (à 50 ms près, espacés d'au
  moins 1 s) ; et les 10 plus fortes crêtes true peak du passage, chacune
  avec son instant, la bande qui domine et la crête de chaque bande à cet
  endroit. L'agent sait ainsi quelle zone et quel moment fautent sans
  essayer des réglages à l'aveugle. Les bandes sont séparées par des filtres
  qui se recouvrent : une note au milieu d'une bande y lit 1 à 1,5 dB de
  moins.
- Tempo estimé (`tempo` : BPM et confiance), depuis l'enveloppe des
  attaques ; il peut tomber sur la moitié ou le double du tempo ressenti. En
  direct, le tempo de Logic est aussi transmis (`tempo_bpm`) et l'agent s'en
  sert pour caler attaques et relâchements.
- Sections de 3 s dans le temps (en mode B, seulement avec `sections: true`).
- **Observations** : seuils fixes appliqués aux mesures, avec leur source.
  Ce sont des pistes à regarder, pas des réglages ni forcément des défauts.

### Mode A

- `analyze_audio` : le fichier source **entier** (ou un rendu).
- `render_preview` : applique les réglages de la session au passage le plus
  fort de 30 s (par défaut), à un segment ou au fichier entier.
- `compare_renders` : compare deux rendus (ou la source) **à loudness égale**,
  pour que « plus fort » ne passe pas pour « mieux ».

## 5. Les références

Deux choses distinctes :

- **Écouter** une référence dans Logic : panneau REF du plugin (ou
  `live_set_reference` par l'agent). Le bouton REF bascule l'écoute, à niveau
  égalisé.
- **Comparer sur le morceau entier** : `analyze_reference` sur un ou plusieurs
  fichiers WAV. Il compare la **source de la session ouverte (mode A, fichier
  entier)** avec chaque référence, à loudness égale : écarts de niveau, de
  spectre, de stéréo. Avec plusieurs références, il donne la moyenne et la
  dispersion (une forte dispersion signifie qu'elles ne sont pas d'accord).

- **Comparer sans bounce** : `live_compare_reference` compare les dernières
  secondes jouées dans Logic (mêmes règles de fenêtre que `live_analyze`) à
  la référence chargée dans le plugin, ou aux fichiers donnés. Les écarts
  décrivent alors ce passage, pas le morceau entier : jouez un passage
  comparable à la référence (refrain contre refrain).

Pour une comparaison sur tout le morceau, faites un bounce, demandez à
l'agent d'ouvrir une session dessus et d'utiliser `analyze_reference`. Pour
que l'agent voie la référence chargée dans le plugin, partagez-la (bouton
Share du panneau REF) ; sinon donnez-lui le chemin du fichier.

L'agent est instruit de traiter une référence comme une source de questions
(« vos références ont des basses plus mono, voulez-vous aller dans ce
sens ? »), jamais comme une courbe à copier.

## 6. Propositions, Agent control, Keep / Revert

Avec Agent control activé, `live_apply_changes` est une **proposition** :

1. Elle est appliquée immédiatement, pour que vous l'entendiez.
2. Le panneau IA du plugin affiche la justification de l'agent et chaque
   modification (avant → après).
3. Vous pouvez décocher des modifications, comparer **Before / After**, puis
   **Keep** (garder, éventuellement seulement les cases cochées) ou **Revert**.
4. Une seule proposition à la fois : une nouvelle remplace celle en attente.
5. L'agent lit votre décision avec `live_get_history` (en écoute, gardée avec
   les modifications écartées, annulée, remplacée) et doit en tenir compte
   avant la suivante.

L'agent ne voit pas votre décision tant qu'il n'appelle pas
`live_get_history` : dites-lui simplement « j'ai gardé » ou « regarde ce que
j'ai fait ».

En mode A, l'équivalent est `propose_changes` puis `apply_proposal` ou
`reject_proposal`, sur votre réponse dans la conversation.

## 7. Exemple de séance

1. « Connecte-toi à Sonder sur la sortie stéréo. »
2. Lancez le refrain, laissez jouer 30 s.
3. « Analyse l'entrée et la sortie des 20 dernières secondes et dis-moi ce
   que tu remarques. »
4. « Propose quelque chose de discret pour les aigus. » (Agent control
   activé.)
5. Rejouez le passage, comparez Before / After, Keep ou Revert.
6. « Regarde ce que j'ai gardé et continue. »

## 8. Place disque des sessions

Rien n'est supprimé automatiquement. Chaque session (mode A) garde ses
réglages, instantanés, rendus (environ 11 Mo pour 30 s) et exports. Demandez
à l'agent « liste mes sessions et leur taille » (`list_sessions`, avec le
total), puis « supprime celles-ci » : `delete_sessions` n'agit qu'après votre
accord explicite sur la liste, refuse la session ouverte et tout dossier hors
du dossier des sessions, et ne touche jamais aux fichiers WAV d'origine. Les
masters exportés dans une session partent avec elle. Les analyses en direct
ne créent pas de session (un seul fichier de capture par instance, réécrit).

## 9. Limites connues

- L'affichage de l'éditeur est parfois en retard sur une valeur changée par
  l'agent ou l'hôte ; il se rattrape ensuite.
- Cmd+Z n'atteint pas Logic ; le bouton Undo de l'éditeur fonctionne.
- Les instances ne sont pas nommées d'après la piste : à distinguer par leur
  activité (lecture, pic).
- Voir aussi [validation/phase5-report.md](validation/phase5-report.md).

## 10. Suite possible

- **Nommer les instances** d'après la piste (`ContextName` AU), pour ne plus
  deviner laquelle est le master. Demande un ajout au patch vendoré
  truce-au et une validation dans Logic.
- N'enregistrer que lorsque le transport joue : écarté pour l'instant
  (Logic ne signale pas toujours la lecture, par exemple en monitoring
  d'entrée) ; l'avertissement de silence couvre le cas courant.
