# FAST-AQ-V2 — Architecture and API contract
Status: approved design; implementation pending. Scope: Rust core, MySQL canonical storage, derived FAISS index; Django is authenticated UI/proxy only.

## 1. Additive database migration
Preserve the existing fast_aq_entries table, IDs, question, answer, language, status, evidence_json, approval metadata and timestamps. Preserve fast_aq_vectors and fast_aq_duplicate_keys. Never DROP, TRUNCATE or replace existing rows during migration.

| New column | MySQL type | Legacy default |
|---|---|---|
| category | VARCHAR(255) NULL | NULL (uncategorized) |
| keywords | JSON NULL | NULL (empty list) |
| source_reference | TEXT NULL | NULL (unverified) |
| alt_questions | JSON NULL | NULL (empty list) |
| is_active | BOOLEAN NOT NULL DEFAULT FALSE | FALSE |
| revision | BIGINT UNSIGNED NOT NULL DEFAULT 0 | 0 (legacy/unindexed) |

New entries require nonempty question, answer and category; language is explicit; keywords and alt_questions are arrays of strings, source_reference optional. Rust validates sizes, types and identifiers. Existing approval/evidence rules remain independent of activation: activation must not imply scientific approval. Legacy rows are retained and may be enabled only after review and successful vectorization. This conservative default avoids publishing unreviewed historical content.

Use serialized, idempotent migration with information_schema checks for each column; MySQL DDL implicitly commits, so resume safely after partial migration and verify schema before serving. Backfill vectors without changing historical text. Existing vector cache is not an authoritative per-entry registry: add an entry-linked vector store (entry ID, entry revision, model/version, dimension, vector bytes, content fingerprint) with referential integrity; preserve old cache until compatibility is verified. Derive vector status from validated matching records (pending/ready/error); do not label legacy vectors ready without verification.

## 2. Rust API contract (proposed protocol 1)
Local bounded JSON request/response over core_control fast-aq stdin/stdout; no public unauthenticated endpoint. Django authenticates and authorizes administrative mutations, enforces CSRF and proxies requests; Rust validates payload and performs all persistence, embedding, ranking and revision logic.

| action | request fields besides action | result |
|---|---|---|
| create | entry: question, answer, category, language, optional keywords, source_reference, alt_questions | entry, knowledge_revision |
| list | optional cursor, limit, category, is_active | entries (including vector status), next_cursor, knowledge_revision |
| update | id, expected_revision, entry (full editable fields) | entry, knowledge_revision |
| set_active | id, expected_revision, is_active | entry, knowledge_revision |
| delete | id, expected_revision, confirm_id (must equal id) | deleted_id, knowledge_revision |
| vectors | optional cursor, limit, entry_id | vector metadata, next_cursor, knowledge_revision |
| search | query, optional category, limit | ranked hits, knowledge_revision |

All responses contain protocol: 1; successful responses contain status: ok; failures contain stable error codes (invalid_request, not_found, revision_conflict, duplicate_entry, embedding_failed, database_unavailable, index_unavailable). No raw database errors or secrets. List pagination uses stable ID order and bounded limits. Search returns entry ID/revision, question, answer, category, source/evidence metadata and score. Use parameterized SQL; preserve duplicate-key consistency transactionally, including historical duplicates. Reject stale expected_revision.

## 3. Immediate vectors and durable revision
Reuse Mysql::knowledge_revision() and knowledge_settings key kb.revision as the single durable revision authority; no parallel counter. Each successful state-changing create/update/set_active/delete increments kb.revision exactly once in the same InnoDB transaction as the entry and canonical vector changes, using the existing locked revision mechanism. Assign the resulting revision to changed surviving entries. No-op or failed mutations do not increment it. Reject overflow. Serialize competing writers and verify expected_revision under lock.

Rust computes embeddings synchronously before committing create/update (and activation if necessary); validate finite nonzero vectors, dimension, model identity and content fingerprint. Embed question, alternative questions and answer/context using explicitly versioned representation; never claim local hash embeddings are semantic model embeddings. Persist vector bytes atomically with the entry; on failure roll back. Deactivation excludes vectors from retrieval immediately; deletion removes the entry-linked vectors and reconciles duplicate keys atomically. Keep disabled vectors only if revision-consistent and excluded from search.

After commit invalidate local exact/semantic/vector caches immediately and rebuild/publish immutable FAISS snapshots tagged with durable revision and embedding identity. Across processes, check kb.revision before reuse and again before returning hydrated hits; use a consistent database read snapshot or revision fence and retry/reject if changed. Never serve stale snapshots after a committed mutation, including if rebuild fails; rebuild from canonical MySQL or return index_unavailable. A failed derived-index publication must not be reported as a rolled-back committed mutation. Restart recovery validates revision, membership, dimensions and fingerprints before reuse.

## 4. Complete search and evidence policy
Evaluate all eligible active, revision-consistent entries (exact full scan or equivalent exhaustive FAISS flat search); never stop at first match or restrict candidate evaluation to two hits. Rank direct answers and related topics, then return a bounded relevant subset; exclude inactive, deleted, stale and scientifically ineligible evidence. Validate thresholds on multilingual benchmarks. When a supported direct answer exists, target conceptual evidence contribution 80% Fast A&Q and 20% Knowledge Base; otherwise use Knowledge Base. This is not a character/token quota and cannot override evidence quality, conflicts or abstention rules. Cite traceable sources; unsupported claims must not be promoted to verified evidence.

## 5. Acceptance and scope
Later implementation must test migration preservation/idempotence, CRUD validation, stale writes, duplicate consistency, immediate vector persistence, transaction rollback, revision increments, concurrent mutation/search, cross-process invalidation, restart recovery and exhaustive related-hit retrieval. No code or database change is included in this architecture-only commit.

Existing implementation references: [mysql.rs](../../model_core/src/mysql.rs), [fast_aq_index.rs](../../model_core/src/fast_aq_index.rs), [fast_aq_snapshot.rs](../../model_core/src/fast_aq_snapshot.rs), [embedding.rs](../../model_core/src/embedding.rs).
Technical references: [MySQL implicit commits](https://dev.mysql.com/doc/refman/8.4/en/implicit-commit.html), [InnoDB locking reads](https://dev.mysql.com/doc/refman/8.4/en/innodb-locking-reads.html), [FAISS index types](https://github.com/facebookresearch/faiss/wiki/Faiss-indexes).
