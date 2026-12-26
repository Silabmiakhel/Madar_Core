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

    pub fn book_graph_counts(&self, book_id: &str) -> Result<(u64, u64), String> {
        self.conn()?.exec_first(
            "SELECT (SELECT COUNT(*) FROM knowledge_graph_nodes WHERE book_id=?), (SELECT COUNT(*) FROM knowledge_graph_edges WHERE book_id=?)",
            (book_id,book_id)
        ).map_err(|e| e.to_string())?.ok_or_else(|| "missing graph counts".into())
    }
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
        let book = uuid::Uuid::new_v4().to_string();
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
        let chunk = uuid::Uuid::new_v4().to_string();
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
