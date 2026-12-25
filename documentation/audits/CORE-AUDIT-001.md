# CORE-AUDIT-001 — Core independence and integration

Status: partial source audit; implementation and acceptance pending.
Baseline: 6bed107b2978966bbbf6f938ee57851444a0f585.

## CORE-RULE-001
Develop Madar_Core as a standalone, integrated, modular Rust core. Remove mandatory external runtime services through validated internal replacements. Preserve functionality, data integrity and reference material. Do not remove dependencies until call sites, compatibility and benchmarks have been checked. The developer handles implementation and documentation; the owner runs aggregate local acceptance tests after coherent change batches.

## Observations
- model_core/Cargo.toml declares nine direct dependencies: faiss-sys, mysql, lopdf, zip, quick-xml, blake2, moka, arc-swap, sysinfo.
- model_core/src/lib.rs exports faiss, json and fast_aq_snapshot only.
- model_core/src/main.rs was not found at the inspected path.
- pipeline.rs imports concrete Mysql and FaissStore types; its documentation identifies MySQL as canonical storage.
- mysql.rs contains model registry, teacher calibration, distilled experience and skill schemas; migration must preserve semantics and data.
- faiss.rs uses native C FFI and supports exact and HNSW indexes. Rust wrappers do not make the native implementation pure Rust.
- Reference Python files are not proof of runtime Python dependencies.

## Migration gates
1. Inventory tracked files, Cargo targets, build scripts, imports, reference code and runtime service dependencies.
2. Establish a standalone compilation and test baseline; distinguish inactive source files from compiled modules.
3. Define storage and vector-search contracts from complete call-site and schema analysis.
4. Implement internal replacements with compatibility, persistence, recovery and concurrency tests. Retain old adapters until parity is established.
5. Separate document ingestion from the core execution path; evaluate remaining libraries by measured performance and correctness.
6. Validate full tests and benchmarks before removing obsolete adapters and dependencies.

No source deletion or replacement is authorized by this partial audit alone. No build or benchmark was executed during this audit.

## References
- [Cargo metadata](https://doc.rust-lang.org/cargo/commands/cargo-metadata.html)
- [Cargo targets](https://doc.rust-lang.org/cargo/reference/cargo-targets.html)
- [FAISS upstream](https://github.com/facebookresearch/faiss)

## Approved correction — CORE-SETUP-002
MySQL and FAISS are retained mandatory components, not replacement candidates. The standalone database is `core`. Django is a separate management interface; computational logic remains Rust. Earlier migration gates concerning replacement of these two components are superseded. No old database migration or deletion is implied.
