# CORE-ARCH-025 — Unified operational and scientific responsibilities

Approved user specification. All former Deputy responsibilities belong directly to MADAR Core under CORE-RULE-006 and CORE-RULE-007. No separate identity, authority or agent. Rust owns execution; Django only UI and user/access management.

## Operational responsibilities
1. Model lifecycle: llama-server chat and embedding processes, /health, resource control, context limits and GPU layers. Historical ports 8093/8094 are reference values, not a change to current deployment.
2. KB pipeline: PDF, DOCX, TXT extraction, normalization, intelligent chunking, embeddings, MySQL and local/global FAISS.
3. Hybrid retrieval: semantic FAISS and lexical MySQL FULLTEXT, deterministic RRF.
4. Strict grounding: distinguish ordinary greetings from scientific questions; exclusively retrieved book evidence for scientific answers; abstain without valid evidence; validate output and citation numbers before release.
5. Fast A&Q: exact and semantic matching of approved recurring questions; source books must remain active and unchanged.
6. Scheduler and residency: chat concurrency, memory bounds, resource tickets.
7. Madar-LLM v2 evolution: clean three-language datasets, model_registry version records, GPU idle gate, quality-based promotion or rollback.

## Scientific responsibilities transferred from former Deputy
8. Typed graph and multi-step reasoning: book, chapter, section, chunk, evidence and claim nodes; Supports and Contradicts relations.
9. Cross-book discovery: cosine semantic comparison, candidate scientific bridges and hypotheses, human approval before acceptance.
10. Experience distillation: approved reasoning paths, conservative scoring by independent books and reasoning depth, quarantine contradictions and unsupported items.
11. Skill synthesis and lifecycle: combine experiences by objective, record prerequisites and sources.
12. Source invalidation and audit: deletion, deactivation or content change invalidates dependent experiences and skills; complete audit trail.
13. Nightly experience feed: validated reasoning and answers supplied to governed LoRA evolution pipeline.

All approval gates, provenance, resource bounds, rollback and evidence restrictions remain. These are required capabilities, not claims of current implementation. Preserve historical sources and existing database identifiers until audited migration. Training remains disabled until separately validated and authorized.
