# Current verified status

CORE-VALIDATION-009: owner report confirms Rust release build exit 0 and cargo test exit 0; 42 passing test executions (some graph tests repeated across targets), zero failures. FAISS 7, evidence graph 5, identity 4, Fast AQ 1, graph compare 23, Moka 2. OpenBLAS installation confirmed. Django 5.2.20 confirmed in venv; explicit venv Python check passed and all 8 config/users tests passed in 2.930s using MySQL test database. Owner screenshot confirms authenticated dashboard reports MySQL Available, FAISS Available, Rust bridge Responding. This validates health probes, not full ingestion or inference.

CORE-STATIC-011: owner screenshot shows unstyled admin; static serving under DEBUG=False suspected. Local opt-in debug setting implemented; browser verification passed.

CORE-CHAT-012 implemented, not compiled or tested; local Ollama and model tag not confirmed.

CORE-GGUF-013 implemented, compile and actual inference pending; owner placed GGUF files, runtime installation not confirmed.

Owner report: CORE-GGUF-013 release build succeeded in 89s; inventory lists two GGUF files (1,471,805,856 and 2,889,514,080 bytes). Qwen3-1.7B loaded successfully, 4 threads, 2048 context, one slot, loopback 18081. Actual chat response not yet verified. Runtime warns no API key and permissive CORS.

CORE-CHAT-014 standalone responsive chat implemented; browser and tests pending.

CORE-WORKSPACE-015 navigation and tabs implemented; Rust inventory displayed; resource ingestion and lifecycle controls explicitly disabled pending integration. Tests and browser verification pending.

CORE-MODEL-016 implemented, uncompiled and untested. Supervisor token and launch required; settings session-only.

CORE-MODEL-017 implemented durable settings and process RAM/CPU sampling; compile and local verification pending.

CORE-MODEL-018 implemented; compilation, MySQL schema and real throughput verification pending.

CORE-KB-AUDIT-019 initial source triage completed; scientific modules not integrated; current chat diagnostic only.

CORE-KB-020 independent ingestion primitives activated in source; compilation pending.

CORE-KB-021 source restoration and module declarations committed; build compatibility not verified.

CORE-IDENTITY-023 physical module move committed; compilation pending.

CORE-KB-026: owner check exit 101, 9 test compile errors; targeted fixes committed, recheck pending.

Owner validation at 88c1b4d: cargo check --all-targets exit 0, finished in 7.99s; lib test reported 5 warnings (1 duplicate). Test execution and runtime KB integration remain pending.

CORE-KB-027: registry bridge implemented; schema initialization not executed; compile and runtime verification pending.

CORE-KB-028: upload registration implemented; compile/runtime pending; no extraction/indexing yet.

CORE-KB-029: baseline worker implemented, not compiled or run; PDF and semantic embedding pending.

CORE-KB-030: first integrity increment committed; compile/test pending.

CORE-KB-030 revision: implementation and isolated live test committed; execution pending.

## CORE-WEB-031 | 2026-12-26
Home and staff login, Chat, Knowledge and Model Control available outside admin. Local launcher starts supervisor, worker and Django. Initialized Rust KB schema in configured MySQL. Token kept in ignored .env. See README for setup.
Django check and 17 tests passed. Release Rust suite passed with isolated MySQL plus two explicit live revision/embedding tests. Earlier CORE-KB-030 logs predate this run. TXT smoke test covered ingestion, FAISS verification, disable/enable and cited Qwen 1.7B answer. Live health returned MySQL and FAISS true. Pending broader retrieval evaluation, OCR and GPU validation.

### CORE-WEB-031 — Chat workspace layout follow-up (2026-12-26)
New chat moved to the chat header; local model inventory moved from sidebar to a composer dropdown with explicit Load / Switch. Uses existing shared, single-model supervisor; switching unloads the old model before loading the selected inventory entry. Draft and knowledge checkbox are retained on model actions. Sending with a selected model requires that model to be ready at the status check; this does not provide atomic per-request model isolation across concurrent staff sessions. The existing New chat action clears the current user's diagnostic history. Global navigation and Rust core remain unchanged. Added Django regression cases; live Windows runtime and browser verification pending.
