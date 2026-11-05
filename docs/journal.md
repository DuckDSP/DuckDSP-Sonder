# Journal des limitations et problèmes

- 2026-10-26 — truce-driver 6.3.0 : `Script::set_param` documenté
  « normalized » mais appliqué en valeur plaine. Contourné dans les tests.
- 2026-10-26 — truce 6.3.0 : automatisation AU appliquée par bloc
  (offset 0). À mesurer dans Logic.
- 2026-10-26 — Mac de Vincent (macOS 15.7.4, Xcode 26.2, arm64, Rust 1.97.0) :
  `scripts/validate-macos.sh` OK. 27/27 tests (dont la glue AU sans
  allocation), AUv2 arm64 signé ad hoc, `auval -strict` réussi + 5/5
  passes. Logs : ~/AI/mastering/plugin-rs/validation-logs/20261026-100949/.
  Logic Pro pas encore testé (checklist manuelle).
- 2026-10-26 — Signature ad hoc : distribution = Developer ID + notarisation
  à prévoir.
- 2026-10-26 — `assert_editor_lifecycle` instancie l'éditeur sans fenêtre
  réelle : l'ouverture/fermeture dans Logic reste à tester.
- 2026-10-26 — Vincent : ouverture et fonctionnement dans Logic OK (Stereo
  Out). Renommage : plugin « Sonder », éditeur « DuckDSP », AU
  `aufx Sndr Duck` (ancien `aufx MsP0 Vncn` désinstallé). Codes définitifs
  dès la première distribution.
- 2026-10-26 — Vincent : checklist Logic OK sauf redimensionnement
  impossible. Cause (lue dans truce-au/shim/au_v2_view.m) : en AUv2, truce
  fige volontairement la vue à la taille naturelle de l'éditeur et ignore
  tout redimensionnement par l'hôte. Un redimensionnement déclenché par le
  plugin (`request_resize`, ex. poignée ou zoom dans l'UI) est prévu par
  truce mais pas encore vérifié dans Logic.
- 2026-10-26 — Codes AU provisoires : fabricant `DKDS` (commun à la gamme
  DuckDSP), sous-type `Sndr` pour Sonder. Règles Apple : 4 caractères, pas
  tout en minuscules (réservé Apple), pas `Demo`/`DEMO`. Apple ne tient plus
  de registre : unicité vérifiée par recherche et sur les AU installés.
- 2026-10-26 — Décision (Vincent) : Truce retenu ; redimensionnement AUv2 traité en phase 1 (branche phase1/egui-resize, non testée).
- 2026-10-26 — Phase 1 : découpage en 8 étapes et interfaces proposés dans
  `docs/decisions/0002-phase1-decoupage-et-interfaces.md`, en attente de
  validation par Vincent avant toute implémentation.
- 2026-10-26 — ADR 0002 acceptée par Vincent, avec pentes LP/HP 6 à
  48 dB/oct (paramètre « pente » par bande, id hôte 1000 + 16·n + 5).
- 2026-10-26 — É1, test Logic (Vincent) sur 219f303 : zoom et poignée
  agrandissent le contenu mais pas la fenêtre (contenu rogné), bords de
  fenêtre inopérants. Cause : conteneur AUv2 figé dans truce-au
  (`shim/au_v2_view.m`). Correctif conformément à l'ADR 0001 (« patch amont
  de truce ») : truce-au copié dans `vendor/truce-au` et patché, voir
  `vendor/truce-au/PATCHES.md`.
- 2026-10-26 — Logic héberge les AUv2 hors processus (AUHostingServiceXPC) :
  il faut redimensionner la fenêtre de service, pas seulement le conteneur.
  truce-egui ignorait le `zoom_factor` (rognage, clics décalés) : patché
  aussi (`vendor/truce-egui`). Validé dans Logic par Vincent, sauf les bords
  de fenêtre (fenêtre de service non « resizable » côté Logic) : limitation
  acceptée. Décision : ADR 0003.
- 2026-10-26 — É1, contrôle final dans Logic (Vincent) : boutons de zoom OK,
  poignée fonctionnelle mais saccadée (délais de redimensionnement de
  truce-egui). Décision de Vincent : publier tel quel, fluidité reprise en É7.
- 2026-10-26 — É2 : protocole v2 (schéma 2) : 51 paramètres (gain, bypass
  global, bypass EQ, 8 bandes × {actif, type, fréquence, gain, Q, pente}),
  `ParamId`, `EngineState` JSON par clé avec migration v1 → v2. L'adaptateur
  n'expose encore que les 2 paramètres de la phase 0 (É6).
- 2026-10-26 — Le Mac de Vincent n'a pas d'accès GitHub (dépôt privé) :
  le code y est transmis par bundle git.
- 2026-10-26 — Phase 1, étapes É4 (moteur), É5 (rendu hors ligne) et É6
  (adaptateur du plugin sur le moteur) : les 51 paramètres du protocole
  sont exposés à l'hôte, le transport hôte → moteur est sans allocation
  ni verrou (vérifié par `rt-paranoid`), et la sortie du plugin est
  identique à celle de `sonder-render` à 1e-6 près quand les changements
  de paramètre tombent sur les frontières de bloc.
- 2026-10-26 — Vérification indépendante d'É6 : hors frontière de bloc,
  truce regroupe les changements situés à moins de 32 échantillons du
  début d'un sous-bloc et les applique en avance (écart ~1e-2 avec un rendu
  au calendrier exact). Limite acceptée pour la phase 1 et documentée
  (ADR 0002 §3.5), test du calendrier effectif ajouté ; granularité AUv2
  réelle de Logic à mesurer en É8. Toutes les sorties sont maintenant
  écrites quelle que soit la largeur de bus reçue.
- 2026-10-26 — É7 : interface de l'EQ (`mastering-ui`), sans truce ni
  objet audio, branchée par `ParamAccess`. Retour de Vincent sur la fausse
  impression d'un passe-haut trop fort : le curseur générique de Logic est
  en échelle log (milieu ≈ 630 Hz) ; l'interface affiche maintenant les
  fréquences sur un axe gradué. La poignée redimensionne au relâchement
  (plus de saccades). Vumètres d'entrée ajoutés (après ceux de sortie, ids
  inchangés).
- 2026-10-26 — É8, validation de la phase 1 dans Logic (Vincent, Mac
  Apple Silicon, macOS 15.7.4). Bounce hors ligne identique au bit près à
  `sonder-render` avec les réglages de référence ; hors ligne, temps réel
  et réouverture du projet identiques au bit près entre eux ; contrôles à
  l'oreille (écriture et lecture d'automatisation, changement de type,
  bypass, buffer, fréquence d'échantillonnage) OK ; 20 instances sans
  surcharge. CPU du moteur : 0,055 % d'un cœur (référence, 48 kHz), moins
  de 1 % avec 8 bandes automatisées en continu. Deux défauts trouvés et
  corrigés : l'interface arrondissait la fréquence au hertz (un pixel de
  glissement, 79,7 Hz, s'affichait « 80 Hz ») ; truce-au appliquait
  l'automatisation planifiée au début du bloc hôte (patch 2, ADR 0003).
  Rapport : `docs/validation/phase1-report.md`.
- 2026-10-26 — Phase 2 : découpage en 12 étapes et interfaces proposés dans
  `docs/decisions/0004-phase2-decoupage-et-interfaces.md` (compresseur,
  limiteur true peak, mesures LUFS / true peak, analyseur de spectre,
  presets, A/B, design, suivis de phase 1), en attente de validation par
  Vincent avant toute implémentation. Transport audio → UI : champ
  `#[skip]` de truce portant des atomiques (anneau d'échantillons qui
  écrase le plus ancien, crêtes par `fetch_max`), sans verrou ni
  allocation côté audio.
- 2026-10-26 — ADR 0004 acceptée par Vincent, après revue du coordinateur.
  Gain de sortie placé après le limiteur et plafonné à 0 dB tant que le
  limiteur est actif. Presets d'usine dans Logic : mécanisme à trancher
  avant É11.
- 2026-10-26 — Phase 2, É1 (PR #15) : flou après redimensionnement
  raccourci sous macOS (`RESIZE_SETTLE` 50 ms, patch 2 de truce-egui,
  ADR 0003 avenant) et commentaire périmé de truce-au corrigé. Mac :
  112 tests, auval 5/5 ; Logic (Vincent) : petit flash restant, beaucoup
  plus court, pas gênant.
- 2026-10-26 — Phase 2, É2 : protocole v3 (schéma 3, 70 paramètres) :
  ordre de chaîne (id 3), compresseur (2000–2011) et limiteur (3000–3005),
  inactifs par défaut ; `ParamSpec` gagne `automatable` et `since` ;
  type `Preset` (JSON : métadonnées + paramètres, migré comme l'état).
  Moteur : les nouveaux paramètres sont mémorisés mais ne traitent rien
  (sortie de phase 1 au bit près). Plugin : paramètres déclarés à
  l'hôte ; l'ordre de chaîne est « hidden » (seul moyen dans truce
  6.3.0 de le rendre non automatisable). Chargement d'un projet de
  phase 1 : la version persistée (2) déclenche, au bloc audio suivant,
  la remise aux défauts des paramètres v3 (truce laisse les ids absents
  à leur valeur courante). Limite : un état sans version persistée
  (phase 0) n'est pas concerné. Revue du coordinateur : remise dans le
  thread audio acceptée (ADR 0004 amendée, §3.1), réclamée par
  `compare_exchange` (un seul passage) et suivie du rejeu des
  événements du sous-bloc, pour qu'une automatisation reçue au premier
  bloc ne soit pas écrasée.
- 2026-10-26 — Phase 2, É3 : crate `mastering-analysis` (pondération K à
  toute fréquence d'échantillonnage, `LoudnessMeter` momentary /
  short-term / intégré / LRA par histogrammes préalloués, `PeakMeter`
  crête, true peak, écrêtages, RMS ; `Report` et `measure`) et
  `mastering-dsp::TruePeakDetector` (4× filtre de l'annexe 2 de BS.1770,
  8× sinc fenêtré Kaiser, pour le limiteur d'É7). CLI `sonder-measure
  IN.wav [--json]` et `sonder-render --report OUT.json` (entrée et
  sortie). Cas EBU Tech 3341 (1–5) et 3342 (1–4) régénérés et conformes
  aux 6 fréquences d'échantillonnage, indépendance à la taille de bloc,
  aucune allocation en traitement. Écarts mesurés : le filtre 4× de
  l'annexe 2 lit jusqu'à +0,21 dB au-dessus du vrai pic (192 kHz,
  15 kHz) : tolérance interne +0,25 / −0,4 dB hors 48 kHz (48 kHz :
  +0,2 / −0,4, conforme EBU) ; le 8× est à ±0,01 dB. La pondération K
  lit 0,02 LU de moins à 192 kHz qu'à 48 kHz (transformation
  bilinéaire), dans la tolérance de ±0,1 LU. Les blocs plus forts que
  +10 LUFS tombent dans la dernière case de l'histogramme au lieu d'être
  perdus. Un fichier mono est mesuré selon BS.1770 (un canal) ;
  `--dual-mono` le mesure comme il sonne sur un bus stéréo (+3 LU),
  décision du coordinateur. Tolérance true peak hors 48 kHz acceptée par
  le coordinateur comme exigence interne (Tech 3341 ne couvre que
  48 kHz). Même étape, suite de la revue d'É2 : test rt-paranoid
  permanent du chemin de migration (état v2 chargé + automatisation au
  premier bloc), texte d'origine de B1 barré dans l'ADR 0004.
- 2026-10-27 — Phase 2, É4 : transport audio → éditeur et analyseur.
  `mastering-analysis::share` : anneaux stéréo sans verrou (seqlock,
  échantillons en `AtomicU32`, aucun `unsafe`), relevés de mesures
  (`fetch_max` sur les crêtes), commandes UI → audio par générations.
  `SpectrumAnalyzer` (realfft 3.5.0, Hann, 1/6 d'octave, pente
  4,5 dB/oct, balistique en dB/s). Moteur : crêtes d'entrée et de
  sortie, true peak 4× et loudness de la sortie, `take_meters`,
  `reset_integrated` ; `Engine::reset` (arrêt, repositionnement) garde
  l'intégré et la LRA ; sortie identique au bit près. Plugin : champ
  `#[skip] analysis` partagé avec l'éditeur, anneaux alimentés seulement
  pendant que l'éditeur dessine (battement de l'UI, l'ancien
  `AtomicBool` ne pouvait pas savoir que la fenêtre est fermée). UI :
  spectre avant (contour) / après (rempli) derrière la courbe d'EQ,
  courbe tracée à la fréquence réelle du moteur, M / S / I / LRA / TP
  max / écrêtages et bouton de remise à zéro. Le test de déchirement à
  deux threads ne détectait pas le retrait de la marge `B` : ajout d'un
  test unitaire qui rejoue l'entrelacement pas à pas (vérifié par
  mutation). Coût (conteneur Linux, `sonder-bench`) : mesures 73 ns par
  trame (0,35 % d'un cœur à 48 kHz, surtout le true peak 4× en f64),
  transport 2 ns par trame, une image d'éditeur 108 µs à 48 kHz
  (0,65 % d'un cœur à 60 images/s). Le détecteur true peak sera à
  optimiser avec le limiteur (É7), qui l'utilise aussi.
- 2026-10-27 — Phase 2, suivi d'É4 : essai de Vincent dans Logic
  (graphe juste, CPU bas, courbe « en escalier » dans les graves) et
  revue du coordinateur. Spectre en moyenne des puissances L/R (un
  contenu en opposition de phase ne disparaît plus), interpolation en dB
  entre bins dans les graves (test : monotone entre deux bins voisins,
  plus aucune marche, vérifié par mutation). `StereoRing::push` vérifie
  en debug la limite `MAX_PUSH`. Commentaire de l'éditeur mis à jour
  (battement). `validate-macos.sh` : plus de `auval -a` (rescannait tous
  les plugins ; `auval -strict -v` échoue déjà si Sonder n'est pas
  enregistré), deux passes répétées au lieu de cinq (demande de Vincent).
- 2026-10-27 — Phase 2, É5 : crate `mastering-tests`, corpus de
  non-régression. 65 rendus de signaux synthétiques déterministes
  (aucun WAV versionné) par des états de référence JSON ; la référence
  de phase 1 migre dans `corpus/states/`. Valeurs attendues : métriques
  d'É3 et RMS par segment à ±0,001 dB, plus un hachage exact des
  échantillons rangé par plateforme (bibliothèque mathématique du
  système, ADR 0004 §3.9). `sonder-corpus` (`--check`, `--bless`,
  `--list`, `--write-wav`). Un gain de sortie +0,01 dB fait échouer le
  corpus par les métriques et par le hachage ; un Q de cloche ×1,0001
  le fait échouer par le hachage (44 cas).
  Validation Mac : 184 tests, auval strict, corpus vert ; les 65
  hachages macos-aarch64 sont identiques aux hachages Linux. Le bless
  sur le Mac décalait les métriques d'un ulp à la relecture du JSON :
  `float_roundtrip` activé et test de relecture exacte ajouté.
- 2026-10-27 — Phase 2, É6 : compresseur. `mastering-dsp::Compressor`
  (feed-forward, crête ou RMS sur fenêtre glissante de 10 ms, genou
  quadratique, smooth branching en dB, lien stéréo, passe-haut de
  sidechain, makeup, mix parallèle ; contourné par défaut et alors
  inerte au bit près). Moteur : paire EQ / compresseur dans l'ordre de
  `chain.order`, changement d'ordre par fondu 5 ms + 5 ms avec
  permutation à l'échantillon près quelle que soit la taille des blocs,
  réduction de gain dans les relevés. Tests : courbe statique à
  ±0,05 dB (crête et RMS), constantes d'attaque et de relâchement
  mesurées à ±5 %, lien 0 / 50 / 100 %, filtre de sidechain, mix 0 % =
  entrée exacte, bypass et changement d'ordre sans clic, blocs 1…4096
  identiques, sans allocation. Corpus : 52 cas compresseur (117 au
  total) ; les 65 cas existants passent sans re-bless ; un genou modifié
  de 0,005 % fait échouer 33 cas. Suivis d'É5 : `sonder-corpus --strict`
  (CI via `SONDER_CORPUS_STRICT`, `validate-macos.sh`) et
  `scripts/mac-import-bundle.sh` (remet `corpus.json` en place avant le
  checkout d'un bundle sur le Mac).
- 2026-10-27 — Phase 2, É7 : limiteur true peak.
  `mastering-dsp::TruePeakLimiter` : lookahead 2 ms, détection 4×
  toujours active (+ 8× en option), minimum glissant et rampe alignés sur
  l'interpolateur du compteur, marge de 0,005 dB, pince finale ; contourné
  par défaut, alors retard pur au bit près. Moteur : limiteur après la
  paire, gain de sortie après lui et plafonné à 0 dB tant qu'il tourne
  (option B), latence constante `round(0,002 · fs)`, chemin sec du bypass
  global retardé, gain de sortie et fondu global calculés à l'entrée puis
  retardés (chaque automation agit sur son échantillon d'entrée),
  réduction de gain dans les relevés. Renderer : `compensate_latency`
  (vrai par défaut). Tests : plafond true peak (compteur 4× d'É3) sur
  signaux piégeux de 44,1 à 192 kHz, en 4× et 8× ; crête d'échantillon ;
  dépassement 16× publié (ADR §3.4) ; latence = retard d'une impulsion ;
  bypass sans clic ; blocs 1…4096 identiques ; sans allocation ; THD+N
  gelés. Corpus : les 117 cas existants passent sans re-bless (hachages
  inchangés), 52 cas limiteur (169 au total), tous sous leur plafond
  mesuré sur le rendu. Suivis d'É6 inclus : flush de l'enveloppe du
  compresseur sous 1e-30, migration v2→v3 qui écarte les clés `comp.*`
  et `limiter.*`, `sonder-corpus` lit `SONDER_CORPUS_STRICT`.
- 2026-10-27 — Phase 2, É8 : adaptateur plugin v3. Aucun changement de
  code moteur ou plugin : les paramètres viennent d'É2 et la latence
  d'É7. Tests du plugin à travers le driver truce :
  - avec EQ, compresseur et limiteur actifs (entrée +9 dB), et des
    automations de bypass, d'ordre, de détection 8×, de plafond et de gain
    de sortie > 0, la sortie égale le rendu hors ligne à ±1e-6, à 44,1 et
    96 kHz, sur la grille comme hors de la grille (planning du chunker) ;
  - la sortie est en retard exactement de la latence annoncée ;
  - la latence est juste dès le premier prepare et suit chaque
    changement de fréquence sur une même instance ;
  - rt-paranoid avec les dynamiques en marche à 96 kHz.
  Le truce-au vendoré n'a pas besoin de patch : il amorce sa latence à
  la création, la relit au reset et la notifie à l'hôte quand elle
  change. Contrôle Logic de 10 minutes
  (`docs/phase2-logic-checklist.md`, `scripts/phase2-validation.sh`) :
  projet de phase 1 rouvert à l'identique, bounce avec le limiteur actif
  comparé au rendu hors ligne (aligné à l'échantillon, sous −90 dBFS) et
  true peak du bounce mesuré au plafond près.

- 2026-10-27 — Phase 2, É9 : maquette de design. Thème
  (`mastering-ui::theme` : couleurs, tailles, espacements, Inter pour les
  libellés, JetBrains Mono pour les valeurs) et maquette 1000 × 620
  (`mastering-ui::mock`) dessinée par egui sur des données inventées :
  en-tête, chaîne, éditeurs EQ, compresseur et limiteur, colonne de
  mesures. Captures à 75, 100 et 200 % dans `docs/design/phase2/`,
  produites par un rendu logiciel des maillages d'egui réservé aux tests
  (`crates/mastering-ui/tests/support/raster.rs`, encodeur `png` déjà
  présent dans le graphe de truce, en dépendance de dev). Rien de branché
  dans le plugin : l'éditeur actuel ne change pas. En attente de l'accord
  de Vincent avant É10.

- É9 (PR A, révision) : maquette refaite dans une direction plus « premium » demandée par Vincent (inspiration FabFilter) : fenêtre 1100 × 660, en-tête aéré, cartes de chaîne, panneau de détail de bande, boutons rotatifs avec cases de valeur, échelle GR unique par graphe, spectre plus discret.

- É9 (PR B) : filtre 8× plus plat. Table équiripple de 64 coefficients par phase (scripts/design-x8-filter.py, Remez 512 coefficients) : ondulation ±0,011 dB jusqu'à 0,47 fs, réjection −78 dB dès 0,53 fs. Le 4× reste identique au bit près, et le limiteur garde une rampe d'attaque séparée pour le 8×. Dépassement analogique (reconstruction idéale par FFT, pire cas sur la matrice fréquences × plafonds × réglages, ADR 0004 §3.4) : jusqu'à environ +1,2 dB en 8× (bruit écrêté, 0,49 fs), contre +2,6 dB en 4×. Le « < +0,16 dB » d'abord publié venait d'un compteur Kaiser 16× qui coupe vers 0,45 fs. Corpus macOS béni par Vincent (hashes identiques à Linux) ; bench Mac 48k/512 : limiteur 4× 101 ns/trame, 8× 196 ns/trame. Six cas 8× du corpus ont été rebénis sur Linux ; il reste à les bénir sur Mac.

- É10a : vraie coque de l'éditeur à 1100 × 660, comme dans la maquette (en-tête, chaîne de cartes, zone d'édition, colonne de mesures).
  - Chaîne : on peut réordonner l'EQ et le compresseur par glisser. Le glisser n'écrit que `chain.order`, en une seule édition hôte. Le bouton d'alimentation d'une carte bascule le bypass de son module.
  - Colonne de mesures : niveaux IN/OUT, gain de sortie (glisser vertical, flèches de ±0,5 dB, double-clic pour 0 dB), loudness M/S/I, LRA, TP max et réinitialisation.
  - Zoom : il est sauvegardé dans l'état du plugin (clé persistante `ui_scale`, hors paramètres) et restauré à l'ouverture. Il est borné à 75–200 %, donc jamais sous la taille minimale du patch resize.
  - Lisibilité : plus aucun texte sous 10 px logiques à 75 % (taille minimale 13,5 pt), vérifié par un test sur les trois pages.
  - Code partagé : les helpers de dessin sont passés dans `paint.rs`, communs à la maquette et à l'éditeur.
  - Compresseur et limiteur : des lignes de réglages simples en attendant leurs panneaux (É10c et É10d).
  - Captures de l'éditeur réel dans `docs/design/phase2/editor/`.
  - Coût d'une frame d'éditeur (Linux, release) : EQ 237 µs, compresseur 109 µs, limiteur 80 µs.
  - Audio inchangé : le corpus strict passe sans re-bless.

- É10b : EQ restylé comme dans la maquette, et suivis de la revue d'É10a.
  - Graphe : grille et libellés des axes hors du tracé, spectre discret, remplissage par bande, courbe totale lumineuse, nœuds avec halo. La grille est tessellée une seule fois (clé : rect du tracé et zoom) ; les remplissages et la courbe aussi, reconstruits seulement quand les bandes, la sélection, le bypass ou le zoom changent. Les gestes du graphe ne changent pas.
  - Pastilles de bandes (clic : sélection ; double-clic : marche/arrêt ; « + » : première bande libre en cloche à 1 kHz) et panneau de détail : icône de forme (clic : marche/arrêt), menus type et pente, boutons Fréquence / Q / Gain avec cases de valeur. Un réglage que le type n'utilise pas est inerte.
  - Contrôles partagés dans `controls.rs` : un glisser = une édition hôte (begin au clic, end au relâchement), molette et double-clic (valeur par défaut) = une édition chacun. Chaque bouton rotatif est tessellé une fois par aspect.
  - Suivis : un zoom NaN ou absent redonne 100 % (le zoom est maintenant écrit avec la version de schéma, donc un état de phase 1 repart à 1,0) ; fermer l'éditeur pendant un glisser termine l'édition ouverte ; « Range » affiche « – » sans signal ; test rt-paranoid avec l'éditeur qui dessine pendant le traitement audio.
  - Coût d'une frame, mesuré en instructions sous callgrind (`scripts/callgrind-editor.sh`, détail dans `docs/perf/e10b-callgrind.md`) : page EQ à 1,22 M instructions par frame contre 1,19 M sur main (1,02×). La première version était à 1,53 M : pastilles sans clip, maillage des courbes à sommets partagés et décimé, un seul halo, boutons rotatifs à 24 segments tessellés ensemble, grille et courbes fusionnées dans un seul maillage qui ouvre sa propre primitive (le tessellateur ne le recopie plus).
  - En-tête du panneau comme dans la maquette (Analyzer Pre + Post, Range ±24 dB), en affichage seul : ces réglages sont fixes pour l'instant.
  - Audio inchangé : le corpus strict passe sans re-bless.

- É10c : panneau du compresseur, comme dans la maquette.
  - Courbe de transfert : `mastering_dsp::compressor::transfer_db`, la fonction du module (courbe statique, makeup, mix parallèle). Un test fait passer un niveau continu dans le compresseur et retrouve la courbe à 0,01 dB près. Le point lumineux suit le niveau d'entrée.
  - Historique de 6 s (entrée, sortie, réduction de gain) : 360 colonnes à 60 par seconde d'horloge UI, quel que soit le rythme des frames, sans allocation, dans `AnalysisReader` (le limiteur s'en servira en É10d).
  - Contrôles : seuil, ratio, knee, attaque, release, makeup, mix ; détection et stereo link dans l'en-tête ; filtre sidechain (marche/arrêt et fréquence).
  - Coût d'une frame : compresseur 119 µs (104 avant), EQ et limiteur inchangés. Corpus strict inchangé.

- É10d : panneau du limiteur, comme dans la maquette. Fin d'É10.
  - Historique de 6 s : niveau de sortie, niveau avant limitation (sortie + réduction de gain, en couleur du module là où il a été rabaissé), plafond en pointillés, réduction de gain pendue au plafond (0 à 12 dB).
  - Contrôles : entrée, plafond, release, auto release, détection 4×/8× (aussi dans l'en-tête). L'infobulle du plafond et de la détection dit ce qui est garanti : un true peak au sens BS.1770 (mesure suréchantillonnée 4×).
  - Lectures : réduction de gain actuelle et maximale sur l'historique, true peak de sortie depuis la dernière remise à zéro.
  - Les anciennes lignes de réglages (`panels.rs`) sont supprimées. La carte du limiteur affiche « −1.0 dBTP » pour ne plus chevaucher « fixed ».
  - Coût d'une frame : limiteur 96 µs (80 avant), EQ et compresseur inchangés. Corpus strict inchangé.

- É11b : A/B et annuler / rétablir de l'éditeur.
  - En-tête comme dans la maquette : A | B, copie vers l'autre emplacement (A→B ou B→A), Undo, Redo (grisés quand vides).
  - A/B : la première bascule vers B part d'une copie de A ; chaque bascule restaure l'autre emplacement au bit près, en un seul geste hôte. Test : résidu d'une sinusoïde autour d'une bascule Init ↔ chaque preset d'usine, au moins 10 fois sous celui d'une bascule sans lissage (marge mesurée : environ 100×).
  - Deux historiques (amendement de l'ADR 0004, point 11) : Logic fait foi pour Cmd+Z ; les boutons de l'éditeur utilisent une pile propre (100 pas) qui n'enregistre que les gestes de l'éditeur et ne remet que les paramètres changés par le geste (l'automation n'est pas touchée).
  - L'en-tête est dessiné dans son propre maillage (clip), ce qui limite le coût des nouveaux boutons. Coût d'une frame sous callgrind : EQ 1,39 M instructions (1,27 M avant), compresseur 1,41 M (1,26 M). Corpus strict inchangé.

- É11c : Cmd+Z et les autres touches reviennent à Logic quand aucun champ texte n'est en saisie (patch 3 de `vendor/truce-egui`, validé par le coordinateur). Avant, truce-egui capturait tout événement clavier. Test de la décision avec l'éditeur réel : éditeur au repos et après des clics → hôte ; nom de preset en saisie → éditeur ; après Échap → hôte. Validé dans Logic le 28/10 (barre d'espace, saisie). Limite connue : Cmd+Z et Cmd+Maj+Z ne remontent pas (chemin `performKeyEquivalent` de baseview) ; suivi non bloquant décidé par le coordinateur.
- É11 validé dans Logic par Vincent le 28/10 : presets d'usine dans le menu de Logic, navigateur et presets utilisateur, A/B sans clic en lecture, Undo / Redo de l'éditeur.

- É12a : outillage de la validation de fin de phase. `scripts/phase2-validation.sh` rend aussi les références des presets d'usine Loud & Modern et Gentle Glue (depuis leurs JSON) et d'une automatisation du bypass du compresseur, et compare les bounces de Logic avec les seuils fixés par le coordinateur : hors ligne au bit près, temps réel sous −120 dBFS, automatisation sous −60 dBFS. Checklist Logic : `docs/phase2-logic-checklist.md`, section 5 (environ 20 minutes).

- É12 : validation de fin de phase 2 dans Logic par Vincent (28/10). Projet de phase 1 rouvert, limiteur, preset hors ligne, preset en temps réel et preset après réouverture : identiques au bit près, latence compensée exactement. Plafond −1,0049 dBTP. Loudness Logic −3,9 LUFS contre −3,85 pour Sonder. 20 instances sans surcharge. Automatisation exacte au point automatisé ; écart de 8 ms au début du bounce, dû au dernier état du plugin gardé par Logic (fondu voulu). Rapport : `docs/validation/phase2-report.md`. Fin de la phase 2.

## Phase 4 (ADR 0006)

- É1 : chaîne généralisée. Schéma de paramètres 4 : `chain.slot1` à `chain.slot6` (ids hôte 4 à 9, non automatisables, cachés) remplacent `chain.order`. Un état venu de l'hôte avec un doublon est normalisé (le premier emplacement l'emporte, les modules manquants à la fin dans l'ordre canonique) ; `apply_changes` refuse un lot qui laisse un doublon ; l'éditeur échange deux emplacements en un seul geste hôte.
  - Migration : un fichier v3 passe ses `chain.order` dans les emplacements (`v3_to_v4`) ; dans Logic, `chain.order` reste déclaré sous l'id 3, caché, et `migrate_loaded_state` le lit une fois pour un projet de schéma 3, puis le remet à 0. Il ne fait plus partie des paramètres du protocole.
  - Le corpus garde ses définitions : la clé `chain.order` de ses cas (états et automatisation) est lue comme la migration la lit. Audio identique au bit près, sans re-bless.
  - Ordre canonique et par défaut : EQ, EQ dynamique, compresseur, multibande, exciter, imager. L'exciter est réordonnable comme les autres (latence nulle, ADR 0006 décision 2) : pas de retard de contrôle ni de file d'événements datée.
  - Limites : l'EQ dynamique, le multibande, l'exciter et l'imager ont déjà un emplacement mais ne sont pas encore construits (le moteur les saute). Changer l'ordre fait le creux de 10 ms même si seuls ces modules bougent. Limite connue de la migration : truce laisse un id absent d'un état chargé à sa valeur courante, on ne peut donc pas savoir si un état de schéma 3 contient l'id 3. Hors d'un chargement, l'id 3 vaut 0 (EQ puis Comp), si bien qu'un tel état retombe sur l'ordre par défaut (testé). La valeur lue serait périmée dans deux cas seulement : un hôte qui écrit lui-même ce paramètre caché, ou deux chargements de schéma 3 avant un bloc audio.
  - Presets d'usine pour les hôtes régénérés (emplacements à la place de l'id 3).
- É2 : M/S par bande dans l'EQ. Champ `eq.bandN.channel` (Stéréo, Mid, Side ; id de champ 6, automatisable : un changement fait un fondu comme un changement de forme). Une bande M/S encode m=(l+r)/2, s=(l−r)/2, filtre l'un des deux, puis décode. Sans bande M/S, l'EQ est identique au bit près.
  - Tests : `eq_ms.rs` (signal mono : Mid égal à Stéréo et Side transparent ; signal en opposition de phase : l'inverse ; une bande Mid ne touche que le mid ; encodage et décodage seuls transparents ; changement de canal sans clic et indépendant de la taille de bloc).
  - Éditeur : courbe du mid pleine, courbe du side en pointillés (violet `SIDE`), lettre M ou S près du nœud et dans la pastille, menu Canal. Bench de frame EQ : 247 µs contre 212 µs sur main (1,5 % d'un cœur à 60 images/s).
  - Corpus : 7 cas ajoutés (état `eq-ms`, 44,1 et 96 kHz, automatisation), hashes Linux bénis ; hashes Mac en É12. Cas existants inchangés.
- É3 : EQ dynamique, 4 bandes (`dyneq.bandN.*`, ids hôte 4000 + 16·n + champ ; `dyneq.bypass` en 4900, l'ADR ne fixait pas l'id de l'en-tête). Par bande : forme (cloche, plateau grave, plateau aigu), fréquence, Q, seuil, ratio, plage signée (−18 à +18 dB), mode (au-dessus ou au-dessous du seuil), attaque, relâchement, canal (stéréo, mid, side). Toutes les bandes sont coupées par défaut.
  - DSP : `y = x + k·(E(x) − x)`, `E` étant la bande de l'EQ statique à la plage complète et `k = (10^(g/20) − 1)/(10^(R/20) − 1)`. Le gain est exact au centre d'une cloche ou sur le plateau d'un plateau, et la bande égale l'EQ statique à pleine plage. Seul `k` suit le signal ; les coefficients ne changent qu'avec la fréquence, le Q ou la plage (lissés). Niveau : RMS (unipolaire, 10 ms) du signal filtré par la détection (passe-bande à la fréquence et au Q de la bande pour une cloche, passe-bas ou passe-haut 12 dB/oct pour un plateau), lié sur gauche et droite. Calculateur de gain du compresseur (genou dur), miroir pour le mode « au-dessous », plafonné à la plage. Changer de forme, de mode ou de canal fait un fondu de la contribution de la bande (10 ms).
  - Tests : bande saturée égale à la bande de l'EQ statique à 0,1 dB (trois formes, coupe et accentuation) ; gain sur sinus en paliers conforme à la courbe à 0,1 dB aux 6 fréquences d'échantillonnage ; attaque et relâchement à ±10 % ; mode au-dessous (expansion et remontée) ; M/S identique au bit près sur la composante non traitée ; balayage du seuil sans discontinuité ; indépendance de la taille de bloc ; bandes coupées ou module contourné identiques au bit près ; aucune allocation.
  - Limite : le relâchement mesuré ajoute la décroissance du détecteur (10 ms pour 4,3 dB de descente jusqu'au seuil, une cinquantaine de millisecondes sur un grand écart). Il est à ±10 % pour les relâchements longs du mastering (1 s et plus), plus long que réglé pour les relâchements courts.
  - Moteur : le module tourne à son emplacement de la chaîne. Les mesures de gain par bande (`DynamicEq::gain_db`) existent côté DSP ; elles rejoignent `MeterFrame` avec le panneau de l'éditeur (É8). Pas de trait `ChainStage` (ADR 0006 §3.2) : le moteur garde l'API typée de l'EQ et du compresseur (`set_band`, `set_bypass`, `snap`). Ces écarts avec l'ADR sont validés par le coordinateur le 28/10.
  - Corpus : 7 cas ajoutés (état `dyneq`, dont 44,1 kHz et une automatisation avec changements de mode, de forme, contournement et réordonnancement), hashes Linux bénis ; aucun cas existant modifié. Presets d'usine régénérés.
- É4 : compresseur multibande, 3 ou 4 bandes. En-tête `mb.*` en 5000 à 5005 (contournement, actif par défaut ; nombre de bandes ; 3 crossovers de 40 Hz à 16 kHz, 120 Hz, 1 kHz et 5 kHz par défaut ; détection crête ou RMS), bandes `mb.bandN.*` en 5100 + 16·n + champ (seuil, ratio, attaque, relâchement, gain de compensation, contournement, solo).
  - DSP : crossovers Linkwitz-Riley 24 dB/oct (`crossover.rs`, partagé avec l'imager en É5). Les bandes basses passent par les passe-tout des crossovers au-dessus, si bien que la somme est un passe-tout plat (0,01 dB, testé aux 6 fréquences). Latence nulle. Crossovers triés, bornés et espacés d'au moins 1/3 d'octave ; leur mouvement est lissé en log. Chaque bande a un compresseur de la phase 2 (lien stéréo total, genou fixe de 6 dB, pas de sidechain). En mode 3 bandes, la bande 3 couvre les bandes 3 et 4 (le troisième crossover reste dans le filtre, la somme reste plate).
  - Changer le nombre de bandes : les compresseurs font leur fondu de contournement (10 ms), le module bascule, réinitialise les compresseurs et les rétablit en fondu. Pas de clic (testé), le résultat ne dépend pas de la taille de bloc. Solo par bande en fondu ; plusieurs solos possibles.
  - Tests : somme plate, réponse impulsionnelle passe-tout, réduction de gain par bande à 1 dB de la courbe statique, balayage des crossovers sans clic, changement de nombre de bandes, solo, contournement identique au bit près, indépendance de la taille de bloc, aucune allocation ; moteur : neutre contourné, actif à son emplacement.
  - Limites : réduction de gain par bande (`gain_reduction_db`) disponible côté DSP, elle rejoint `MeterFrame` avec l'éditeur (É8). Genou non réglable (6 dB). Un sinus près d'un crossover se répartit entre deux bandes, chacune le voit plus bas que son niveau réel.
  - Corpus : 7 cas ajoutés (état `multiband`, 44,1 kHz, automatisation avec crossovers, nombre de bandes, solo, contournement, détection, réordonnancement), hashes Linux bénis ; aucun cas existant modifié. Presets d'usine régénérés.
- É5 : imager stéréo, 4 bandes. Paramètres `imager.*` en 6000 à 6009 : contournement (actif par défaut), 3 crossovers (40 Hz à 16 kHz, 200 Hz, 2 kHz et 6 kHz par défaut, triés et espacés comme ceux du multibande), largeur par bande (0 à 200 %, 100 % par défaut), basses mono (coupé par défaut) et leur fréquence (20 à 300 Hz, 120 Hz).
  - DSP : séparateur 4 bandes du multibande ; dans chaque bande le side `(l − r)/2` est multiplié par la largeur, le mid n'est jamais touché. Basses mono : deux passe-hauts Linkwitz-Riley en cascade (48 dB/oct) sur le side, et les passe-tout correspondants sur le mid (et sur le side quand les basses mono sont coupées), si bien que mid et side gardent la même phase et que l'activation est un simple fondu. Latence nulle. À 100 % sans basses mono, la sortie est l'entrée à travers des passe-tout (plate en amplitude).
  - Tests : 100 % plat à 0,01 dB aux 6 fréquences, 0 % mono, contenu mono (L = R) identique quelle que soit la largeur, largeur appliquée à sa bande seule (+6,02 dB à 200 %, à 0,3 dB près à cause des pentes des crossovers), basses mono : side sous −100 dB à 20 Hz pour 120 Hz et à 0,1 dB près deux octaves au-dessus, aux 6 fréquences ; changements sans clic, contournement identique au bit près, indépendance de la taille de bloc, aucune allocation.
  - Mesures (`MeterFrame`) : corrélation de la sortie (globale et dans les 4 bandes de l'imager, aux crossovers de l'imager même contourné), perte mono `−10·log10((l² + r² + 2lr) / (2·(l² + r²)))`, plafonnée à 60 dB. Moyennes exponentielles de 300 ms, sans retrait de la moyenne comme `mastering-analysis` (écart sous 0,01 sur un signal stable, testé). Le silence se lit corrélation 1, perte 0. Valeurs courantes, pas des maxima.
  - Limite : la perte mono suit la moyenne de 300 ms ; après un passage mono, une opposition de phase complète met environ 1,4 s à atteindre le plafond.
  - Corpus : 7 cas ajoutés (état `imager`, 44,1 kHz, automatisation avec largeurs, basses mono, contournement, réordonnancement), hashes Linux bénis ; aucun cas existant modifié. Presets d'usine régénérés.
- É6 : exciter. Paramètres `exciter.*` en 7000 à 7006 : contournement (actif par défaut), caractère (Tape, Tube, Warm Clip, Hard Clip), drive (0 à 24 dB, 6 par défaut), mix (0 à 100 %, 50), tonalité (passe-haut du chemin saturé, 20 Hz à 8 kHz, 3 kHz), sortie (−12 à +12 dB), suréchantillonnage (1×, 2×, 4× par défaut).
  - DSP : au rythme suréchantillonné, `y = v + mix·HP(sat(v) − v)`, HP Butterworth 12 dB/oct à la tonalité. Sous la tonalité le signal propre est toujours là, au-dessus le saturé le remplace selon le mix ; à mix 0 la sortie est l'entrée passée par le même aller-retour de rééchantillonnage (sec et saturé en phase, pas de peigne, testé). Courbes : Tape `tanh`, Tube `tanh + 0,3·tanh²` (harmoniques paires ; le continu est retiré par le passe-haut), Warm Clip cubique (pente 1, plat à ±1 dès 1,5), Hard Clip. Compensation de niveau : un sinus de crête −12 dBFS garde sa crête (la partie impaire pour Tube). Changer de caractère ou de suréchantillonnage fait un fondu de 10 ms (les deux côtés tournent).
  - Suréchantillonnage : demi-bandes IIR polyphase à passe-tout (conception elliptique de HIIR), 12 passe-tout pour le premier étage (bande passante jusqu'à 20 kHz, réjection > 120 dB à toutes les fréquences d'échantillonnage), 6 pour le second (> 100 dB). Latence nulle : la latence de la chaîne ne change pas (testé). Réponse à mix 0 plate à 0,01 dB jusqu'à 20 kHz aux 6 fréquences.
  - Déphasage publié (mix 0, phase à 1 / 5 / 10 / 20 kHz, modulo 360°) : 44,1 kHz 2× −34° / −175° / −17° / −159°, 4× −47° / 123° / −143° / −67° ; 48 kHz 2× −36° / 177° / −28° / −7°, 4× −47° / 119° / −145° / 106° ; 96 kHz 2× −24° / −119° / 118° / −148°, 4× −30° / −150° / 57° / 88°. Retard de phase à 1 kHz sous 0,15 ms (testé).
  - Mesures : harmoniques H1 à H20 d'un sinus de 1 kHz (−12 dBFS, drive 12 dB, 4×) à 0,3 dB de la courbe statique pour les 4 caractères. Aliasing, sinus de 5 kHz à −12 dBFS, raie non harmonique la plus forte jusqu'à 24 kHz (puis jusqu'à 20 kHz) :
    - drive 12 dB, Tape et Tube : 1× −45 dB (−67 / −55), 2× −97 dB (−160 / −154), 4× −97 dB (−155 / −160) ; Warm Clip et Hard Clip ne saturent pas encore à ce niveau (sous −150 dB).
    - drive 24 dB : Tape 1× −19, 2× −53, 4× −71 dB (jusqu'à 20 kHz −26, −60, −120) ; Tube idem à 1 dB près (4× −115 jusqu'à 20 kHz) ; Warm Clip 1× −17, 2× −46, 4× −67 dB (−71 jusqu'à 20 kHz) ; Hard Clip 1× −16, 2× −38, 4× −54 dB.
    - Le critère du plan (−90 dB en 4×, −70 en 2×) est tenu à drive 12 dB. La raie limite à 2× et 4× tombe à 23 kHz : c'est H5 (25 kHz), dans la bande de transition du premier étage, repliée. Aux drives forts et pour les écrêtages, les harmoniques élevées dépassent 4× : l'aliasing reste mesurable, plus fort pour Hard Clip (limite connue, à arbitrer si un 8× ou des écrêteurs adoucis sont voulus).
  - Tests : contourné identique au bit près, changements sans clic, indépendance de la taille de bloc, aucune allocation ; moteur : neutre contourné, latence inchangée, actif à son emplacement.
  - Corpus : 7 cas ajoutés (état `exciter`, 44,1 kHz, automatisation avec drive, caractère, suréchantillonnage, tonalité, contournement, mix, réordonnancement), hashes Linux bénis ; aucun cas existant modifié. Presets d'usine régénérés.
- É7 : maquette des modules avancés (`mastering-ui/src/mock4.rs`, captures `docs/design/phase4/`), validée par Vincent le 29/10.
- É8 : éditeur, chaîne à 7 cartes et panneau EQ dynamique.
  - Chaîne : les 6 modules de la section dans l'ordre de `chain.slot1..6`, puis le limiteur, séparé par un trait. Un clic sur une carte ouvre son panneau, le point allumé à gauche du nom bascule le contournement du module (une édition). Glisser une carte déplace son module à l'emplacement sous la carte, les modules entre les deux se décalent d'un cran ; seuls les emplacements qui changent sont écrits, dans un seul geste hôte (toutes les éditions ouvertes avant la première valeur). Le limiteur ne bouge pas. Les panneaux multibande, imager et exciter arrivent en É9 et É10 ; d'ici là leur carte (contournement, résumé) fonctionne.
  - Panneau EQ dynamique : par bande, la forme à pleine amplitude (pointillés) et le gain appliqué en direct (rempli), puis la somme des bandes, calculés par `mastering_dsp::dyn_eq_band_response_db` à la fréquence d'échantillonnage du moteur. Poignée à (fréquence, amplitude) : la glisser règle les deux dans un geste, double-clic pour allumer ou éteindre la bande, double-clic dans le vide pour allumer la première bande éteinte à cette fréquence. Pastilles de bandes avec gain en direct, puis allumage, forme, Above / Below, St / Mid / Side et 7 boutons.
  - Mesures : `MeterFrame::dyn_eq_db`, ampleur du gain de chaque bande (maximum depuis la dernière lecture, positif ; le signe est celui de l'amplitude de la bande). L'éditeur l'affiche avec une retombée de 20 dB/s.
  - Coût d'une frame d'éditeur (bench `editor_frame_cost`) : EQ dynamique 130 µs, les autres pages inchangées (la chaîne a son propre clip, sans quoi le maillage principal grossissait et la page compresseur doublait).
  - Tests : clics et contournement des cartes, déplacement par glisser (un geste, emplacements seuls, limiteur fixe), toutes les permutations restent valides ; éditeur ouvert sur les 7 pages pendant le traitement audio sans allocation ni verrou côté audio. Corpus inchangé (204 cas).
- É9 : panneaux multibande et imager.
  - Multibande : bandes teintées sur le spectre de sortie, réduction de gain de chaque bande suspendue en haut (0 à 12 dB), seuil de chaque bande en pointillés sur l'échelle du spectre, crossovers en poignées à glisser (un geste hôte par crossover ; affichés à leur valeur appliquée, espacée). En-tête : 3 / 4 bandes, détection. Une colonne par bande : solo, contournement, seuil, ratio, attaque, relâchement, compensation ; la quatrième est grisée en mode 3 bandes.
  - Imager : largeur de chaque bande en barre (0 à 200 %), zone des basses mono hachurée, corrélation de chaque bande au pied de sa barre, crossovers à glisser comme ceux du multibande ; vectorscope des 1024 derniers échantillons de sortie (mid vers le haut, side en travers), barre de corrélation, perte en mono. Boutons de largeur, interrupteur des basses mono et leur fréquence.
  - Mesures : `MeterFrame::mb_gr_db` (réduction de gain par bande, maximum depuis la dernière lecture). L'éditeur affiche aussi la corrélation et la perte mono publiées en É5, et `AnalysisView::scope` donne les derniers échantillons de sortie au vectorscope.
  - Coût d'une frame d'éditeur : imager 141 µs, multibande 300 µs (surtout la tessellation des 20 boîtes de valeur et des 4 colonnes ; 1,8 % d'un cœur à 60 images/s).
  - Tests : glisser un crossover (un geste, son seul paramètre), sélecteur 3 / 4 bandes, solo et contournement de bande, basses mono, bouton de largeur, bords des bandes, points du vectorscope ; éditeur ouvert sur les 7 pages pendant l'audio sans allocation. Corpus inchangé (204 cas).
- É10 : panneau exciter. Courbe de transfert du caractère au drive courant (`mastering_dsp::exciter::curve` et sa compensation de niveau), spectre avant / après la chaîne avec la tonalité en poignée à glisser (zone du chemin saturé teintée au-dessus), caractère Tape / Tube / Warm / Hard avec une ligne d'explication, drive, tonalité, mix, sortie, suréchantillonnage 1× / 2× / 4×. Coût d'une frame : 196 µs. Tests : sélecteurs et poignée de tonalité (un geste), courbe symétrique et saturante. Corpus inchangé (204 cas).
- É11 : analyse de référence et agent.
  - `mastering_analysis::compare_reference(source, refs)` : écarts référence − source, une ou plusieurs références. Niveaux bruts (intégré, LRA, PLR, facteur de crête, true peak) ; à loudness égale (chaque référence ramenée au loudness intégré de la source) : spectre 1/6 d'octave, 5 bandes ; stéréo (corrélation globale et par bande, side / mid, perte mono) ; sections (la plus forte et la plus faible, relatives au loudness intégré de chaque fichier). Avec plusieurs références : moyenne et écart max − min (un écart large dit qu'elles divergent).
  - Agent : l'outil MCP `analyze_reference` (champs `path` et/ou `paths`) compare la source entière, journalise l'événement `reference` et donne des observations (`reference_band` au-delà de 3 dB si les références s'accordent à 4 dB près, `reference_crest`, `reference_plr` au-delà de 3 dB, `reference_low_correlation` au-delà de 0,2). Nouvelle observation sur un fichier seul : `sibilance` (5 à 9 kHz plus de 2 dB au-dessus de 2 à 4,5 kHz en puissances de bande) ; les observations de corrélation et de mono renvoient à l'imager. `sonder-guide` décrit la chaîne complète, la règle « une référence n'est pas une cible » (les écarts servent à poser des questions, pas à copier une courbe) et quand recourir aux modules avancés.
  - `sonder-measure IN.wav --reference REF.wav [--reference …]` imprime la comparaison en JSON.
  - Presets d'usine : De-ess & Tame (EQ dynamique, sibilance et bas-médiums), Wide & Solid (imager, basses mono sous 120 Hz), Multiband Sheen (multibande 3 bandes et exciter Tape à 20 %), plafond −1 dBTP.
  - Tests : référence = source → écarts nuls ; source +6 dB → écarts spectraux nuls après égalisation ; moyenne et écart sur deux références ; scénario MCP stdio (outil listé, appel sans référence refusé, deux références) ; `sonder-measure --reference` ; chaque preset d'usine rendu par `sonder-render`, les nouveaux sous −1 dBFS et utilisant un module avancé ; presets relus par l'éditeur et générés pour les hôtes.
- É12 : validation Mac et rapport `docs/validation/phase4-report.md` (projet de phase 3 rouvert bit-exact dans Logic, preset agent tous modules bit-exact, auval strict, 20 instances, hashes macOS des 35 nouveaux cas). Phase 4 terminée.

## 2026-10-29 — Phase 5 É1 : faisabilité de la passerelle (Mac, Logic)
- AU de test (`--features bridge-spike`, commit 0a3bccd), auval OK. Projet Sondar_Test_IA_Master2 rouvert dans Logic.
- Socket Unix créé dans le vrai dossier `~/Library/Application Support/DuckDSP/Sonder/bridge/` (pas de redirection de sandbox, rien sous `~/Library/Containers`), et `nc -U` reçoit la réponse.
- Le processus qui ouvre le socket est **AUHostingServiceXPC_arrow** (Logic charge l'AU hors de son processus), pas Logic. Conséquence : plusieurs instances partagent un pid, donc la passerelle nomme les sockets par identifiant d'instance, pas par pid.
- Décision (ADR 0007 §4 point 4) : **transport par socket Unix retenu** ; le repli par fichiers JSON est abandonné.
- 2026-11-05 — Phase 6 (stabilisation) : VST3 macOS validée par pluginval
  en CI (PR #97), VST3 Windows en CI avec tests, pluginval et installateur
  (PR #98), test de robustesse du moteur (PR #99), version 1.0.0. Rapport :
  `docs/validation/phase6-report.md`.
