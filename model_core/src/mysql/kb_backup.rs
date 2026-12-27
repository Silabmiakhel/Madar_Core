//! CORE-KB-SCALE-01.3: read-only logical KB backup and non-destructive restore.
use super::Mysql;
use super::bump_knowledge_revision_tx;
use mysql::prelude::Queryable;
use serde_json::{json, Map, Value};
use std::{fs, fs::OpenOptions, io::Write, path::Path};

const BACKUP_FORMAT: &str = "madar-kb-vectors-graphs";
const BACKUP_VERSION: u64 = 1;
const MAX_WEIGHT_PPM: u64 = 1_000_000;
/// On-disk FAISS index / sidecar extensions invalidated after a restore so the
/// next search rebuilds indexes from the restored vectors. Covers all five
/// companion files produced for a KB index (`.index`, `.ids`, `.dim`, `.count`
/// and the `.kind` sidecar).
const INDEX_EXTENSIONS: [&str; 5] = ["index", "ids", "dim", "count", "kind"];

impl Mysql {
    /// Export a consistent snapshot. The SHA-256 covers the UTF-8 bytes of
    /// the compact JSON payload, not the outer envelope.
    /// Existing destination files are never overwritten.
    pub fn export_kb_vectors_and_graphs_backup(&self, file_path: &Path) -> Result<String, String> {
        let mut conn = self.conn()?;
        let opts = mysql::TxOpts::default()
            .set_isolation_level(Some(mysql::IsolationLevel::RepeatableRead))
            .set_with_consistent_snapshot(true);
        let mut tx = conn.start_transaction(opts).map_err(|e| e.to_string())?;
        let queries = [
        ("knowledge_books", "SELECT JSON_OBJECT('id',`id`,'title',`title`,'is_active',`is_active`,'original_filename',`original_filename`,'author',`author`,'language',`language`,'subject',`subject`,'edition',`edition`,'category',`category`,'file_type',`file_type`,'file_size',`file_size`,'total_pages',`total_pages`,'total_chunks',`total_chunks`,'total_vectors',`total_vectors`,'embedding_model',`embedding_model`,'embedding_version',`embedding_version`,'content_hash',`content_hash`,'index_file',`index_file`,'status',`status`,'error_message',`error_message`,'created_at',`created_at`,'updated_at',`updated_at`,'indexed_at',`indexed_at`) FROM knowledge_books ORDER BY id"),
        ("knowledge_chunks", "SELECT JSON_OBJECT('id',`id`,'book_id',`book_id`,'chapter_id',`chapter_id`,'section_id',`section_id`,'chunk_index',`chunk_index`,'page_number',`page_number`,'chapter',`chapter`,'heading',`heading`,'text',`text`,'token_count',`token_count`,'chunk_kind',COALESCE(`chunk_kind`,'regular'),'vector_id',`vector_id`) FROM knowledge_chunks ORDER BY id"),
        ("knowledge_vectors", "SELECT JSON_OBJECT('id',`id`,'chunk_id',`chunk_id`,'vector',HEX(`vector`),'dim',`dim`,'dtype',`dtype`,'model_id',`model_id`,'model_version',`model_version`,'created_at',`created_at`) FROM knowledge_vectors ORDER BY id"),
        ("knowledge_graph_nodes", "SELECT JSON_OBJECT('id',`id`,'book_id',`book_id`,'chunk_id',`chunk_id`,'node_key',`node_key`,'node_kind',`node_kind`,'label',`label`) FROM knowledge_graph_nodes ORDER BY id"),
        ("knowledge_graph_edges", "SELECT JSON_OBJECT('id',`id`,'book_id',`book_id`,'from_node_id',`from_node_id`,'to_node_id',`to_node_id`,'relation',`relation`,'weight_ppm',`weight_ppm`,'chunk_id',`chunk_id`) FROM knowledge_graph_edges ORDER BY id"),
        ];
        let mut tables = serde_json::Map::new();
        let mut counts = serde_json::Map::new();
        for (name, query) in queries {
            let rows: Vec<String> = tx.query(query).map_err(|e| e.to_string())?;
            let values: Vec<Value> = rows.iter().map(|row| serde_json::from_str(row))
                .collect::<Result<_, _>>().map_err(|e| e.to_string())?;
            counts.insert(name.into(), json!(values.len()));
            tables.insert(name.into(), json!(values));
        }
        let payload = json!({"format":"madar-kb-vectors-graphs","version":1,
            "vector_encoding":"hex","tables":tables});
        let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        // Use the existing MySQL SHA2 implementation without a new dependency.
        let digest: Option<String> = tx.exec_first("SELECT SHA2(?,256)", (&bytes,))
            .map_err(|e| e.to_string())?;
        let digest = digest.filter(|s| s.len()==64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or("backup checksum unavailable")?;
        tx.commit().map_err(|e| e.to_string())?;
        let envelope = json!({"sha256":digest,"payload":payload});
        let output = serde_json::to_vec(&envelope).map_err(|e| e.to_string())?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(file_path)
            .map_err(|e| e.to_string())?;
        if let Err(error) = file.write_all(&output).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = std::fs::remove_file(file_path);
            return Err(error.to_string());
        }
        Ok(json!({"status":"ok","sha256":digest,"counts":counts}).to_string())
    }

    /// Non-destructive, transactional restore of the five KB tables from a backup
    /// produced by `export_kb_vectors_and_graphs_backup`.
    ///
    /// Validation order (fail-fast, before any write):
    ///   1. Envelope parsing, format/version check and per-vector `dim > 0` plus
    ///      exact `dim * 4` byte-length (f32) validation and per-edge weight cap
    ///      (`weight_ppm <= 1_000_000`), all in pure Rust.
    ///   2. Cryptographic SHA-256 over `serde_json::to_vec(payload)` verified
    ///      against the envelope digest via MySQL `SELECT SHA2(?,256)` using a
    ///      constant-time comparison; any difference is rejected immediately.
    ///
    /// Then, inside a single InnoDB transaction: JSON_TABLE-driven
    /// `INSERT ... ON DUPLICATE KEY UPDATE` for all five tables (no cascade
    /// deletes, so books/rows outside the backup and any learning or audit data
    /// are preserved), followed by `bump_knowledge_revision_tx`. After a
    /// successful commit the on-disk FAISS index sidecars listed in
    /// `INDEX_EXTENSIONS` are removed (when `indexes_dir` is supplied) so the
    /// next search rebuilds them from the restored vectors.
    pub fn import_kb_vectors_and_graphs_restore(
        &self,
        file_path: &Path,
        indexes_dir: Option<&Path>,
    ) -> Result<String, String> {
        let file_bytes = fs::read(file_path).map_err(|e| format!("read backup: {}", e))?;

        // ---- 1. Parse envelope + pure-Rust structural validation ----
        let envelope: Value = serde_json::from_slice(&file_bytes)
            .map_err(|e| format!("invalid backup JSON: {}", e))?;
        let sha256 = envelope
            .get("sha256")
            .and_then(|v| v.as_str())
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| "missing or malformed envelope sha256".to_string())?;
        let payload = envelope
            .get("payload")
            .ok_or_else(|| "missing backup payload".to_string())?;
        validate_backup_payload(payload)?;

        // Canonical bytes used both for the SHA check and as the JSON_TABLE source.
        // Re-serializing the parsed payload reproduces exactly the bytes the
        // exporter hashed, so the digest matches `export_kb_vectors_and_graphs_backup`.
        let payload_bytes = serde_json::to_vec(payload)
            .map_err(|e| format!("serialize payload: {}", e))?;
        let payload_json = std::str::from_utf8(&payload_bytes)
            .map_err(|e| format!("payload not utf8: {}", e))?;

        let counts = table_counts(payload);

        // ---- 2. Single InnoDB transaction ----
        let mut conn = self.conn()?;
        let mut tx = conn
            .start_transaction(mysql::TxOpts::default())
            .map_err(|e| e.to_string())?;

        // Cryptographic verification via MySQL SHA2 (matches the exporter exactly).
        let computed: Option<String> = tx
            .exec_first("SELECT SHA2(?,256)", (&payload_bytes,))
            .map_err(|e| e.to_string())?;
        let computed = computed
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| "backup checksum unavailable".to_string())?;
        if !constant_time_eq(computed.as_bytes(), sha256.as_bytes()) {
            return Err("backup checksum mismatch (file tampered or corrupted)".into());
        }

        // ---- 3. JSON_TABLE restore (non-destructive, aligned) ----
        for stmt in restore_statements() {
            tx.exec_drop(stmt, (payload_json,))
                .map_err(|e| format!("restore statement failed: {}", e))?;
        }

        bump_knowledge_revision_tx(&mut tx)?;
        tx.commit().map_err(|e| e.to_string())?;

        // ---- 4. Disk index alignment (after commit) ----
        let indexes_cleared = match indexes_dir {
            Some(dir) => clear_index_sidecars(dir)?,
            None => 0u64,
        };

        Ok(json!({
            "status": "ok",
            "sha256": sha256,
            "counts": counts,
            "indexes_cleared": indexes_cleared,
        })
        .to_string())
    }
}

/// The five JSON_TABLE-driven upsert statements, in dependency order
/// (books -> chunks -> vectors -> nodes -> edges) so foreign keys resolve.
/// Note: the `COLUMNS (...)` clause lives *inside* `JSON_TABLE(...)` in MySQL.
fn restore_statements() -> [&'static str; 5] {
    [
        // knowledge_books
        "INSERT INTO knowledge_books (id,title,is_active,original_filename,author,language,subject,edition,category,file_type,file_size,total_pages,total_chunks,total_vectors,embedding_model,embedding_version,content_hash,index_file,status,error_message,created_at,updated_at,indexed_at) SELECT jt.id,jt.title,jt.is_active,jt.original_filename,jt.author,jt.language,jt.subject,jt.edition,jt.category,jt.file_type,jt.file_size,jt.total_pages,jt.total_chunks,jt.total_vectors,jt.embedding_model,jt.embedding_version,jt.content_hash,jt.index_file,jt.status,jt.error_message,jt.created_at,jt.updated_at,jt.indexed_at FROM JSON_TABLE(CAST(? AS JSON), '$.tables.knowledge_books[*]' COLUMNS (id CHAR(36) PATH '$.id', title VARCHAR(500) PATH '$.title', is_active UNSIGNED PATH '$.is_active', original_filename VARCHAR(500) PATH '$.original_filename', author VARCHAR(255) PATH '$.author', language VARCHAR(64) PATH '$.language', subject VARCHAR(255) PATH '$.subject', edition VARCHAR(100) PATH '$.edition', category VARCHAR(100) PATH '$.category', file_type VARCHAR(32) PATH '$.file_type', file_size BIGINT PATH '$.file_size', total_pages INT PATH '$.total_pages', total_chunks INT PATH '$.total_chunks', total_vectors INT PATH '$.total_vectors', embedding_model VARCHAR(128) PATH '$.embedding_model', embedding_version VARCHAR(64) PATH '$.embedding_version', content_hash VARCHAR(64) PATH '$.content_hash', index_file VARCHAR(1000) PATH '$.index_file', status VARCHAR(32) PATH '$.status', error_message TEXT PATH '$.error_message', created_at VARCHAR(64) PATH '$.created_at', updated_at VARCHAR(64) PATH '$.updated_at', indexed_at VARCHAR(64) PATH '$.indexed_at')) AS jt ON DUPLICATE KEY UPDATE title=VALUES(title), is_active=VALUES(is_active), original_filename=VALUES(original_filename), author=VALUES(author), language=VALUES(language), subject=VALUES(subject), edition=VALUES(edition), category=VALUES(category), file_type=VALUES(file_type), file_size=VALUES(file_size), total_pages=VALUES(total_pages), total_chunks=VALUES(total_chunks), total_vectors=VALUES(total_vectors), embedding_model=VALUES(embedding_model), embedding_version=VALUES(embedding_version), content_hash=VALUES(content_hash), index_file=VALUES(index_file), status=VALUES(status), error_message=VALUES(error_message), created_at=VALUES(created_at), updated_at=VALUES(updated_at), indexed_at=VALUES(indexed_at)",
        // knowledge_chunks
        "INSERT INTO knowledge_chunks (id,book_id,chapter_id,section_id,chunk_index,page_number,chapter,heading,text,token_count,chunk_kind,vector_id) SELECT jt.id,jt.book_id,jt.chapter_id,jt.section_id,jt.chunk_index,jt.page_number,jt.chapter,jt.heading,jt.text,jt.token_count,COALESCE(jt.chunk_kind,'regular'),jt.vector_id FROM JSON_TABLE(CAST(? AS JSON), '$.tables.knowledge_chunks[*]' COLUMNS (id CHAR(36) PATH '$.id', book_id CHAR(36) PATH '$.book_id', chapter_id CHAR(36) PATH '$.chapter_id', section_id CHAR(36) PATH '$.section_id', chunk_index INT PATH '$.chunk_index', page_number INT PATH '$.page_number', chapter VARCHAR(255) PATH '$.chapter', heading VARCHAR(500) PATH '$.heading', text TEXT PATH '$.text', token_count INT PATH '$.token_count', chunk_kind VARCHAR(32) PATH '$.chunk_kind', vector_id CHAR(36) PATH '$.vector_id')) AS jt ON DUPLICATE KEY UPDATE book_id=VALUES(book_id), chapter_id=VALUES(chapter_id), section_id=VALUES(section_id), chunk_index=VALUES(chunk_index), page_number=VALUES(page_number), chapter=VALUES(chapter), heading=VALUES(heading), text=VALUES(text), token_count=VALUES(token_count), chunk_kind=VALUES(chunk_kind), vector_id=VALUES(vector_id)",
        // knowledge_vectors
        "INSERT INTO knowledge_vectors (id,chunk_id,vector,dim,dtype,model_id,model_version,created_at) SELECT jt.id,jt.chunk_id,UNHEX(jt.vector_hex),jt.dim,jt.dtype,jt.model_id,jt.model_version,jt.created_at FROM JSON_TABLE(CAST(? AS JSON), '$.tables.knowledge_vectors[*]' COLUMNS (id CHAR(36) PATH '$.id', chunk_id CHAR(36) PATH '$.chunk_id', vector_hex LONGTEXT PATH '$.vector', dim INT PATH '$.dim', dtype VARCHAR(16) PATH '$.dtype', model_id VARCHAR(128) PATH '$.model_id', model_version VARCHAR(64) PATH '$.model_version', created_at VARCHAR(64) PATH '$.created_at')) AS jt ON DUPLICATE KEY UPDATE chunk_id=VALUES(chunk_id), vector=VALUES(vector), dim=VALUES(dim), dtype=VALUES(dtype), model_id=VALUES(model_id), model_version=VALUES(model_version), created_at=VALUES(created_at)",
        // knowledge_graph_nodes
        "INSERT INTO knowledge_graph_nodes (id,book_id,chunk_id,node_key,node_kind,label) SELECT jt.id,jt.book_id,jt.chunk_id,jt.node_key,jt.node_kind,jt.label FROM JSON_TABLE(CAST(? AS JSON), '$.tables.knowledge_graph_nodes[*]' COLUMNS (id BIGINT UNSIGNED PATH '$.id', book_id CHAR(36) PATH '$.book_id', chunk_id CHAR(36) PATH '$.chunk_id', node_key VARCHAR(255) PATH '$.node_key', node_kind VARCHAR(32) PATH '$.node_kind', label TEXT PATH '$.label')) AS jt ON DUPLICATE KEY UPDATE book_id=VALUES(book_id), chunk_id=VALUES(chunk_id), node_key=VALUES(node_key), node_kind=VALUES(node_kind), label=VALUES(label)",
        // knowledge_graph_edges
        "INSERT INTO knowledge_graph_edges (id,book_id,from_node_id,to_node_id,relation,weight_ppm,chunk_id) SELECT jt.id,jt.book_id,jt.from_node_id,jt.to_node_id,jt.relation,jt.weight_ppm,jt.chunk_id FROM JSON_TABLE(CAST(? AS JSON), '$.tables.knowledge_graph_edges[*]' COLUMNS (id BIGINT UNSIGNED PATH '$.id', book_id CHAR(36) PATH '$.book_id', from_node_id BIGINT UNSIGNED PATH '$.from_node_id', to_node_id BIGINT UNSIGNED PATH '$.to_node_id', relation VARCHAR(32) PATH '$.relation', weight_ppm INT UNSIGNED PATH '$.weight_ppm', chunk_id CHAR(36) PATH '$.chunk_id')) AS jt ON DUPLICATE KEY UPDATE book_id=VALUES(book_id), from_node_id=VALUES(from_node_id), to_node_id=VALUES(to_node_id), relation=VALUES(relation), weight_ppm=VALUES(weight_ppm), chunk_id=VALUES(chunk_id)",
    ]
}

/// Decode a hex string into bytes; returns `None` on odd length or invalid digit.
fn decode_hex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = hex_val(bytes[i])?;
        let lo = hex_val(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Constant-time equality for equal-length byte slices, used for the SHA-256
/// digest comparison so a mismatch leaks no timing information.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Ensure a named table is present in the backup `tables` object and is a JSON array.
fn require_array<'a>(
    tables: &'a Map<String, Value>,
    name: &str,
) -> Result<&'a Vec<Value>, String> {
    tables
        .get(name)
        .and_then(|v| v.as_array())
        .ok_or_else(|| format!("missing or invalid table: {}", name))
}

/// Pure-Rust, fail-fast structural validation performed before any DB write.
/// Checks the backup format/version and vector-encoding, that every vector's
/// `dim > 0` and its hex-encoded blob decodes to exactly `dim * 4` bytes (f32),
/// and that every graph edge weight is within `MAX_WEIGHT_PPM`. All arithmetic
/// uses checked operations to avoid overflow.
pub(crate) fn validate_backup_payload(payload: &Value) -> Result<(), String> {
    let format = payload
        .get("format")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing backup format".to_string())?;
    if format != BACKUP_FORMAT {
        return Err(format!("unsupported backup format: {}", format));
    }
    let version = payload
        .get("version")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| "missing backup version".to_string())?;
    if version != BACKUP_VERSION {
        return Err(format!("unsupported backup version: {}", version));
    }
    let encoding = payload.get("vector_encoding").and_then(|v| v.as_str());
    if encoding != Some("hex") {
        return Err(format!("unsupported vector_encoding: {:?}", encoding));
    }
    let tables = payload
        .get("tables")
        .and_then(|v| v.as_object())
        .ok_or_else(|| "missing backup tables".to_string())?;

    require_array(tables, "knowledge_books")?;
    let chunks = require_array(tables, "knowledge_chunks")?;
    for (i, c) in chunks.iter().enumerate() {
        if let Some(kind) = c.get("chunk_kind") {
            let kind = kind
                .as_str()
                .ok_or_else(|| format!("chunk[{}] chunk_kind must be a string", i))?;
            if !["regular", "chapter_summary", "book_summary"].contains(&kind) {
                return Err(format!("chunk[{}] invalid chunk_kind: {}", i, kind));
            }
        }
    }
    let vectors = require_array(tables, "knowledge_vectors")?;
    require_array(tables, "knowledge_graph_nodes")?;
    let edges = require_array(tables, "knowledge_graph_edges")?;

    // Vector dimension + byte-length validation (overflow-safe).
    for (i, v) in vectors.iter().enumerate() {
        let dim = v
            .get("dim")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| format!("vector[{}] missing dim", i))?;
        if dim == 0 {
            return Err(format!("vector[{}] dim must be > 0", i));
        }
        let expected_bytes = dim
            .checked_mul(4)
            .ok_or_else(|| format!("vector[{}] dim overflow", i))?;
        let hex = v
            .get("vector")
            .and_then(|x| x.as_str())
            .ok_or_else(|| format!("vector[{}] missing vector blob", i))?;
        let bytes = decode_hex(hex).ok_or_else(|| format!("vector[{}] invalid hex blob", i))?;
        if bytes.len() as u64 != expected_bytes {
            return Err(format!(
                "vector[{}] blob length {} != dim({}) * 4",
                i,
                bytes.len(),
                dim
            ));
        }
    }

    // Graph edge weight range validation.
    for (i, e) in edges.iter().enumerate() {
        let w = e
            .get("weight_ppm")
            .and_then(|x| x.as_u64())
            .ok_or_else(|| format!("edge[{}] missing weight_ppm", i))?;
        if w > MAX_WEIGHT_PPM {
            return Err(format!(
                "edge[{}] weight_ppm {} exceeds max {}",
                i, w, MAX_WEIGHT_PPM
            ));
        }
    }

    Ok(())
}

/// Count rows per table from the parsed payload (mirrors the exporter's counts).
fn table_counts(payload: &Value) -> Map<String, Value> {
    let mut counts = Map::new();
    if let Some(tables) = payload.get("tables").and_then(|v| v.as_object()) {
        for name in [
            "knowledge_books",
            "knowledge_chunks",
            "knowledge_vectors",
            "knowledge_graph_nodes",
            "knowledge_graph_edges",
        ] {
            let n = tables
                .get(name)
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            counts.insert(name.to_string(), json!(n));
        }
    }
    counts
}

/// Remove stale on-disk FAISS index sidecars named in `INDEX_EXTENSIONS` so the
/// next search rebuilds them from the restored vectors. Operates only within
/// `dir` and only on files whose extension matches; returns the count removed.
fn clear_index_sidecars(dir: &Path) -> Result<u64, String> {
    let mut cleared = 0u64;
    for entry in fs::read_dir(dir).map_err(|e| format!("read index dir: {}", e))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if INDEX_EXTENSIONS.contains(&ext) {
                    if fs::remove_file(&path).is_ok() {
                        cleared += 1;
                    }
                }
            }
        }
    }
    Ok(cleared)
}

#[cfg(test)]
mod tests {
    use super::{validate_backup_payload, Mysql};
    use mysql::prelude::Queryable;
    use serde_json::{json, Value};

    /// Minimal, structurally valid backup payload (passes `validate_backup_payload`).
    fn sample_payload() -> Value {
        json!({
            "format": "madar-kb-vectors-graphs",
            "version": 1,
            "vector_encoding": "hex",
            "tables": {
                "knowledge_books": [ {"id":"b1","title":"Book"} ],
                "knowledge_chunks": [ {"id":"c1","book_id":"b1","chunk_index":0,"text":"hello"} ],
                "knowledge_vectors": [ {"id":"v1","chunk_id":"c1","vector":"00000000000000000000000000000000","dim":4,"dtype":"float32"} ],
                "knowledge_graph_nodes": [ {"id":1,"book_id":"b1","chunk_id":"c1","node_key":"k1","node_kind":"concept","label":"L"} ],
                "knowledge_graph_edges": [ {"id":1,"book_id":"b1","from_node_id":1,"to_node_id":1,"relation":"r","weight_ppm":1000,"chunk_id":"c1"} ]
            }
        })
    }

    #[test]
    fn restore_rejects_invalid_vector_dimension() {
        // dim == 0
        let mut p = sample_payload();
        p["tables"]["knowledge_vectors"][0]["dim"] = json!(0);
        assert!(validate_backup_payload(&p).is_err(), "dim=0 must be rejected");

        // hex blob far too short (dim=4 needs 16 bytes = 32 hex chars; "00" is 1 byte)
        let mut p = sample_payload();
        p["tables"]["knowledge_vectors"][0]["vector"] = json!("00");
        assert!(validate_backup_payload(&p).is_err(), "short blob must be rejected");

        // dim raised without lengthening the blob -> byte mismatch
        let mut p = sample_payload();
        p["tables"]["knowledge_vectors"][0]["dim"] = json!(8);
        assert!(validate_backup_payload(&p).is_err(), "dim/blob mismatch must be rejected");

        // non-hex blob
        let mut p = sample_payload();
        p["tables"]["knowledge_vectors"][0]["vector"] =
            json!("zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz");
        assert!(validate_backup_payload(&p).is_err(), "invalid hex must be rejected");
    }

    #[test]
    fn restore_rejects_bad_format_version_and_weight() {
        let mut p = sample_payload();
        p["format"] = json!("other");
        assert!(validate_backup_payload(&p).is_err());

        let mut p = sample_payload();
        p["version"] = json!(2);
        assert!(validate_backup_payload(&p).is_err());

        let mut p = sample_payload();
        p["vector_encoding"] = json!("base64");
        assert!(validate_backup_payload(&p).is_err());

        let mut p = sample_payload();
        p["tables"]["knowledge_graph_edges"][0]["weight_ppm"] = json!(2_000_000);
        assert!(
            validate_backup_payload(&p).is_err(),
            "weight over PPM max must be rejected"
        );
    }

    /// Tampered backup (valid structure, wrong SHA-256 envelope) must be rejected
    /// before any row is written. Requires a live MySQL (MADAR_DB_PASSWORD).
    #[test]
    #[ignore]
    fn restore_rejects_tampered_backup_bad_sha() {
        let db = Mysql::new().expect("need live MySQL (MADAR_DB_PASSWORD)");
        db.init_schema().expect("init_schema");
        let dir = std::env::temp_dir()
            .join(format!("madar_restore_{}", crate::mysql::simple_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tampered.bin");
        // Structurally valid payload but a wrong (all-zero) SHA-256 envelope.
        let envelope = json!({
            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
            "payload": sample_payload()
        });
        std::fs::write(&file, serde_json::to_vec(&envelope).unwrap()).unwrap();
        let res = db.import_kb_vectors_and_graphs_restore(&file, None);
        assert!(
            res.is_err(),
            "tampered backup with bad SHA-256 must be rejected"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// End-to-end happy path: build a valid backup (mirroring the exporter
    /// shape), import it, and confirm rows landed. Requires a live MySQL.
    #[test]
    #[ignore]
    fn restore_roundtrip_happy_path() {
        let db = Mysql::new().expect("need live MySQL (MADAR_DB_PASSWORD)");
        db.init_schema().expect("init_schema");
        let dir = std::env::temp_dir()
            .join(format!("madar_restore_{}", crate::mysql::simple_uuid()));
        std::fs::create_dir_all(&dir).unwrap();
        let backup = dir.join("kb.bin");

        let payload = sample_payload();
        let bytes = serde_json::to_vec(&payload).unwrap();
        let digest: Option<String> = {
            let mut conn = db.conn().unwrap();
            conn.exec_first("SELECT SHA2(?,256)", (&bytes,)).unwrap()
        };
        let digest = digest.expect("sha2 digest");
        let envelope = json!({ "sha256": digest, "payload": payload });
        std::fs::write(&backup, serde_json::to_vec(&envelope).unwrap()).unwrap();

        let res = db.import_kb_vectors_and_graphs_restore(&backup, None);
        assert!(res.is_ok(), "valid backup should restore: {:?}", res.err());

        let mut conn = db.conn().unwrap();
        let books: Vec<(String,)> =
            conn.query("SELECT id FROM knowledge_books").unwrap();
        assert!(
            books.iter().any(|(id,)| id == "b1"),
            "restored book b1 missing"
        );

        // Best-effort cleanup (FK cascade removes dependent rows).
        let _ = conn.exec_drop("DELETE FROM knowledge_books WHERE id=?", ("b1",));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
