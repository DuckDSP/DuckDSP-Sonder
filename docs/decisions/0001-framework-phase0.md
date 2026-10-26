# ADR 0001 : framework de plugin (phase 0)

Statut : **accepté le 2026-10-26 par Vincent** : Truce 6.3.0 retenu. auval validé sur Mac, checklist Logic OK sauf redimensionnement, reporté en phase 1.
Date : 2026-10-26. Contexte : cahier des charges v1.0, §2.2 et §12.

## 1. Ce qui a été vérifié (sources lues, pas seulement les README)

| Candidat | Version / activité | AUv2 réel | GUI | Licence | Verdict |
|---|---|---|---|---|---|
| **Truce** | 6.3.0 (crates.io, 18/07/2026). Projet créé en mars 2026, ~1 700 commits, 1 mainteneur principal. v1.0 → v6.0 entre le 26/06 et le 10/07/2026. | Oui : shim C de 2 200 lignes (`truce-au/shim/au_v2_shim.c`) qui gère ClassInfo (état), ParameterList/Info, BypassEffect, Latency, TailTime, CocoaUI, AUEventListenerNotify (gestes d'automatisation). Commande `cargo truce validate --auval`. | egui, iced, Slint, Vizia, rendu CPU/GPU intégré | MIT/Apache-2.0 + « Truce Framework Rider » (restriction seulement pour revendre truce comme framework). Sans effet pour un plugin. | **Candidat principal** |
| nice-plug (ex « NIH-plug » BillyDM, Codeberg) | actif (commit 18/10/2026), « expérimental », « tests limités sur macOS » | **Non** : CLAP et VST3 seulement | egui, iced, Vizia | ISC | Possible seulement via clap-wrapper (voir B) |
| Logic-NIH-plug | 25 commits en 6 mois, un auteur | **Non fonctionnel** : `src/wrapper/au/wrapper.rs` contient `TODO: call plugin.process()`, latence et tail non implémentés | — | ISC | **Écarté** |
| NIH-plug amont (robbert-vdh) | mode maintenance | Non | — | ISC (VST3 : GPLv3 via vst3-sys) | Écarté |
| clap-wrapper (free-audio) | v0.17, actif (20/10/2026) | Oui, CLAP → AUv2 via l'AudioUnitSDK d'Apple | — | MIT + Apache-2.0 | Option B avec nice-plug |
| iPlug2 (C++) | actif, Cockos contribue (210 commits / 6 mois) | Oui, mature | IGraphics, WebView, SwiftUI | zlib-like | Repli C++ |
| JUCE 9 (C++) | 9.0.4 | Oui, référence du marché | JUCE GUI | AGPLv3 ou licence commerciale | Repli C++, coût de licence à vérifier |

## 2. Constats issus du prototype (vérifiés par tests, Linux x86_64)

1. Le workspace compile avec truce 6.3.0 (CLAP + VST3 sous Linux ; AUv2 exige macOS).
2. Les 26 tests passent, dont : absence d'allocation dans `process` et dans la glue CLAP/VST3 (`rt-paranoid` ; contrôle négatif fait : une allocation volontaire fait échouer les 3 tests), aller-retour d'état, état corrompu sans crash, ouverture/fermeture de l'éditeur 20 fois (instanciation, pas d'affichage réel).
3. **Équivalence plugin / DSP hors ligne** : la sortie du plugin via truce est identique à ±1e-6 au DSP appelé directement, pour des blocs de 64 à 4 096 échantillons.
4. Écarts entre documentation et code de truce, trouvés en lisant les sources :
   - `truce-driver` : `Script::set_param` est documenté « normalized » mais la valeur est appliquée en valeur plaine (`set_plain`).
   - `truce-core/chunked_process.rs` : en AU, les événements de paramètre arrivent tous à l'offset 0 (« AU until ramp decoding lands ») : l'automatisation AU est appliquée au début de chaque bloc, pas à l'échantillon près. Le lissage dans notre DSP évite les clics, mais l'alignement temporel dépend de la taille de buffer.
   - Le trait `Params` est scellé : les paramètres doivent être déclarés via la macro `derive`. Notre registre `mastering-protocol` reste la source de vérité, et un test vérifie que la déclaration truce lui correspond (id, nom, plage, défaut, drapeau bypass).

## 3. Risques

| Risque | Gravité | Mesure |
|---|---|---|
| Truce : mainteneur unique, API instable (6 versions majeures en 3 semaines) | Élevée | Version épinglée `=6.3.0` ; DSP, protocole et moteur sans dépendance à truce ; l'adaptateur est la seule couche à réécrire en cas de changement |
| Licence truce modifiée en mai 2026 (ajout du Rider) | Moyenne | Licence relue, compatible pour un plugin ; à revérifier à chaque mise à jour |
| Automatisation AU alignée sur les blocs | Moyenne | À mesurer dans Logic (test 7 de la checklist) ; sinon contribution amont ou option B |
| AUv2 : pas de redimensionnement par l'hôte (vue figée par truce, constaté dans Logic le 26/10) | Moyenne (exigence §2.3) | Redimensionnement piloté par le plugin (poignée / zoom via `request_resize`) à prototyper et vérifier dans Logic en phase 1 ; sinon patch amont de truce ou AUv3 |
| Logic Pro : checklist faite le 26/10, tout OK sauf redimensionnement | — | `docs/phase0-logic-checklist.md` (auval -strict déjà réussi, 5/5) |

## 4. Décision

- **Truce 6.3.0 est retenu pour l'adaptateur AUv2** (auval strict 5/5, checklist Logic OK sauf redimensionnement). Le redimensionnement AUv2 est un chantier de phase 1 : redimensionnement piloté par le plugin (zoom + poignée, branche `phase1/egui-resize`, à vérifier dans Logic).
- Si le redimensionnement piloté par le plugin échoue en phase 1 : patch amont de truce, sinon **option B** = nice-plug (CLAP) + clap-wrapper (AUv2), même DSP, même protocole. Repli C++ (iPlug2 puis JUCE) seulement si A et B échouent.
- **AUv2 d'abord**, AUv3 plus tard (Logic charge très bien les AUv2, l'AUv3 impose une app conteneur et un sandbox).
- **Rust stable 1.97.0**, toolchain épinglée, édition 2024. Build par Cargo + `cargo-truce` (pas de CMake : il n'est utile qu'avec l'option C++ ou clap-wrapper).
- GUI : le prototype utilise le rendu intégré de truce ; le choix egui / iced / Slint se fera en phase 1 (les trois ont un backend truce).

## 5. Critères de sélection finale

1. `auval -strict` réussi, 5 passes consécutives. **Fait (26/10, Mac de Vincent).**
2. Les 14 tests de `docs/phase0-logic-checklist.md` OK, sans crash.
3. Bounce offline Logic = bounce temps réel (null test).
4. Aucune allocation dans le callback audio. **Fait** (Linux + Mac, glue CLAP/VST3/AU).
5. Restauration de projet exacte.
