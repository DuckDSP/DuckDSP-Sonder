# Architecture et interfaces (proposition initiale, phase 0 — voir les ADR pour l’état actuel)

Seuls `mastering-protocol`, `mastering-dsp` et `mastering-plugin` existent
aujourd'hui. Les autres crates sont des interfaces à valider avant
délégation ; aucune n'est implémentée avant la décision de framework.

```
mastering-protocol   (aucune dépendance)
      ▲         ▲            ▲              ▲
mastering-dsp   mastering-analysis          │
      ▲                ▲                    │
mastering-engine ──────┘                    │
   ▲        ▲          ▲                    │
plugin   renderer    agent (MCP) ───────────┘
   ▲
  ui (ne voit que protocol + snapshots de mesures)
```

Règles : le DSP n'importe ni framework, ni GUI, ni I/O. Seul
`mastering-plugin` dépend de truce. L'agent ne parle jamais au thread audio.

## mastering-protocol (existe)
- `ParamSpec { key, host_id, name, module, unit, kind, smoothing_ms, description }`
- `ALL_PARAMS`, `PARAM_SCHEMA_VERSION`, `find_by_key`, `find_by_host_id`.
- `key` (texte) et `host_id` (u32) sont stables à vie ; toute évolution
  passe par une migration d'état versionnée.
- À ajouter en phase 1 : sérialisation (serde) des états et presets,
  schémas JSON pour l'agent.

## mastering-dsp (existe)
```rust
pub trait StereoProcessor: Send {
    fn prepare(&mut self, sample_rate: f64, max_block_size: usize); // peut allouer
    fn reset(&mut self);                                            // temps réel
    fn latency_samples(&self) -> u32 { 0 }
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);     // temps réel
}
```
Contrats : sortie indépendante de la taille de bloc (testé), aucune
allocation, NaN/Inf neutralisés, lissage interne par échantillon.

## mastering-engine (à faire, phase 1)
- `Chain` : liste ordonnée de modules préalloués, ordre modifiable hors
  thread audio, bypass par module avec latence constante.
- `EngineState` : valeurs de tous les paramètres + ordre de la chaîne,
  versionné. Publié vers le thread audio par échange atomique de
  snapshot (pas de mutex).
- `apply(&EngineState)` est la seule porte d'entrée pour le plugin, le
  rendu hors ligne et l'agent.

## mastering-analysis (phase 2, ADR 0004)
- En place (É3) : `LoudnessMeter` (pondération K, LUFS M/S/I, LRA
  EBU Tech 3342, histogrammes préalloués), `PeakMeter` (crête, true peak
  4× de BS.1770-4 annexe 2 via `mastering_dsp::TruePeakDetector`,
  écrêtages, RMS), `Report` / `measure` (rapport hors ligne, mêmes
  mesureurs). Streaming, aucune allocation après `new`. Corrélation et
  spectre : É4.
- Côté plugin (ADR 0004) : les mesures (LUFS, true peak, réductions de
  gain) tournent dans le thread audio, sans allocation, avec le même code
  que le rendu hors ligne ; le thread audio publie relevés et échantillons
  par des atomiques (champ `#[skip]` de truce, anneau qui écrase le plus
  ancien) et le spectre (FFT) est calculé dans le thread de l'interface.

## mastering-renderer (à faire, phase 1)
- `render(input_wav, &EngineState, block_size) -> output_wav`, avec
  `ScopedFlushToZero`. Test d'équivalence avec le plugin (déjà en place
  pour le gain).
- `sonder-measure IN.wav [--json]` et `sonder-render --report` : rapport
  de mesures de `mastering-analysis`.

## mastering-agent (phase 3)
- Serveur MCP local ; ne parle qu'à engine + renderer + analysis
  (mode A, hors ligne). Le mode B (passerelle vers Logic) est hors périmètre
  jusqu'à la phase 5.
