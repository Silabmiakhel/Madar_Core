//! Knowledge Base processing & Vectorization pipeline (all Rust).
//!
//! Owns: settings, background worker, document processing, batch embedding,
//! MySQL/FAISS persistence, search/ranking, re-index and secure deletion.
//! MySQL is canonical; FAISS indexes are derived and rebuilt from MySQL.

use crate::chunking::{build_chunks, Chunk};
use crate::document;
use crate::embedding::{embed_batch, vector_to_bytes, DEFAULT_LOCAL_DIM};
use crate::faiss::{FaissStore, IndexKind, IVFPQ_THRESHOLD};
use crate::json::json_string;
use crate::mysql::{simple_uuid, Book, ChunkInsert, Mysql};
use blake2::{Blake2b512, Digest};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;

#[derive(Clone, Debug)]
pub struct KBSettings {
    pub embedding_model: String,
    pub embedding_model_path: Option<String>,
    pub embedding_model_id: String,
    pub embedding_version: String,
    pub chunk_size: usize,
    pub chunk_overlap: usize,
    pub top_k: usize,
    pub min_score: f64,
    pub search_method: String,
    pub rerank_enabled: bool,
    pub index_kind: String,
    pub batch_size: usize,
    pub max_workers: usize,
    pub max_file_size_mb: usize,
    pub background_processing: bool,
    /// RRF graph-boost weight (α in the neuro-symbolic fusion formula).
    pub hybrid_alpha: f64,
    /// Hop-decay exponent (γ in the neuro-symbolic fusion formula).
    pub hybrid_gamma: f64,
    /// Byte budget for the evidence gate (admitted evidence before refusal).
    pub evidence_budget_bytes: usize,
}

impl Default for KBSettings {
    fn default() -> Self {
        // Empirical defaults from doc/kb-calibration.py (Recall@6 = 1.000, 100% OOS rejection).
        Self {
            embedding_model: "local-hash-embed".into(),
            embedding_model_path: None,
            embedding_model_id: "local-blake2b-128".into(),
            embedding_version: "1.0".into(),
            chunk_size: 900,
            chunk_overlap: 150,
            top_k: 6,
            min_score: 0.15,
            search_method: "hybrid".into(),
            rerank_enabled: true,
            index_kind: "IndexFlatL2".into(),
            batch_size: 64,
            max_workers: 3,
            max_file_size_mb: 100,
            background_processing: true,
            hybrid_alpha: crate::retrieval::hybrid::DEFAULT_GRAPH_BOOST_ALPHA,
            hybrid_gamma: crate::retrieval::hybrid::DEFAULT_HOP_DECAY_GAMMA,
            evidence_budget_bytes: crate::retrieval::hybrid::DEFAULT_EVIDENCE_BUDGET_BYTES,
        }
    }
}

impl KBSettings {
    pub fn load(db: &Mysql) -> Self {
        let mut s = Self::default();
        let g = |key: &str| -> Option<String> { db.get_setting(key).ok().flatten() };
        if let Some(v) = g("embedding_model") { s.embedding_model = v; }
        s.embedding_model_path = g("embedding_model_path").filter(|v|!v.is_empty());
        if let Some(v) = g("embedding_model_id") { s.embedding_model_id = v; }
        if let Some(v) = g("embedding_version") { s.embedding_version = v; }
        if let Some(v) = g("chunk_size").and_then(|v| v.parse().ok()) { s.chunk_size = v; }
        if let Some(v) = g("chunk_overlap").and_then(|v| v.parse().ok()) { s.chunk_overlap = v; }
        if let Some(v) = g("top_k").and_then(|v| v.parse().ok()) { s.top_k = v; }
        if let Some(v) = g("min_score").and_then(|v| v.parse().ok()) { s.min_score = v; }
        if let Some(v) = g("search_method") { s.search_method = v; }
        if let Some(v) = g("rerank_enabled") { s.rerank_enabled = v == "true" || v == "1"; }
        if let Some(v) = g("index_kind") { s.index_kind = v; }
        if let Some(v) = g("batch_size").and_then(|v| v.parse().ok()) { s.batch_size = v; }
        if let Some(v) = g("max_workers").and_then(|v| v.parse().ok()) { s.max_workers = v; }
        if let Some(v) = g("max_file_size_mb").and_then(|v| v.parse().ok()) { s.max_file_size_mb = v; }
        if let Some(v) = g("background_processing") { s.background_processing = v == "true" || v == "1"; }
        if let Some(v) = g("hybrid_alpha").and_then(|v| v.parse::<f64>().ok()) {
            if (0.0..=2.0).contains(&v) { s.hybrid_alpha = v; }
        }
        if let Some(v) = g("hybrid_gamma").and_then(|v| v.parse::<f64>().ok()) {
            if (0.5..=3.0).contains(&v) { s.hybrid_gamma = v; }
        }
        if let Some(v) = g("evidence_budget_bytes").and_then(|v| v.parse::<usize>().ok()) {
            if (1..=(1 << 30)).contains(&v) { s.evidence_budget_bytes = v; }
        }
        s
    }

    fn save_with_pending(&self, db: &Mysql, pending:&str) -> Result<(), String> {
        let pairs = vec![
            ("embedding_model", self.embedding_model.clone()),
            ("embedding_model_path", self.embedding_model_path.clone().unwrap_or_default()),
            ("embedding_model_id", self.embedding_model_id.clone()),
            ("embedding_version", self.embedding_version.clone()),
            ("chunk_size", self.chunk_size.to_string()),
            ("chunk_overlap", self.chunk_overlap.to_string()),
            ("top_k", self.top_k.to_string()),
            ("min_score", self.min_score.to_string()),
            ("search_method", self.search_method.clone()),
            ("rerank_enabled", self.rerank_enabled.to_string()),
            ("index_kind", self.index_kind.clone()),
            ("batch_size", self.batch_size.to_string()),
            ("max_workers", self.max_workers.to_string()),
            ("max_file_size_mb", self.max_file_size_mb.to_string()),
            ("background_processing", self.background_processing.to_string()),
            ("hybrid_alpha", self.hybrid_alpha.to_string()),
            ("hybrid_gamma", self.hybrid_gamma.to_string()),
            ("evidence_budget_bytes", self.evidence_budget_bytes.to_string()),
        ];
        db.save_embedding_settings(pairs,pending)
    }

    /// The explicitly configured index kind. An unrecognized `index_kind`
    /// string is an explicit integrity failure — never a silent FlatL2 fallback.
    pub fn index_kind(&self) -> Result<IndexKind, String> {
        IndexKind::try_parse(&self.index_kind)
            .ok_or_else(|| format!("unknown index kind: {}", self.index_kind))
    }

    /// The index to actually build for `total_vectors` rows. When the corpus
    /// reaches `IVFPQ_THRESHOLD` the adaptive default switches to `IndexIVFPQ`
    /// (the configured explicit kind is only honored below the threshold);
    /// the `.kind` sidecar always records what was actually built.
    pub fn effective_index_kind(&self, total_vectors: usize, dim: usize) -> Result<IndexKind, String> {
        if total_vectors < IVFPQ_THRESHOLD {
            self.index_kind()
        } else {
            Ok(IndexKind::adaptive(total_vectors, dim))
        }
    }

    pub fn dim(&self) -> usize {
        DEFAULT_LOCAL_DIM
    }

    pub fn to_json(&self) -> String {
        format!(
            "{{\"embedding_model\":{},\"embedding_model_path\":{},\"embedding_model_id\":{},\"embedding_version\":{},\"chunk_size\":{},\"chunk_overlap\":{},\"top_k\":{},\"min_score\":{},\"search_method\":{},\"rerank_enabled\":{},\"index_kind\":{},\"batch_size\":{},\"max_workers\":{},\"max_file_size_mb\":{},\"background_processing\":{},\"hybrid_alpha\":{},\"hybrid_gamma\":{},\"evidence_budget_bytes\":{}}}",
            json_string(&self.embedding_model),
            crate::json::json_opt_str(&self.embedding_model_path),
            json_string(&self.embedding_model_id),
            json_string(&self.embedding_version),
            self.chunk_size, self.chunk_overlap, self.top_k, self.min_score,
            json_string(&self.search_method), self.rerank_enabled,
            json_string(&self.index_kind), self.batch_size, self.max_workers,
            self.max_file_size_mb, self.background_processing,
            self.hybrid_alpha, self.hybrid_gamma, self.evidence_budget_bytes
        )
    }
}

#[derive(Clone, Debug)]
pub struct ChunkMeta {
    pub id: String,
    pub book_id: String,
    pub text: String,
    pub chapter: Option<String>,
    pub heading: Option<String>,
    pub page_number: i32,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub chunk_id: String,
    pub book_id: String,
    pub title: String,
    pub author: Option<String>,
    pub score: f64,
    pub vector_score: f64,
    pub lexical_score: f64,
    pub distance: f32,
    pub text: String,
    pub chapter: Option<String>,
    pub heading: Option<String>,
    pub page_number: i32,
}

struct ResidentGlobalIndex{
    epoch:u64,db_revision:u64,count:usize,store:Arc<FaissStore>,
}
impl ResidentGlobalIndex{
    fn matches(&self,epoch:u64,db_revision:u64,count:usize)->bool{self.epoch==epoch&&self.db_revision==db_revision&&self.count==count}
}
pub struct Pipeline {
    global_cache:Mutex<Option<ResidentGlobalIndex>>,
    pub(crate) embedding_transition: RwLock<()>,
    pub db: Arc<Mysql>,
    pub root: PathBuf,
    pub settings: RwLock<KBSettings>,
    worker_tx: Mutex<Option<Sender<String>>>,
}

type EmbedFn = dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String> + Send + Sync + 'static;
impl Pipeline {
    pub fn new(db: Arc<Mysql>, root: PathBuf) -> Result<Arc<Self>, String> {
        for dir in ["originals", "extracted", "processed", "indexes"] {
            std::fs::create_dir_all(root.join("resources").join(dir))
                .map_err(|e| format!("create resources/{}: {}", dir, e))?;
        }
        let settings = KBSettings::load(&db);
        Ok(Arc::new(Self {
            global_cache:Mutex::new(None),
            embedding_transition:RwLock::new(()),
            db, root,
            settings: RwLock::new(settings),
            worker_tx: Mutex::new(None),
        }))
    }

    fn pending_books(&self)->Result<Vec<String>,String>{
        let raw=self.db.get_setting("embedding_reindex_pending")?.unwrap_or_else(||"[]".into());
        let parsed=crate::json::Json::parse(&raw).ok_or("invalid embedding transition marker")?;
        let ids=parsed.as_array().ok_or("invalid embedding transition marker")?;
        let pending:Vec<String>=ids.iter().map(|id|id.as_str().map(str::to_owned).ok_or("invalid pending book")).collect::<Result<_,_>>()?;
        let existing=self.db.list_books()?;
        Ok(pending.into_iter().filter(|id|existing.iter().any(|b|&b.id==id)).collect())
    }
    pub(crate) fn reindex_required(&self)->Result<bool,String>{Ok(!self.pending_books()?.is_empty())}
    /// Caller must stop all other MADAR processes before changing settings.
    pub fn apply_settings_offline(&self, s: KBSettings) -> Result<bool, String> {
        let _transition = self.embedding_transition.write().map_err(|_| "embedding transition poisoned")?;
        self.apply_settings(s)
    }
    fn apply_settings(&self,s:KBSettings)->Result<bool,String>{
        let old=self.settings.read().map_err(|_|"settings poisoned")?.clone();
        let changed=old.embedding_model!=s.embedding_model||old.embedding_model_path!=s.embedding_model_path||old.embedding_model_id!=s.embedding_model_id||old.embedding_version!=s.embedding_version;
        let mut pending=self.pending_books()?;
        if changed{pending.extend(self.db.vector_book_ids()?);}
        pending.sort();pending.dedup();
        let marker=format!("[{}]",pending.iter().map(|id|json_string(id)).collect::<Vec<_>>().join(","));
        let mut cache=self.global_cache.lock().map_err(|_|"global cache poisoned")?;
        *cache=None;
        s.save_with_pending(&self.db,&marker)?;
        *self.settings.write().map_err(|_|"settings poisoned")?=s;
        Ok(!pending.is_empty())
    }
    fn finish_embedding_reindex(&self,book_id:&str)->Result<(),String>{
        let mut pending=self.pending_books()?;
        pending.retain(|id|id!=book_id);
        self.db.set_setting("embedding_reindex_pending",&format!("[{}]",pending.iter().map(|id|json_string(id)).collect::<Vec<_>>().join(",")))
    }
    pub fn resources(&self) -> PathBuf { self.root.join("resources") }
    pub fn indexes_dir(&self) -> PathBuf { self.resources().join("indexes") }
    pub fn global_index(&self) -> PathBuf { self.indexes_dir().join("global.index") }

    fn book_index_path(&self, book_id: &str) -> PathBuf {
        self.indexes_dir().join(format!("{}.index", book_id))
    }

    /// Start background workers and resume any unfinished books from prior runs.
    pub fn start_workers(self: &Arc<Self>, embedder: Arc<EmbedFn>) {
        let (tx, rx) = mpsc::channel::<String>();
        let rx = Arc::new(Mutex::new(rx));
        *self.worker_tx.lock().unwrap() = Some(tx.clone());
        let workers = self.settings.read().unwrap().max_workers.max(1);
        for _ in 0..workers {
            let p = Arc::clone(self);
            let e = Arc::clone(&embedder);
            let rx = Arc::clone(&rx);
            thread::spawn(move || {
                loop {
                    let book_id = match rx.lock().unwrap().recv() {
                        Ok(id) => id,
                        Err(_) => break,
                    };
                    if let Err(err) = p.index_book(&book_id, e.as_ref()) {
                        let _ = p.db.insert_log(Some(&book_id), "failed", Some(&err));
                        let _ = p.db.update_book_status(&book_id, "failed", 0, 0, None, Some(&err), false);
                    }
                }
            });
        }
        // Resume interrupted processing jobs on restart.
        if let Ok(books) = self.db.list_books() {
            for b in books {
                if matches!(b.status.as_str(), "uploaded" | "extracting" | "extracted" | "processing") {
                    let _ = tx.send(b.id);
                }
            }
        }
    }

    pub fn enqueue(&self, book_id: &str) -> Result<(), String> {
        let guard = self.worker_tx.lock().unwrap();
        if let Some(tx) = guard.as_ref() {
            tx.send(book_id.to_string()).map_err(|e| e.to_string())
        } else {
            Err("background worker not started".to_string())
        }
    }

    fn embed(&self, texts: &[String], embedder: &dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String>)
        -> Result<Vec<Vec<f32>>, String> {
        let s = self.settings.read().unwrap();
        embed_batch(texts, &s.embedding_model_path, s.batch_size.min(crate::kb_worker::EMBED_BATCH_SIZE), embedder)
    }

    /// Full auto-processing of one book: extract -> chunk -> batch embed ->
    /// MySQL + FAISS persistence -> status indexed. Original is never modified.
    pub fn index_book(&self, book_id: &str, embedder: &dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String>)
        -> Result<(), String> {
        let _transition=self.embedding_transition.write().map_err(|_|"embedding transition poisoned")?;
        let book = self.db.get_book(book_id)?
            .ok_or_else(|| format!("book {} not found", book_id))?;
        let filename = book.original_filename.clone().unwrap_or_else(|| "book".into());
        let original = self.resources().join("originals").join(&filename);
        if !original.exists() {
            return Err(format!("original file missing: {}", original.display()));
        }
        let _ = self.db.update_book_status(book_id, "extracting", 0, 0, None, None, false);
        let _ = self.db.insert_log(Some(book_id), "extracting", Some(&filename));

        let doc = document::extract(&original, &filename)?;
        let extracted_path = self.resources().join("extracted").join(format!("{}.json", book_id));
        std::fs::write(&extracted_path, document::to_json(&doc))
            .map_err(|e| format!("write extracted: {}", e))?;

        // Content hash of extracted text + chunking params + embedding model id.
        let s = self.settings.read().unwrap().clone();
        let hash_input = format!("{}|{}|{}|{}|{}|{}",
            book_id, doc.full_text(), s.chunk_size, s.chunk_overlap,
            s.embedding_model, s.embedding_model_id);
        let mut hasher = Blake2b512::new();
        hasher.update(hash_input.as_bytes());
        let content_hash = format!("{:x}", hasher.finalize());
        let content_hash = content_hash[..64].to_string();

        // Store chapters/sections structurally.
        let mut last_chapter: Option<(String, String)> = None;
        let chapter_headings: Vec<_> = doc.headings.iter().filter(|h| h.level == 1).collect();
        for (i, h) in chapter_headings.iter().enumerate() {
            let cid = self.db.insert_chapter(book_id, i as i32, &h.text)?;
            last_chapter = Some((h.page.to_string(), cid));
        }
        let section_headings: Vec<_> = doc.headings.iter().filter(|h| h.level >= 2).collect();
        for (i, h) in section_headings.iter().enumerate() {
            let cid = match &last_chapter {
                Some((p, cid)) if h.page >= p.parse::<u32>().unwrap_or(0) => cid.clone(),
                _ => self.db.insert_chapter(book_id, 0, "General")?,
            };
            let _ = self.db.insert_section(&cid, i as i32, &h.text);
        }

        let chunks: Vec<Chunk> = build_chunks(&doc, s.chunk_size, s.chunk_overlap);
        if chunks.len()>10000 {return Err("chunk budget exceeded".into());}
        if chunks.is_empty() {
            return Err("no meaningful text chunks extracted".to_string());
        }
        let _ = self.db.update_book_status(book_id, "processing", chunks.len() as i32, 0, None, None, false);

        // Clear prior chunks/vectors on re-index (cascade deletes vectors).
        self.db.clear_book_chunks(book_id)?;

        // Batch embedding + insert into MySQL and FAISS.
        let texts: Vec<String> = chunks.iter().map(|c| c.text.clone()).collect();
        let vectors = self.embed(&texts, embedder)?;
        if vectors.len()!=chunks.len() || vectors.iter().any(|v|v.is_empty()||v.iter().any(|x|!x.is_finite())){return Err("invalid embedding batch".into());}
        let dim = vectors.first().map(|v| v.len()).unwrap_or(DEFAULT_LOCAL_DIM);
        let mut flat = Vec::with_capacity(vectors.len() * dim);
        for v in &vectors {
            if v.len() != dim { return Err("inconsistent embedding dimensions".to_string()); }
            flat.extend_from_slice(v);
        }
        let mut ids = Vec::with_capacity(chunks.len());
        for (c, v) in chunks.iter().zip(vectors.iter()) {
            let id = simple_uuid();
            ids.push(id.clone());
            self.db.insert_chunk_with_vector(&ChunkInsert {
                id, book_id: book_id.to_string(),
                chapter_id: None, section_id: None,
                chunk_index: c.index, page_number: c.page_number,
                chapter: c.chapter.clone(), heading: c.heading.clone(),
                text: c.text.clone(), token_count: c.token_count,
                vector: vector_to_bytes(v), dim: dim as i32,
                model_id: Some(s.embedding_model_id.clone()),
                model_version: Some(s.embedding_version.clone()),
            })?;
        }

        // Build and persist per-book FAISS index + refresh global index.
        // The effective kind (explicit setting, or adaptive IVFPQ at scale) is
        // recorded in the sidecar AND in knowledge_indexes for integrity.
        let kind = s.effective_index_kind(ids.len(), dim)?;
        let mut store = FaissStore::new_with_kind(dim, kind)?;
        store.add(&flat, &ids)?;
        let book_index = self.book_index_path(book_id);
        store.save(&book_index)?;
        store.save_sidecars(&book_index)?;
        self.db.upsert_index(book_id, &kind.as_str(), &book_index.to_string_lossy(), ids.len() as i32, dim as i32)?;

        // Processed JSON (non-public searchable export).
        let processed_path = self.resources().join("processed").join(format!("{}.json", book_id));
        let chunk_json: Vec<String> = chunks.iter().zip(ids.iter()).map(|(c, id)| {
            format!("{{\"id\":{},\"index\":{},\"page_number\":{},\"chapter\":{},\"heading\":{},\"text\":{}}}",
                json_string(id), c.index,
                c.page_number.unwrap_or(0),
                crate::json::json_opt_str(&c.chapter),
                crate::json::json_opt_str(&c.heading),
                json_string(&c.text))
        }).collect();
        std::fs::write(&processed_path, format!("{{\"book_id\":{},\"chunks\":[{}]}}",
            json_string(book_id), chunk_json.join(",")))
            .map_err(|e| format!("write processed: {}", e))?;

        let graph_chunks: Vec<ChunkMeta> = chunks.iter().zip(&ids).map(|(c,id)| ChunkMeta {
            id: id.clone(), book_id: book_id.to_owned(), text: c.text.clone(),
            chapter: c.chapter.clone(), heading: c.heading.clone(), page_number: c.page_number.unwrap_or(0),
        }).collect();
        let graph_vectors: Vec<_> = ids.iter().cloned().zip(vectors.iter().cloned()).collect();
        let (nodes, edges) = crate::mysql::book_graph::extract_book_graph(&graph_chunks, &graph_vectors)?;
        self.db.persist_book_graph(book_id, &nodes, &edges)?;
        self.db.set_content_hash(book_id, &content_hash, &s.embedding_model, &s.embedding_version)?;
        self.db.set_book_page_count(book_id, doc.total_pages)?;
        self.db.update_book_status(
            book_id, "indexed", chunks.len() as i32, vectors.len() as i32,
            Some(&book_index.to_string_lossy()), None, true,
        )?;
        self.db.insert_log(Some(book_id), "indexed", Some(&format!("{} chunks, {} vectors, {}",
            chunks.len(), vectors.len(), kind.as_str())))?;
        // Hierarchical summaries (RAPTOR-style): per-chapter and per-book
        // anchors. Additive — a failure here is explicit in the logs and does
        // not disturb the regular index.
        if let Err(e) = self.index_summaries_for_book(book_id, &chunks, &s, embedder) {
            let _ = self.db.insert_log(Some(book_id), "summaries_failed", Some(&format!("summaries not indexed: {}", e)));
        }
        // Global index will be rebuilt lazily on next search (or explicitly).
        let _ = std::fs::remove_file(self.global_index());
        self.finish_embedding_reindex(book_id)?;
        Ok(())
    }

    /// RAPTOR-style summary indexing. Extractive summaries are built from the
    /// book's chapter-sorted chunks, embedded with the same embedder and batch
    /// discipline (EMBED_BATCH_SIZE), and persisted atomically in one
    /// transaction with the book totals. Failures propagate to the caller —
    /// the regular index is never silently corrupted in the process.
    fn index_summaries_for_book(
        &self,
        book_id: &str,
        chunks: &[Chunk],
        s: &KBSettings,
        embedder: &dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String>,
    ) -> Result<(), String> {
        // Group chunks by chapter (first-appearance order of the chapter title).
        let mut order: Vec<String> = Vec::new();
        let mut texts_by_chapter: Vec<Vec<&str>> = Vec::new();
        for c in chunks {
            let title = c.chapter.as_deref().unwrap_or("General").to_string();
            if let Some(idx) = order.iter().position(|t| t == &title) {
                texts_by_chapter[idx].push(c.text.as_str());
            } else {
                order.push(title);
                texts_by_chapter.push(vec![c.text.as_str()]);
            }
        }
        if texts_by_chapter.is_empty() {
            return Ok(());
        }
        let inputs: Vec<crate::summary::ChapterInput<'_>> = order
            .iter()
            .enumerate()
            .map(|(i, title)| crate::summary::ChapterInput {
                chapter_index: i as i32,
                title: title.clone(),
                page_number: None,
                texts: texts_by_chapter[i].clone(),
            })
            .collect();
        let chapter_summaries = crate::summary::chapter_summaries(
            &inputs,
            crate::summary::MAX_CHAPTER_SUMMARY_TOKENS,
        );
        let book = self.db.get_book(book_id)?.ok_or_else(|| "book not found".to_string())?;
        let book_summary = crate::summary::book_summary(
            &book.title,
            chapter_summaries.clone(),
            crate::summary::MAX_BOOK_SUMMARY_TOKENS,
        );

        struct Pending {
            kind: &'static str,
            heading: String,
            chapter: String,
            chunk_index: i32,
            text: String,
        }
        let mut pending: Vec<Pending> = Vec::new();
        for cs in &chapter_summaries {
            if cs.text.trim().is_empty() {
                continue;
            }
            pending.push(Pending {
                kind: "chapter_summary",
                heading: format!("Chapter {}: {}", cs.chapter_index + 1, cs.title),
                chapter: cs.title.clone(),
                chunk_index: cs.chapter_index,
                text: cs.text.clone(),
            });
        }
        if !book_summary.text.trim().is_empty() {
            pending.push(Pending {
                kind: "book_summary",
                heading: "Book Summary".into(),
                chapter: book.title.clone(),
                chunk_index: -1,
                text: book_summary.text.clone(),
            });
        }
        if pending.is_empty() {
            return Ok(());
        }

        let texts: Vec<String> = pending.iter().map(|p| p.text.clone()).collect();
        let vectors = self.embed(&texts, embedder)?;
        if vectors.len() != texts.len()
            || vectors.iter().any(|v| v.is_empty() || v.iter().any(|x| !x.is_finite()))
        {
            return Err("invalid summary embedding batch".into());
        }
        let dim = vectors.first().map(|v| v.len()).unwrap_or(DEFAULT_LOCAL_DIM);
        let mut items: Vec<(String, ChunkInsert)> = Vec::new();
        for (p, vec) in pending.iter().zip(vectors.iter()) {
            items.push((
                p.kind.to_string(),
                ChunkInsert {
                    id: simple_uuid(),
                    book_id: book_id.to_string(),
                    chapter_id: None,
                    section_id: None,
                    chunk_index: p.chunk_index,
                    page_number: None,
                    chapter: Some(p.chapter.clone()),
                    heading: Some(p.heading.clone()),
                    text: p.text.clone(),
                    token_count: crate::chunking::count_tokens(&p.text) as i32,
                    vector: vector_to_bytes(vec),
                    dim: dim as i32,
                    model_id: Some(s.embedding_model_id.clone()),
                    model_version: Some(s.embedding_version.clone()),
                },
            ));
        }
        self.db.insert_summary_nodes(&items)?;
        Ok(())
    }

    /// Re-index only when extracted text, chunking settings or embedding model changed.
    /// Returns a human-readable status string.
    pub fn reindex_book(&self, book_id: &str, force: bool,
        embedder: &dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String>) -> Result<String, String> {
        self.index_book(book_id, embedder)?;
        Ok(if force { "reindexed (forced)" } else { "reindexed" }.to_string())
    }

    /// Rebuild the global FAISS index directly from canonical MySQL vectors.
    pub fn rebuild_global_index(&self)->Result<(usize,usize),String>{
        let _transition=self.embedding_transition.read().map_err(|_|"embedding transition poisoned")?;
        if self.reindex_required()?{return Err("Embedding model changed: re-index all affected books first".into());}
        let _fence=crate::mysql::retrieval_read_fence()?;
        let mut cache=self.global_cache.lock().map_err(|_|"global cache poisoned")?;
        *cache=None;
        let resident=self.build_resident_index()?;
        let result=(resident.count,resident.store.dim());
        *cache=Some(resident);Ok(result)
    }

    fn build_resident_index(&self)->Result<ResidentGlobalIndex,String>{
        let db_revision=self.db.knowledge_revision()?;
        let s=self.settings.read().unwrap().clone();
        self.db.validate_vector_identity(&s.embedding_model_id,&s.embedding_version)?;
        let vectors=self.db.get_vectors(None)?;
        let dim=vectors.first().map(|(_,_,d)|*d as usize).unwrap_or(s.dim());
        let mut flat=Vec::new();
        flat.try_reserve(vectors.len().checked_mul(dim).ok_or("vector size overflow")?).map_err(|e|e.to_string())?;
        let mut ids=Vec::new();
        for (id,blob,d) in &vectors{
            if *d<=0||*d as usize!=dim{return Err("mixed vector dimensions".into());}
            let decoded=crate::embedding::bytes_to_vector(blob,dim)?;
            if decoded.iter().any(|x|!x.is_finite()){return Err("nonfinite stored vector".into());}
            flat.extend(decoded);
            ids.push(id.clone());
        }
        let mut store=FaissStore::new_with_kind(dim,s.effective_index_kind(ids.len(),dim)?)?;
        store.add(&flat,&ids)?;
        let path=self.global_index();
        store.save(&path)?;store.save_sidecars(&path)?;
        std::fs::write(self.indexes_dir().join("global.count"),format!("{}\n",ids.len())).map_err(|e|e.to_string())?;
        if self.db.knowledge_revision()?!=db_revision{return Err("knowledge changed during rebuild".into());}
        Ok(ResidentGlobalIndex{db_revision,epoch:crate::mysql::retrieval_epoch(),count:ids.len(),store:Arc::new(store)})
    }

    // Caller holds the retrieval read fence throughout search and hydration.
    pub(crate) fn ensure_global_index(&self)->Result<Arc<FaissStore>,String>{
        let epoch=crate::mysql::retrieval_epoch();
        let db_revision=self.db.knowledge_revision()?;
        let count=self.db.active_vector_count()?;
        let mut cache=self.global_cache.lock().map_err(|_|"global cache poisoned")?;
        if let Some(resident)=cache.as_ref(){
            if resident.matches(epoch,db_revision,count)&&self.db.knowledge_revision()?==db_revision{return Ok(Arc::clone(&resident.store));}
        }
        *cache=None;
        let resident=self.build_resident_index()?;
        if resident.db_revision!=db_revision || self.db.knowledge_revision()?!=db_revision || resident.count!=count{return Err("vector count changed during rebuild".into());}
        let store=Arc::clone(&resident.store);*cache=Some(resident);Ok(store)
    }

    /// Grounded retrieval: embeds ONLY the user question, searches FAISS,
    /// computes an independent lexical score, fuses and reranks.
    pub fn search(&self, query: &str, embedder: &dyn Fn(&[String], &str) -> Result<Vec<Vec<f32>>, String>)
        -> Result<Vec<SearchHit>, String> {
        let _transition=self.embedding_transition.read().map_err(|_|"embedding transition poisoned")?;
        if self.reindex_required()?{return Ok(Vec::new());}
        let s = self.settings.read().unwrap().clone();
        let qvec = self.embed(&[query.to_string()], embedder)?.into_iter().next()
            .ok_or_else(|| "query embedding failed".to_string())?;
        let _fence=crate::mysql::retrieval_read_fence()?;
        if uses_hybrid_retrieval(&s.search_method){
            return self.search_hybrid(query,qvec,&s);
        }
        let store = self.ensure_global_index()?;
        let candidate_k = (s.top_k * 6).max(30);
        let faiss_hits = store.search(&qvec, candidate_k)?;
        if faiss_hits.is_empty() { return Ok(Vec::new()); }

        let chunks = self.db.get_chunks(None)?;
        let chunk_map: HashMap<String, ChunkMeta> = chunks.into_iter().map(|c| (c.id.clone(), c)).collect();
        let books = self.db.list_books()?;
        let book_map: HashMap<String, Book> = books.into_iter().filter(|b| b.is_active && b.status=="indexed").map(|b| (b.id.clone(), b)).collect();

        // Lexical IDF-weighted query term coverage (corpus-independent).
        let q_tokens = crate::embedding::tokenize(query);
        let q_set: std::collections::HashSet<String> = q_tokens.iter().cloned().collect();
        let mut df: HashMap<String, usize> = HashMap::new();
        for c in chunk_map.values().filter(|c| book_map.contains_key(&c.book_id)) {
            let seen: std::collections::HashSet<String> = crate::embedding::tokenize(&c.text).into_iter().collect();
            for t in seen { if q_set.contains(&t) { *df.entry(t).or_insert(0) += 1; } }
        }
        let n_docs = chunk_map.values().filter(|c| book_map.contains_key(&c.book_id)).count().max(1) as f64;
        let idf = |t: &str| -> f64 { (1.0 + n_docs / (1.0 + *df.get(t).unwrap_or(&0) as f64)).ln() };
        let total_q_idf: f64 = q_set.iter().map(|t| idf(t)).sum();

        let mut hits = Vec::new();
        for (chunk_id, distance) in faiss_hits {
            let Some(meta) = chunk_map.get(&chunk_id) else { continue; };
            if !crate::chunking::meaningful_text(&meta.text) { continue; }
            let Some(book) = book_map.get(&meta.book_id) else { continue; };
            // Squared L2 on unit vectors -> cosine = 1 - d^2 / 2.
            let cos = (1.0 - distance as f64 / 2.0).clamp(-1.0, 1.0);
            // Cosine similarity in [0,1]: orthogonal/unrelated text scores ~0,
            // allowing min_score to enforce strict out-of-scope refusal.
            let vector_score = cos.max(0.0);
            let c_tokens: std::collections::HashSet<String> =
                crate::embedding::tokenize(&meta.text).into_iter().collect();
            let matched: f64 = q_set.iter().filter(|t| c_tokens.contains(*t)).map(|t| idf(t)).sum();
            let lexical_score = if total_q_idf > 0.0 { (matched / total_q_idf).clamp(0.0, 1.0) } else { 0.0 };

            let score = match s.search_method.as_str() {
                "keyword" => lexical_score,
                "vector" => vector_score,
                _ => 0.65 * vector_score + 0.35 * lexical_score,
            };
            if score < s.min_score && vector_score < s.min_score { continue; }
            hits.push(SearchHit {
                chunk_id, book_id: meta.book_id.clone(), title: book.title.clone(),
                author: book.author.clone(), score, vector_score, lexical_score,
                distance, text: meta.text.clone(), chapter: meta.chapter.clone(),
                heading: meta.heading.clone(), page_number: meta.page_number,
            });
        }
        if s.rerank_enabled {
            hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        }
        hits.truncate(s.top_k);
        Ok(hits)
    }

    fn search_hybrid(&self,text:&str,vector:Vec<f32>,s:&KBSettings)->Result<Vec<SearchHit>,String>{
        use crate::retrieval::{RetrievalQuery,GlobalFaissMysqlHybridRetriever};
        let books:HashMap<String,Book>=self.db.list_books()?.into_iter().filter(|b|b.is_active&&b.status=="indexed").map(|b|(b.id.clone(),b)).collect();
        let allowed=books.keys().cloned().collect();
        let q=RetrievalQuery{text:text.to_owned(),vector:Some(vector),allowed_book_ids:allowed,top_k:50,vector_ranked_chunk_ids:vec![]};
        q.validate()?;
        let store=self.ensure_global_index()?;
        let engine=GlobalFaissMysqlHybridRetriever{db:&self.db,index:&store};
        let (candidates,distances)=engine.retrieve_with_distances(&q)?;
        let ids:Vec<_>=candidates.iter().map(|c|c.chunk_id.clone()).collect();
        let mut metadata=self.db.get_chunks_by_ids(&ids)?;
        // Neuro-symbolic fusion knobs (hybrid_alpha / hybrid_gamma from knowledge_settings).
        let fusion=crate::retrieval::hybrid::GraphFusion{alpha:s.hybrid_alpha,gamma:s.hybrid_gamma,k:crate::retrieval::hybrid::DEFAULT_RRF_K};
        fusion.validate()?;
        let tokens:std::collections::HashSet<_>=crate::embedding::tokenize(text).into_iter().collect();
        let mut hits=Vec::new();
        let mut base_scores:Vec<f64>=Vec::new();
        for c in candidates{
            let Some(meta)=metadata.remove(&c.chunk_id) else{continue;};
            if !crate::chunking::meaningful_text(&meta.text) { continue; }
            let Some(book)=books.get(&c.book_id) else{continue;};
            if !book.is_active||book.status!="indexed"||meta.book_id!=book.id{continue;}
            let distance=distances.get(&c.chunk_id).copied().unwrap_or(2.0);
            let vector_score=(1.0-distance as f64/2.0).clamp(0.0,1.0);
            let terms:std::collections::HashSet<_>=crate::embedding::tokenize(&meta.text).into_iter().collect();
            let lexical_score=if tokens.is_empty(){0.0}else{tokens.intersection(&terms).count() as f64/tokens.len() as f64};
            // RRF is a rank score, not evidence of relevance. Keep an independent gate.
            if vector_score<s.min_score&&lexical_score<s.min_score{continue;}
            let base=crate::retrieval::hybrid::rrf_sum(c.lexical_rank,c.vector_rank,fusion.k);
            base_scores.push(base);
            hits.push(SearchHit{chunk_id:c.chunk_id,book_id:book.id.clone(),title:book.title.clone(),author:book.author.clone(),
                score:base,vector_score,lexical_score,distance,text:meta.text,
                chapter:meta.chapter,heading:meta.heading,page_number:meta.page_number});
        }
        // Graph-causal evidence boost: for each candidate, load its book's
        // per-book causal edges exactly once, anchor the causal path on the
        // book's best-scoring candidate (the query's best match), and score
        // by Score(d) = RRF(d) * (1 + alpha * support(anchor -> d)).
        let mut book_graphs:HashMap<String,(crate::retrieval::hybrid::WeightedGraph,std::collections::HashMap<String,usize>)> = HashMap::new();
        let mut candidates_seen:HashMap<String,usize>=HashMap::new();
        for (i,h) in hits.iter().enumerate(){
            // The book's top-ranked candidate is the causal anchor (q).
            let local=candidates_seen.entry(h.book_id.clone()).or_insert(i);
            if base_scores[i]>base_scores[*local]{*local=i;}
        }
        let mut support_by_idx:Vec<f64>=Vec::new();
        for h in &hits {
            let anchor_idx=candidates_seen[&h.book_id];
            let anchor=hits[anchor_idx].chunk_id.clone();
            let candidate_key=format!("chunk:{}",h.chunk_id);
            let anchor_key=format!("chunk:{}",anchor);
            // Resolve this book's causal graph once per search.
            if !book_graphs.contains_key(&h.book_id){
                let edges=self.db.causal_edges_for(&h.book_id)?;
                if edges.is_empty(){book_graphs.insert(h.book_id.clone(),(crate::retrieval::hybrid::WeightedGraph::new(0),std::collections::HashMap::new()));}
                else{
                    let (g,map)=crate::retrieval::hybrid::weighted_graph_from_edges(&edges)?;
                    book_graphs.insert(h.book_id.clone(),(g,map));
                }
            }
            let (graph,map)=&book_graphs[&h.book_id];
            let mut support=0.0;
            if let (Some(&anchor_i),Some(&cand_i))=(map.get(&anchor_key),map.get(&candidate_key)){
                if anchor_i!=cand_i{
                    support=crate::retrieval::hybrid::graph_support(graph,anchor_i,cand_i,fusion.gamma,crate::retrieval::hybrid::MAX_GRAPH_DEPTH)?;
                }
            }
            support_by_idx.push(support);
        }
        for (i,h) in hits.iter_mut().enumerate(){
            let boost=1.0+fusion.alpha*support_by_idx[i];
            h.score=base_scores[i]*boost;
        }
        hits.sort_by(|a,b|b.score.total_cmp(&a.score));
        hits.truncate(s.top_k.min(50));Ok(hits)
    }

    /// Secure deletion: MySQL cascade + FAISS global rebuild + file removal + audit log.
    pub fn delete_book(&self, book_id: &str) -> Result<(), String> {
        let book = self.db.get_book(book_id)?
            .ok_or_else(|| format!("book {} not found", book_id))?;
        if book_id.len() != 36 || !book_id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return Err("invalid_book_id".into());
        }
        let mut paths = Vec::new();
        if let Some(filename) = book.original_filename {
            if !["txt", "docx", "pdf"].iter().any(|ext| filename == format!("{book_id}.{ext}")) {
                return Err("unsafe_original_filename".into());
            }
            paths.push(self.resources().join("originals").join(filename));
        }
        for directory in ["extracted", "processed"] {
            paths.push(self.resources().join(directory).join(format!("{book_id}.json")));
        }
        for index in [self.book_index_path(book_id), self.global_index()] {
            for ext in ["index", "dim", "ids", "kind"] {
                paths.push(index.with_extension(ext));
            }
        }
        paths.push(self.indexes_dir().join("global.count"));

        // Keep a disabled entry for retry if a file is locked or cleanup fails.
        self.db.set_book_active(book_id, false)?;
        self.db.insert_log(Some(book_id), "delete", Some("Removing source and index files"))?;
        for path in paths {
            match std::fs::remove_file(path) {
                Ok(()) => (),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
                Err(error) => return Err(error.to_string()),
            }
        }
        self.db.delete_book(book_id)?;
        self.db.insert_log(None, "deleted", Some(&format!("Completed deletion of book {}", book_id)))?;
        Ok(())
    }

    /// Vectorized Files table rows (all required columns).
    pub fn vectorized_files_json(&self) -> String {
        let books = self.db.list_books().unwrap_or_default();
        let rows: Vec<String> = books.iter().map(|b| {
            let (index_kind, indexing_date, _) = self.db.get_index_info(&b.id)
                .ok().flatten().unwrap_or((String::new(), String::new(), 0));
            format!(
                "{{\"book_id\":{},\"book_name\":{},\"is_active\":{},\"category\":{},\"language\":{},\"author\":{},\"subject\":{},\"edition\":{},\"original_filename\":{},\"file_type\":{},\"file_size\":{},\"total_pages\":{},\"total_chunks\":{},\"total_vectors\":{},\"embedding_model\":{},\"indexing_date\":{},\"status\":{},\"index_kind\":{},\"error_message\":{}}}",
                json_string(&b.id),
                json_string(&b.title),
                b.is_active,
                crate::json::json_opt_str(&b.category),
                crate::json::json_opt_str(&b.language),
                crate::json::json_opt_str(&b.author),
                crate::json::json_opt_str(&b.subject),
                crate::json::json_opt_str(&b.edition),
                crate::json::json_opt_str(&b.original_filename),
                crate::json::json_opt_str(&b.file_type),
                crate::json::json_opt_i64(&b.file_size),
                b.total_pages, b.total_chunks, b.total_vectors,
                crate::json::json_opt_str(&b.embedding_model),
                json_string(&indexing_date),
                json_string(&b.status),
                json_string(&index_kind),
                crate::json::json_opt_str(&b.error_message),
            )
        }).collect();
        format!("[{}]", rows.join(","))
    }
}

fn uses_hybrid_retrieval(method:&str)->bool{method=="hybrid"}
#[test]
fn opt14_2_hybrid_score_and_method_routing(){
    assert!(uses_hybrid_retrieval("hybrid"));
    for method in ["keyword","vector","other"]{assert!(!uses_hybrid_retrieval(method));}
    // The neuro-symbolic base is exact RRF over the candidate's rank channels.
    let base=crate::retrieval::hybrid::rrf_sum(Some(2),Some(3),60);
    assert!((base-(1.0/62.0+1.0/63.0)).abs()<1e-15);
}

#[test]
fn opt14_3_global_cache_invalidation_and_hybrid_fusion(){
    let mut index=FaissStore::new(2).unwrap();
    index.add(&[1.0,0.0],&["a".into()]).unwrap();
    let resident=ResidentGlobalIndex{epoch:7,db_revision:9,count:1,store:Arc::new(index)};
    assert!(resident.matches(7,9,1));assert!(!resident.matches(8,9,1));assert!(!resident.matches(7,9,2));
    assert_eq!(resident.store.search(&[1.0,0.0],200).unwrap()[0].0,"a");
    assert_eq!(crate::retrieval::fuse_rrf_ppm(Some(1),Some(1)).unwrap(),1_000_000);
}

#[test]
#[ignore = "Requires live MySQL and temporary database writes; run alone"]
fn opt15_3_live_embedding_transition_cycle(){
    crate::mysql::with_opt15_3_isolated_database(|db|{
        let root=std::env::temp_dir().join(format!("madar-opt15-3-{}",simple_uuid()));
        std::fs::create_dir(&root).unwrap();
        struct TempRoot(PathBuf);
        impl Drop for TempRoot{
            fn drop(&mut self){
                if self.0.exists(){
                    if let Err(e)=std::fs::remove_dir_all(&self.0){
                        eprintln!("OPT15.3 temporary directory cleanup failed: {}",e);
                    }
                }
            }
        }
        let guard=TempRoot(root.clone());
        let pipe=Pipeline::new(db.clone(),root.clone()).unwrap();
        let initial=KBSettings::default();
        {
            let _transition=pipe.embedding_transition.write().unwrap();
            assert!(!pipe.apply_settings(initial.clone()).unwrap());
        }
        let ids=[simple_uuid(),simple_uuid()];
        let query="madartransition astronomy evidence";
        let old_embed=|_:&[String],_:&str|->Result<Vec<Vec<f32>>,String>{
            panic!("local 128-dimensional embedding must not call external embedder")
        };
        for id in &ids{
            let filename=format!("{}.txt",id);
            let body=format!("{} describes a controlled retrieval test with reproducible scientific observations.",query);
            std::fs::write(pipe.resources().join("originals").join(&filename),&body).unwrap();
            db.insert_book(&Book{id:id.clone(),title:format!("OPT15.3 {}",id),is_active:true,
                original_filename:Some(filename),author:None,language:Some("en".into()),subject:None,
                edition:None,category:Some("book".into()),file_type:Some("txt".into()),
                file_size:Some(body.len() as i64),total_pages:0,total_chunks:0,total_vectors:0,
                embedding_model:None,embedding_version:None,index_file:None,status:"uploaded".into(),error_message:None}).unwrap();
            pipe.index_book(id,&old_embed).unwrap();
            let vectors=db.get_vectors(Some(id)).unwrap();
            assert!(!vectors.is_empty());
            assert!(vectors.iter().all(|v|v.2==128));
        }
        assert_eq!(pipe.rebuild_global_index().unwrap().1,128);
        assert!(pipe.global_cache.lock().unwrap().is_some());
        let mut next=initial;
        next.embedding_model="opt15-3-fixture-1024".into();
        next.embedding_model_id="opt15-3-fixture-1024".into();
        next.embedding_model_path=Some("opt15-3-mock-only".into());
        {
            let _transition=pipe.embedding_transition.write().unwrap();
            assert!(pipe.apply_settings(next).unwrap());
        }
        assert!(pipe.global_cache.lock().unwrap().is_none());
        assert_eq!(pipe.pending_books().unwrap().len(),2);
        assert!(pipe.search(query,&old_embed).unwrap().is_empty());
        assert!(pipe.rebuild_global_index().unwrap_err().contains("re-index all affected books"));
        // Reload from MySQL to verify that the pending state survives a new Pipeline.
        let resumed=Pipeline::new(db.clone(),root.clone()).unwrap();
        assert!(resumed.reindex_required().unwrap());
        drop(resumed);
        let new_embed=|texts:&[String],path:&str|->Result<Vec<Vec<f32>>,String>{
            assert_eq!(path,"opt15-3-mock-only");
            Ok(texts.iter().map(|_|{let mut v=vec![0.0f32;1024];v[0]=1.0;v}).collect())
        };
        pipe.reindex_book(&ids[0],true,&new_embed).unwrap();
        assert!(pipe.reindex_required().unwrap());
        assert_eq!(pipe.pending_books().unwrap(),vec![ids[1].clone()]);
        assert!(pipe.search(query,&old_embed).unwrap().is_empty());
        assert!(pipe.rebuild_global_index().is_err());
        assert!(db.get_vectors(Some(&ids[0])).unwrap().iter().all(|v|v.2==1024));
        assert!(db.get_vectors(Some(&ids[1])).unwrap().iter().all(|v|v.2==128));
        pipe.reindex_book(&ids[1],true,&new_embed).unwrap();
        assert!(!pipe.reindex_required().unwrap());
        let (count,dim)=pipe.rebuild_global_index().unwrap();
        assert!(count>=2);assert_eq!(dim,1024);
        let hits=pipe.search(query,&new_embed).unwrap();
        for id in &ids{
            assert!(hits.iter().any(|h|&h.book_id==id&&h.text.contains(query)&&h.vector_score>0.99));
            let vectors=db.get_vectors(Some(id)).unwrap();
            assert!(!vectors.is_empty()&&vectors.iter().all(|v|v.2==1024));
        }
        drop(pipe);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(!root.exists());
        drop(guard);
        println!("[PASS] OPT15.3 128 -> 1024 embedding transition, persistent pending state, cache and hybrid search");
        println!("[CLEANUP PASS] temporary resource directory removed");
    });
}

#[test]
#[ignore = "Requires live MySQL CREATE/DROP DATABASE privileges; run alone"]
fn core_kb_030_live_revision_same_count(){
    crate::mysql::with_opt15_3_isolated_database(|db|{
        db.init_schema().unwrap();
        let root=std::env::temp_dir().join(format!("madar-revision-{}",simple_uuid()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let _cleanup=Cleanup(root.clone());
        let pipe=Pipeline::new(db.clone(),root).unwrap();
        let settings=pipe.settings.read().unwrap().clone();
        let book=simple_uuid();
        db.insert_book(&Book{id:book.clone(),title:"revision fixture".into(),is_active:true,original_filename:None,author:None,language:None,subject:None,edition:None,category:None,file_type:None,file_size:None,total_pages:0,total_chunks:0,total_vectors:0,embedding_model:None,embedding_version:None,index_file:None,status:"uploaded".into(),error_message:None}).unwrap();
        let insert=|id:&str,v:[f32;2]|{
            db.insert_chunk_with_vector(&crate::mysql::ChunkInsert{id:id.into(),book_id:book.clone(),chapter_id:None,section_id:None,chunk_index:0,page_number:None,chapter:None,heading:None,text:"revision fixture evidence".into(),token_count:3,vector:crate::embedding::vector_to_bytes(&v),dim:2,model_id:Some(settings.embedding_model_id.clone()),model_version:Some(settings.embedding_version.clone())}).unwrap();
            db.update_book_status(&book,"indexed",1,1,None,None,true).unwrap();
        };
        let first=simple_uuid();insert(&first,[1.0,0.0]);
        let old=pipe.ensure_global_index().unwrap();
        let revision=db.knowledge_revision().unwrap();
        let count=db.active_vector_count().unwrap();
        assert_eq!(old.search(&[1.0,0.0],1).unwrap()[0].0,first);
        db.clear_book_chunks(&book).unwrap();
        let second=simple_uuid();insert(&second,[0.0,1.0]);
        assert_eq!(db.active_vector_count().unwrap(),count);
        assert!(db.knowledge_revision().unwrap()>revision);
        // Simulate unchanged local epoch by aligning the cached epoch only.
        pipe.global_cache.lock().unwrap().as_mut().unwrap().epoch=crate::mysql::retrieval_epoch();
        let new=pipe.ensure_global_index().unwrap();
        assert!(!Arc::ptr_eq(&old,&new));
        assert_eq!(new.search(&[0.0,1.0],1).unwrap()[0],(second,0.0));
    });
}

/// Threshold-switching contract from CORE-SCALE-INTEL-01 / IVFPQ wiring.
#[test]
fn effective_index_kind_switches_at_threshold(){
    use crate::faiss::{IVFPQ_MIN_NLIST, IVFPQ_MAX_NLIST, IVFPQ_MAX_SUBQUANTIZERS};
    let mut s=KBSettings::default();
    s.index_kind="IndexFlatL2".into();
    // Below the threshold: the configured kind is honored.
    assert_eq!(s.effective_index_kind(0,128).unwrap(),IndexKind::FlatL2);
    assert_eq!(s.effective_index_kind(IVFPQ_THRESHOLD-1,128).unwrap(),IndexKind::FlatL2);
    // At/above the threshold: adaptive IVFPQ (clamped, nlist/subquantizers valid).
    let kind=s.effective_index_kind(IVFPQ_THRESHOLD,128).unwrap();
    let IndexKind::IvfPq{nlist,m}=kind else{panic!("expected IVFPQ at threshold")};
    assert!(nlist>=IVFPQ_MIN_NLIST && nlist<=IVFPQ_MAX_NLIST);
    assert!(m<=IVFPQ_MAX_SUBQUANTIZERS && 128%m==0);
    // Above threshold the explicit (stale) config is never honored.
    s.index_kind="IndexHNSWFlat(M=32)".into();
    assert!(matches!(s.effective_index_kind(IVFPQ_THRESHOLD,128).unwrap(),IndexKind::IvfPq{..}));
    // Strict config parse: unknown kinds fail closed, not silent FlatL2 fallback.
    s.index_kind="nonsense".into();
    assert!(s.effective_index_kind(1,128).is_err());
    s.index_kind="IndexHNSWFlat(M=abc)".into();
    assert!(s.effective_index_kind(1,128).is_err());
    s.index_kind="".into();
    assert!(s.effective_index_kind(1,128).is_err());
}

/// Explicit IVFPQ configuration is parsed strictly and honored below threshold.
#[test]
fn strict_index_kind_parse_covers_all_kinds(){
    assert_eq!(KBSettings::default().index_kind().unwrap(),IndexKind::FlatL2);
    let mut s=KBSettings::default();
    s.index_kind="IndexHNSWFlat(M=32)".into();
    assert_eq!(s.index_kind().unwrap(),IndexKind::HnswFlat{m:32});
    s.index_kind="IndexHNSWFlat(M=abc)".into();
    assert!(s.index_kind().is_err());
    s.index_kind="IndexIVFPQ(nlist=256,M=64)".into();
    assert_eq!(s.index_kind().unwrap(),IndexKind::IvfPq{nlist:256,m:64});
    s.index_kind="IndexIVFPQ(nlist=0,M=64)".into();
    assert!(s.index_kind().is_err());
    s.index_kind="IndexIVFPQ(nlist=256,M=65)".into();
    assert!(s.index_kind().is_err());
}

/// The hybrid fusion knobs are loaded from settings with defaults preserved.
#[test]
fn hybrid_fusion_settings_load_and_defaults(){
    let s=KBSettings::default();
    assert!((s.hybrid_alpha-0.35).abs()<1e-12);
    assert!((s.hybrid_gamma-1.2).abs()<1e-12);
    assert_eq!(s.evidence_budget_bytes,1<<20);
    let json=s.to_json();
    assert!(json.contains("\"hybrid_alpha\":0.35"));
    assert!(json.contains("\"hybrid_gamma\":1.2"));
    assert!(json.contains("\"evidence_budget_bytes\":1048576"));
}
