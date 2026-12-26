//! CORE-KB-SCALE-01.3: read-only logical KB backup.
use super::Mysql;
use mysql::prelude::Queryable;
use serde_json::{json, Value};
use std::{fs::OpenOptions, io::Write, path::Path};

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
        ("knowledge_chunks", "SELECT JSON_OBJECT('id',`id`,'book_id',`book_id`,'chapter_id',`chapter_id`,'section_id',`section_id`,'chunk_index',`chunk_index`,'page_number',`page_number`,'chapter',`chapter`,'heading',`heading`,'text',`text`,'token_count',`token_count`,'vector_id',`vector_id`) FROM knowledge_chunks ORDER BY id"),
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
}
