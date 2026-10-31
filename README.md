# Sonder — DuckDSP

**Sonder** est un plugin de mastering modulaire écrit en Rust, édité sous le
nom **DuckDSP**. Il vise une chaîne de mastering complète, de niveau
professionnel, pilotable à la main dans le DAW ou par un assistant IA via un
serveur MCP local. Tout le traitement est déterministe et reste sur la
machine.

> Statut : projet en développement actif, encore privé et non distribué,
> appelé à devenir open source. Les phases 0
> à 5 du cahier des charges sont terminées ; la phase 6 (stabilisation) est
> la prochaine. Formats : **AU v2 (Logic Pro, macOS Apple Silicon)** en
> priorité, VST3 aussi compilé.

## Fonctionnalités

- **Chaîne de mastering** : EQ, EQ dynamique, compresseur, multibande,
  exciter, imager stéréo par bandes, limiteur true peak avec
  suréchantillonnage, mesures de loudness (LUFS, true peak, spectre).
- **Interface** dans l'esprit FabFilter / iZotope : graphes mis en avant,
  presets d'usine et utilisateur, bypass global, bouton **Match** (ramène la
  sortie à la loudness de l'entrée, pour comparer honnêtement).
- **Référence** : chargement d'un morceau (WAV, AIFF, FLAC, MP3, M4A),
  spectres à loudness égale, écoute alternée au même niveau, boucle sur un
  passage.
- **Panneau IA** : l'agent propose des réglages avec leur justification ;
  chaque changement est écoutable, cochable, puis gardé ou annulé.
- **Serveur MCP `sonder-mcp`** : analyse et mastering de fichiers WAV hors
  ligne, et pilotage des instances ouvertes dans Logic (désactivé tant que
  l'utilisateur ne coche pas « Agent control »).
- **Automatisation** à l'échantillon près, état sauvegardé avec le projet.

## Compiler et installer

Prérequis : Rust stable (`rust-toolchain.toml`), macOS Apple Silicon pour
l'AU. Le framework est [Truce](https://crates.io/crates/truce) 6.3.0, avec
un patch vendoré dans `vendor/truce-au` (voir ADR 0003).

```sh
cargo test --workspace --all-features          # tests (Linux ou macOS)
cargo truce install --au2 --user               # build + installe l'AU (~/Library/Audio/Plug-Ins/Components)
auval -strict -v aufx Sndr DKDS                # validation Apple
```

Serveur MCP : voir [`docs/mcp-install.md`](docs/mcp-install.md) et le guide
d'utilisation [`docs/guide-agent.md`](docs/guide-agent.md).

## Structure du dépôt

| Dossier | Rôle |
|---|---|
| `crates/mastering-protocol` | Paramètres, état, presets, protocole plugin ↔ agent (aucune dépendance) |
| `crates/mastering-dsp` | Modules DSP temps réel (sans allocation, sans framework) |
| `crates/mastering-analysis` | Mesures : loudness, true peak, spectre |
| `crates/mastering-engine` | Assemblage de la chaîne |
| `crates/mastering-plugin` | Intégration Truce (AU / VST3) |
| `crates/mastering-ui` | Éditeur graphique |
| `crates/mastering-renderer` | Outils en ligne de commande : rendu, mesures, bench |
| `crates/mastering-agent` | Serveur MCP `sonder-mcp` |
| `crates/mastering-tests` | Corpus de non-régression (hashes bit à bit Linux/macOS) |
| `vendor/truce-au` | Patch du wrapper AU de Truce |
| `docs/` | Architecture, décisions (ADR), rapports de validation par phase |

Pour aller plus loin : [`docs/architecture.md`](docs/architecture.md),
[`docs/decisions/`](docs/decisions/), [`docs/validation/`](docs/validation/)
(rapport de chaque phase, avec les limites connues).

## Licence

Le projet a vocation à devenir open source ; la licence sera choisie au
moment de l'ouverture du dépôt. D'ici là, tous droits réservés
(`UNLICENSED`) : le code est visible à titre de consultation uniquement,
sans réutilisation ni redistribution sans accord écrit de l'auteur.

## Crédits

- [Inter](https://github.com/rsms/inter) 4.1, police des libellés de l'interface,
  © The Inter Project Authors, SIL Open Font License 1.1
  (`crates/mastering-ui/assets/Inter-OFL.txt`).
- JetBrains Mono, police des valeurs, fournie par `truce-font`
  (SIL Open Font License 1.1).
