//! FAISS vector store backed by the vendored FAISS C API + real OpenBLAS.
//!
//! Rust-only vectorization/search layer for MADAR. Supports exact `IndexFlatL2`,
//! approximate `IndexHNSWFlat` (via `faiss_index_factory("HNSW<M>,Flat")`) and
//! approximate `IndexIVFPQ` (via `faiss_index_factory("IVF<N>,PQ<M>")`).
//!
//! Adaptive index selection (see `IndexKind::adaptive`): indexes whose total
//! vector count is `>=` `IVFPQ_THRESHOLD` switch automatically to `IndexIVFPQ`
//! with an 8-bit product quantization; smaller indexes keep exact FlatL2 search.
//! Persists FAISS index + id mapping + metadata under `resources/indexes/<id>.*`.

use std::ffi::{c_char, c_int, CStr, CString};
use std::os::raw::c_void;
use std::path::{Path, PathBuf};
use std::ptr;

// Importing faiss-sys bindings keeps the dependency from being pruned as unused,
// propagating its native link directives (static faiss_c/faiss + real OpenBLAS).
use faiss_sys::{
    faiss_IndexIVF_cast, faiss_IndexIVF_nlist, faiss_IndexIVF_set_nprobe,
    faiss_Index_is_trained, faiss_Index_train, FaissIndex_H,
};

/// FAISS `idx_t` is `int64_t` by default.
type Idx = i64;

/// Minimum total vectors before an index switches to adaptive `IndexIVFPQ`.
pub const IVFPQ_THRESHOLD: usize = 100_000;
/// Clamp range for the adaptive coarse-quantizer centroid count.
pub const IVFPQ_MIN_NLIST: usize = 256;
pub const IVFPQ_MAX_NLIST: usize = 16384;
/// Upper bound on the number of sub-quantizers (8-bit codes).
pub const IVFPQ_MAX_SUBQUANTIZERS: usize = 64;

extern "C" {
    fn faiss_IndexFlatL2_new_with(p_index: *mut *mut c_void, d: Idx) -> c_int;
    fn faiss_index_factory(
        p_index: *mut *mut c_void,
        d: c_int,
        description: *const c_char,
        metric: u32,
    ) -> c_int;
    fn faiss_Index_add(index: *mut c_void, n: Idx, x: *const f32) -> c_int;
    fn faiss_Index_search(
        index: *mut c_void,
        n: Idx,
        x: *const f32,
        k: Idx,
        distances: *mut f32,
        labels: *mut Idx,
    ) -> c_int;
    fn faiss_Index_d(index: *const c_void) -> c_int;
    fn faiss_Index_ntotal(index: *mut c_void) -> Idx;
    fn faiss_Index_free(index: *mut c_void);
    fn faiss_get_last_error() -> *const c_char;
    fn faiss_write_index_fname(index: *const c_void, f: *const c_char) -> c_int;
    fn faiss_read_index_fname(fname: *const c_char, io_flags: c_int, p_out: *mut *mut c_void) -> c_int;
}

/// Supported FAISS index types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexKind {
    /// Exact brute-force squared L2 search.
    FlatL2,
    /// Hierarchical Navigable Small World graph over Flat storage (approximate L2),
    /// `m` = number of bi-directional links per node (typically 16 or 32).
    HnswFlat { m: usize },
    /// Inverted File with Product Quantization: `nlist` coarse centroids
    /// (8-bit codes), `m` sub-quantizers (each sub-quantizer covers `dim/m` dims).
    IvfPq { nlist: usize, m: usize },
}

impl IndexKind {
    /// Largest sub-quantizer count (`min(IVFPQ_MAX_SUBQUANTIZERS, dim)`) that
    /// divides `dim` exactly. `m >= 1` always; `m == dim` is allowed (1-dim codes).
    pub fn max_subquantizers(dim: usize) -> usize {
        if dim == 0 { return 1; }
        let mut m = IVFPQ_MAX_SUBQUANTIZERS.min(dim);
        while m > 1 && dim % m != 0 { m -= 1; }
        m
    }

    /// Adaptive centroid count for `total_vectors`: `round(4 * sqrt(N))`,
    /// clamped to `[IVFPQ_MIN_NLIST, IVFPQ_MAX_NLIST]`.
    pub fn adaptive_nlist(total_vectors: usize) -> usize {
        let n = total_vectors.max(1) as f64;
        let raw = (4.0 * n.sqrt()).round() as usize;
        raw.clamp(IVFPQ_MIN_NLIST, IVFPQ_MAX_NLIST)
    }

    /// Small, explicitly configured indexes can afford to scan more lists.
    /// Keep the adaptive policy for larger indexes and never exceed the list count.
    pub fn adaptive_nprobe(nlist: usize) -> usize {
        if nlist < 128 {
            return nlist.min(32);
        }
        (nlist / 32).max(16)
    }

    /// Adaptive switch: `>= IVFPQ_THRESHOLD` vectors -> `IndexIVFPQ`, else `FlatL2`.
    pub fn adaptive(total_vectors: usize, dim: usize) -> Self {
        if total_vectors < IVFPQ_THRESHOLD {
            return IndexKind::FlatL2;
        }
        IndexKind::IvfPq {
            nlist: Self::adaptive_nlist(total_vectors),
            m: Self::max_subquantizers(dim),
        }
    }

    pub fn is_ivf_pq(&self) -> bool {
        matches!(self, IndexKind::IvfPq { .. })
    }

    /// Number of inverted lists to scan per query (1 for non-IVF indexes).
    pub fn nprobe(&self) -> usize {
        match self {
            IndexKind::IvfPq { nlist, .. } => Self::adaptive_nprobe(*nlist),
            _ => 1,
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            IndexKind::FlatL2 => "IndexFlatL2".to_string(),
            IndexKind::HnswFlat { m } => format!("IndexHNSWFlat(M={})", m),
            IndexKind::IvfPq { nlist, m } => format!("IndexIVFPQ(nlist={},M={})", nlist, m),
        }
    }

    pub fn factory_string(&self) -> String {
        match self {
            IndexKind::FlatL2 => "Flat".to_string(),
            IndexKind::HnswFlat { m } => format!("HNSW{},Flat", m),
            IndexKind::IvfPq { nlist, m } => format!("IVF{},PQ{}", nlist, m),
        }
    }

    /// Strict parse: unknown kinds return `None` (callers must reject).
    pub fn try_parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() { return None; }
        if s == "IndexFlatL2" || s == "Flat" { return Some(IndexKind::FlatL2); }
        if let Some(rest) = s.strip_prefix("IndexHNSWFlat(M=") {
            let m = rest.strip_suffix(')').and_then(|v| v.parse::<usize>().ok());
            return m.map(|m| IndexKind::HnswFlat { m });
        }
        if let Some(rest) = s.strip_prefix("HNSW") {
            let m = rest.split(',').next().and_then(|v| v.parse::<usize>().ok());
            return m.map(|m| IndexKind::HnswFlat { m });
        }
        if let Some(rest) = s.strip_prefix("IndexIVFPQ(") {
            let inner = rest.strip_suffix(')')?;
            let mut nlist = None;
            let mut m = None;
            for pair in inner.split(',') {
                let pair = pair.trim();
                if let Some((k, v)) = pair.split_once('=') {
                    let parsed = v.trim().parse::<usize>().ok();
                    match k.trim() {
                        "nlist" => nlist = parsed,
                        "M" => m = parsed,
                        _ => {}
                    }
                }
            }
            return match (nlist, m) {
                (Some(nlist), Some(m))
                    if nlist > 0 && m > 0 && m <= IVFPQ_MAX_SUBQUANTIZERS =>
                {
                    Some(IndexKind::IvfPq { nlist, m })
                }
                _ => None,
            };
        }
        None
    }

    pub fn parse(s: &str) -> Self {
        Self::try_parse(s).unwrap_or(IndexKind::FlatL2)
    }
}

fn faiss_check(rc: c_int, op: &str) -> Result<(), String> {
    if rc == 0 {
        return Ok(());
    }
    let err_ptr = unsafe { faiss_get_last_error() };
    let msg = if err_ptr.is_null() {
        "unknown faiss error".to_string()
    } else {
        // FAISS owns this error buffer; borrow and copy it without freeing it.
        unsafe { CStr::from_ptr(err_ptr) }
            .to_string_lossy()
            .into_owned()
    };
    Err(format!("faiss {} failed (code {}): {}", op, rc, msg))
}

/// FAISS vector index with a row -> external-id mapping.
pub struct FaissStore {
    ptr: *mut c_void,
    dim: usize,
    kind: IndexKind,
    ids: Vec<String>,
}

// SAFETY: uniquely owned CPU index; mutation requires &mut self; Drop runs once.
// Shared operations are read-only CPU searches/serialization. No GPU indexes.
// Native CPU search concurrency contract: FAISS Threads-and-asynchronous-calls.
unsafe impl Send for FaissStore {}
unsafe impl Sync for FaissStore {}

impl FaissStore {
    pub fn new(dim: usize) -> Result<Self, String> {
        Self::new_with_kind(dim, IndexKind::FlatL2)
    }

    pub fn new_with_kind(dim: usize, kind: IndexKind) -> Result<Self, String> {
        if dim == 0 || dim > c_int::MAX as usize { return Err("Invalid FAISS dimension".into()); }
        let mut ptr: *mut c_void = ptr::null_mut();
        match kind {
            IndexKind::FlatL2 => {
                faiss_check(
                    unsafe { faiss_IndexFlatL2_new_with(&mut ptr, dim as Idx) },
                    "IndexFlatL2_new_with",
                )?;
            }
            IndexKind::HnswFlat { .. } => {
                let desc = CString::new(kind.factory_string()).map_err(|e| e.to_string())?;
                faiss_check(
                    unsafe { faiss_index_factory(&mut ptr, dim as c_int, desc.as_ptr(), 1) },
                    "index_factory(HNSW)",
                )?;
            }
            IndexKind::IvfPq { .. } => {
                let desc = CString::new(kind.factory_string()).map_err(|e| e.to_string())?;
                faiss_check(
                    unsafe { faiss_index_factory(&mut ptr, dim as c_int, desc.as_ptr(), 1) },
                    "index_factory(IVFPQ)",
                )?;
            }
        }
        if ptr.is_null() {
            return Err("faiss returned null index pointer".to_string());
        }
        if kind.is_ivf_pq() {
            let ivf = unsafe { faiss_IndexIVF_cast(ptr.cast::<FaissIndex_H>()) };
            if ivf.is_null() {
                unsafe { faiss_Index_free(ptr) };
                return Err("failed to cast factory-built index to IndexIVF".to_string());
            }
            unsafe { faiss_IndexIVF_set_nprobe(ivf, kind.nprobe()) };
        }
        Ok(Self { ptr, dim, kind, ids: Vec::new() })
    }

    pub fn dim(&self) -> usize { self.dim }
    pub fn kind(&self) -> IndexKind { self.kind }
    pub fn len(&self) -> Idx { unsafe { faiss_Index_ntotal(self.ptr) } }

    /// Native training state (authoritative for `IndexIVF` — the factory-built
    /// `IndexIVFPQ` is untrained until `train` runs).
    fn native_is_trained(&self) -> bool {
        unsafe { faiss_Index_is_trained(self.ptr.cast::<FaissIndex_H>()) != 0 }
    }

    /// Add `vectors` (f32, row-major, `n*dim`) with matching external ids.
    pub fn add(&mut self, vectors: &[f32], ids: &[String]) -> Result<(), String> {
        let n = ids.len();
        if n.checked_mul(self.dim) != Some(vectors.len()) || vectors.iter().any(|v| !v.is_finite()) {
            return Err(format!(
                "vector length {} does not match n={} x dim={}",
                vectors.len(), n, self.dim
            ));
        }
        if n == 0 { return Ok(()); }
        if n > Idx::MAX as usize { return Err("Too many vectors".into()); }
        if self.kind.is_ivf_pq() && !self.native_is_trained() {
            // IndexIVF throws when adding to an untrained index; train first.
            faiss_check(
                unsafe { faiss_Index_train(self.ptr.cast::<FaissIndex_H>(), n as Idx, vectors.as_ptr()) },
                "IVFPQ_train",
            )?;
        }
        self.ids.try_reserve(n).map_err(|e| e.to_string())?;
        let owned_ids = ids.to_vec();
        faiss_check(unsafe { faiss_Index_add(self.ptr, n as Idx, vectors.as_ptr()) }, "Index_add")?;
        self.ids.extend(owned_ids);
        Ok(())
    }

    /// Search `query` (length `dim`) for `k` nearest vectors by squared L2.
    /// Returns `Vec<(external_id, squared_l2_distance)>` sorted ascending.
    pub fn search(&self, query: &[f32], k: usize) -> Result<Vec<(String, f32)>, String> {
        if query.len() != self.dim || query.iter().any(|v| !v.is_finite()) {
            return Err(format!("query length {} does not match dim {}", query.len(), self.dim));
        }
        let ntotal = usize::try_from(self.len()).map_err(|_| "Invalid native count")?;
        if ntotal != self.ids.len() { return Err("Native count mismatch".into()); }
        if ntotal == 0 || k == 0 { return Ok(Vec::new()); }
        let k = k.min(ntotal);
        let mut distances = vec![0.0f32; k];
        let mut labels = vec![0i64; k];
        faiss_check(
            unsafe {
                faiss_Index_search(
                    self.ptr, 1, query.as_ptr(), k as Idx,
                    distances.as_mut_ptr(), labels.as_mut_ptr(),
                )
            },
            "Index_search",
        )?;
        let mut out = Vec::with_capacity(k);
        for i in 0..k {
            let label = labels[i];
            if label < 0 { continue; }
            let id = self.ids.get(label as usize).cloned().ok_or("FAISS label missing from ID mapping")?;
            if !distances[i].is_finite() { return Err("Non-finite native distance".into()); }
            out.push((id, distances[i]));
        }
        Ok(out)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        faiss_check(unsafe { faiss_write_index_fname(self.ptr, cpath.as_ptr()) }, "write_index_fname")
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let cpath = CString::new(path.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        let mut ptr: *mut c_void = ptr::null_mut();
        let rc = unsafe { faiss_read_index_fname(cpath.as_ptr(), 0, &mut ptr) };
        faiss_check(rc, "read_index_fname")?;
        if ptr.is_null() {
            return Err("faiss read_index_fname returned null index".to_string());
        }
        let dim = read_sidecar(path, "dim")
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let kind_raw = read_sidecar(path, "kind");
        if dim == 0 {
            unsafe { faiss_Index_free(ptr); }
            return Err(format!("dimension sidecar not found for {}", path.display()));
        }
        let kind = match kind_raw {
            Some(s) => match IndexKind::try_parse(&s) {
                Some(parsed) => parsed,
                None => {
                    unsafe { faiss_Index_free(ptr); }
                    return Err(format!("unsupported or corrupted kind sidecar: {:?}", s));
                }
            },
            None => {
                unsafe { faiss_Index_free(ptr); }
                return Err("kind sidecar not found for index".into());
            }
        };
        if unsafe { faiss_Index_d(ptr) } as usize != dim {
            unsafe { faiss_Index_free(ptr); }
            return Err("FAISS native dimension mismatch".into());
        }
        if kind.is_ivf_pq() {
            let ivf = unsafe { faiss_IndexIVF_cast(ptr.cast::<FaissIndex_H>()) };
            if ivf.is_null() {
                unsafe { faiss_Index_free(ptr); }
                return Err("FAISS index is not an IndexIVFPQ".into());
            }
            // Native integrity check: persisted centroid count must match the
            // validated sidecar (a corrupted sidecar would silently search the
            // wrong coarse quantizer).
            if unsafe { faiss_IndexIVF_nlist(ivf) } as usize
                != match kind { IndexKind::IvfPq { nlist, .. } => nlist, _ => 0 }
            {
                unsafe { faiss_Index_free(ptr); }
                return Err("FAISS IVF centroid count mismatch".into());
            }
            unsafe { faiss_IndexIVF_set_nprobe(ivf, kind.nprobe()) };
        }
        let ids: Vec<String> = read_sidecar(path, "ids")
            .unwrap_or_default()
            .lines().filter(|l| !l.is_empty()).map(|s| s.to_string()).collect();
        if unsafe { faiss_Index_ntotal(ptr) } != ids.len() as i64 {
            unsafe { faiss_Index_free(ptr); }
            return Err("FAISS native ID count mismatch".into());
        }
        Ok(Self { ptr, dim, kind, ids })
    }

    pub fn save_sidecars(&self, path: &Path) -> Result<(), String> {
        write_sidecar(path, "dim", &format!("{}\n", self.dim))?;
        write_sidecar(path, "kind", &format!("{}\n", self.kind.as_str()))?;
        let ids_text = self.ids.iter().map(|s| format!("{}\n", s)).collect::<String>();
        write_sidecar(path, "ids", &ids_text)
    }
}

fn sidecar_path(path: &Path, ext: &str) -> PathBuf {
    path.with_extension(ext)
}

fn read_sidecar(path: &Path, ext: &str) -> Option<String> {
    let p = sidecar_path(path, ext);
    if p.exists() { std::fs::read_to_string(p).ok() } else { None }
}

fn write_sidecar(path: &Path, ext: &str, content: &str) -> Result<(), String> {
    std::fs::write(sidecar_path(path, ext), content).map_err(|e| e.to_string())
}

impl Drop for FaissStore {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { faiss_Index_free(self.ptr); }
        }
    }
}

#[cfg(test)]
#[path = "faiss/validation.rs"]
mod validation;

#[cfg(test)]
mod tests {
    use super::*;
    use super::validation::{deterministic_vectors, reference_exact_l2};

    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-3 * (1.0 + a.abs().max(b.abs()))
    }

    #[test]
    fn repeated_native_errors_do_not_take_ownership() {
        let mut store = FaissStore::new(2).expect("create index");
        let missing = std::env::temp_dir().join(format!(
            "madar_missing_faiss_{}_{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        )).join("missing.index");
        for _ in 0..3 {
            assert!(FaissStore::load(&missing).is_err());
        }
        store.add(&[1.0, 2.0], &["a".into()]).unwrap();
        assert!(store.search(&[1.0, 2.0], 0).unwrap().is_empty());
        assert_eq!(store.search(&[1.0, 2.0], 1).unwrap()[0].0, "a");
    }

    #[test]
    fn flat_l2_add_and_search() {
        let dim = 4;
        let mut store = FaissStore::new(dim).expect("create index");
        let vectors: Vec<f32> = vec![
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            1.0, 1.0, 0.0, 0.0,
        ];
        let ids = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        store.add(&vectors, &ids).expect("add vectors");
        assert_eq!(store.len(), 4);
        let results = store.search(&[1.0, 0.0, 0.0, 0.0], 2).expect("search");
        assert_eq!(results[0].0, "a");
        assert!(approx_eq(results[0].1, 0.0));
        let results = store.search(&[0.0, 1.0, 0.0, 0.0], 1).expect("search");
        assert_eq!(results[0].0, "b");
    }

    #[test]
    fn flat_l2_matches_independent_reference() {
        // Item 3: compare FAISS results against pure-Rust exact L2 computation.
        let dim = 32;
        let n = 500;
        let corpus = deterministic_vectors(n, dim, 0x5EED);
        let ids: Vec<String> = (0..n).map(|i| format!("chunk-{}", i)).collect();
        let mut store = FaissStore::new(dim).expect("create FlatL2");
        store.add(&corpus, &ids).expect("add vectors");

        for q in 0..20 {
            let query = deterministic_vectors(1, dim, 0xBEEF + q as u64);
            let expected = reference_exact_l2(&corpus, dim, &query, 10);
            let actual = store.search(&query, 10).expect("FAISS search");
            assert_eq!(actual.len(), expected.len());
            for (i, ((exp_id, exp_dist), (act_id, act_dist))) in
                expected.iter().zip(actual.iter()).enumerate()
            {
                assert_eq!(act_id, &ids[*exp_id], "top-{} id mismatch for query {}", i, q);
                assert!(
                    approx_eq(*act_dist, *exp_dist),
                    "top-{} distance mismatch: faiss={} reference={}",
                    i, act_dist, exp_dist
                );
            }
        }
    }

    #[test]
    fn hnsw_matches_reference_for_small_corpus() {
        let dim = 16;
        let n = 1000;
        let corpus = deterministic_vectors(n, dim, 0xC0FFEE);
        let ids: Vec<String> = (0..n).map(|i| format!("h-{}", i)).collect();
        let mut store = FaissStore::new_with_kind(dim, IndexKind::HnswFlat { m: 16 })
            .expect("create HNSWFlat");
        store.add(&corpus, &ids).expect("add HNSW vectors");

        let mut total_hits = 0;
        let queries = 20;
        for q in 0..queries {
            let query = deterministic_vectors(1, dim, 0x1234 + q as u64);
            let expected = reference_exact_l2(&corpus, dim, &query, 5);
            let actual = store.search(&query, 5).expect("HNSW search");
            let exp_ids: Vec<String> = expected.iter().map(|(i, _)| ids[*i].clone()).collect();
            total_hits += actual.iter().filter(|(id, _)| exp_ids.contains(id)).count();
        }
        let recall = total_hits as f64 / (queries * 5) as f64;
        assert!(recall >= 0.90, "HNSW recall@5 too low: {:.3}", recall);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dim = 3;
        let mut store = FaissStore::new(dim).expect("create index");
        let vectors: Vec<f32> = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        let ids = vec!["x".into(), "y".into()];
        store.add(&vectors, &ids).expect("add vectors");

        let tmp = std::env::temp_dir().join(format!("madar_faiss_test_{}.index", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        store.save(&tmp).expect("save index");
        store.save_sidecars(&tmp).expect("save sidecars");

        let loaded = FaissStore::load(&tmp).expect("load index");
        assert_eq!(loaded.dim, dim);
        assert_eq!(loaded.kind(), IndexKind::FlatL2);
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.ids, ids);

        let results = loaded.search(&[4.0, 5.0, 6.0], 1).expect("search");
        assert_eq!(results[0].0, "y");

        for ext in ["", "dim", "ids", "kind"] {
            let p = if ext.is_empty() { tmp.clone() } else { tmp.with_extension(ext) };
            let _ = std::fs::remove_file(p);
        }
    }
}


#[cfg(test)]
mod ivfpq_native_tests {
    // NOTE: these native tests require a toolchain with the vendored FAISS library.
    use super::*;
    use super::validation::{deterministic_vectors, reference_exact_l2};

    // FAISS trains 256 centroids per 8-bit subquantizer and recommends 39 samples each.
    const TRAINING_ROWS: usize = 256 * 39;

    #[test]
    fn ivfpq_add_search_save_load_roundtrip() {
        let dim = 16;
        let n = TRAINING_ROWS;
        let corpus = deterministic_vectors(n, dim, 0xDEAD_BEEF);
        let ids: Vec<String> = (0..n).map(|i| format!("ivf-{}", i)).collect();
        let kind = IndexKind::IvfPq { nlist: 32, m: 4 };
        let mut store = FaissStore::new_with_kind(dim, kind).expect("create IVFPQ");
        store.add(&corpus, &ids).expect("add vectors");
        assert_eq!(store.len(), n as i64);
        let results = store.search(&corpus[0..dim], 5).expect("search");
        assert!(!results.is_empty());
        assert!(results.iter().all(|(id, _)| ids.contains(id)));
        let tmp = std::env::temp_dir().join(format!("madar_ivfpq_test_{}.index", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        store.save(&tmp).expect("save");
        store.save_sidecars(&tmp).expect("sidecars");
        let loaded = FaissStore::load(&tmp).expect("load");
        assert_eq!(loaded.kind(), kind);
        assert_eq!(loaded.len(), n as i64);
        assert_eq!(loaded.ids, ids);
        let results = loaded.search(&corpus[0..dim], 5).expect("search");
        assert!(!results.is_empty());
        assert!(results.iter().all(|(id, _)| ids.contains(id)));
        for w in results.windows(2) { assert!(w[0].1 <= w[1].1, "distances must be ascending"); }
        for ext in ["", "dim", "ids", "kind"] {
            let p = if ext.is_empty() { tmp.clone() } else { tmp.with_extension(ext) };
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn ivfpq_recall_at_10_against_exact_reference() {
        // Conservative gate: approximate PQ index on a synthetic corpus must
        // still deliver high recall against the independent brute-force reference.
        let dim = 32;
        let n = TRAINING_ROWS;
        let corpus = deterministic_vectors(n, dim, 0xF00D_FEED);
        let ids: Vec<String> = (0..n).map(|i| format!("r-{}", i)).collect();
        let kind = IndexKind::IvfPq { nlist: 64, m: 8 };
        let mut store = FaissStore::new_with_kind(dim, kind).expect("create IVFPQ");
        store.add(&corpus, &ids).expect("add");
        let queries = 10;
        let mut total_hits = 0usize;
        for q in 0..queries {
            let query = deterministic_vectors(1, dim, 0xBEEF + q as u64);
            let expected = reference_exact_l2(&corpus, dim, &query, 10);
            let actual = store.search(&query, 10).expect("search");
            let exp_ids: Vec<String> = expected.iter().map(|(i, _)| ids[*i].clone()).collect();
            total_hits += actual.iter().filter(|(id, _)| exp_ids.contains(id)).count();
        }
        let recall = total_hits as f64 / (queries * 10) as f64;
        assert!(recall >= 0.70, "IVFPQ recall@10 too low: {:.3}", recall);
    }

    #[test]
    fn corrupted_kind_sidecar_is_rejected() {
        let dim = 8;
        let mut store = FaissStore::new_with_kind(dim, IndexKind::IvfPq { nlist: 4, m: 2 }).expect("create IVFPQ");
        let vectors = deterministic_vectors(TRAINING_ROWS, dim, 0xC0FFEE);
        let ids: Vec<String> = (0..TRAINING_ROWS).map(|i| format!("c-{}", i)).collect();
        store.add(&vectors, &ids).expect("add");
        let tmp = std::env::temp_dir().join(format!("madar_ivfpq_corrupt_test_{}.index", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        store.save(&tmp).expect("save");
        store.save_sidecars(&tmp).expect("sidecars");
        // Corrupt the kind sidecar: must not silently reload as FlatL2.
        let kind_path = tmp.with_extension("kind");
        std::fs::write(&kind_path, "IndexIVFPQ(nlist=999999,M=64)\n").expect("write corrupt");
        let load = FaissStore::load(&tmp);
        assert!(load.is_err(), "corrupted kind sidecar must be rejected");
        let kind_path = tmp.with_extension("kind");
        std::fs::write(&kind_path, "definitely-not-a-kind\n").expect("write corrupt");
        assert!(FaissStore::load(&tmp).is_err(), "unknown kind must be rejected");
        std::fs::remove_file(&kind_path).expect("remove corrupt");
        assert!(FaissStore::load(&tmp).is_err(), "missing kind sidecar must be rejected");
        for ext in ["", "dim", "ids", "kind"] {
            let p = if ext.is_empty() { tmp.clone() } else { tmp.with_extension(ext) };
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod ivfpq_selection_tests {
    use super::*;

    /// Adaptive threshold: below 100k vectors stays exact; at/above switches.
    #[test]
    fn threshold_switches_at_exact_boundary() {
        assert_eq!(IndexKind::adaptive(0, 128), IndexKind::FlatL2);
        assert_eq!(IndexKind::adaptive(99_999, 1024), IndexKind::FlatL2);
        match IndexKind::adaptive(100_000, 1024) {
            IndexKind::IvfPq { nlist, m } => {
                assert!(nlist >= IVFPQ_MIN_NLIST && nlist <= IVFPQ_MAX_NLIST);
                assert_eq!(m, 64);
            }
            ref other => panic!("expected IvfPq at threshold, got {:?}", other),
        }
        assert!(IndexKind::adaptive(200_000, 1024).is_ivf_pq());
    }

    /// nlist = round(4 * sqrt(N)) clamped to [256, 16384].
    #[test]
    fn nlist_formula_and_clamps() {
        assert_eq!(IndexKind::adaptive_nlist(1), IVFPQ_MIN_NLIST);          // rounds below 256 -> clamp
        assert_eq!(IndexKind::adaptive_nlist(100_000), 1265);              // round(4*sqrt(100k)) = 1265
        assert_eq!(IndexKind::adaptive_nlist(10_000_000), 12649);          // round(4*3162.2776)=12649; within clamp
        assert_eq!(IndexKind::adaptive_nlist(4_000_000), 8000);            // 4*2000 = 8000
        assert_eq!(IndexKind::adaptive_nlist(100_000_000), IVFPQ_MAX_NLIST);
    }

    #[test]
    fn nprobe_matches_formula() {
        assert_eq!(IndexKind::adaptive_nprobe(4), 4);
        assert_eq!(IndexKind::adaptive_nprobe(64), 32);
        assert_eq!(IndexKind::adaptive_nprobe(256), 16);
        assert_eq!(IndexKind::adaptive_nprobe(512), 16);
        assert_eq!(IndexKind::adaptive_nprobe(1024), 32);
        assert_eq!(IndexKind::adaptive_nprobe(4096), 128);
        assert_eq!(IndexKind::adaptive_nprobe(16384), 512);
        assert_eq!(IndexKind::IvfPq { nlist: 4096, m: 64 }.nprobe(), 128);
    }

    /// M = largest divisor of dim not exceeding 64.
    #[test]
    fn max_subquantizers_divides_dim() {
        assert_eq!(IndexKind::max_subquantizers(0), 1);
        assert_eq!(IndexKind::max_subquantizers(1), 1);
        assert_eq!(IndexKind::max_subquantizers(2), 2);
        assert_eq!(IndexKind::max_subquantizers(7), 7);
        assert_eq!(IndexKind::max_subquantizers(16), 16);
        assert_eq!(IndexKind::max_subquantizers(128), 64);   // 128 % 64 = 0
        assert_eq!(IndexKind::max_subquantizers(96), 48);    // 96 % 48 = 0, 96 % 64 = 32
        assert_eq!(IndexKind::max_subquantizers(100), 50);   // 100 % 50 = 0, 100 % 64 = 36
        assert_eq!(IndexKind::max_subquantizers(1024), 64);
        assert_eq!(IndexKind::max_subquantizers(4096), 64);
    }

    /// Factory string and strict parse roundtrip.
    #[test]
    fn factory_string_and_strict_parse_roundtrip() {
        let kind = IndexKind::IvfPq { nlist: 1024, m: 32 };
        assert_eq!(kind.factory_string(), "IVF1024,PQ32");
        assert_eq!(kind.as_str(), "IndexIVFPQ(nlist=1024,M=32)");
        let parsed = IndexKind::try_parse(&kind.as_str()).expect("strict parse");
        assert_eq!(parsed, kind);
        assert_eq!(IndexKind::parse(&kind.as_str()), kind);
        // Legacy and flat spellings still parse.
        assert_eq!(IndexKind::try_parse("IndexFlatL2"), Some(IndexKind::FlatL2));
        assert_eq!(IndexKind::try_parse("HNSW16,Flat"), Some(IndexKind::HnswFlat { m: 16 }));
        // Strict parse rejects malformed strings rather than silently defaulting.
        assert_eq!(IndexKind::try_parse("IVF1024,PQ32"), None);
        assert_eq!(IndexKind::try_parse("IndexIVFPQ(nlist=1024)"), None);
        assert_eq!(IndexKind::try_parse("IndexIVFPQ(nlist=0,M=64)"), None);
        assert_eq!(IndexKind::try_parse("IndexIVFPQ(nlist=1024,M=0)"), None);
        assert_eq!(IndexKind::try_parse(""), None);
        assert_eq!(IndexKind::try_parse("IndexHNSWFlat(M=abc)"), None);
    }

    /// Adaptive selection produces a factory-string-valid kind at the real scale.
    #[test]
    fn adaptive_factory_string_for_scale() {
        let kind = IndexKind::adaptive(20_000_000, 1024);
        assert_eq!(kind.factory_string(), format!("IVF{},PQ64", 16384));
        assert_eq!(kind.nprobe(), 512);
        assert!(kind.is_ivf_pq());
    }
}

#[cfg(test)]
mod safety_regression {
    use super::*;
    #[test]
    fn invalid_inputs_preserve_index() {
        assert!(FaissStore::new(0).is_err());
        let mut f=FaissStore::new(2).unwrap();
        assert!(f.add(&[f32::NAN,0.], &["bad".into()]).is_err());
        assert!(f.add(&[1.], &["bad".into()]).is_err());
        assert_eq!(f.len(),0);
        f.add(&[1.,0.], &["good".into()]).unwrap();
        assert!(f.search(&[f32::INFINITY,0.],1).is_err());
        assert_eq!(f.search(&[1.,0.],1).unwrap()[0].0,"good");
    }
    #[test]
    fn concurrent_cpu_readers() {
        let mut f=FaissStore::new(2).unwrap();
        f.add(&[1.,0.,0.,1.], &["a".into(),"b".into()]).unwrap();
        let f=std::sync::Arc::new(f);
        let barrier=std::sync::Arc::new(std::sync::Barrier::new(4));
        let threads:Vec<_>=(0..4).map(|_| {
            let f=f.clone(); let b=barrier.clone();
            std::thread::spawn(move || { b.wait(); for _ in 0..250 {
                assert_eq!(f.search(&[1.,0.],1).unwrap()[0].0,"a");
                assert_eq!(f.search(&[0.,1.],1).unwrap()[0].0,"b");
            } })
        }).collect();
        for t in threads {t.join().unwrap();}
    }
}
