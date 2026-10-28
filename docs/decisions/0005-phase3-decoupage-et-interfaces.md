# ADR 0005 : phase 3, découpage et interfaces du contrôle par Claude

Statut : **accepté le 2026-10-28 par le coordinateur** (arbitrages du §5 ci-dessous), sur la base du lancement de la phase 3 par Vincent. Client (Vincent, 28/10) : Claude Code en priorité, mais tout client MCP doit marcher (Codex par exemple).
Sources lues : cahier des charges v1.0 (§2.4, §4.8, §5, §6.3, §7, §8, §10 phase 3), mémoire du projet, `docs/validation/phase2-report.md`, ADR 0002 et 0004, code de `main` (93daded).

## 1. Périmètre

Livrable du cahier (§10, phase 3) : **mastering hors ligne pilotable par Claude** (mode A du §8.3). Contenu du cahier : serveur MCP, API de paramètres, analyse audio automatique, propositions de réglages, rendu et comparaison d'itérations, historique et snapshots.

S'y ajoutent les suivis de la phase 2 : chemin AVX2 sans FMA, détection 8× seulement près du plafond, option `check` qui ignore les ~20 premières ms du test d'automatisation. Cmd+Z vers l'hôte reste optionnel (fin de phase, si Vincent le veut).

Hors périmètre (phases suivantes du cahier) : modules avancés, analyse de référence et M/S (phase 4) ; passerelle avec le plugin ouvert dans Logic et section « mastering intelligent » dans l'éditeur (phase 5, elle suppose la passerelle). Pendant la phase 3, le lien avec Logic passe par un **preset** : l'agent exporte son réglage dans le dossier des presets utilisateur, Vincent l'ouvre dans Sonder.

## 2. Ce qui existe déjà et sert de base

- `mastering-protocol` : 70 paramètres décrits (`ParamSpec` : clé stable, id hôte, unité, plage, loi, défaut, module, description, `since`), `EngineState` JSON versionné, `Preset`, migrations.
- `mastering-renderer` : `render(input, sr, state, opts)` (compense la latence), `measure`, `compare` (résidu, crête, RMS), `best_lag`, lecture et écriture WAV.
- `mastering-analysis::report::Report` : LUFS I / M max / S max, LRA, true peak et crête par canal, RMS, facteur de crête, PLR, écrêtage, série short-term par seconde.
- Coût : ~110 à 200 ns par trame (chaîne complète) → un titre de 4 min à 48 kHz se rend en ~2 s. Les outils MCP peuvent donc être synchrones.
- Manque pour l'analyse « automatique » : spectre moyen et distribution par bandes, corrélation stéréo, niveaux M/S, compatibilité mono, statistiques par section dans le temps.

## 3. Découpage (une PR vers `main` par étape)

Barre de chaque PR (règle de Vincent du 28/10) : `cargo test --workspace --all-features`, clippy `-D warnings --all-features`, corpus strict sans re-bless. Vérification lourde seulement pour É2 (DSP, plafond). Mac seulement là où c'est marqué.

| # | Étape | Contenu | Preuve de fin |
|---|---|---|---|
| É0 | ADR 0005 | Ce plan, une fois arbitré, dans `docs/decisions/`. | Fusion. |
| É1 | Suivis de phase 2 (petits) | `phase2-validation.sh check --skip-ms N` (défaut 0 ; le test d'automatisation l'utilise à 20) via `sonder-compare --skip-ms`. Chemin AVX2 sans FMA pour `TruePeakDetector::peak_of` : variante `#[target_feature(enable = "avx2")]` choisie à l'exécution (`is_x86_feature_detected!`), x86_64 seulement ; même ordre de sommation par phase, Rust ne contracte jamais `a*b+c` en FMA → résultat identique au bit près. aarch64 inchangé. | Test : variante AVX2 = scalaire au bit près sur 10⁶ échantillons aléatoires (4× et 8×) ; corpus sans re-bless ; bench Linux avant/après. Pas de Mac (code x86 seulement). |
| É2 | 8× seulement près du plafond | Dans `envelope()`, la sortie 8× n'influe que si `peak > limit`. On calcule d'abord une borne bon marché : `B = Σk maxp |c[k][p]| · |x[n−k]|` (64 produits au lieu de 512). Si `B ≤ limit`, le 8× ne peut pas dépasser le seuil : on saute la convolution (l'historique est toujours poussé). Rigoureux, donc audio identique au bit près. | Test de la borne (B ≥ sortie 8× sur bruit, sinus près de fs/2, impulsions) ; corpus strict sans re-bless (plafond inchangé par construction) ; bench 48 et 192 kHz, musique près du plafond et loin. **Mac** : `validate-macos.sh` + bench (pas de Logic : audio identique). |
| É3 | Analyse étendue (`mastering-analysis`) | `AnalysisReport` v1 (§4.2) : spectre moyen (moyenne de Welch, Hann d'environ 0,68 s, puissance par bande de 1/6 d'octave), énergie par bandes fixes, pente spectrale, corrélation stéréo (globale, par bande grave / médium / aigu), niveaux M/S, perte de loudness en mono, sections dans le temps (fenêtres de 3 s : LUFS S, crête, corrélation), écrêtage, ratio crête/loudness. Sur le fichier entier (comme `measure`), hors thread audio. `sonder-measure --full`. | Pente en puissance par bande (convention validée par le coordinateur le 28/10) : bruit rose plat ±0,5 dB/oct, bruit blanc +3 ±0,5 ; sinus : énergie dans la bonne bande ±0,1 dB ; L=R → corrélation 1, S = silence ; L=−R → −1 ; bruits indépendants → |c| < 0,02 ; mono L=R → perte mono 0 LU ; aux 6 fréquences d'échantillonnage. Le `Report` actuel et le corpus restent inchangés. |
| É4 | API de paramètres (`mastering-protocol`) | Catalogue lisible par machine (`catalog()` : modules, chaîne, paramètres avec plage, loi, unité, défaut, description, automatisable, `since`, version de schéma, latence par fréquence). `ParamChange { key, value }` et `apply_changes(&mut EngineState, &[ParamChange]) -> Result<Vec<AppliedChange>, Vec<ChangeError>>` : **atomique** (tout ou rien), valeurs hors plage **refusées** (pas bornées en silence), enum acceptée par nom ou index, bool par `true/false`. `StateDiff` entre deux états. Relecture des 70 descriptions (unités, effet, interactions : sortie plafonnée à 0 dB limiteur actif, etc.). | Catalogue = `ALL_PARAMS` (couverture, clés uniques) ; atomicité (une erreur → état intact) ; refus hors plage, clé inconnue, NaN ; aller-retour JSON ; diff ; aucune description vide ou < 20 caractères. |
| É5 | `mastering-agent` : sessions (bibliothèque, sans MCP) | Nouveau crate (§4.3). Une session = un fichier source + un dossier : état courant, snapshots, rendus, historique en JSONL (append-only). Opérations : ouvrir, lire / modifier l'état, snapshot / restauration, rendu d'aperçu (segment) ou complet, mesure, comparaison d'itérations **à loudness égalisé**, rapport de session (Markdown). Garde-fous : la source n'est jamais écrite, tout écrit sous le dossier de session, empreinte de la source (taille + hachage) vérifiée à chaque rendu. | Tests sur dossiers temporaires : rendu de session = `sonder-render` au bit près ; restauration d'un snapshot = état au bit près ; historique rejouable (rejouer le JSONL redonne l'état courant) ; source modifiée → erreur explicite ; comparaison à loudness égalisé (deux rendus à +3 dB d'écart → écart égalisé ≈ 0). |
| É6 | `sonder-mcp` : serveur MCP stdio | Binaire dans `mastering-agent` ; transport MCP (point 1 du §5) ; les 17 outils du §4.4 (cahier §8.2 + sessions), schémas d'entrée JSON générés, erreurs MCP lisibles ; `instructions` du serveur et un prompt `sonder-guide` qui portent les règles du cahier §8.4. Doc d'installation pour Claude Code et Codex. | Test d'intégration qui lance le binaire et parle MCP sur stdio : `initialize`, `tools/list` (exactement les 17 outils, schémas valides), `prompts/get sonder-guide`, sessions confinées au dossier des sessions, un scénario complet ouvrir → analyser → modifier → rendre → comparer → restaurer. Inspecteur MCP officiel en contrôle manuel. |
| É7 | Observations et propositions | `analyze_audio` renvoie, en plus des mesures, des **observations** déterministes, chacune avec sa mesure, son seuil et sa source (ex. TP > −1 dBTP pour la diffusion, écrêtage, corrélation des graves < 0,5, perte mono > 3 LU, LRA très bas, pente spectrale hors d'un intervalle large, loudness vs cible choisie). Flux de proposition : `propose_changes` (en attente, avec justification et nature : mesure / hypothèse / proposition esthétique), `apply_proposal`, `reject_proposal` ; tout passe dans l'historique avec l'auteur (agent ou utilisateur). Le serveur **ne calcule pas de réglage** : les propositions viennent de Claude (point 5 du §5). | Chaque observation testée sur un signal qui la déclenche et un qui ne la déclenche pas ; proposition refusée = état intact ; annulation après application = état précédent au bit près. |
| É8 | Export | `export_master` : WAV 16 ou 24 bits, dither TPDF (cahier §4.8), uniquement à l'export, graine fixe (rendu reproductible), ou float 32 sans dither ; `export_preset` : écrit un preset dans `~/Library/Application Support/DuckDSP/Sonder/Presets`, lisible par le navigateur de Sonder. | Bruit de dither : RMS théorique ±0,1 dB, plancher plat, pas de corrélation avec le signal ; 24 bits sans dither interdit ; preset exporté relu par `mastering-ui::presets` et par `sonder-render`. |
| É9 | Validation de phase | Sur le Mac : `sonder-mcp` branché dans Claude Code ; scénario sur un titre de Vincent : analyse, 3 itérations, comparaison, restauration, export du master et du preset ; preset chargé dans Logic, bounce → **identique au rendu de l'agent au bit près** (exigence §2.4). Journal, `docs/validation/phase3-report.md`. | Rapport avec preuves (null test, transcript de session, historique). |
| É10 (optionnel) | Cmd+Z vers Logic | Patch de baseview (vendoré comme truce-au / truce-egui) pour que `performKeyEquivalent` renvoie Cmd+Z / Cmd+Maj+Z à l'hôte. | **Mac** : Cmd+Z dans Logic, éditeur au premier plan. |

Ordre : É0, puis É1 et É3 peuvent avancer en parallèle (fichiers disjoints : `true_peak.rs` + scripts / `mastering-analysis`). É2 après É1 (même fichier). Ensuite strictement en série : É4 → É5 → É6 → É7 → É8 → É9. `Cargo.toml` / `Cargo.lock` sont touchés par É3 (peut-être), É5 et É6 : jamais deux de ces PR ouvertes en même temps.

## 4. Interfaces clés

### 4.1 Protocole (É4)

```rust
// mastering-protocol, derrière `serde`
pub struct Catalog { pub schema_version: u32, pub modules: Vec<ModuleInfo>, pub params: Vec<ParamInfo> }
pub struct ParamInfo { key, host_id, name, module, unit, kind /* float{min,max,taper}|bool|enum{variants} */,
                       default, automatable, since, description }
pub fn catalog() -> Catalog;

pub struct ParamChange { pub key: String, pub value: ParamValue }   // ParamValue = Number(f64) | Bool | Choice(String)
pub struct AppliedChange { pub key: &'static str, pub old: f64, pub new: f64 }
pub enum ChangeError { UnknownKey(String), OutOfRange { key, value, min, max }, WrongType { key, expected }, NotFinite(String) }
pub fn apply_changes(state: &mut EngineState, changes: &[ParamChange]) -> Result<Vec<AppliedChange>, Vec<ChangeError>>;
pub fn diff(a: &EngineState, b: &EngineState) -> Vec<AppliedChange>;
```

### 4.2 Analyse (É3)

```rust
// mastering-analysis::full
pub struct AnalysisReport {
    pub version: u32,                 // 1
    pub levels: Report,               // le rapport actuel, inchangé
    pub spectrum: Spectrum,           // bandes de 1/6 oct. (puissance, dBFS), pente dB/oct (régression 50 Hz–10 kHz, rose = 0)
    pub bands: Vec<BandEnergy>,       // sub <60, grave 60–250, bas-médium 250–2k, haut-médium 2k–6k, aigu 6k–20k : part en dB
    pub stereo: StereoStats,          // corrélation globale et par bande, M et S en dB RMS, perte mono en LU
    pub sections: Vec<Section>,       // fenêtres de 3 s : début, LUFS S, crête, corrélation
}
pub fn analyze(left: &[f32], right: &[f32], sample_rate: f64) -> AnalysisReport;
```

### 4.3 Session (É5)

```text
<racine>/<nom>-<AAAAMMJJ-HHMM>/     racine : argument de open_session, sinon $SONDER_SESSIONS_DIR,
                                    sinon ~/Library/Application Support/DuckDSP/Sonder/Sessions (macOS)
                                    ou le dossier de données de la plateforme
  session.json        source (chemin, taille, BLAKE3 ou SHA-256), sr, état courant
  history.jsonl       un événement par ligne : horodatage, auteur, type, changements, justification, nature
  snapshots/NNN-<nom>.json   EngineState + note
  renders/rNNN.wav, rNNN.json   rendu + état + AnalysisReport
  report.md           rapport de session régénéré
```

```rust
pub struct Session { /* dossier, source, état, compteurs */ }
impl Session {
    pub fn open(source: &Path, root: &Path, name: Option<&str>) -> Result<Self, AgentError>;
    pub fn resume(dir: &Path) -> Result<Self, AgentError>;
    pub fn state(&self) -> &EngineState;
    pub fn apply(&mut self, changes: &[ParamChange], why: &Rationale) -> Result<Vec<AppliedChange>, AgentError>;
    pub fn snapshot(&mut self, name: &str, note: &str) -> Result<SnapshotId, AgentError>;
    pub fn restore(&mut self, id: SnapshotId) -> Result<Vec<AppliedChange>, AgentError>;
    pub fn render(&mut self, range: RenderRange /* Full | Segment{start_s,len_s} | Loudest{len_s} */) -> Result<RenderId, AgentError>;
    pub fn compare(&self, a: RenderRef, b: RenderRef, match_loudness: bool) -> Result<Comparison, AgentError>; // RenderRef = Source | Render(id)
    pub fn report(&self) -> Result<String, AgentError>;
}
pub struct Rationale { pub text: String, pub kind: RationaleKind /* Measurement | Hypothesis | Aesthetic | Verified */, pub author: Author }
```

### 4.4 Outils MCP (É6, É7, É8)

| Outil | Rôle |
|---|---|
| `get_engine_capabilities` | catalogue (§4.1), fréquences acceptées, latence, version |
| `list_modules` | modules, ordre de la chaîne, états on/off |
| `get_parameters` | valeurs courantes (filtrables par module) |
| `get_mastering_state` | état complet + session + dernier rendu |
| `open_session` / `resume_session` / `list_sessions` | ajouts au cahier : pas de session, pas de fichier. Le dossier des sessions est fixé au lancement (`--sessions-dir`), jamais par le client ; `resume_session` n'accepte qu'un dossier situé dessous |
| `set_parameter` | un changement (passe par `apply_changes`) |
| `apply_parameter_changes` | lot atomique, justification obligatoire |
| `propose_changes` / `apply_proposal` / `reject_proposal` | flux de proposition (É7) |
| `analyze_audio` | `AnalysisReport` + observations, sur la source ou un rendu |
| `analyze_reference` | **phase 4** (cahier) : présent mais renvoie « non disponible en phase 3 » |
| `render_preview` | segment (par défaut les 30 s les plus fortes) ou titre entier |
| `measure_render` | analyse d'un rendu |
| `compare_renders` | deux rendus ou source/rendu, écarts bruts et à loudness égalisé |
| `save_snapshot` / `restore_snapshot` | |
| `get_processing_report` | historique + rapport Markdown |
| `export_master` / `export_preset` | É8 |

Tel que construit en É6 : 17 outils (`get_engine_capabilities`, `list_modules`, `get_parameters`, `get_mastering_state`, `open_session`, `resume_session`, `list_sessions`, `set_parameter`, `apply_parameter_changes`, `analyze_audio`, `analyze_reference`, `render_preview`, `measure_render`, `compare_renders`, `save_snapshot`, `restore_snapshot`, `get_processing_report`) et le prompt `sonder-guide` ; É7 ajoute `propose_changes`, `apply_proposal`, `reject_proposal`, `revert_proposal` (21 outils), et `analyze_audio` renvoie aussi les observations (`target_lufs` optionnel) ; É8 ajoute `export_master` (24 bits par défaut, 16 bits, ou float ; dans `exports/` de la session) et `export_preset` (dossier fixé au lancement par `--presets-dir`, sinon celui du navigateur de presets), soit 23 outils.

Les réponses sont du JSON compact (pas de tableaux d'échantillons) ; le spectre est renvoyé au 1/6 d'octave (~60 points).

## 5. Décisions (arbitrages du coordinateur, 28/10/2026)

1. **Transport MCP : `rmcp`**, SDK Rust officiel (Apache-2.0, `modelcontextprotocol/rust-sdk`), version épinglée exactement et publiée depuis au moins deux semaines, **limité au binaire `sonder-mcp`** ; il tire `tokio`, sans effet sur le plugin. La bibliothèque `mastering-agent` n'en dépend pas, donc le choix reste réversible (repli : JSON-RPC stdio écrit à la main).
2. **Client** : MCP standard en stdio, sans extension propre à un client. Claude Code en priorité (Vincent), la doc d'installation couvre Claude Code et Codex ; É6 se teste avec un client générique (test d'intégration JSON-RPC, inspecteur MCP).
3. **Sessions** : dossier utilisateur configurable (argument de `open_session`, puis `SONDER_SESSIONS_DIR`), par défaut `~/Library/Application Support/DuckDSP/Sonder/Sessions` sur macOS, le dossier de données de la plateforme ailleurs.
4. **Formats** : WAV seulement en phase 3.
5. **Réglages** : seul Claude les propose ; le serveur mesure et signale (observations objectives) sans calculer de « mastering automatique ». Toute modification de l'état passe par `apply_changes` (`set_parameter`, lots, propositions acceptées, restaurations).
6. **Dither TPDF en phase 3** (É8), sans noise shaping, à l'export seulement.
7. **Pas de section « mastering intelligent » dans l'éditeur avant la phase 5** (passerelle) ; l'historique est lisible dans `report.md`, le résultat arrive dans Logic par preset.
8. **Presets d'usine** retouchés à l'écoute pendant É9, avec l'agent.

## 6. Contrat temps réel

Inchangé (ADR 0002 §4, ADR 0004 §4). La phase 3 ne touche le thread audio qu'en É1 et É2 (`mastering-dsp`), sans allocation ni branche dépendant d'autre chose que le signal. Le serveur MCP est un processus séparé, jamais lié au plugin : le temps réel ne dépend pas de Claude (cahier §9.4).
