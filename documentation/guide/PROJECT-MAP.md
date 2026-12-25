# Project map

- model_core/Cargo.toml: Rust package and dependencies.
- model_core/src/lib.rs: currently observed exports faiss, json, fast_aq_snapshot.
- model_core/src/bin/core_control.rs: local health CLI.
- model_core/src/mysql.rs: canonical storage source; full integration not verified.
- model_core/src/pipeline.rs: ingestion source; full integration not verified.
- model_core/vendor/faiss-sys/build.rs: native FAISS/OpenBLAS build.
- web/config/: Django settings, dashboard, health bridge, routes and tests.
- .env.example: shared local configuration template; actual .env is private.
- migration/: reference material; not established as active runtime.
- experiments/: experimental material; inventory pending.
- documentation/: architecture, rules, algorithms, functions, formulas, technologies, database, benchmarks, audits, development and guide.

web/users/: user management app; built-in auth models and admin, permission-gated landing page.

web/chat/ diagnostic web chat; model_core/src/chat.rs local model transport.

models/ local ignored GGUF weights; runtime/ local llama-server binaries; model_core/src/model_registry.rs inventory and launch.

CORE-CHAT-014: standalone /chat/ root landing; chat template and local static CSS/JS under web/chat/.

CORE-WORKSPACE-015: shared chat/base.html, web/knowledge/ and web/model_control/ standalone apps.

CORE-MODEL-016: model_supervisor.rs owns child process; web/model_control/bridge.py uses Rust CLI control protocol.

CORE-MODEL-017: model_settings.rs owns state/model-settings.json; sysinfo process telemetry in supervisor.

CORE-MODEL-018: conversation.rs owns MySQL conversation turns; chat.rs extracts optional runtime throughput.

CORE-KB-AUDIT-019: initial scientific module inventory in documentation/audits/CORE-KB-AUDIT-019.md.

CORE-KB-020: document, chunking, embedding exported by lib.rs; pipeline/mysql still inactive.

CORE-KB-021: restored model_evolution from migration reference; kernel/deputy/retrieval/mysql/pipeline declared in lib.rs.

CORE-IDENTITY-022: deputy/ is a legacy name for internal core learning capabilities, not a separate identity.

CORE-IDENTITY-023: active core_learning/ replaces deputy/; legacy database names retained.

CORE-ARCH-025: unified 13 operational/scientific responsibility groups; former Deputy capabilities belong to core_learning and other appropriate Core subsystems.

CORE-KB-027: core_control kb-list and explicit kb-init --confirm; web/knowledge/bridge.py read-only canonical registry.

CORE-KB-028: kb_ingestion.rs and kb-upload CLI register original resources; Django relays bytes.

CORE-KB-029: kb_worker.rs foreground baseline ingestion, existing pipeline/document reused.

CORE-ARCH-030: mysql.rs transaction revision -> pipeline.rs resident FAISS invalidation.
