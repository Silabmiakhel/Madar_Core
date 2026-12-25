# CORE-KB-AUDIT-019 — Initial source inventory

Baseline: b98d9792eb3ee8125ea434e85a80d3af3a2c6901

Inspected src tree, lib.rs, kernel/mod.rs, kernel/evidence/mod.rs, and source excerpts/symbols of pipeline.rs, embedding.rs, retrieval/mod.rs, output_validation.rs, deputy/mod.rs, benchmark_manager.rs. This is initial triage, not full dependency or correctness audit.

| Component | Observed | Integration requirement |
|---|---|---|
| pipeline | 711 lines; settings, worker, MySQL/FAISS imports | audit schema, lifecycle, deletion, embedding callback |
| embedding | BLAKE2b feature hashing and model callback | hash baseline is not semantic embedding; validate multilingual retrieval |
| retrieval | bounded query, hybrid retrievers, deterministic RRF | audit MySQL and FAISS contracts |
| kernel | task observation, routing, scheduler, evidence | activate only after dependency tests |
| evidence | identity, numeric graph, snapshots, experiments, skills; several modules test-only | preserve test-only boundaries; verify provenance and persistence |
| deputy | training disabled; trusted caller approval hooks | implement actual authorization and validation before promotion |
| output_validation | citation gate and verifier | missing crate::http dependency; adapt transport; semantic verdict not proof |
| benchmark_manager | subprocess benchmark registry, MySQL dependency | validate persistence and isolation |

None of these top-level modules are exported by current lib.rs. Some submodules may be compiled in standalone benchmark binaries. Current chat path bypasses KB verification. No code activation or tests in this audit.

Next: full dependency audit of document/chunking/embedding/mysql/pipeline; canonical resource ingestion; candidate retrieval and provenance; fail-closed answer gate; controlled experiments and deputy experience promotion. No raw model output as authoritative answer.
