# Phase 3 : validation sur le Mac (É9, environ 30 minutes)

But : vérifier, sur un de tes titres, que Claude Code pilote Sonder par MCP de bout en bout. La preuve finale est que le preset exporté par l'agent, chargé dans Logic, donne un bounce **identique au bit près** au master de l'agent (cahier §2.4).

Les comparaisons sont faites par `scripts/phase3-validation.sh`. Les fichiers vont dans `validation-logs/phase3/`.

## 0. Terminal, dans `~/AI/mastering/sonder`

```
source "$HOME/.cargo/env"
scripts/validate-macos.sh && scripts/phase3-validation.sh prepare
```

`validate-macos.sh` réinstalle le plug-in : le limiteur a changé en É2, et le bounce doit venir de ce code. `prepare` affiche la commande `claude mcp add …` : lance-la une fois. Ensuite, `claude mcp list` doit montrer `sonder` connecté.

## 1. Session avec l'agent, dans Claude Code

1. Choisis un titre en WAV (44,1 à 192 kHz) et note sa fréquence d'échantillonnage.
2. Ouvre Claude Code dans n'importe quel dossier, puis demande par exemple : « Avec Sonder, ouvre `~/Music/…/titre.wav`, analyse-le et propose-moi un mastering prudent. »
3. Laisse l'agent faire au moins **3 itérations**. À chaque fois, il doit :
   - proposer des changements ;
   - attendre ton accord ;
   - appliquer ;
   - faire un rendu ;
   - comparer à loudness égal.

   Refuse au moins une proposition. Fais-lui aussi faire un snapshot, puis une restauration.
4. Quand le résultat te plaît, demande :
   - « exporte le master en float et en 24 bits » ;
   - « exporte le preset sous le nom Phase 3 test ».
5. Note le **dossier de session** que l'agent indique (sous `~/Library/Application Support/DuckDSP/Sonder/Sessions/`).

À observer : l'agent distingue mesure, hypothèse et goût. Il ne dit pas « mieux » seulement parce que c'est plus fort. Les observations de l'analyse sont citées avec leur seuil.

## 2. Logic

1. Nouveau projet, à la **même fréquence d'échantillonnage** que le titre. Importe le titre au tout début (mesure 1, sans décalage).
2. Mets Sonder en insert sur la piste. Dans le navigateur de presets de Sonder, charge **Phase 3 test** : il est dans les presets utilisateur.
3. Fais un bounce **hors ligne** du titre entier, depuis le début.
   - Format : WAV, 32 bits flottants, sans normalisation, sans dither, « Inclure la queue audio » décoché.
   - Fichier : `validation-logs/phase3/bounces/agent-preset.wav`.

## 3. Terminal

```
scripts/phase3-validation.sh check "<dossier de session>" "$HOME/Library/Application Support/DuckDSP/Sonder/Presets/Phase 3 test.json"
```

Deux comparaisons doivent donner `PASS` (bit-exact) :
- `agent-vs-renderer` : export de l'agent contre `sonder-render` avec le preset ;
- `logic-vs-agent` : bounce de Logic contre export de l'agent.

Copie la sortie du terminal dans le fil, avec :
- le dossier de session (`report.md` et `history.jsonl`, ou le dossier zippé) ;
- tes impressions sur l'échange avec l'agent : clarté, prudence, ce qui manque.
