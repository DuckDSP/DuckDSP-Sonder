# ADR 0007 : phase 5, découpage et interfaces de la passerelle Logic

Statut : **accepté le 2026-10-29 par Vincent** (plan et arbitrages du §4), sur la base du lancement de la phase 5.
Sources lues : ADR 0002, 0004, 0005, 0006, `docs/validation/phase4-report.md`, `docs/architecture.md`, code de `main` (12f3c4c).

## 1. Périmètre

Livrables : **passerelle Logic** (mode B : un agent MCP pilote l'instance de Sonder ouverte dans Logic), **section « mastering intelligent »** dans l'éditeur, **référence chargée dans l'éditeur** (reportée de la phase 4, ADR 0006 §5 point 7), suivis du rapport de phase 4.

Hors périmètre : AUv3, EQ linear-phase, exciter par bande, M/S du compresseur et du multibande.

## 2. Principes

- Le serveur `sonder-mcp` reste un serveur MCP standard (stdio, outils génériques) utilisable par n'importe quel client MCP ; le mode A (hors ligne) est inchangé.
- La passerelle ne touche le thread audio que par les mécanismes existants (paramètres hôte, atomiques, anneaux pré-alloués) : ni allocation ni verrou côté audio.
- Un changement venu de l'agent suit le chemin d'un geste de l'utilisateur (begin/set/end edit) : Logic le voit, l'automatisation et l'annulation restent cohérentes.
- Le pilotage par un agent est **coupé par défaut** et s'active dans l'éditeur, par instance.
- La latence n'est pas une contrainte (plugin de mastering).

## 3. Découpage (une PR vers `main` par étape)

Barre de chaque PR : tests stricts, clippy `-D warnings --all-features`, corpus strict sans re-bless ; vérification lourde pour É3 et É4 (temps réel). Ordre strictement en série, sauf É9 qui peut avancer en parallèle de É6–É8 (fichiers disjoints).

| # | Étape | Contenu | Preuve |
|---|---|---|---|
| É0 | ADR 0007 | Ce plan arbitré, protocole de la passerelle figé. | Fusion. |
| É1 | Faisabilité Mac (spike) | Vérifier qu'une instance AU dans Logic peut ouvrir un socket Unix local dans `~/Library/Application Support/DuckDSP/Sonder/bridge/` (Logic charge-t-il l'AU dans son processus ou dans AUHostingService sandboxé ?). Repli si bloqué : dossier d'échange par fichiers JSON. | Mac/Logic : un client en ligne de commande lit le nom de l'instance. |
| É2 | Protocole passerelle (`mastering-protocol`) | Messages JSON versionnés : hello, état, catalogue, `apply_changes` (réutilise l'API atomique), relevés, capture audio, snapshot. Tests d'aller-retour. | Tests. |
| É3 | Serveur passerelle dans le plugin | Thread dédié (hors audio) par instance, découverte (fichier d'annonce par instance, nettoyé à la fermeture), changements appliqués comme des gestes (begin/set/end edit), état poussé par les atomiques existants. Opt-in : réglage « autoriser le pilotage par un agent », coupé par défaut. | Tests en hôte simulé ; corpus sans re-bless ; zéro allocation audio (test existant). |
| É4 | Capture du signal en direct | Anneau de N secondes (pré-alloué) de l'entrée et de la sortie, lu par la passerelle pour que l'agent analyse ce que Logic joue (`AnalysisReport` existant). | Capture = signal joué au bit près en hôte simulé. |
| É5 | Outils MCP du mode B | `list_live_instances`, `connect_instance`, `get_live_state`, `apply_live_changes`, `analyze_live`, `snapshot_live` / `restore_live`, `pull_live_to_session` / `push_session_to_live`. Le mode A (hors ligne) est inchangé ; erreurs lisibles si aucune instance. | Test d'intégration MCP stdio avec un faux plugin. |
| É6 | Maquette UI section IA + référence | Panneau « mastering intelligent » (propositions en attente avec justification, accepter / refuser, historique, état de connexion) et chargement d'une référence. **Validation de Vincent.** | Captures. |
| É7 | Section IA dans l'éditeur | Implémentation de la maquette ; accepter/refuser depuis l'éditeur repasse par le protocole. | Tests UI, bench d'image. |
| É8 | Référence dans l'éditeur | Charger un WAV de référence (thread non audio), comparer spectre / loudness / largeur avec le signal en direct ; écoute de la référence à loudness égalisé (si retenu). | Tests ; bench. |
| É9 | Suivis phase 4 | Hash `imager-automation` différent Linux/macOS ; automatisation Logic d'un paramètre par nouveau module ; (optionnel) 8× ou écrêtages adoucis de l'exciter. | Corpus identique sur les deux plateformes. |
| É10 | Validation Mac + rapport | Claude Code pilote Sonder dans Logic : analyse en direct, 3 itérations, acceptation dans l'éditeur, bounce = rendu de l'agent au bit près ; auval ; `docs/validation/phase5-report.md`. | Rapport. |

## 4. Arbitrages (Vincent, 29/10)

1. Pilotage par un agent coupé par défaut, case à cocher dans l'éditeur.
2. La référence peut être écoutée dans le plugin, à loudness égalisé (É8).
3. Exciter 8× reporté : l'aliasing à fort drive reste une limite v1.
4. Transport : socket Unix local par instance sous `~/Library/Application Support/DuckDSP/Sonder/bridge/`, si É1 confirme que Logic le permet ; sinon dossier d'échange par fichiers JSON (décision en fin d'É1, consignée au journal).
