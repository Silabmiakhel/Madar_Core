//! CORE-KB-SCALE-01.1: per-book graph persistence.
use crate::mysql::{Mysql, bump_knowledge_revision_tx, retrieval_write_fence};
use mysql::prelude::Queryable;

pub(crate) fn migrate(conn: &mut mysql::PooledConn) -> Result<(), String> {
    conn.query_drop("CREATE TABLE IF NOT EXISTS knowledge_graph_nodes (
        id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
        book_id CHAR(36) NOT NULL,
        chunk_id CHAR(36) NOT NULL,
        node_key VARCHAR(255) NOT NULL,
        node_kind VARCHAR(32) NOT NULL,
        label TEXT NOT NULL,
        UNIQUE KEY uq_book_node (book_id, node_key),
        INDEX idx_kgn_book (book_id),
        FOREIGN KEY (book_id) REFERENCES knowledge_books(id) ON DELETE CASCADE
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4").map_err(|e| e.to_string())?;
    conn.query_drop("CREATE TABLE IF NOT EXISTS knowledge_graph_edges (
        id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
        book_id CHAR(36) NOT NULL,
        from_node_id BIGINT UNSIGNED NOT NULL,
        to_node_id BIGINT UNSIGNED NOT NULL,
        relation VARCHAR(32) NOT NULL,
        weight_ppm INT UNSIGNED NOT NULL,
        chunk_id CHAR(36) NOT NULL,
        INDEX idx_kge_book (book_id),
        FOREIGN KEY (book_id) REFERENCES knowledge_books(id) ON DELETE CASCADE,
        FOREIGN KEY (from_node_id) REFERENCES knowledge_graph_nodes(id) ON DELETE CASCADE,
        FOREIGN KEY (to_node_id) REFERENCES knowledge_graph_nodes(id) ON DELETE CASCADE
    ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4").map_err(|e| e.to_string())
}

impl Mysql {
    /// Nodes: (chunk_id, node_key, node_kind, label).
    /// Edges: (from_key, to_key, relation, weight_ppm, chunk_id).
    pub fn persist_book_graph(
        &self, book_id: &str,
        nodes: &[(String, String, String, String)],
        edges: &[(String, String, String, u32, String)],
    ) -> Result<(), String> {
        let _fence = retrieval_write_fence()?;
        let mut conn = self.conn()?;
        let mut tx = conn.start_transaction(mysql::TxOpts::default()).map_err(|e| e.to_string())?;
        let book: Option<String> = tx.exec_first(
            "SELECT id FROM knowledge_books WHERE id=? FOR UPDATE", (book_id,)
        ).map_err(|e| e.to_string())?;
        let book = book.ok_or("unknown book")?;
        tx.exec_drop("DELETE FROM knowledge_graph_edges WHERE book_id=?", (&book,)).map_err(|e| e.to_string())?;
        tx.exec_drop("DELETE FROM knowledge_graph_nodes WHERE book_id=?", (&book,)).map_err(|e| e.to_string())?;
        let mut ids = std::collections::HashMap::new();
        for (chunk, key, kind, label) in nodes {
            tx.exec_drop("INSERT INTO knowledge_graph_nodes (book_id,chunk_id,node_key,node_kind,label) VALUES (?,?,?,?,?)",
                (&book,chunk,key,kind,label)).map_err(|e| e.to_string())?;
            let id = tx.last_insert_id().ok_or("missing graph node id")?;
            ids.insert(key.as_str(), id);
        }
        for (from, to, relation, weight, chunk) in edges {
            if *weight > 1_000_000 { return Err("graph weight exceeds PPM range".into()); }
            let a = ids.get(from.as_str()).ok_or("unknown graph source")?;
            let b = ids.get(to.as_str()).ok_or("unknown graph target")?;
            tx.exec_drop("INSERT INTO knowledge_graph_edges (book_id,from_node_id,to_node_id,relation,weight_ppm,chunk_id) VALUES (?,?,?,?,?,?)",
                (&book,*a,*b,relation,*weight,chunk)).map_err(|e| e.to_string())?;
        }
        bump_knowledge_revision_tx(&mut tx)?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Aggregate all books, including those without graph records, in one query.
    pub fn all_book_graph_counts(&self) -> Result<std::collections::HashMap<String, (u64, u64)>, String> {
        let rows: Vec<(String, u64, u64)> = self.conn()?.query(
            "SELECT b.id, COALESCE(n.total,0), COALESCE(e.total,0)
             FROM knowledge_books b
             LEFT JOIN (SELECT book_id, COUNT(*) AS total FROM knowledge_graph_nodes GROUP BY book_id) n ON n.book_id=b.id
             LEFT JOIN (SELECT book_id, COUNT(*) AS total FROM knowledge_graph_edges GROUP BY book_id) e ON e.book_id=b.id"
        ).map_err(|e| e.to_string())?;
        Ok(rows.into_iter().map(|(id,n,e)| (id,(n,e))).collect())
    }

    /// Load all causal edges for a book as (from_key, to_key, weight_ppm), keyed
    /// by node_key (not row id) so they can be mapped into a traversal graph.
    /// The graph is validated at persistence time, so an edge whose source or
    /// target has no node row is an integrity failure — it is rejected
    /// explicitly, never silently filtered out.
    pub fn causal_edges_for(&self, book_id: &str) -> Result<Vec<(String, String, u32)>, String> {
        let totals: Option<(u64, u64)> = self.conn()?.exec_first(
            "SELECT (SELECT COUNT(*) FROM knowledge_graph_edges WHERE book_id = ?), (SELECT COUNT(*) FROM knowledge_graph_edges e JOIN knowledge_graph_nodes f ON f.id = e.from_node_id JOIN knowledge_graph_nodes t ON t.id = e.to_node_id WHERE e.book_id = ?)",
            (book_id, book_id),
        ).map_err(|e| format!("causal_edges_for: {}", e))?;
        let (total, joined) = totals.unwrap_or((0, 0));
        if total != joined {
            return Err(format!(
                "causal_edges_for: {} edge(s) missing source or target node (book {book_id})",
                total - joined
            ));
        }
        let rows: Vec<(String, String, u32)> = self.conn()?.query(
            "SELECT f.node_key, t.node_key, e.weight_ppm
             FROM knowledge_graph_edges e
             JOIN knowledge_graph_nodes f ON f.id = e.from_node_id
             JOIN knowledge_graph_nodes t ON t.id = e.to_node_id
             WHERE e.book_id = ?
             ORDER BY e.id",
            (book_id,),
        ).map_err(|e| format!("causal_edges_for: {}", e))?;
        Ok(rows)
    }

    pub fn book_graph_counts(&self, book_id: &str) -> Result<(u64, u64), String> {
        self.conn()?.exec_first(
            "SELECT (SELECT COUNT(*) FROM knowledge_graph_nodes WHERE book_id=?), (SELECT COUNT(*) FROM knowledge_graph_edges WHERE book_id=?)",
            (book_id,book_id)
        ).map_err(|e| e.to_string())?.ok_or_else(|| "missing graph counts".into())
    }
}


pub type GraphNode = (String, String, String, String);
pub type GraphEdge = (String, String, String, u32, String);

/// Deterministic, exhaustive within-book cosine comparison; negative scores are omitted.
pub fn extract_book_graph(
    chunks: &[crate::pipeline::ChunkMeta], vectors: &[(String, Vec<f32>)],
) -> Result<(Vec<GraphNode>, Vec<GraphEdge>), String> {
    use std::collections::{BTreeMap, BTreeSet};
    use blake2::{Blake2b512, Digest};
    const SCALE: i128 = 1_000_000;
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut seen = BTreeSet::new();
    let mut lookup = BTreeMap::new();
    for (id, v) in vectors {
        if lookup.insert(id.as_str(), v).is_some() { return Err("duplicate vector id".into()); }
    }
    if lookup.len() != chunks.len() { return Err("graph vector count mismatch".into()); }
    let mut normalized = Vec::new();
    let mut previous: Option<String> = None;
    let mut dimension = None;
    for c in chunks {
        let key = format!("chunk:{}", c.id);
        if !seen.insert(key.clone()) { return Err("duplicate chunk id".into()); }
        nodes.push((c.id.clone(), key.clone(), "chunk".into(), c.id.clone()));
        for (kind, title) in [("chapter", &c.chapter), ("heading", &c.heading)] {
            if let Some(title) = title.as_ref().filter(|s| !s.trim().is_empty()) {
                let mut hash = Blake2b512::new();
                hash.update(kind.as_bytes());
                hash.update([0]);
                if kind == "heading" {
                    hash.update(c.chapter.as_deref().unwrap_or("").as_bytes());
                    hash.update([0]);
                }
                hash.update(title.as_bytes());
                let topic = format!("{}:{:x}", kind, hash.finalize());
                if seen.insert(topic.clone()) {
                    nodes.push((c.id.clone(), topic.clone(), kind.into(), title.clone()));
                }
                edges.push((key.clone(), topic, "belongs_to".into(), 1_000_000, c.id.clone()));
            }
        }
        if let Some(prev) = previous.replace(key.clone()) {
            edges.push((prev, key, "next_chunk".into(), 1_000_000, c.id.clone()));
        }
        let v = lookup.get(c.id.as_str()).ok_or("missing graph vector")?;
        if v.is_empty() || v.iter().any(|x| !x.is_finite()) { return Err("invalid graph vector".into()); }
        if dimension.replace(v.len()).is_some_and(|d| d != v.len()) { return Err("graph dimension mismatch".into()); }
        let norm = v.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>().sqrt();
        if !norm.is_finite() || norm == 0.0 { return Err("invalid graph norm".into()); }
        normalized.push(v.iter().map(|&x| (f64::from(x)/norm * SCALE as f64).round() as i128).collect::<Vec<_>>());
    }
    let denominator = SCALE.checked_mul(SCALE).ok_or("graph scale overflow")?;
    for i in 0..chunks.len() {
        for j in i+1..chunks.len() {
            let dot = normalized[i].iter().zip(&normalized[j]).try_fold(0i128, |sum, (&a,&b)| {
                sum.checked_add(a.checked_mul(b).ok_or("graph product overflow")?).ok_or("graph sum overflow")
            })?;
            let ppm = dot.max(0).checked_mul(SCALE).and_then(|x| x.checked_add(denominator/2)).ok_or("graph score overflow")? / denominator;
            let weight = u32::try_from(ppm.min(SCALE)).map_err(|_| "graph weight overflow")?;
            if weight >= 700_000 {
                edges.push((format!("chunk:{}",chunks[i].id),format!("chunk:{}",chunks[j].id),"semantic_link".into(),weight,chunks[i].id.clone()));
            }
        }
    }
    Ok((nodes,edges))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn core_kb_scale_01_1_live_book_graph() {
        let db = Mysql::new().unwrap();
        db.init_schema().unwrap();
        db.init_schema().unwrap();
        let book = crate::mysql::simple_uuid();
        struct Guard<'a> { db: &'a Mysql, book: &'a str }
        impl Drop for Guard<'_> {
            fn drop(&mut self) {
                if let Ok(mut c) = self.db.conn() {
                    let _ = c.exec_drop("DELETE FROM knowledge_books WHERE id=?", (self.book,));
                }
            }
        }
        let _guard = Guard { db: &db, book: &book };
        db.conn().unwrap().exec_drop("INSERT INTO knowledge_books (id,title) VALUES (?,?)",
            (&book,"CORE-KB-SCALE-01.1 fixture")).unwrap();
        let chunk = crate::mysql::simple_uuid();
        let nodes = vec![
            (chunk.clone(),"a".into(),"concept".into(),"A".into()),
            (chunk.clone(),"b".into(),"concept".into(),"B".into()),
        ];
        let edges = vec![("a".into(),"b".into(),"related".into(),750_001u32,chunk.clone())];
        let revision = db.knowledge_revision().unwrap();
        db.persist_book_graph(&book,&nodes,&edges).unwrap();
        assert_eq!(db.book_graph_counts(&book).unwrap(),(2,1));
        assert!(db.knowledge_revision().unwrap() > revision);
        let weight: Option<u32> = db.conn().unwrap().exec_first(
            "SELECT weight_ppm FROM knowledge_graph_edges WHERE book_id=?", (&book,)).unwrap();
        assert_eq!(weight,Some(750_001));
        let invalid = vec![("a".into(),"missing".into(),"related".into(),1u32,chunk)];
        assert!(db.persist_book_graph(&book,&nodes,&invalid).is_err());
        assert_eq!(db.book_graph_counts(&book).unwrap(),(2,1));
        db.persist_book_graph(&book,&nodes,&[]).unwrap();
        assert_eq!(db.book_graph_counts(&book).unwrap(),(2,0));
        db.persist_book_graph(&book,&nodes,&edges).unwrap();
        db.delete_book(&book).unwrap();
        assert_eq!(db.book_graph_counts(&book).unwrap(),(0,0));
    }
}
