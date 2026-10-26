# ADR 0002 : phase 1, découpage et interfaces des modules

Statut : **accepté le 2026-10-26 par Vincent**, avec un amendement : coupe-bas et coupe-haut en 6, 12, 18, 24, 36 et 48 dB/oct (§3.1, §3.2). Les autres points du §5 sont acceptés tels que proposés. §3.2 aligné le 26/10 sur le code d'É3 (vérification indépendante) : `design` prend la pente et renvoie un `BandDesign` en cascade, les bandes sont des `EqBand` du protocole, `set_band` ignore un index hors plage.
Contexte : cahier des charges v1.0, §2.3, §2.4, §3, §4.1, §7, §10 (phase 1) ; ADR 0001 (Truce 6.3.0 retenu).

Livrable de phase 1 (cahier §10) : **plugin AU avec gain et EQ paramétrique**, même moteur dans Logic et en rendu hors ligne, tests de base.

## 1. Ce qui a été vérifié avant de proposer (sources truce 6.3.0 lues)

- `#[derive(Params)]` accepte `#[nested(base = N)]` : un struct de paramètres réutilisé N fois avec une base d'identifiants **fixée à la main**. Une bande d'EQ = un struct, 8 champs `#[nested]`. Les ids hôtes restent stables sans les écrire un par un.
- Plages disponibles : `linear`, `log`, `skewed`, `sym_skewed`. Types : `FloatParam`, `BoolParam`, `IntParam`, `EnumParam<T>` (`#[derive(ParamEnum)]`). Les ids de paramètres doivent rester sous `METER_ID_BASE = 1 << 24`.
- Les paramètres truce sont des atomiques lus sans verrou depuis `process` ; truce découpe les blocs aux événements datés, sauf en AU (tout à l'offset 0, voir journal).
- État : truce sauvegarde les valeurs des paramètres par id hôte, plus un bloc libre (`save_state`/`snapshot_into` publié sans verrou, `load_state` appliqué sur le thread audio entre deux blocs) et des champs `#[persist]`. `migrate_state` existe pour les états étrangers.
- Éditeur : `PluginContext` expose `begin_edit / set_param (normalisé) / end_edit / get_param_plain / request_resize`. La branche `phase1/egui-resize` (219f303) utilise `truce-egui` avec zoom + poignée, **non testée dans Logic**.

## 2. Découpage en étapes (une PR vers `main` par étape)

Chaque étape se termine par des preuves : `cargo test` complet, clippy sans avertissement, et pour les étapes marquées **Mac** : build AU + `auval -strict` + vérifications Logic via Remote Control sur un clone frais du dépôt.

| # | Étape | Contenu | Preuve de fin |
|---|---|---|---|
| É1 | Redimensionnement AUv2 (risque bloquant de l'ADR 0001) | Valider la branche `phase1/egui-resize` dans Logic : zoom 75–200 %, poignée, Retina, rouverture à la bonne taille. Corriger, puis fusionner. | **Mac** : auval 5/5, checklist resize dans Logic. Si échec : arbitrage (patch amont truce ou option B). |
| É2 | Protocole v2 | Types `Enum` et loi `Log`, index dense `ParamId`, définitions EQ 8 bandes, `EngineState` sérialisable (JSON par clé), migration v1 → v2. | Tests unitaires : unicité clés/ids, défauts dans les plages, aller-retour JSON, migration v1, valeurs invalides. |
| É3 | DSP : biquad + EQ paramétrique | `Biquad` (RBJ, f64 interne), `ParametricEq` 8 bandes, 5 types, pentes LP/HP 6 à 48 dB/oct, minimum phase, lissage, réponse en fréquence calculée (`magnitude_db`). | Réponse mesurée = formule analytique (±0,01 dB) aux 6 fréquences d'échantillonnage ; stabilité aux limites ; pas de clic sur balayage ; NaN/Inf ; indépendance à la taille de bloc. |
| É4 | `mastering-engine` | `Engine` : chaîne préallouée EQ → gain de sortie → bypass global, `set_param`, `apply_state`, latence. | Test sans allocation (allocateur compteur) ; bloc 1…4096 identiques ; bypass global = entrée exacte. |
| É5 | `mastering-renderer` (premier rendu hors ligne) | Bibliothèque + CLI `sonder-render in.wav out.wav --state state.json [--block N]`, sortie WAV float 32 bits. | Test : rendu = `Engine` appelé directement (bit à bit) ; rendus à 64 et 4096 identiques ; WAV relu identique. |
| É6 | Adaptateur plugin sur `Engine` | Paramètres truce (8 bandes `#[nested]`), lecture des atomiques par sous-bloc, état versionné, compatibilité des projets phase 0. | Test de conformité protocole ↔ truce ; équivalence plugin ↔ rendu hors ligne ±1e-6 (blocs 64…4096) ; `rt-paranoid` ; projet phase 0 relu. **Mac** : auval 5/5. |
| É7 | `mastering-ui` (GUI initiale, egui) | Vue principale (chaîne, bypass par module, vumètres entrée/sortie), éditeur EQ : courbe de réponse, nœuds déplaçables, saisie numérique. | Tests de logique UI (conversions, hit-test des nœuds) ; ouverture/fermeture répétée. **Mac** : checklist UI dans Logic. |
| É8 | Validation de phase | Checklist Logic phase 1 : automatisation de paramètres EQ, sauvegarde/restauration, bounce offline = temps réel, null test bounce Logic ↔ `sonder-render`, première mesure CPU. Journal, bilan. | **Mac** : rapport avec logs ; ADR mise à jour. |

Ordre : É1 et É2 sont indépendantes (on peut les mener en parallèle sans toucher les mêmes fichiers). É3 dépend d'É2, É4 d'É3, É5 et É6 d'É4, É7 d'É6 (et d'É1), É8 de tout.

## 3. Interfaces proposées

### 3.1 `mastering-protocol` (aucune dépendance obligatoire ; `serde` derrière la fonctionnalité `serde`)

```rust
pub enum Taper { Linear, Log }                 // Log : fréquences, Q

pub enum ParamKind {
    Float { min: f64, max: f64, default: f64, taper: Taper },
    Bool  { default: bool },
    Enum  { variants: &'static [&'static str], default: u32 },
}

pub struct ParamSpec {                         // champs existants conservés
    pub key: &'static str,                     // "eq.band3.freq_hz"
    pub host_id: u32,
    pub name: &'static str,                    // "EQ 3 Freq"
    pub module: ModuleId,                      // remplace &'static str
    pub unit: Unit,
    pub kind: ParamKind,
    pub smoothing_ms: f64,
    pub description: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ParamId(u16);                       // index dense dans ALL_PARAMS
pub const PARAM_COUNT: usize;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModuleId { Global, Eq, Output }

pub enum FilterType { Bell, LowShelf, HighShelf, LowPass, HighPass } // ordre = valeur Enum, figé
pub enum Slope { Db6, Db12, Db18, Db24, Db36, Db48 }                  // idem, LP/HP seulement

/// Valeurs plaines de tous les paramètres + version. Seul format d'échange
/// entre plugin, rendu hors ligne, presets et (phase 3) agent.
#[derive(Clone, PartialEq)]
pub struct EngineState {
    values: [f64; PARAM_COUNT],                // taille fixe, pas d'allocation ; en mémoire toujours à la version courante
}
impl EngineState {
    pub fn default() -> Self;
    pub fn get(&self, id: ParamId) -> f64;
    pub fn set(&mut self, id: ParamId, plain: f64);       // passe par sanitize
    #[cfg(feature = "serde")] pub fn to_json(&self) -> String;   // porte schema_version
    #[cfg(feature = "serde")] pub fn from_json(s: &str) -> Result<LoadedState, StateError>; // migre ; LoadedState liste clés inconnues et valeurs corrigées
}
```

Règles :
- **Sérialisation par clé texte** (`{"schema_version":2,"params":{"eq.band1.freq_hz":120.0,…}}`) : une clé inconnue est ignorée et signalée, une clé absente prend sa valeur par défaut. Les migrations sont des fonctions pures `vN → vN+1`, testées.
- **Numérotation des ids hôtes** (définitive dès la première distribution) : 1–99 global et sortie (1 = gain de sortie, 2 = bypass global, inchangés depuis la phase 0), 100–199 en-tête EQ (100 = bypass du module), bande *n* (0…7) : `1000 + 16·n + {0 actif, 1 type, 2 fréquence, 3 gain, 4 Q, 5 pente}`, le reste réservé. Les modules futurs prennent des blocs de 1000 (compresseur 2000…, limiteur 3000…).
- Paramètres EQ par bande : actif (bool, défaut faux), type (enum, défaut Bell), fréquence 20 Hz–20 kHz log (défauts répartis 60, 150, 400, 1 k, 2,5 k, 5 k, 10 k, 16 kHz), gain ±18 dB (0), Q 0,1–18 log (0,707). pente (enum, défaut 12 dB/oct ; choix 6, 12, 18, 24, 36, 48 dB/oct, **décision de Vincent**). Pour LP/HP, le gain est ignoré ; la pente ne s'applique qu'à LP/HP. Bornes à confirmer à l'écoute ; les changer après distribution impose une migration.
- Les tables sont générées par une `const fn` ou une macro locale dans le crate, pas recopiées à la main 8 fois. Un test vérifie que les ids suivent la règle ci-dessus.

### 3.2 `mastering-dsp`

Le trait `StereoProcessor` reste inchangé. Ajouts :

```rust
pub struct Biquad { /* coefficients et état en f64, forme transposée directe II */ }
impl Biquad {
    pub fn set_coefs(&mut self, c: BiquadCoefs);           // TR
    pub fn process_sample(&mut self, l: f64, r: f64) -> (f64, f64); // TR
    pub fn reset(&mut self);
}
/// Jusqu'à MAX_SECTIONS (4) sections en cascade : une pour cloche et plateaux,
/// 1 à 4 pour LP/HP selon la pente (amendement 26/10, voir ci-dessous).
pub struct BandDesign { pub sections: [BiquadCoefs; MAX_SECTIONS], pub len: usize }
pub fn design(kind: FilterType, sr: f64, freq: f64, gain_db: f64, q: f64, slope: Slope) -> BandDesign; // pure, TR

pub struct ParametricEq { /* 8 bandes préallouées */ }
impl ParametricEq {
    pub fn set_band(&mut self, band: usize, p: &EqBand);   // TR, cible lissée ; band >= 8 ignoré (jamais de panique)
    pub fn set_bypass(&mut self, bypass: bool);            // TR, fondu sans clic
    pub fn snap(&mut self, bands: &[EqBand; 8], bypass: bool);
}
impl StereoProcessor for ParametricEq { /* latence 0 */ }

/// Réponse en dB de la configuration donnée, pour l'interface et les tests.
/// Fonction pure, sans état : l'UI ne lit jamais l'objet DSP.
pub fn eq_magnitude_db(bands: &[EqBand; 8], sr: f64, freq: f64) -> f64;
```

Choix techniques à valider :
- **Calcul interne en f64** pour les biquads (précision des filtres graves à 192 kHz), interface `&mut [f32]` inchangée.
- **Lissage** : fréquence lissée en domaine logarithmique, gain en dB, Q en log ; coefficients recalculés **à chaque échantillon pendant une rampe uniquement**, aucun recalcul à l'état stable. C'est la solution la plus simple qui garde la sortie indépendante de la taille de bloc. Si la mesure CPU d'É8 l'exige, un recalcul tous les N échantillons sur une grille fixée par un compteur interne (et non par l'hôte) reste possible sans changer l'interface.
- **Pentes LP/HP** : filtre de Butterworth d'ordre 1, 2, 3, 4, 6 ou 8 réalisé en cascade de sections (une section du 1er ordre pour 6 et 18 dB/oct, puis des biquads) ; 4 biquads préalloués par bande, aucun alloué en cours de traitement. Q = 0,707 donne la réponse de Butterworth (−3 dB à la coupure) ; un autre Q agit comme résonance sur la section la plus résonante, en multipliant son Q par Q/0,707 (sans effet à 6 dB/oct). Tests : pente mesurée ±0,5 dB/oct à 2 octaves de la coupure pour chaque choix, −3 dB à la coupure à Q 0,707.
- Changement de type de filtre, de pente ou activation d'une bande : fondu de 10 ms entre ancienne et nouvelle sortie de la bande (pas de saut de coefficients).
- Mid/Side et analyseur superposé : voir §5.

### 3.3 `mastering-engine` (nouveau)

```rust
pub struct Engine { eq: ParametricEq, output: GainStage, current: EngineState, /* … */ }

impl Engine {
    pub fn new() -> Self;                                  // peut allouer
    pub fn prepare(&mut self, sample_rate: f64, max_block_size: usize); // hors thread audio
    pub fn reset(&mut self);                               // TR
    pub fn set_param(&mut self, id: ParamId, plain: f64);  // TR, O(1), cible lissée
    pub fn apply_state(&mut self, s: &EngineState, snap: bool); // TR ; snap = sans rampe (rappel d'état)
    pub fn state(&self) -> &EngineState;
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]); // TR
    pub fn latency_samples(&self) -> u32;                  // somme des modules, constante quel que soit le bypass
}
```

- Chaîne de la phase 1 **fixe** : EQ → gain de sortie → bypass global. L'ordre est déjà un concept du moteur (tableau de `ModuleId`) mais une seule permutation est valide tant qu'il n'y a que deux modules ; la réorganisation par l'utilisateur arrive avec le compresseur (phase 2).
- `set_param` est la **seule porte d'entrée** des valeurs : le plugin, le rendu hors ligne et plus tard l'agent l'appellent tous. Le moteur ne connaît ni truce, ni fichiers, ni GUI.
- Bypass par module : paramètre `<module>.bypass`, fondu sans clic, latence inchangée.

### 3.4 `mastering-renderer` (nouveau)

```rust
pub struct RenderOptions { pub block_size: usize, pub automation: Vec<AutomationPoint> }
pub struct AutomationPoint { pub frame: u64, pub id: ParamId, pub plain: f64 }

pub fn render(input: &StereoAudio, sample_rate: f64, state: &EngineState, opts: &RenderOptions) -> StereoAudio;
pub fn read_wav(path) -> Result<(StereoAudio, f64)>;     // mono dupliqué, >2 canaux refusé
pub fn write_wav_f32(path, &StereoAudio, sample_rate) -> Result<()>;
```

- Lecture/écriture WAV via `hound` (MIT/Apache-2.0, version épinglée). Sortie float 32 bits uniquement : le dithering 16/24 bits (cahier §4.8) est hors phase 1.
- Les blocs sont coupés aux points d'automatisation, exactement comme truce le fait en CLAP/VST3 : c'est ce qui garantit l'équivalence avec le plugin. `ScopedFlushToZero` actif pendant tout le rendu.

### 3.5 `mastering-plugin` (adaptateur, seul crate qui dépend de truce)

- Déclare les paramètres truce : un struct `EqBandParams` réutilisé par `#[nested(base = 1000 + 16·n)]`. Le test de conformité existant est étendu à tous les paramètres (id, nom, plage, loi, défaut, variantes d'enum).
- À chaque sous-bloc : lit les atomiques truce, compare au dernier état poussé (tableau préalloué), appelle `Engine::set_param` pour les seules valeurs changées. Pas d'allocation, pas de verrou.
- État de l'hôte : valeurs par id (truce) + un champ `#[persist]` `schema_version` pour les migrations. Un projet Logic de la phase 0 (ids 1 et 2) doit se rouvrir avec ses valeurs.
- Latence déclarée = `Engine::latency_samples()` (0 en phase 1).
- Bus : mono et stéréo (défaut de truce). L'adaptateur écrit toujours la 2e sortie si elle existe (entrée mono recopiée des deux côtés), quelle que soit la largeur reçue.
- **Position des changements de paramètre (limite acceptée pour la phase 1, 26/10).** Le découpeur de truce 6.3.0 (`chunked_process.rs`) coupe le bloc hôte à chaque événement de paramètre daté, sauf s'il tombe à moins de `min_subblock_samples` (32 par défaut, non modifié) du début du sous-bloc courant : il est alors appliqué au début de ce sous-bloc, donc jusqu'à 31 échantillons en avance. Un événement sans date (décalage 0) s'applique au début du bloc hôte. La sortie du plugin est donc identique au rendu hors ligne (±1e-6) pour ce calendrier effectif, pas pour le calendrier exact ; l'écart mesuré avec le calendrier exact atteint ~1e-2 sur un changement brusque. Tests : `plugin_output_equals_offline_render` (changements alignés) et `unaligned_changes_follow_the_documented_schedule` (calendrier effectif reproduit). Côté AUv2, truce transmet le `bufferOffset` de `ScheduleParameters` (rampes : valeur finale au décalage de départ) ; la granularité réellement envoyée par Logic est à mesurer en É8. Piste si besoin : `[automation] min_subblock_samples` plus petit dans `truce.toml`.

  **Mesuré en É8 (26/10, Logic, automatisation précise à l'échantillon active).** En amont, truce-au écrivait chaque valeur de `ScheduleParameters` dans le magasin de paramètres avant le rendu : tout le bloc hôte voyait la nouvelle valeur dès l'échantillon 0 (changement à la trame 216 000 appliqué à 215 040, début du bloc de 1024). Corrigé par le patch 2 de `vendor/truce-au` (ADR 0003, avenant) : le bounce Logic est alors identique au bit près au rendu hors ligne avec le changement à la trame 216 000. La limite de 31 échantillons ci-dessus reste la seule approximation connue.

### 3.6 `mastering-ui` (nouveau ; dépend d'egui et du protocole, pas de truce ni du DSP)

```rust
/// Implémenté par l'adaptateur au-dessus de truce `PluginContext`.
pub trait ParamAccess {
    fn get_plain(&self, id: ParamId) -> f64;
    fn begin_edit(&self, id: ParamId);
    fn set_plain(&self, id: ParamId, plain: f64);   // converti en normalisé par l'adaptateur
    fn end_edit(&self, id: ParamId);
    fn request_resize(&self, w: u32, h: u32) -> bool;
}
pub struct Meters { pub in_peak: [f32; 2], pub out_peak: [f32; 2] }

pub fn draw(ui: &mut egui::Ui, params: &dyn ParamAccess, meters: &Meters, st: &mut UiState);
```

- L'UI calcule la courbe d'EQ avec `mastering_dsp::eq_magnitude_db` à partir des valeurs des paramètres : dépendance vers une fonction pure seulement, jamais vers l'objet audio (si tu préfères, cette fonction peut migrer dans un petit crate `mastering-dsp-design`).
- Chaque geste UI passe par `begin_edit / set_plain / end_edit`, donc par l'hôte : l'automatisation Logic reste cohérente.
- Réalisé en É7 (26/10) : `mastering-ui` (graphe 20 Hz–20 kHz en échelle log, graduations 1-2-5 par décade, valeurs en Hz/kHz, saisie « 1k », « 2,5 kHz » ; points glissables fréquence + gain, double-clic pour couper ou ajouter une bande, molette pour Q ; panneau de bande ; chaîne EQ → sortie ; vumètres entrée et sortie). L'adaptateur implémente `ParamAccess` sur le pont truce (`get_param_plain`, `set_param` normalisé par le protocole). Taille de base 760 × 460, zoom 75–200 %. **Poignée** : redimensionnement au relâchement, avec la taille cible affichée pendant le glisser, au lieu d'un redimensionnement continu saccadé (délais de truce-egui, ADR 0003) ; aucun patch supplémentaire de truce.
- Choix du toolkit : **egui** (via `truce-egui`) — déjà prototypé sur la branche resize, adapté aux vumètres et courbes redessinés à chaque image ; iced et Slint ne sont pas prototypés. Le trait `ParamAccess` garde la possibilité de changer de toolkit sans toucher DSP ni moteur.

### 3.7 `mastering-tests`

Pas de nouveau crate en phase 1 : les tests vivent dans chaque crate, l'équivalence plugin ↔ rendu dans `mastering-plugin/tests`. Le crate `mastering-tests` (corpus versionné de non-régression, §9.3) est créé en phase 2 avec le compresseur et le limiteur, quand il y aura plusieurs traitements à comparer entre versions.

## 4. Contrat temps réel (vérifié par des tests, pas déclaré)

Fonctions TR : `Engine::{reset, set_param, apply_state, process}`, tout `process` / `set_*` des modules DSP, la glue `process` de l'adaptateur.

1. Aucune allocation, libération, verrou, attente, I/O, appel système bloquant ni journalisation. Vérifié par `rt-paranoid` (truce) dans le plugin et par un allocateur compteur dans les tests du moteur.
2. Toute mémoire dimensionnée dans `new` / `prepare`. Un bloc plus grand que `max_block_size` est traité en plusieurs passes, jamais refusé.
3. Sortie indépendante de la taille de bloc : à paramètres datés identiques, sortie identique bit à bit pour tous les découpages (1, 64, 127, 4096…).
4. NaN/Inf en entrée remplacés par 0 et comptés ; NaN/Inf de paramètres neutralisés par `sanitize`. Aucun NaN ne sort du moteur, y compris filtres aux limites (20 Hz à 192 kHz, Q 18, ±18 dB).
5. Denormals : FTZ actif (truce dans le plugin, `ScopedFlushToZero` hors ligne).
6. Tout changement de paramètre est lissé ; tout bypass est un fondu ; la latence déclarée ne change pas avec le bypass.
7. Le thread UI ne lit jamais l'objet DSP : il passe par les paramètres de l'hôte et des vumètres atomiques.

## 5. Points à arbitrer par Vincent

1. **Mid/Side de l'EQ** (§4.1) : le cahier le liste pour l'EQ, mais le planning le place en phase 4 (« Traitements Mid/Side »). Je propose phase 4, avec une interface d'EQ qui l'autorise déjà (un traitement stéréo par paires de canaux).
2. **Analyseur spectral superposé** (§4.1) : il dépend de `mastering-analysis` (FFT, file SPSC entre threads). Je propose de l'ajouter en phase 2 avec les mesures LUFS/true peak ; la phase 1 affiche la courbe de réponse seule.
3. **GUI egui** (§2.3) : choix proposé ci-dessus, sans prototype iced/Slint.
4. **Numérotation des ids hôtes** (§3.1) : définitive dès la première distribution.
5. **Bornes des paramètres EQ** (§3.1) : gain ±18 dB, Q 0,1–18. **Amendé par Vincent : pentes LP/HP 6, 12, 18, 24, 36, 48 dB/oct dès la phase 1.**
6. **Recalcul des coefficients à chaque échantillon pendant les rampes** (§3.2), à revoir seulement si la mesure CPU le demande.

## 6. Hors périmètre de la phase 1

Compresseur, limiteur, mesures LUFS/true peak, presets et A/B (phase 2) ; serveur MCP (phase 3) ; M/S, multibande, imager, exciter, linear phase (phase 4) ; passerelle Logic (phase 5) ; dithering et export 16/24 bits ; AUv3 ; oversampling.
