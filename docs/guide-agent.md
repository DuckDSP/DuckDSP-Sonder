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
  après avoir joué.
- Si vous rejouez un autre passage, l'analyse suivante porte sur les
  dernières secondes, donc sur ce nouveau passage.
- Lors de l'écoute de la **référence** (bouton REF), l'analyse et les
  vumètres restent sur votre mix, pas sur la référence.
- Avec 20 s, la loudness intégrée et le LRA décrivent ce passage, pas le
  morceau. Pour des chiffres sur tout le morceau, utilisez le mode A sur un
  bounce (`open_session` puis `analyze_audio`).

## 4. Que mesure chaque outil

### Lecture seule, mode B

| Outil | Signal | Fenêtre | Contenu |
|---|---|---|---|
| `live_list_instances` | sortie | dernière seconde | instances, fréquence, agent control, lecture en cours, pic de sortie |
| `live_get_parameters` | aucun | instantané | tous les réglages du plugin (unités réelles) |
| `live_get_meters` | sortie (correlation, loudness, true peak) et limiteur | **depuis l'appel précédent** | loudness momentanée, court terme, intégrée ; true peak ; réduction du limiteur ; corrélation ; lecture en cours |
| `live_analyze` | sortie par défaut, ou `tap: "input"` | `seconds` dernières secondes (20 par défaut) | même analyse que `analyze_audio`, plus des observations |
| `live_get_history` | aucun | journal | propositions et décisions (voir §6) |
| `live_get_reference` | aucun | instantané | la référence chargée, seulement si vous l'avez partagée (bouton Share) ou si l'agent l'a chargée |

Comparer `tap: "input"` et `tap: "output"` sur le même passage montre ce que
Sonder change. Comme les deux tampons sont remplis en même temps, il suffit
d'avoir joué une fois.

### Analyse complète (`analyze_audio`, `live_analyze`, `measure_render`)

- Loudness BS.1770 : intégrée, court terme, LRA.
- True peak (suréchantillonné 4×) et sample peak, PLR, facteur de crête,
  détection d'écrêtage.
- Spectre moyen en bandes de 1/6 d'octave (un bruit rose apparaît plat) et
  énergie dans cinq grandes bandes.
- Stéréo : corrélation globale et par bande, rapport mid/side, perte de
  loudness en mono.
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
- **Comparer** chiffres à l'appui : `analyze_reference` sur un ou plusieurs
  fichiers WAV. Il compare la **source de la session ouverte (mode A, fichier
  entier)** avec chaque référence, à loudness égale : écarts de niveau, de
  spectre, de stéréo. Avec plusieurs références, il donne la moyenne et la
  dispersion (une forte dispersion signifie qu'elles ne sont pas d'accord).

Conséquence pratique : pour comparer votre mix à une référence, l'agent a
besoin d'une session ouverte sur un **bounce de votre mix**. Le chemin le plus
simple : faites un bounce, demandez à l'agent d'ouvrir une session dessus,
partagez la référence (bouton Share du panneau REF, l'agent récupère son
chemin avec `live_get_reference`) ou donnez-lui le chemin du fichier.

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

## 8. Limites connues

- L'affichage de l'éditeur est parfois en retard sur une valeur changée par
  l'agent ou l'hôte ; il se rattrape ensuite.
- Cmd+Z n'atteint pas Logic ; le bouton Undo de l'éditeur fonctionne.
- Les instances ne sont pas nommées d'après la piste : à distinguer par leur
  activité (lecture, pic).
- Voir aussi [validation/phase5-report.md](validation/phase5-report.md).

## 9. Améliorations proposées

Points où les outils laissent l'utilisateur deviner, à traiter dans une
étape ultérieure :

1. **`live_analyze` ne signale pas le silence.** Retourner la part de la
   fenêtre réellement jouée (transport en lecture, signal au-dessus de −70
   dBFS) et un avertissement si elle est faible ; idéalement, n'enregistrer
   que lorsque le transport joue.
2. **Pas de retour sur la fenêtre analysée.** Indiquer depuis quand le
   tampon enregistre et combien de secondes il contient, et en donner une
   trace dans le panneau IA (« analyse des 20 dernières secondes »).
3. **L'enregistrement démarre à la connexion, sans le dire au plugin.**
   Afficher dans l'en-tête un indicateur « agent connecté, enregistrement en
   cours », pour savoir quand lancer la lecture.
4. **`analyze_reference` exige une session sur fichier.** Permettre de
   comparer une référence à une capture `live_analyze`, sans bounce.
5. **Nommer les instances** d'après la piste (`ContextName` AU), pour ne plus
   deviner laquelle est le master.
