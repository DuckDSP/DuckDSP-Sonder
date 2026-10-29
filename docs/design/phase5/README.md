# Maquette de la phase 5 (É6)

Captures de la section « mastering intelligent » et de la référence,
dessinées par le moteur de rendu logiciel maison, à 100 % et 200 %.
Elles se régénèrent avec :

    SONDER_WRITE_CAPTURES=1 cargo test --release -p mastering-ui --test design phase5

Code : `crates/mastering-ui/src/mock5.rs` (maquette seule ; branchée en
É7 pour l'IA et en É8 pour la référence).

## Principes

- Deux boutons dans l'en-tête, **AI** (menthe) et **REF** (blanc chaud),
  ouvrent leur panneau à la place du module ; la chaîne reste visible.
  Le point du bouton AI s'allume quand un agent est connecté, un badge
  compte les propositions en attente.
- **Pilotage par un agent coupé par défaut** (ADR 0007 §4.1) : case
  « Agent control » enregistrée avec le projet ; coupé, l'agent lit les
  niveaux et réglages mais ne peut rien changer.
- **Une proposition est appliquée tout de suite pour être écoutée** :
  justification de l'agent, tableau avant → après, comparaison
  Before/After (A/B), une case par modification pour en écarter
  certaines (validé par Vincent le 29/10), puis Keep ou Revert. L'historique liste les
  propositions (gardée, annulée, en écoute) et les gestes de
  l'utilisateur.
- **Référence** : fichier WAV, spectres superposés (mix plein, référence
  en trait), écart par bande, chiffres côte à côte (loudness, LRA, true
  peak, PLR, largeur, corrélation), écoute Mix/Ref à loudness égalisé,
  et « Share with the agent » pour que l'agent s'en serve.

## Pages

| Page | Fichier |
|---|---|
| IA, pilotage coupé (défaut) | `ai-off-*.png` |
| IA, proposition en écoute | `ai-proposal-*.png` |
| Référence | `reference-*.png` |

## Éditeur (É7)

Le panneau IA est construit dans l'éditeur (`crates/mastering-ui/src/ai_view.rs`) ;
captures de l'éditeur réel dans `editor/` (`ai-off-*`, `ai-proposal-*`), régénérées par
le test `ai_panel_captures`. Pour faire de la place au bouton AI, le navigateur de
presets de l'en-tête est un peu plus étroit (220 points) et décalé à gauche.
