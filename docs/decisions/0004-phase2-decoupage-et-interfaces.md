# ADR 0004 : phase 2, découpage et interfaces des modules

Statut : **accepté le 2026-10-26 par Vincent**, après revue du coordinateur (bloquants B1 à B4, remarques N1 à N8, intégrés ci-dessous). Point 4 tranché par Vincent : option B (limiteur puis gain de sortie, gain plafonné à 0 dB limiteur actif). Les autres points du §5 sont acceptés tels que proposés ; le point 11 (presets d'usine) reste à trancher avant É11.
Contexte : cahier des charges v1.0, §3.1, §4.3, §4.7, §5.1, §6.1, §7, §9, §10 (phase 2) ; ADR 0002 (phase 1, interfaces et contrat temps réel, toujours en vigueur) ; ADR 0003 (patchs truce) ; rapport `docs/validation/phase1-report.md` ; souhaits de Vincent du 26/10 (analyseur de spectre derrière la courbe d'EQ, interface inspirée de FabFilter / iZotope).

Livrable de phase 2 (cahier §10) : **première chaîne de mastering utilisable** : compresseur, limiteur true peak, mesures LUFS et true peak, presets, comparaison A/B, rapport de mesures. S'y ajoutent l'analyseur de spectre, une passe de design, et deux suivis de la phase 1.

## 1. Ce qui a été vérifié avant de proposer (sources truce 6.3.0 lues)

- **Champs `#[skip]` du derive `Params`** (`truce-derive` 6.3.0, `has_skip_attr`) : un champ non paramètre, construit par `Default`, porté par le même `Arc<Params>` que voient `process` (par `&Params`) et `editor(Arc<Params>)`. La documentation du derive cite ce cas d'usage : « a lock-free queue of audio-thread events ». C'est le canal prévu par truce entre thread audio et éditeur, sans rien patcher.
- **Vumètres truce** (`MeterStore`) : 256 cases `AtomicU32` (f32), lecture et écriture `Relaxed`, dernière valeur seulement. Suffisant pour les crêtes de la phase 1, insuffisant pour un spectre (des milliers de points) et pour une crête « maximum depuis la dernière image » (une crête entre deux images de l'UI est perdue).
- **Presets** : `truce-utils` 6.3.0 fournit une bibliothèque de presets (`.trucepreset` : métadonnées + état), presets d'usine dans le bundle, presets utilisateur dans un dossier par OS ; le shim AUv2 (`vendor/truce-au/shim/au_v2_shim.c`) sert `kAudioUnitProperty_FactoryPresets` et `PresentPreset` à partir de callbacks Rust. Logic peut donc lister des presets d'usine dans son menu.
- **Rechargement d'état truce** (`truce-derive` 6.3.0, `restore_values`) : seuls les ids présents dans l'état sauvegardé sont écrits (`set_plain`) ; un id absent garde sa valeur **courante**, pas son défaut. Le champ `#[persist] schema_version` est un `RwLock` lu seulement au chargement et à la sauvegarde (`params.rs`).
- **Presets d'usine AUv2** : le shim lit des fichiers `.trucepreset` dans `Contents/Resources/Presets/` du bundle (`vendor/truce-au/src/lib.rs`, `enumerate_scope` / `load_preset_file`), pas des données intégrées au binaire.
- **Latence** : truce-au relit `latency()` après chaque rendu et notifie `kAudioUnitProperty_Latency` à Logic s'il change (`latency_cache`).
- **FFT** : `realfft` 3.5.0 (MIT) sur `rustfft` 6.4.1 (MIT ou Apache-2.0), Rust pur, maintenus, `rust-version` compatible.
- **État actuel du code** : l'UI dessine la courbe à 48 kHz quelle que soit la fréquence de l'hôte (`UiState::curve_sample_rate`, elle ne la connaît pas) ; le moteur a une chaîne fixe `[Eq, Output]` ; `ModuleId` = `Global, Eq, Output` ; schéma de paramètres 2, 51 paramètres.

## 2. Découpage en étapes (une PR vers `main` par étape)

Même règle qu'en phase 1 : chaque étape se termine par `cargo test --workspace --all-features`, clippy `-D warnings`, aucune régression (les 112 tests existants et la référence `docs/validation/phase1-reference.json` restent verts ; depuis É5, cette référence vit dans `crates/mastering-tests/corpus/states/` et le corpus d'É5 la couvre), et pour les étapes **Mac** : build AU, `auval -strict`, vérifications dans Logic via Remote Control sur `~/AI/mastering/sonder` (code transmis par bundle git). Le coordinateur vérifie indépendamment avant chaque fusion.

| # | Étape | Contenu | Preuve de fin |
|---|---|---|---|
| É1 | Suivis de phase 1 | Commentaire périmé `vendor/truce-au/src/lib.rs:741` (le chemin AUv2 transmet désormais les événements planifiés, patch 2) ; flash flou → net ~0,5 s après redimensionnement : `RESIZE_SETTLE` de truce-egui (300 ms) inutile depuis que la poignée redimensionne au relâchement → patch 3 de `vendor/truce-egui` limité à macOS, consigné dans `PATCHES.md`. | Tests verts. **Mac** : auval ; Logic : zoom et poignée sans flash, sans bandes noires. |
| É2 | Protocole v3 et branchements neutres | `ModuleId::{Compressor, Limiter}`, paramètres du compresseur (2000…) et du limiteur (3000…), ordre de chaîne (id 3), migration v2 → v3, type `Preset` (métadonnées + `EngineState`). Pour que l'étape soit verte seule : branches neutres dans le moteur (`set_param` mémorise, aucun traitement), paramètres truce déclarés, tests d'adaptateur mis à jour (`PARAM_COUNT`), remise aux défauts des paramètres v3 au chargement d'un état v2 (§3.1). | Unicité clés/ids, règle de numérotation, défauts dans les plages, aller-retour JSON, migration v2 → v3 ; conformité protocole ↔ truce ; **état v2 chargé sur une instance dont compresseur et limiteur sont actifs → les deux redeviennent inactifs** ; sortie inchangée au bit près (référence de phase 1). |
| É3 | `mastering-analysis` : mesures | Nouveau crate. Pondération K, `LoudnessMeter` (momentary, short-term, integrated, LRA, BS.1770-4 / EBU R128), crête d'échantillon, true peak 4× (filtre de l'annexe 2 de BS.1770, partagé avec le limiteur), comptage d'écrêtage, RMS / facteur de crête / PLR. Tout en streaming, temps réel. CLI `sonder-measure in.wav [--json]` (rapport de mesures v1, avec évolution short-term dans le temps). | Cas synthétiques des documents EBU Tech 3341 (loudness, true peak) et 3342 (LRA) régénérés par code, tolérances de ces documents (±0,1 LU ; LRA ±1 LU ; true peak +0,2 / −0,4 dB) aux 6 fréquences d'échantillonnage ; sans allocation (allocateur compteur) ; indépendance à la taille de bloc. |
| É4 | Transport audio → UI et analyseur de spectre | `mastering-analysis::share` (§3.3, protocole de lecture de l'anneau) ; le moteur publie un relevé de mesures ; l'adaptateur alimente un `AnalysisShared` porté par un champ `#[skip]` ; l'UI calcule le spectre (FFT) et le dessine derrière la courbe d'EQ (avant/après traitement), reçoit la fréquence d'échantillonnage réelle, affiche crête, true peak et LUFS. | Test de non-déchirement (producteur et consommateur sur deux threads, échantillons numérotés, blocs de 1 à 1024 trames : toute fenêtre déclarée valide est une suite contiguë) ; `rt-paranoid` dans le plugin ; spectre d'un sinus à la bonne fréquence et au bon niveau ±0,5 dB ; coût mesuré (`sonder-bench`), éditeur fermé = pas d'écriture. **Mac** : Logic, analyseur fluide, CPU. |
| É5 | `mastering-tests` (non-régression) | Nouveau crate : corpus synthétique versionné (générateurs déterministes, pas de WAV dans le dépôt), états de référence, valeurs attendues (hachage des échantillons et métriques d'É3) ; la référence de phase 1 y migre. | Le corpus passe ; un écart volontaire (gain +0,01 dB) le fait échouer. |
| É6 | Compresseur | `mastering-dsp::Compressor` (§3.4) ; moteur : module dans la chaîne, ordre EQ ↔ compresseur, réduction de gain dans le relevé. | Courbe statique = formule (seuil, ratio, genou) ±0,05 dB ; constantes d'attaque et de relâchement mesurées ±5 % ; lien stéréo 0 / 100 % ; filtre de sidechain ; mix 0 % = entrée exacte ; changement d'ordre sans clic ; blocs 1…4096 identiques ; sans allocation ; état phase 1 rendu identique au bit près. |
| É7 | Limiteur true peak | `mastering-dsp::TruePeakLimiter` (§3.4) ; moteur : latence constante, chemin sec du bypass global retardé d'autant ; renderer : compensation de latence (sortie alignée sur l'entrée). | Sur tout le corpus : true peak mesuré (4×, É3) ≤ plafond ; dépassement mesuré à 16× publié ; plafond exact en crête d'échantillon ; latence déclarée = latence mesurée (impulsion) ; THD+N mesuré sur sinus et gelé en non-régression ; blocs 1…4096 identiques ; sans allocation. |
| É8 | Adaptateur plugin v3 | Paramètres déjà déclarés en É2 ; ici : latence déclarée et notifiée, équivalence avec le rendu hors ligne une fois les modules réels, projet Logic de phase 1. | Plugin ↔ `sonder-render` ±1e-6 avec compresseur et limiteur actifs ; latence notifiée à 44,1 et 96 kHz ; `rt-paranoid`. **Mac** : auval, projet de phase 1 rouvert identique (latence compensée). |
| É9 | Maquette de design | Thème (couleurs, typographie, espacements) dans `mastering-ui::theme`, mise en page cible (en-tête, chaîne, éditeur de module, colonne de mesures), rendue par egui lui-même en captures statiques (pas d'outil externe), soumise à Vincent avant d'écrire les panneaux. | Captures à 75, 100 et 200 % ; **accord de Vincent**. |
| É10 | Interface des modules | Dans le design accepté : panneau compresseur (courbe de transfert, historique de réduction de gain), panneau limiteur (historique de réduction, plafond, true peak), chaîne réordonnable, colonne de mesures (crête, TP, LUFS M/S/I, LRA, réinitialisation). | Tests de logique UI (conversions, hit-tests) ; captures. **Mac** : checklist UI dans Logic. |
| É11 | Presets, A/B, annuler/rétablir | Presets JSON (§3.6) : navigateur dans l'UI, presets d'usine listés dans le menu de Logic (mécanisme tranché avant l'étape, point 11), presets utilisateur ; A/B ; annuler/rétablir. Tout changement passe par l'hôte. | Aller-retour preset ↔ état ; preset lu par `sonder-render` ; A/B et annuler restaurent l'état au bit près ; migration d'un preset v2. **Mac** : presets d'usine visibles dans Logic, A/B pendant la lecture sans clic. |
| É12 | Validation de phase | Checklist Logic phase 2 : null tests avec compresseur et limiteur (bounce ↔ `sonder-render`), hors ligne = temps réel, rappel d'état et de preset, automatisation, latence compensée, mesures LUFS / TP croisées avec le Loudness Meter de Logic, CPU, 20 instances. Journal, rapport. | **Mac** : `docs/validation/phase2-report.md` avec preuves. |

Ordre (révisé, B3) : les étapes qui touchent le moteur (`mastering-engine`), l'adaptateur (`mastering-plugin/src/lib.rs`) ou `Cargo.toml` / `Cargo.lock` sont **strictement en série** : É2 → É3 → É4 → É5 → É6 → É7 → É8 → É10 → É11 → É12. Une seule de ces PR est ouverte à la fois, la suivante part du `main` qui contient la précédente.
Seules deux étapes peuvent avancer en parallèle, car leurs fichiers sont disjoints de la série : É1 (`vendor/` uniquement, à tout moment) et É9 (`mastering-ui/src/theme.rs` et captures, sans dépendance nouvelle, pendant É5 à É8).

## 3. Interfaces proposées

### 3.1 `mastering-protocol` v3

```rust
pub enum ModuleId { Global, Eq, Output, Compressor, Limiter }   // ajouts après les variantes existantes

pub enum ChainOrder { EqThenComp, CompThenEq }                   // valeur Enum figée
pub enum Detection { Peak, Rms }
pub enum TpOversampling { X4, X8 }                               // détection du limiteur

pub struct Preset {                                              // derrière `serde`
    pub name: String, pub author: String, pub description: String,
    pub schema_version: u32, pub state: EngineState,
}
```

Paramètres nouveaux (bornes à confirmer à l'écoute, même règle qu'en phase 1 : figées à la première distribution, sinon migration) :

| Clé | Id hôte | Plage | Défaut |
|---|---|---|---|
| `chain.order` | 3 | EQ→Comp / Comp→EQ | EQ→Comp |
| `comp.bypass` | 2000 | bool | **vrai** (module inactif) |
| `comp.threshold_db` | 2001 | −60…0 dB | −18 |
| `comp.ratio` | 2002 | 1…20, log | 2 |
| `comp.attack_ms` | 2003 | 0,1…100 ms, log | 10 |
| `comp.release_ms` | 2004 | 10…2000 ms, log | 150 |
| `comp.knee_db` | 2005 | 0…24 dB | 6 |
| `comp.makeup_db` | 2006 | 0…24 dB | 0 |
| `comp.detection` | 2007 | Peak / RMS | RMS |
| `comp.stereo_link` | 2008 | 0…100 % | 100 |
| `comp.sc_hpf_on` | 2009 | bool | faux |
| `comp.sc_hpf_hz` | 2010 | 20…500 Hz, log | 100 |
| `comp.mix` | 2011 | 0…100 % | 100 |
| `limiter.bypass` | 3000 | bool | **vrai** |
| `limiter.input_db` | 3001 | 0…24 dB | 0 |
| `limiter.ceiling_db` | 3002 | −12…0 dBTP | −1 |
| `limiter.release_ms` | 3003 | 1…1000 ms, log | 100 |
| `limiter.auto_release` | 3004 | bool | vrai |
| `limiter.tp_oversampling` | 3005 | 4× / 8× | 4× |

- **Nouveaux modules inactifs par défaut, et remis à zéro au chargement d'un état v2** (B1). truce relit un projet par id hôte et ne touche pas aux ids absents : ils gardent leur valeur **courante**. Une instance neuve a ses défauts, mais un état de phase 1 chargé sur une instance déjà réglée (Logic : rappel d'un réglage utilisateur, copier-coller d'insert, annulation) laisserait compresseur et limiteur actifs. Règle : si le `schema_version` relu est inférieur à 3, l'adaptateur remet **tous les paramètres apparus en v3** à leur défaut (`set_plain`), au premier bloc audio qui suit le chargement (voir l'amendement ci-dessous). ~~Texte d'origine : à la fin du chargement d'état, hors thread audio, dans le chemin `load_state` / `load_persist`, avec un `RwLock<SchemaVersion>` lu hors thread audio.~~ Remplacé par l'amendement É2 : `load_persist` ne donne pas accès aux autres paramètres, et le champ est devenu un atomique. Les défauts neutres restent nécessaires pour les instances neuves. La migration v2 → v3 d'un `EngineState` JSON applique la même règle. Test dédié en É2.
- **Amendement É2 (accepté par le coordinateur le 2026-10-26)** : la remise aux défauts se fait **dans le thread audio**, au premier bloc qui suit le chargement, et non dans le chemin de chargement. Motif : `load_persist` ne donne accès qu'au champ `#[persist]` lui-même, pas aux autres paramètres, et un `RwLock` n'est pas lisible depuis le thread audio. Le champ devient un atomique (`SchemaVersionCell`, même format persisté qu'en phase 1) ; `process` appelle `SonderParams::migrate_loaded_state(events)` avant de lire les paramètres. Trois règles, chacune testée : (1) temps réel : `set_plain` atomiques, ni verrou ni allocation ; (2) un seul passage par chargement : la version est réclamée par `compare_exchange` avant la remise, un chargement concurrent laisse sa propre version pour le bloc suivant ; (3) ordre déterministe : truce applique les événements du sous-bloc avant `process`, donc la remise les rejoue après les défauts, et une automatisation reçue au premier bloc n'est pas écrasée. Limite : un état sans version persistée (phase 0) est marqué courant sans remise.
- `chain.order` n'est pas automatisable (un changement d'ordre est un geste d'édition, pas un mouvement musical).

### 3.2 `mastering-dsp` : primitives partagées

```rust
/// Interpolateur polyphase 4× (coefficients de l'annexe 2 de BS.1770-4) ou 8×.
/// Utilisé par le limiteur (détection) et par le true-peak meter : le
/// plafond garanti par l'un est mesuré par l'autre avec le même filtre.
pub struct TruePeakDetector { /* historique préalloué */ }
impl TruePeakDetector {
    pub fn new(factor: TpOversampling) -> Self;
    pub fn process_sample(&mut self, x: f32) -> f32;  // TR : crête absolue sur les sous-échantillons
    pub fn latency_samples(&self) -> u32;
    pub fn reset(&mut self);
}
```

### 3.3 `mastering-analysis` (nouveau ; dépend de `mastering-dsp` et `mastering-protocol`, pas de truce, pas d'egui)

**Mesures (temps réel, streaming, aucune allocation après `new`)** :

```rust
pub struct LoudnessMeter { /* pondération K, blocs de 100 ms, histogrammes préalloués */ }
impl LoudnessMeter {
    pub fn new(sample_rate: f64) -> Self;                      // alloue
    pub fn process(&mut self, l: &[f32], r: &[f32]);           // TR
    pub fn momentary_lufs(&self) -> f64;                       // 400 ms
    pub fn short_term_lufs(&self) -> f64;                      // 3 s
    pub fn integrated_lufs(&self) -> f64;                      // double portail, BS.1770-4
    pub fn loudness_range_lu(&self) -> f64;                    // EBU Tech 3342
    pub fn reset(&mut self);                                   // TR
}
pub struct PeakMeter { /* crête d'échantillon, true peak, écrêtages */ }

/// Relevé publié par le moteur après chaque `process` (valeurs simples, Copy).
#[derive(Clone, Copy, Default)]
pub struct MeterFrame {
    pub in_peak: [f32; 2], pub out_peak: [f32; 2], pub out_true_peak: [f32; 2],
    pub comp_gr_db: f32, pub limiter_gr_db: f32,              // max depuis le dernier relevé
    pub momentary_lufs: f32, pub short_term_lufs: f32,
    pub integrated_lufs: f32, pub loudness_range_lu: f32,
    pub clipped_samples: u32,
}

pub struct Report { /* intégré, LRA, max M et S, TP max, crête, RMS, PLR, écrêtages, série short-term */ }
pub fn measure(audio: &StereoAudio, sample_rate: f64) -> Report;   // hors ligne, mêmes structures
```

- **Intégré et LRA sans allocation** : les blocs de portail sont rangés dans un histogramme préalloué (pas de 0,01 LU de −70 à +10 LUFS, somme d'énergie exacte par case). L'erreur ne porte que sur la case qui contient le seuil relatif (< 0,01 LU), loin des tolérances EBU (±0,1 LU). C'est ce qui permet de mesurer l'intégré dans le plugin, avec les mêmes nombres que le rapport hors ligne.
- Mesures dans le thread audio, spectre dans le thread UI : voir point à arbitrer 2.
- **Remise à zéro de l'intégré et de la LRA** : seulement par le bouton de l'UI (`CommandCells`) ou par un changement de fréquence d'échantillonnage. `Engine::reset` (que Logic déclenche à l'arrêt et au repositionnement) remet à zéro les filtres de pondération et les fenêtres glissantes (momentary, short-term), pas les histogrammes : l'intégré d'un passage écouté en plusieurs fois s'accumule, comme sur un loudness meter matériel.
- **Tolérances** : EBU Tech 3341 ne spécifie le true peak qu'à 48 kHz ; appliquer ses tolérances aux 5 autres fréquences est une exigence interne de Sonder, pas une conformité à la norme. Amendement É3 (accepté par le coordinateur le 2026-10-26) : le filtre 4× de l'annexe 2 lit jusqu'à +0,21 dB au-dessus du vrai pic hors 48 kHz (192 kHz, 15 kHz) ; la tolérance interne y est +0,25 / −0,4 dB. À 48 kHz, +0,2 / −0,4 dB, conforme EBU. Un fichier mono est mesuré selon BS.1770 (un canal) ; `sonder-measure --dual-mono` le mesure comme il sonne sur un bus stéréo.

**Transport audio → UI (`mastering_analysis::share`)**, sans verrou ni allocation côté audio :

```rust
/// Porté par un champ `#[skip]` de `SonderParams` : même instance pour
/// `process` et pour l'éditeur. Construit hors du thread audio.
pub struct AnalysisShared {
    pub sample_rate: AtomicF64Cell,     // écrit par l'audio dans `reset`
    pub editor_open: AtomicBool,        // l'audio n'écrit les anneaux que si vrai
    pub pre: StereoRing,                // entrée de la chaîne (spectre « avant »)
    pub post: StereoRing,               // sortie (spectre « après »)
    pub meters: MeterCells,             // relevés
    pub commands: CommandCells,         // UI → audio (réinitialiser l'intégré)
}

/// Anneau à un producteur, un consommateur, qui écrase le plus ancien.
/// Producteur sans attente : jamais bloqué, jamais d'échec.
pub struct StereoRing { /* Box<[AtomicU32]> × 2, capacité 2^17 trames, write_pos: AtomicU64 */ }
impl StereoRing {
    pub fn push(&self, l: &[f32], r: &[f32]);                       // audio : stores Relaxed, puis write_pos Release
    pub fn read_latest(&self, out_l: &mut [f32], out_r: &mut [f32]) -> ReadResult; // UI
}

/// Crêtes « maximum depuis la dernière lecture » : `fetch_max` sur les bits.
/// Valable seulement pour des f32 ≥ +0 : la publication remplace −0, NaN et
/// les valeurs négatives par +0 ; les réductions de gain sont stockées en dB
/// positifs. L'UI lit par `swap(0)`. Valeurs simples (LUFS) : store / load.
pub struct MeterCells { /* AtomicU32 par champ de MeterFrame */ }
impl MeterCells {
    pub fn publish(&self, f: &MeterFrame);          // audio
    pub fn take(&self) -> MeterFrame;               // UI ; champs non cohérents entre eux (chacun est atomique, pas l'ensemble)
}

/// UI → audio : compteurs de génération (l'audio compare à sa copie locale).
pub struct CommandCells { pub reset_integrated: AtomicU32 }
```

Règles :
- **Tout est atomique**, y compris les échantillons de l'anneau (`AtomicU32` portant les bits d'un f32) : pas de course de données au sens de Rust, donc pas d'`unsafe`. Un store `Relaxed` coûte un store ordinaire sur arm64 et x86-64.
- **Écriture (audio)** : pour chaque trame, store `Relaxed` des deux échantillons à l'indice `(w + i) mod C` ; puis `write_pos.store(w + n, Release)` une fois par bloc. Un `push` écrit au plus `SCRATCH_FRAMES` (1024) trames : l'adaptateur pousse par sous-bloc.
- **Lecture (UI), schéma seqlock** (B4) : `w1 = write_pos.load(Acquire)` ; copie `Relaxed` des trames `[w1 − N, w1)` ; `fence(Acquire)` ; `w2 = write_pos.load(Relaxed)`. Pendant la copie, le producteur peut déjà écraser des cases au-delà de `w2` sans l'avoir publié (bloc en cours) : une trame d'indice `k` n'est valide que si `k ≥ w2 + B − C`, où `B` = 1024 est la taille maximale d'un `push` et `C` la capacité. Les trames plus anciennes sont déclarées invalides ; si la fenêtre demandée en contient, l'image est refaite ou sautée (`ReadResult::Torn`). Avec `C` = 2^17 et une FFT de 32 768 points au plus, la marge est de plus de 90 000 trames, soit près de 0,5 s à 192 kHz : un retard de l'UI plus long que ça est rare et sans conséquence (une image sautée). L'audio n'attend jamais l'UI.
- Ce protocole est documenté dans le code et vérifié par le test de non-déchirement d'É4.
- L'UI ne lit jamais l'objet audio (ADR 0002 §4.7, inchangé) : elle lit des atomiques publiés.
- Éditeur fermé : l'audio n'écrit pas les anneaux (une lecture atomique par bloc), mais publie toujours les mesures (l'intégré continue de compter).
- **Amendement É4** (à accepter par le coordinateur) :
  - ~~`editor_open: AtomicBool`~~ remplacé par un **battement de l'UI** : l'éditeur appelle `AnalysisShared::heartbeat()` (un `fetch_add`) à chaque image ; côté audio, `FeedGate::should_feed` compare le compteur à sa copie une fois par bloc et alimente les anneaux tant qu'il a bougé depuis moins d'une seconde d'audio (`FEED_TIMEOUT_S`). Raison : truce-egui garde la closure de l'UI vivante entre la fermeture et la réouverture de la fenêtre et n'offre pas de rappel de fermeture ; un compteur d'éditeurs ouverts ne redescendrait jamais à zéro. Le battement ne demande aucun rappel ni patch de truce.
  - Le test de non-déchirement à deux threads ne provoque pas en pratique l'entrelacement contre lequel la marge `B` protège (producteur arrêté au milieu d'un `push` pendant que le lecteur finit sa copie). Il est rejoué pas à pas par un test unitaire (`in_flight_push_over_the_window_is_torn`) : sans la marge, la fenêtre corrompue passe et le test échoue (vérifié par mutation). La lecture est découpée en étapes privées (`store_frames`, `copy_and_check`) pour ce test ; le protocole est inchangé.
  - `SpectrumAnalyzer::update(l, r, dt_s)` reçoit la durée depuis l'image précédente : la retombée est en dB/s (30 par défaut), indépendante de la cadence d'affichage. Chaque image lit la dernière fenêtre de l'anneau : à 60 images/s, le recouvrement dépasse 75 % (fenêtre de 170 ms à 48 kHz). Pente d'affichage : 4,5 dB/oct **de densité** (la puissance par bande de 1/6 d'octave monte déjà de 3 dB/oct, on ajoute donc 1,5 dB/oct à la puissance de bande), pivot à 1 kHz.
  - Suivi d'É4 (demandé par le coordinateur le 2026-10-27) : ~~canal moyen (L+R)/2~~ remplacé par la **moyenne des puissances** des deux canaux par bin ((|L|² + |R|²)/2, une FFT par canal). Avec la moyenne d'amplitudes, un contenu en opposition de phase disparaissait et un signal sur un seul côté lisait −6 dB ; il lit maintenant −3 dB, et un signal mono garde son niveau. Dans les graves, là où la bande de 1/6 d'octave est plus étroite que le lobe principal (sous ~250 Hz à 48 kHz), la valeur est interpolée en dB, sur l'axe logarithmique, entre les sommes de lobe centrées sur les deux bins voisins : la courbe ne fait plus d'escalier (remarque de Vincent dans Logic). Coût : deux FFT par spectre au lieu d'une.
  - Le moteur mesure l'entrée après remplacement des valeurs non finies, et la sortie après le fondu du bypass global (ce que l'hôte reçoit). `take_meters` est appelé par l'adaptateur après chaque `process` ; l'UI applique la balistique des barres (retombée 20 dB/s) et garde le true peak maximal et le nombre d'écrêtages depuis la dernière remise à zéro (bouton « Réinit. », qui envoie aussi la commande de remise à zéro de l'intégré). `prepare` ne reconstruit les mesures que si la fréquence d'échantillonnage change.

**Spectre (thread UI)** :

```rust
pub struct SpectrumAnalyzer { /* realfft, fenêtre de Hann, recouvrement 75 %, préalloué */ }
impl SpectrumAnalyzer {
    pub fn new(fft_size: usize, sample_rate: f64) -> Self;  // 8192 points à 44,1/48 kHz, mis à l'échelle au-delà, plafonné à 32 768
    pub fn update(&mut self, l: &[f32], r: &[f32]);          // canal moyen (L+R)/2 en phase 2
    pub fn bins_db(&self) -> &[f32];                         // lissé 1/6 d'octave, balistique, pente d'affichage 4,5 dB/oct
}
```

### 3.4 Compresseur et limiteur (`mastering-dsp`)

```rust
pub struct Compressor { /* f64 interne */ }
impl StereoProcessor for Compressor { /* latence 0 */ }
impl Compressor {
    pub fn set_params(&mut self, p: &CompressorParams);   // TR, cibles lissées
    pub fn gain_reduction_db(&self) -> f32;               // max du dernier bloc
}

pub struct TruePeakLimiter { /* lookahead, détection TP, enveloppe */ }
impl StereoProcessor for TruePeakLimiter { /* latence = lookahead + détecteur, constante */ }
impl TruePeakLimiter {
    pub fn set_params(&mut self, p: &LimiterParams);      // TR
    pub fn gain_reduction_db(&self) -> f32;
}
```

- **Compresseur** : feed-forward, calcul de gain en dB avec genou quadratique, détecteur crête ou RMS (fenêtre fixe), lissage attaque / relâchement découplé (« smooth branching », Giannoulis, Massberg et Reiss, JAES 2012), lien stéréo par mélange des niveaux détectés, filtre passe-haut de sidechain (biquad existant), mix parallèle (latence nulle, donc pas de désalignement).
- **Compresseur, précisions d'É6** (implémentation) :
  - **Niveau détecté** : crête = |x| de l'échantillon ; RMS = moyenne des carrés sur une **fenêtre glissante fixe de 10 ms**, avec un tampon alloué dans `prepare` et une somme recalculée exactement une fois par fenêtre pour qu'elle ne dérive pas. Le passage crête ↔ RMS est un fondu de 10 ms entre les deux niveaux en dB, pour éviter un saut de gain.
  - **Lien stéréo** : chaque canal rapproche son niveau (en dB) du plus fort des deux, de la proportion du lien. À 100 %, les deux gains sont identiques ; à 0 %, chaque canal est indépendant.
  - **Lissage** : « smooth branching » sur la réduction de gain en dB, avec `α = exp(-1 / (τ·fs))`. τ est la constante mesurée, soit 63 % d'un échelon.
  - **Paramètres** : seuil, ratio, genou, makeup, lien, mix et fréquence du filtre de sidechain sont lissés en 20 ms ; le bypass, la détection et l'activation du filtre en 10 ms. Attaque et relâchement s'appliquent tout de suite, l'enveloppe restant continue.
  - **Makeup** : il s'applique au chemin compressé, avant le mix parallèle.
  - **Bypass** (le défaut) : une fois le fondu terminé, le compresseur ne calcule plus rien et l'entrée passe intacte, au bit près. Ses rampes sont terminées à l'échantillon où il s'endort, pour que le résultat ne dépende pas de la taille des blocs. Au réveil, filtre, fenêtre RMS et enveloppe repartent du repos, sous le fondu d'entrée de 10 ms.
  - **Ordre de la paire** : `ORDER_FADE_MS` = 5 ms. Le moteur coupe le bloc à l'échantillon où le fondu atteint 0 et permute à cet endroit, quelle que soit la taille du bloc. Redemander l'ordre en cours pendant le fondu de sortie annule la permutation. `reset` termine une permutation en attente.
  - **Coût** (conteneur Linux, `sonder-bench`) : environ 130 ns par trame avec détection RMS et filtre de sidechain.
  - **Preuve « état de phase 1 identique au bit près »** : les 65 cas du corpus d'É5 passent sans re-bless (hachages inchangés).
- **Limiteur** : lookahead **fixe de 2 ms**, détection true peak sur le signal en avance (4× ou 8×, `TruePeakDetector`). Gain cible par échantillon = plafond / crête interpolée ; l'enveloppe appliquée est le **minimum glissant** de ce gain cible sur une fenêtre au moins égale au lookahead, puis lissée (attaque contenue dans le lookahead), ce qui garantit que le gain a atteint sa valeur quand la crête passe. Le gain est appliqué à la fréquence de base, sans modulation brusque (pas de repliement ajouté) ; relâchement réglable, ou automatique (deux constantes selon la durée du dépassement). Ni l'enveloppe ni le signal ne sont suréchantillonnés : seule la détection l'est. Le test du corpus d'É7 tranche si ce schéma tient le plafond ; sinon, l'étape le corrige avant fusion.
- **Latence constante** (N3) : `round(0,002 · fs)` échantillons, soit 96 à 48 kHz et 384 à 192 kHz. Le délai de groupe du détecteur (4× ou 8×) est **pris sur** le lookahead (le signal principal est retardé de 2 ms ; la détection, en avance de 2 ms moins son propre délai), pas ajouté. La latence est donc constante **en millisecondes**, pas en échantillons : elle change avec la fréquence d'échantillonnage, et truce-au la notifie alors à Logic (`latency_cache`). Elle est déclarée même quand le limiteur est contourné. Conformément au cahier §3.1.
- **Amendement É7 (implémentation, mesures du 27/10/2026)** :
  - **Alignement des fenêtres** : délai `D = round(0,002 · fs)` ; la cible (plafond / crête) passe par un minimum glissant de `H = D + 1 + 6 − 6` échantillons puis une moyenne glissante de `A = D + 1 − 6 − 8` échantillons (rampe d'attaque linéaire). 6 = demi-largeur de l'interpolateur 4× du compteur (12 coefficients par phase), 6 et 8 = délais des détecteurs 4× et 8×. Ainsi le gain est déjà bas **et constant** sur tous les échantillons que l'interpolateur du compteur combine autour d'une crête : le plafond tient sur le true peak de la sortie, pas seulement de l'entrée. Relâchement : un pôle, attaque instantanée ; en automatique, constante `release / 4` (1 ms au moins) quand le dernier dépassement a duré moins de 20 ms. Pince finale au plus grand f32 ≤ plafond (crête d'échantillon jamais au-dessus).
  - **Marge de détection de 0,005 dB** : un gain qui varie sous l'interpolateur (rampe, relâchement) peut soulever une valeur interpolée au-dessus de ce que la détection a vu. Sans marge, pire dépassement mesuré +0,0008 dB (bruit blanc +12 dB, relâchement 1 ms) ; avec la marge, pire résultat 0,0042 dB **sous** le plafond sur 11 signaux piégeux × 44,1 / 48 / 96 / 192 kHz × 4× / 8× × 4 plafonds × 3 réglages. Les tests de mutation (fenêtre H ou A décalée, marge retirée) font échouer le test du plafond.
  - **8× s'ajoute au 4×** : le détecteur 4× tourne toujours (le plafond est garanti sur le compteur 4× d'É3 quel que soit le réglage) ; 8× ajoute sa lecture. Sans cela, en 8×, le compteur 4× mesurait jusqu'à +0,47 dB au-dessus du plafond : le filtre 8× d'É3 (Kaiser, 16 coefficients par phase) lit plus bas que le filtre BS.1770 sur du contenu proche de Nyquist.
  - **Dépassement à 16× publié** (interpolateur Kaiser 64 coefficients par phase, 48 kHz, entrée +6 dB, plafond −1 dB) : ISP fs/4 −0,005 dB ; salves 1 kHz −0,011 dB ; clics +0,11 (4×) / +0,08 (8×) ; carré +0,26 / +0,21 ; salves 10 kHz +0,14 / +0,07 ; sinus 12 kHz +0,13 ; 18 et 21,6 kHz +0,40 ; 23,5 et 23,95 kHz (0,49 et 0,499 fs) +2,07 et +2,11 ; bruit blanc +12 dB +1,26 ; master saturé +1,45 dB. Le compteur 4× BS.1770 sous-estime le contenu au-delà de 0,45 fs, et le filtre 8× actuel n'y gagne rien. **Le plafond est donc garanti au sens du true peak BS.1770 4×, pas au-delà de 0,45 fs** ; l'UI et la doc utilisateur le disent (description du paramètre `limiter.ceiling_db`). Suivi accepté par le coordinateur (É9 ou plus tard) : un filtre 8× plat jusqu'à ~0,47 fs (plus de coefficients).
  - **Filtre 8× plat (É9, 27/10/2026)** : equiripple de 512 coefficients (64 par phase, `scripts/design-x8-filter.py`, table vérifiée par les tests de `true_peak.rs`), ±0,012 dB jusqu'à 0,47 fs, 78 dB de réjection dès 0,53 fs, retard du détecteur 32 échantillons (rampe d'attaque 8× raccourcie d'autant ; celle du 4× ne change pas, sortie 4× identique au bit près). Dépassement à 16× en 8× (mêmes signaux) : ISP −0,005 ; salves 1 kHz −0,011 ; clics +0,06 ; carré −0,005 ; salves 10 kHz +0,03 ; sinus 12 kHz +0,02 ; 18 kHz +0,002 ; 21,6 kHz +0,15 ; 23,5 et 23,95 kHz +0,03 et −0,008 ; bruit blanc +12 dB +0,05 ; master saturé +0,11 dB. Le reste à 21,6 kHz (0,45 fs) vient de l'écart entre les 8 points d'interpolation (−0,14 dB au pire), pas du filtre. **Correction (revue du coordinateur, 27/10)** : ce compteur Kaiser 16× coupe lui-même vers 0,45 fs et sous-estime ce qui est au-dessus. Mesure de référence : reconstruction idéale par FFT (sortie entière + 0,5 s de silence, spectre complété de zéros jusqu'à 16×, crête de la transformée inverse ; sortie du test `overshoot_at_16x_is_measured` relue en Python/numpy). Pire cas sur toute la matrice (44,1 / 48 / 96 / 192 kHz × plafonds −0,1 / −1 / −3 dB × réglages : défaut, release 1 ms, entrée +12 dB avec release 1 s, entrée +6 dB), configuration en regard. 8× : master saturé +0,93 (192 kHz, −3 dB, release 1 ms) ; bruit blanc écrêté +1,09 (44,1 kHz, −0,1 dB, release 1 ms) ; sinus 0,49 fs +0,51 (48 kHz, −1 dB, release 1 ms) ; 0,499 fs +3,63 (192 kHz, −1 dB, entrée +6 ; bande de transition) ; 0,45 fs +0,24 (44,1 kHz, −1 dB, release 1 ms) ; carré +0,13 ; clics +0,11 ; tout le reste ≤ +0,04. 4× : master +2,25 (44,1 kHz, −0,1 dB, release 1 ms) ; bruit blanc +2,04 (192 kHz, −3 dB, entrée +6) ; 0,49 fs +2,57 (48 kHz, −1 dB, entrée +12) ; 0,499 fs +5,70 (192 kHz, −1 dB, défaut) ; carré +0,90 ; 0,45 fs +0,71. La vérification indépendante du coordinateur, sur une autre batterie, a mesuré jusqu'à +1,21 dB sur du bruit écrêté (192 kHz, −1 dB) et +1,08 dB à 0,49 fs : on retient donc **jusqu'à environ +1,2 dB en 8×** hors bande de transition. Le 8× réduit nettement le dépassement analogique sur la musique et le bruit écrêté, sans le supprimer ; au-delà de 0,47 fs il n'est pas garanti. Le 4× reste la référence du plafond garanti (BS.1770).
  - **THD+N gelés** (sinus −0,5 dBFS, entrée +6 dB, relâchement manuel) : 997 Hz / 100 ms −113,2 dB ; 50 Hz / 100 ms −41,9 dB ; 50 Hz / 1000 ms −60,8 dB (à 50 Hz, le maintien de 2 ms laisse le gain suivre chaque demi-période).
  - **Chaque paramètre agit sur l'échantillon d'entrée où il change** : le gain d'entrée, le plafond et le bypass du limiteur sont rangés avec chaque échantillon dans la ligne à retard ; le gain de sortie et le fondu du bypass global (appliqués après le lookahead) sont calculés par échantillon d'entrée puis retardés avec l'audio. Sans cela, une automation du gain de sortie arrivait 2 ms trop tôt dans un rendu compensé, et les cas d'automation du corpus auraient changé.
  - **Sous-normaux** : tout l'état du limiteur est en f64, alimenté par des échantillons f32 et des gains dans (0, 1] : rien ne décroît vers zéro. Le relâchement se pose exactement sur le gain maintenu à moins de 1e-12 (réduction revenue à 0 dB exactement, testé).
  - **Coût** (conteneur Linux, `sonder-bench`, 48 kHz) : limiteur actif +126 ns par trame en 4×, +258 ns en 8× ; contourné, ligne à retard seule.

### 3.5 `mastering-engine`

```rust
pub const CHAIN_LEN: usize = 4;   // EQ, compresseur (ordre réglable), limiteur, gain de sortie

impl Engine {
    // inchangé : new, prepare, reset, set_param, apply_state, state, process, latency_samples
    pub fn take_meters(&mut self) -> MeterFrame;   // TR ; remet à zéro les maxima
}
```

- Chaîne : `[EQ, Comp]` dans l'ordre de `chain.order`, puis **limiteur, puis gain de sortie** (décision de Vincent, point 4). Tant que le limiteur est actif, le gain de sortie effectif est plafonné à 0 dB (la valeur du paramètre est conservée, l'UI signale le plafonnement) : le plafond du limiteur tient donc toujours. Avec les nouveaux modules inactifs, la sortie est identique au bit près à la phase 1, à la latence près (compensée par Logic et par le renderer).
- Changement d'ordre : fondu de sortie (5 ms), permutation, fondu d'entrée (5 ms), appliqués **à la sortie de la paire EQ/compresseur, avant le gain de sortie et le limiteur** (N8) : le limiteur voit le creux comme un signal ordinaire et ne réagit pas à une discontinuité. Bref creux de niveau, documenté ; pas de double traitement.
- **Bypass global** (N3) : aujourd'hui, le chemin sec est une copie du bloc courant (`dry_l` / `dry_r`). Avec une latence non nulle, il devient une **ligne à retard** de `round(0,002 · fs)` échantillons, allouée dans `prepare`, pour que le fondu mélange des signaux alignés (sans filtrage en peigne) et que la latence ne dépende pas du bypass.
- Les mesures (crêtes d'entrée et de sortie, LUFS, true peak de sortie, réductions de gain) sont faites par le moteur, donc identiques dans le plugin et hors ligne.

### 3.6 Presets, A/B, annuler / rétablir

- **Un seul format source** : `Preset` JSON (§3.1), lu par le plugin, `sonder-render --state` et plus tard l'agent ; migrations comme `EngineState`. Presets d'usine : le shim AUv2 ne sait lire que des `.trucepreset` dans `Contents/Resources/Presets/` du bundle (N6). Deux voies, à trancher avant É11 (point 11) : générer ces fichiers depuis les JSON au moment du bundle (recommandé : aucun patch, une seule source), ou un patch 4 de `vendor/truce-au` (ADR 0003) qui lirait le JSON intégré. Presets utilisateur dans `~/Library/Application Support/DuckDSP/Sonder/Presets/`, lus et écrits par le thread UI uniquement.
- **Charger un preset, basculer A/B, annuler** = une suite d'éditions hôte (`begin_edit / set_plain / end_edit`) pour les seules valeurs qui changent, comme un geste de l'utilisateur : l'automatisation et l'état du projet Logic restent cohérents. Aucun chemin ne contourne l'hôte.
- A/B : deux `EngineState` côté UI, l'emplacement inactif est sauvegardé avec le projet (champ `#[persist]`). Annuler / rétablir : historique borné d'états, une entrée par geste (`end_edit`).

### 3.7 `mastering-ui`

- Dépend désormais de `mastering-analysis` (spectre, `AnalysisShared`, `MeterFrame`), toujours pas de truce ni du moteur.
- `draw(ui, params: &dyn ParamAccess, analysis: &AnalysisView, st: &mut UiState)` : `AnalysisView` regroupe la fréquence d'échantillonnage réelle (fin de l'hypothèse 48 kHz de la courbe), le dernier `MeterFrame` et les spectres avant/après. `Meters` disparaît au profit de `MeterFrame`.
- Rafraîchissement continu (~60 images/s) seulement quand l'analyseur est visible.
- Amendement É4 : `AnalysisView<'a>` emprunte les spectres à `AnalysisReader` (côté éditeur, dans `mastering-ui` : relevés, lecture des anneaux, FFT, battement) ; `MeterFrame` y devient `MeterDisplay` (barres en dB avec balistique, maxima tenus). Le bouton de remise à zéro passe par `UiState::take_meter_reset()`, que la glue de l'éditeur transmet à `AnalysisReader::reset()`. Le spectre a sa propre échelle (0 à −90 dB, pente appliquée), indépendante de l'axe de gain de l'EQ.

### 3.8 `mastering-renderer`

- `RenderOptions` gagne `compensate_latency: bool` (vrai par défaut : sortie alignée sur l'entrée, même longueur ; c'est ce qui garde la référence de phase 1 identique au bit près).
- `sonder-render --report out.json` écrit le rapport de mesures de la sortie (et de l'entrée) ; `sonder-measure` mesure un fichier seul.

### 3.9 `mastering-tests` (É5, précisé à l'implémentation)

- **Corpus** (`corpus.rs`) : 16 signaux synthétiques déterministes (`signals.rs` : bruits blanc et rose, sinus, balayage, multitons, impulsions, salves à niveaux variables, gauche seule, opposition de phase, crête inter-échantillons fs/4 à 45°, carré, « master » saturé, très faible, silence), chacun rendu par trois états (`default`, `phase1-reference`, `eight-bands`), plus des cas ciblés : EQ extrême, sortie +6 dB (écrêtage), bypass global et d'EQ, 44,1 et 96 kHz, blocs 1 / 37 / 4096, automatisation, et les deux rendus de la validation Logic de phase 1 (bruit blanc 12 s, statique et bande 2 coupée à la trame 216000). 65 cas, environ 2,5 s en `cargo test`. Aucun WAV dans le dépôt ; `sonder-corpus --write-wav DIR` les écrit à la demande.
- **États** : fichiers JSON versionnés dans `corpus/states/`. La référence de phase 1 y migre (`git mv`), les outils et la documentation qui la lisaient pointent vers le nouveau chemin.
- **Valeurs attendues** (`corpus/expected/corpus.json`) : pour chaque cas, sa définition en clair (un changement de définition échoue), les métriques d'É3 (intégré, LRA, M et S max, true peak et crête par canal, RMS, facteur de crête, PLR, échantillons écrêtés) et le RMS par canal sur 8 segments de temps, comparés à **±0,001 dB** sur toutes les plateformes ; et un **hachage FNV-1a 64** des échantillons de sortie, exact, **rangé par plateforme** (`linux-x86_64`, `macos-aarch64`…). Raison : `sin`, `tan`, `powf` viennent de la bibliothèque mathématique du système, qui peut différer d'un ulp entre Linux et macOS ; un hachage commun échouerait sans régression réelle. Une plateforme sans hachage est signalée (métriques seules), pas en échec.
- **Mise à jour** : `sonder-corpus --bless` réécrit le fichier. Un cas dont les métriques et le hachage de la plateforme courante sont inchangés garde ses valeurs et les hachages des autres plateformes ; sinon, les hachages des autres plateformes sont retirés (ils ne s'appliquent plus) et doivent être ré-enregistrés sur ces plateformes. `CORPUS_VERSION` change si un cas est modifié ou retiré. Les flottants sont relus exactement (`serde_json` avec `float_roundtrip`) : sans cela, un bless sur une autre plateforme décalait les métriques stockées d'un ulp (constaté sur le Mac).
- **Preuve d'É5** : `deliberate_gain_change_is_caught` (gain de sortie +0,01 dB : échec des métriques seules, donc sur toute plateforme, et du hachage) ; invariants vérifiés sur les valeurs attendues (chaîne neutre et bypass global = entrée au bit près, blocs 37 et 4096 = bloc 512). Mutation à la main : un Q de cloche multiplié par 1,0001 fait échouer 44 cas par le hachage. Sur le Mac (Apple Silicon), les 65 hachages sont identiques à ceux de Linux x86_64 : la sortie est la même au bit près sur les deux plateformes.
- **Suite** : É6 et É7 ajoutent leurs cas (compresseur, limiteur) ; la preuve « état de phase 1 rendu identique au bit près » d'É6 est le passage des cas `*/phase1-reference` et `phase1/*` sans re-bless.

## 4. Contrat temps réel

ADR 0002 §4 inchangé et étendu : les fonctions TR incluent `Compressor`, `TruePeakLimiter`, `TruePeakDetector`, `LoudnessMeter::process`, `PeakMeter`, `Engine::take_meters`, `StereoRing::push`, `MeterCells::publish`. Vérifié par l'allocateur compteur (moteur, analyse) et `rt-paranoid` (plugin). Le thread UI n'a pas de contrainte temps réel mais ne doit jamais bloquer l'audio : il n'existe aucun verrou partagé entre les deux.

## 5. Points à arbitrer par Vincent

1. **Périmètre** : cahier §10 (compresseur, limiteur TP, LUFS/TP, presets, A/B, rapport) + analyseur + design + suivis, soit 12 étapes. J'ajoute **annuler / rétablir** (cahier §6.1, peu coûteux une fois l'A/B fait). Je propose de **reporter l'écoute à niveau égal** (compensation de gain du bypass, cahier §3.1) : le rapport hors ligne compare déjà à niveau égal, et la version live mérite sa propre étude (elle rend la sortie dépendante de l'historique).
2. **Où tournent les mesures** : LUFS, true peak et réductions de gain dans le thread audio (déterministes, identiques au hors ligne, continuent éditeur fermé) ; spectre dans le thread UI à partir d'un anneau d'échantillons (affichage seulement, coût audio quasi nul).
3. **Modules nouveaux inactifs par défaut** (§3.1) : imposé par la compatibilité des projets de phase 1.
4. **Position du gain de sortie** : **tranché par Vincent le 26/10 : option B.** Les deux options gardent les projets de phase 1 identiques.
   - **Option A, recommandée par l'architecte** : gain de sortie **avant** le limiteur. Le plafond est garanti dans tout bounce, quel que soit le réglage. Le paramètre `limiter.input_db` devient redondant et est retiré (le gain de sortie sert d'entrée du limiteur).
   - **Option B** : limiteur puis gain de sortie (trim final, comme Ozone), avec le gain de sortie **plafonné à 0 dB tant que le limiteur est actif**, pour que le plafond tienne quand même. `limiter.input_db` est conservé.
5. **Limiteur** : lookahead fixe de 2 ms (pas de paramètre en phase 2), détection 4× par défaut (norme BS.1770), 8× en option, latence constante de 2 ms (96 échantillons à 48 kHz) même module contourné. Conséquence : un projet de phase 1 rouvert annonce cette latence (Logic la compense).
6. **Ordre de chaîne** : seuls EQ et compresseur échangeables en phase 2, par un paramètre non automatisable, avec un bref creux de niveau au changement. Le limiteur reste en bout de chaîne.
7. **Dépendance FFT** : `realfft` 3.5.0 + `rustfft` 6.4.1, versions épinglées.
8. **Presets** : format JSON unique (plugin, renderer, agent) plutôt que le format `.trucepreset` ; presets d'usine quand même visibles dans le menu de Logic via truce.
9. **Design** : une étape de maquette (É9) soumise à ton accord avant les panneaux. La taille de base passera probablement de 760 × 460 à environ 1000 × 620 pour loger la colonne de mesures ; police d'interface sans empattement (licence OFL) pour les libellés, JetBrains Mono gardée pour les valeurs.
10. **Corpus musical** (cahier §9.3) : je ne peux pas mettre d'extraits commerciaux dans le dépôt. Proposition : corpus synthétique dans le dépôt ; extraits musicaux fournis par toi, gardés sur ton Mac hors dépôt, seules leurs métriques attendues sont commitées.
11. **Presets d'usine dans Logic** (à trancher avant É11) : `.trucepreset` générés depuis les JSON au moment du bundle (recommandé) ou patch 4 de truce-au.
   **Amendement É11b (2026-10-28, recommandation du coordinateur)** : deux historiques d'annulation coexistent sans se marcher dessus. **Celui de l'hôte fait foi** : Cmd+Z dans Logic annule chaque geste hôte (un glisser, un preset chargé, une bascule A/B, une annulation de l'éditeur, chacun groupé en un seul geste : tous les begin, puis les valeurs, puis les end). Les boutons Undo / Redo de l'éditeur utilisent une pile propre au plugin (100 pas, non sauvegardée) qui n'enregistre que les gestes de l'éditeur ; un pas ne remet que les paramètres que son geste a changés, sans toucher à l'automation ni aux changements faits par l'hôte. Restaurer depuis cette pile est un geste hôte, que Logic peut lui-même annuler. Les deux emplacements A/B vivent avec l'éditeur (non sauvegardés) ; une bascule restaure l'autre emplacement au bit près, en un geste, à travers les lissages du moteur (test : résidu d'une sinusoïde autour de la bascule au moins 10 fois sous celui d'une bascule sans lissage, pour chaque preset d'usine).
   **Tranché le 2026-10-28 par le coordinateur** : génération au bundle, sans patch. Les JSON de `crates/mastering-ui/factory-presets/` sont la seule source (intégrés au plugin pour le navigateur). Les fichiers `crates/mastering-plugin/presets/Factory/*.preset` (format d'auteur de truce, que `cargo truce install` convertit en `.trucepreset`) en sont générés ; un test vérifie qu'ils sont à jour et que le lecteur de truce y trouve chaque paramètre à sa valeur. Le premier preset (« Init », état par défaut) est le défaut de la liste. Un preset d'usine ne porte pas l'entrée `schema_version` : chargé par l'hôte, il fixe tous les paramètres et ne touche ni à la version ni au zoom.

## 6. Hors périmètre de la phase 2

Serveur MCP et API agent (phase 3) ; EQ dynamique, multibande, imager, exciter, analyse de référence, Mid/Side, spectre L/R/M/S (phase 4) ; passerelle Logic (phase 5) ; dithering et export 16/24 bits ; AUv3 ; écoute à niveau égal en direct (sauf décision contraire, point 1) ; suréchantillonnage du traitement (seule la détection du limiteur est suréchantillonnée).
