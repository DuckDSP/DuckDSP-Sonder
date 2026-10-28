# ADR 0006 : phase 4, découpage et interfaces des modules avancés

Statut : **accepté le 2026-10-28 par le coordinateur** (arbitrages du §5 ci-dessous), sur la base du lancement de la phase 4 par Vincent.
Sources lues : cahier des charges v1.0 (§3, §4.1 à §4.6, §5.2, §6, §7, §9, §10 phase 4), mémoire du projet, `docs/validation/phase3-report.md`, ADR 0002, 0004, 0005, code de `main` (af07548).

## 1. Périmètre

Livrable du cahier (§10) : **chaîne de mastering complète**. Contenu : EQ dynamique, compression multibande, stereo imager, exciter, analyse de référence, traitements Mid/Side.

- EQ dynamique (§4.2) : 4 bandes, seuil, ratio/plage, attaque, relâchement, gain, compression et expansion, détection interne configurable, M/S par bande, affichage du gain dynamique.
- Multibande (§4.4) : 3 bandes par défaut, extensible à 4 ; crossovers réglables ; compression par bande ; recombinaison testée.
- Imager (§4.5) : largeur par bande (4 bandes), basses mono sous une fréquence, corrélation et compatibilité mono affichées.
- Exciter (§4.6) : plusieurs caractères de saturation, drive, mix, suréchantillonnage réglable, mesures objectives de distorsion et d'aliasing. Mode par bande reporté (le cahier le dit « évolution ultérieure »).
- M/S (§4.1, §4.2) : mode Stéréo / Mid / Side par bande de l'EQ et de l'EQ dynamique ; l'imager est M/S par nature.
- Analyse de référence (§5.2) : une ou plusieurs références, comparaison à loudness égalisé (spectre, loudness, dynamique, stéréo, bandes, sections), via l'agent et la CLI.
- Ordre de chaîne réglable pour 5 modules (EQ, EQ dynamique, compresseur, multibande, imager ; cahier §4 : « modifier l'ordre lorsque techniquement cohérent »). L'exciter est fixé juste avant le limiteur, le limiteur reste en dernier (§5, point 2).
- Optionnel : Cmd+Z vers Logic (patch baseview), en fin de phase, groupé avec la validation Mac pour ne pas ajouter d'aller-retour.

Hors périmètre : passerelle Logic et section IA dans l'éditeur (phase 5) ; EQ linear-phase, exciter par bande, M/S du compresseur et du multibande (plus tard) ; chargement d'une référence dans l'éditeur (phase 5 ou 6, voir point 7 du §5).

## 2. Découpage (une PR vers `main` par étape)

Barre de chaque PR (règle du 28/10) : `cargo test --workspace --all-features`, clippy `-D warnings --all-features`, corpus strict **sans re-bless des cas existants** (les modules neufs sont inactifs par défaut, donc l'audio des états de phase 3 reste identique au bit près). Vérification lourde seulement pour les étapes DSP (É2 à É6). Mac seulement à É12.

| # | Étape | Contenu | Preuve de fin |
|---|---|---|---|
| É0 | ADR 0006 | Ce plan une fois arbitré. | Fusion. |
| É1 | Chaîne généralisée | Schéma de paramètres v4. Ordre de chaîne en 5 « emplacements » (§3.1), migration v3 → v4 depuis `chain.order`. Le moteur exécute une liste ordonnée de modules (trait commun), changement d'ordre par le même fondu 5 ms qu'aujourd'hui. Seuls EQ et compresseur existent encore ; l'UI garde son glisser-déposer sur 3 cartes. Retard de contrôle et file d'événements du limiteur en place (L = 0 tant que l'exciter n'existe pas). | Migration testée (les deux valeurs de `chain.order`) ; emplacements invalides (doublon) → ordre canonique, sans clic ; corpus strict sans re-bless ; test de changement d'ordre indépendant de la taille de bloc. |
| É2 | M/S de l'EQ | Champ `channel` par bande (Stéréo / Mid / Side). L'EQ fait d'abord ses bandes stéréo, puis encode M/S, applique les bandes Mid et Side, décode ; sans bande M/S active, pas d'encodage (bit-exact). Sélecteur dans le panneau de bande, nœud coloré par canal. | Bande Mid sur L=R : résultat = EQ stéréo ; bande Side sur signal mono : sortie inchangée ; encodage/décodage seul = identité à 1 ulp près ; nouveaux cas de corpus. |
| É3 | EQ dynamique (DSP + paramètres + moteur) | Module `DynamicEq`, 4 bandes (§3.2). Gain modulé à chaque échantillon sans recalcul des coefficients (structure parallèle, §3.2). | Forme statique = cloche / plateau de l'EQ à 0,1 dB ; gain dynamique suit la courbe seuil/ratio/plage sur sinus en paliers ; attaque/relâchement à ±10 % ; expansion ; M/S ; aucune discontinuité (dérivée bornée) sur balayage de seuil ; indépendant de la taille de bloc ; 6 fréquences d'échantillonnage. |
| É4 | Multibande (DSP + paramètres + moteur) | Crossovers Linkwitz-Riley 24 dB/oct, compensation par passe-tout pour que la somme soit un passe-tout (module plat). 3 ou 4 bandes. Compresseur par bande réutilisant le calculateur de gain et l'enveloppe du compresseur existant. | Recombinaison : module plat à 0,01 dB de 20 Hz à 20 kHz, bandes inactives ; réponse impulsionnelle = passe-tout ; GR par bande sur sinus dans la bande ; crossover qui bouge sans clic ; 6 fréquences. |
| É5 | Imager (DSP + paramètres + moteur + mesures) | 4 bandes (crossovers LR4 comme É4), largeur 0 à 200 % par bande, basses mono sous une fréquence. `MeterFrame` gagne corrélation globale et par bande, et la perte mono. | Largeur 100 % = entrée (après passe-tout) ; 0 % → S = 0 dans la bande ; L=R inchangé à toute largeur ; basses mono : S < −100 dB sous la fréquence ; corrélation mesurée = `mastering-analysis` à 0,01. |
| É6 | Exciter (DSP + paramètres + moteur) | 4 caractères (§3.3), drive, mix, tonalité (passe-haut du chemin saturé), suréchantillonnage 1×/2×/4× à latence constante (§5, point 2). Latence de la chaîne D+L, retard de contrôle D+L, événements du limiteur retardés de L. | THD sur sinus 1 kHz conforme à la courbe de chaque caractère ; aliasing : pour un sinus à 5 kHz, raies repliées sous −90 dB en 4× (−70 en 2×), mesure publiée pour 1× ; mix 0 % = entrée retardée au bit près ; latence identique pour tout réglage ; corpus strict sans re-bless (compensation D+L dans le renderer et partout où la latence est lue) ; automatisation dense du limiteur (un changement par échantillon sur ses 6 paramètres) = même résultat que le limiteur seul avec l'audio et les événements retardés de L. **Vérification lourde.** |
| É7 | Maquette UI de la phase 4 | Maquette (rasteriseur maison, comme en phase 2) : bande de chaîne : 5 cartes réordonnables, puis exciter et limiteur fixes dans 1100×660, panneaux EQ dynamique, multibande, imager, exciter, sélecteur M/S. **Validation de Vincent** avant É8. | PNG dans `docs/design/phase4/`, accord de Vincent. |
| É8 | UI : chaîne complète + panneau EQ dynamique | Cartes, glisser-déposer qui n'écrit que les emplacements (dans un geste hôte), panneau EQ dynamique (courbe statique + gain dynamique en direct). | Tests UI existants + non-interférence (aucune allocation ni verrou audio éditeur ouvert) + bench de frame ; corpus inchangé. |
| É9 | UI : panneaux multibande et imager | Graphe des crossovers avec poignées, GR par bande ; imager : largeurs par bande, corrélation, perte mono. | Idem É8. |
| É10 | UI : panneau exciter | Courbe de transfert du caractère, drive, mix, tonalité, suréchantillonnage. | Idem É8. |
| É11 | Analyse de référence + agent | `mastering-analysis::compare_reference(source, refs)` : écarts à loudness égalisé (spectre 1/6 d'oct normalisé, bandes, LUFS, LRA, PLR, facteur de crête, corrélation par bande, M/S, sections). Outil MCP `analyze_reference` réel (une ou plusieurs références), `sonder-measure --reference`. Observations nouvelles (corrélation des graves → imager, sibilance → EQ dynamique, etc.), `sonder-guide` mis à jour pour les nouveaux modules, avec la règle « une référence n'est pas une cible ». Presets d'usine : 2 ou 3 nouveaux qui utilisent les modules. | Référence = source → tous les écarts nuls ; source +6 dB → écart de spectre nul après égalisation ; test MCP stdio (`tools/list`, scénario avec référence) ; presets d'usine relus par l'UI et `sonder-render`. |
| É12 | Validation de phase (Mac) + Cmd+Z optionnel | Build, auval, Logic : ancien projet de phase 3 rouvert (bit-exact), ordre de chaîne et nouveaux modules automatisés, preset de l'agent avec tous les modules, bounce = rendu de l'agent (seuil −120 dBFS), 20 instances, bench CPU sur le Mac. Si Vincent le veut : patch baseview Cmd+Z testé dans la même session. Rapport `docs/validation/phase4-report.md`. | Rapport avec preuves. |

Ordre : É0 → É1 → É2 → É3 → É4 → É5 → É6 strictement en série (protocole et moteur communs). É7 (maquette, fichiers `mastering-ui/src/mock.rs` et `docs/design`) peut avancer pendant É3 à É6. É8 à É10 après É7 et le DSP correspondant. É11 peut avancer en parallèle de É8 à É10 (fichiers `mastering-analysis` / `mastering-agent`), sauf `Cargo.lock`. É12 en dernier.

## 3. Interfaces clés

### 3.1 Protocole (É1, puis chaque module)

```rust
pub const PARAM_SCHEMA_VERSION: u32 = 4;   // toute la phase 4 a since = 4 (rien n'est publié entre les étapes)

pub enum ModuleId { Global, Eq, Output, Compressor, Limiter, DynamicEq, Multiband, Imager, Exciter }

/// Modules réordonnables ; valeur stockée figée.
pub enum ChainModule { Eq, DynamicEq, Compressor, Multiband, Imager }
pub const CHAIN_SLOTS: usize = 5;
// Paramètres `chain.slot1`..`chain.slot5` (ids hôte 4..8), Enum de ChainModule, non automatisables.
pub fn chain_order(s: &EngineState) -> [ChainModule; CHAIN_SLOTS]; // normalisé, voir ci-dessous
// Normalisation (état reçu de l'hôte, automation, preset) : on lit les emplacements dans l'ordre,
// le premier emplacement qui nomme un module l'emporte, les suivants qui le répètent sont ignorés ;
// les modules manquants sont ajoutés à la fin dans l'ordre canonique. `apply_changes` (agent, UI)
// refuse un lot qui laisse un doublon.
// Ordre canonique (défaut) : EQ, EQ dyn, Comp, Multibande, Imager ; puis exciter (fixe), limiteur, gain de sortie.
// Migration v3 → v4 : chain.order = Comp>EQ → Comp, EQ, EQ dyn, Multibande, Imager.
// `chain.order` (id 3) : gardé comme paramètre déprécié inerte (host id jamais réutilisé), retiré du catalogue agent.
```

Ids hôte (blocs de 1000, ADR 0004 §3.1) : EQ dynamique 4000 + 16·n + champ ; multibande 5000 (en-tête) et 5100 + 16·n + champ ; imager 6000 ; exciter 7000. EQ : champ `Channel = 6` dans le pas de 16 existant (`eq.band{n}.channel`, Stereo/Mid/Side).

Paramètres (environ 110 nouveaux, total ≈ 180) :
- EQ dynamique, par bande : enabled, type (Bell / Low Shelf / High Shelf), freq, Q, threshold (dB), ratio (1 à 10), range (−18 à +18 dB : négatif = coupe, positif = boost), mode (Above / Below le seuil), attack, release, channel ; en-tête : bypass.
- Multibande : bypass, band_count (3 / 4), xover1..3 (Hz, log, ordonnés : l'engine trie et impose un écart minimal d'un tiers d'octave), par bande : threshold, ratio, attack, release, makeup, bypass, solo ; détection liée stéréo, peak/RMS comme le compresseur.
- Imager : bypass, xover1..3, width1..4 (0 à 200 %), mono_bass (on/off), mono_freq (20 à 300 Hz).
- Exciter : bypass, character (Tape / Tube / Warm clip / Hard clip), drive (0 à 24 dB), mix (0 à 100 %), tone (passe-haut du chemin saturé, 20 Hz à 8 kHz), output (dB), oversampling (1× / 2× / 4×).

### 3.2 DSP (`mastering-dsp`)

```rust
pub trait ChainStage: StereoProcessor {        // StereoProcessor existe déjà
    fn set_param(&mut self, id: ParamId, plain: f64);
    fn apply_state(&mut self, s: &EngineState, snap: bool);
    fn gain_reduction_db(&self) -> f32 { 0.0 } // pour les mesures
}
pub struct DynamicEq; pub struct MultibandDynamics; pub struct StereoImager; pub struct Exciter;
pub struct LinkwitzRiley4;                     // crossover partagé par É4 et É5
```

- EQ dynamique : chaque bande = `y = x + (g(t) − 1)·F(x)`, avec `F` le filtre passe-bande (cloche) ou d'isolation (plateau) dont la forme reproduit celle de l'EQ statique pour un gain donné ; `g(t)` vient d'un détecteur sur la bande filtrée (même calculateur de gain que le compresseur, dans le sens choisi) et change à chaque échantillon sans recalcul de coefficients. Détection interne réglable par la fréquence et le Q de la bande elle-même (pas de sidechain externe en phase 4).
- Contrat temps réel inchangé (ADR 0002 §4) : allocations dans `prepare` seulement ; tout avance d'un pas par échantillon ; bypass par module en fondu, bit-exact une fois établi.

### 3.3 Exciter

Caractères : Tape (tanh symétrique), Tube (polynôme asymétrique, harmoniques paires, DC retiré), Warm clip (soft clip cubique), Hard clip (écrêtage dur, suréchantillonnage conseillé). Drive en entrée, gain compensé pour que le niveau RMS reste à peu près constant (tolérance documentée), puis mix. Suréchantillonnage par demi-bandes FIR à phase linéaire en cascade.

### 3.4 Moteur

`Engine` contient les 5 modules réordonnables dans un tableau ordonné selon `chain_order`, puis l'exciter, le limiteur et le gain de sortie ; le fondu d'ordre existant s'applique à toute la section réordonnable. `MeterFrame` gagne : GR de l'EQ dynamique par bande, GR du multibande par bande, corrélation (globale et 4 bandes), perte mono. Latence = D (lookahead du limiteur) + L (latence fixe de l'exciter, §5 point 2), toujours déclarée, constante quels que soient les réglages. Seuls l'exciter, le limiteur, le gain de sortie et le bypass global sont en aval du retard L : le gain de sortie et le bypass global sont calculés à l'entrée et passent par le retard de contrôle, porté à D+L ; les changements de paramètres du limiteur passent par une file datée (§3.6). Ainsi chaque paramètre agit toujours sur la trame d'entrée où il change. Elle change une fois par rapport à la phase 3 : Logic la recompense à la réouverture, et l'audio d'un projet de phase 3 reste identique au bit près une fois la latence compensée (les modules en amont ne voient que des zéros en plus au début).

### 3.5 Analyse de référence (É11)

```rust
pub struct ReferenceComparison {
    pub loudness_offset_db: f64,                   // gain appliqué pour égaliser
    pub spectrum_delta_db: Vec<(f64, f64)>,        // (Hz, écart) au 1/6 d'octave, après égalisation
    pub band_energy_delta_db: Vec<BandDelta>,
    pub lufs_i: Delta, pub lra: Delta, pub plr: Delta, pub crest: Delta,
    pub correlation: Vec<BandDelta>, pub side_to_mid_db: Delta,
    pub sections: Vec<SectionDelta>,
}
pub fn compare_reference(src: &AnalysisReport, reference: &AnalysisReport) -> ReferenceComparison;
```

Plusieurs références : comparaison à chacune et à leur moyenne. L'outil MCP renvoie les écarts avec un avertissement fixe (une référence n'est pas une cible : arrangement, timbres, tonalité, esthétique).

### 3.6 File d'événements du limiteur

```rust
struct DelayedEvents { buf: Box<[(u64 /* trame d'échéance */, LimiterField, f64)]>, head: usize, len: usize }
```

`Engine::set_param` sur un paramètre du limiteur enfile `(trame_courante + L, champ, valeur)` ; `process` découpe le bloc aux échéances et applique les événements au limiteur au moment où l'audio de la trame d'origine l'atteint. Avec L = 0, l'événement est appliqué tout de suite (comportement de la phase 3). Dimensionnement prouvé, sans débordement possible : un nouvel événement pour le même champ et la même échéance remplace le précédent (le dernier gagne, comme pour un appel direct) ; les échéances en vol couvrent au plus L + 1 trames ; la capacité, allouée dans `prepare`, est donc `LIMITER_PARAMS × (L + 1)`. Un test vérifie la borne avec une automatisation dense (plusieurs changements par trame sur les 6 paramètres pendant toute la durée) et un `debug_assert` la garde ; en release, si la borne était fausse, le repli déterministe est d'appliquer tout de suite l'événement le plus ancien.

## 4. Contrat temps réel

Inchangé (ADR 0002 §4, ADR 0004 §4). Ajouts : les crossovers et les filtres de suréchantillonnage sont alloués dans `prepare` ; aucun recalcul de coefficients coûteux par échantillon (EQ dynamique : gain seul) ; recalcul des crossovers seulement au changement de paramètre, avec lissage. Budget CPU mesuré à É6 (Linux) et à É12 (Mac) ; pas de seuil inventé avant mesure (cahier §9.4).

## 5. Décisions (arbitrages du coordinateur, 28/10/2026)

1. **Ordre de chaîne : 5 emplacements enum** `chain.slot1..5`, non automatisables (amendé, voir point 2). Jamais de doublon : `apply_changes` rejette un lot qui en crée un ; côté hôte (automation ou état reçu), normalisation déterministe (le premier emplacement l'emporte, modules manquants ajoutés à la fin dans l'ordre canonique), avec un test. La migration depuis `chain.order` est identique au bit près sur le corpus.
2. **Exciter : suréchantillonnage FIR à phase linéaire, latence fixe L toujours déclarée**, que l'exciter soit coupé ou non, quels que soient les réglages et le facteur de suréchantillonnage : L est la latence du chemin 4× ; en 1× et 2×, le signal est retardé pour l'égaler ; coupé, l'exciter est un retard pur de L. **Amendement (coordinateur, 28/10)** : l'exciter est **fixé juste avant le limiteur**, et la section réordonnable compte 5 emplacements, tous à latence nulle. Raison : le corpus contient des cas d'automatisation et un changement d'ordre en cours de rendu ; un retard au milieu d'une section réordonnable décalerait de L les paramètres des modules en aval et le fondu d'ordre, et ces cas ne seraient plus identiques au bit près. En aval de L, il ne reste que le limiteur (file datée, §3.6), le gain de sortie et le bypass global (retard de contrôle D+L). Le corpus reste identique au bit près après compensation de D+L par le renderer, à vérifier partout où la latence est lue. **Reporté** : l'exciter réordonnable (phase 6 au plus tôt, en généralisant la file d'événements à tous les modules en aval).
3. **Nombre de bandes** : EQ dynamique 4, multibande 3 (4 en option), imager 4.
4. **M/S** : EQ et EQ dynamique par bande, imager ; compresseur et multibande restent stéréo liés.
5. **Expansion dans l'EQ dynamique** : incluse (mode Above/Below et plage signée).
6. **UI** : maquette (É7) validée par Vincent avant les panneaux.
7. **Référence dans l'éditeur** : reportée en phase 5 ou 6 ; en phase 4, la référence passe par l'agent et la CLI.
8. **Cmd+Z** : intégré à É12 si le patch baseview reste petit, abandonné sinon sans bloquer la phase.

Règle générale : pas de changement de l'audio existant sans nécessité. Un module neutre ou coupé laisse la chaîne actuelle identique au bit près sur le corpus. Vérification lourde du coordinateur sur É1, É3, É4 et É6.
