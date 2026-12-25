# Unfinished work

- P0 CORE-INTEGRATION-010: inventory active Rust modules versus reference sources; integrate canonical storage and ingestion without losing behavior.
- P1: audit old doc/docs references after relocation.
- P1: unify configuration defaults and add management settings without exposing secrets.
- P1: map cognition, learning, memory, resource governance and benchmarks; implementation status unknown until audited.
- P1: investigate unused dependencies and methods; do not remove without dependency audit.

CORE-BUILD-005 build and test acceptance passed per CORE-VALIDATION-009; live health probes passed.

- P1: production static deployment remains separate.

- P0 CORE-CHAT-012: compile new dependencies, run chat tests, configure local model and validate real response. Add conversation history, KB grounding and settings UI before production use.

- P0 CORE-GGUF-013: install compatible llama-server, compile, verify inventory and inference. Web model switching, settings and lifecycle supervision pending.

- P0 GGUF follow-up: verify browser chat, restrict runtime authentication/CORS, record Cargo.lock update; model token metadata warning noted.

- CORE-CHAT-014: verify standalone chat on desktop/mobile; session display history is not model context. Live active model identity, streaming, settings and runtime security pending.

- P0: connect Rust lifecycle supervision and general settings to Model Control; then integrate Rust ingestion, MySQL registry and FAISS for Knowledge Base. No fake vectorization or runtime state.

- P0: validate supervisor, authenticated inference, process shutdown and settings; persistent settings, crash recovery, telemetry, CORS restriction and ingestion pending.

- P0 CORE-RULE-004: migrate Django session conversation history to Rust-owned user-isolated storage. Verify settings overwrite on Windows, telemetry, authenticated lifecycle; token throughput and crash recovery pending.

- CORE-MODEL-018: validate MySQL user isolation and locking, throughput field compatibility, context budgeting, old Django session migration, runtime crash recovery and CORS. History display only; no multi-turn inference yet.

- P0 CORE-RULE-005: knowledge sovereignty and fail-closed answer gate. Full dependency audit, ingestion, retrieval/provenance, verification, then experiments and deputy promotion. No unverified model answer release.

- P0 CORE-KB-020: resolve missing model_evolution dependency and audit kernel/deputy/retrieval contracts before canonical Mysql/Pipeline activation. Verify extraction and chunking tests; no duplicate schema.

- P0 CORE-KB-021: compile integrated dependency group; resolve transitive errors before enabling canonical schema/ingestion. Training remains disabled.

- P0: audit and migrate deputy-labelled Rust modules and interfaces to core learning; preserve database identifiers until verified migration, integrate inactive capabilities and compile.

- CORE-IDENTITY-023: verify all-target compilation and remaining legacy identifiers; no destructive database migration.

- P0 CORE-KB-024: verify integrated Rust compilation before schema initialization or ingestion. Implement canonical KB control and evidence release gate before autonomous experiments.

- Map CORE-ARCH-025 duties to source, tests and runtime readiness; prioritize KB ingestion, provenance, strict grounding, then governed graph/experience/skill cycles and evolution.

- CORE-KB-026: restore equivalent transport authentication/locality/malformed-request tests when governed learning endpoint is implemented; historical HTTP contract archived. Recheck all targets.

Owner validation at 88c1b4d: cargo check --all-targets exit 0, finished in 7.99s; lib test reported 5 warnings (1 duplicate). Test execution and runtime KB integration remain pending.

- CORE-KB-027: backup/review existing schema before explicit initialization; validate registry; integrate persistent Rust ingestion and evidence gate. Do not auto-run migrations.

- CORE-KB-028: validate upload and schema, reconcile orphan originals, bound document decompression, integrate persistent ingestion worker and real embedding runtime; expose validated upload limits in settings.

- CORE-KB-029: validate worker, isolate PDF parser, reconcile failed partial artifacts, enforce indexed-only retrieval and cross-process consistency before answer release; add model embedding and settings UI.

- CORE-KB-030: validate live fixtures with indexed_at and embedding metadata; complete cross-process cache invalidation, atomic publication, PDF isolation, semantic embeddings and settings UI before grounded release.

- CORE-ARCH-030: run all-target check and isolated revision test; cross-process read fence through hydration and atomic disk publication still pending.
