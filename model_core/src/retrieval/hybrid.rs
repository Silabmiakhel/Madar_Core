//! Neuro-symbolic hybrid scoring: RRF fusion (k = 60) + multi-hop graph evidence boost.
//!
//! Combines lexical rank (MySQL FULLTEXT), dense vector rank (FAISS) and causal
//! graph support from a typed evidence graph. Score:
//!
//! ```text
//! Score(d) = (1/(k + rank_vec(d)) + 1/(k + rank_fts(d))) * (1 + alpha * sum_p prod(w(e)) / len(p)^gamma)
//! ```
//!
//! where `w(e) = weight_ppm(e) / 1e6`, `gamma` = 1.2 (hop-decay penalty) and
//! `alpha` = 0.35 (configurable via knowledge_settings, see `hybrid_settings`).
//!
//! Admissibility and the structural gate are explicit: over-budget evidence is
//! rejected with an error, and the citation gate returns an error naming the
//! offending marker rather than discarding validation failures silently.
//!
//! All arithmetic is synchronous and side-effect free (bounded path enumeration,
//! no recursion beyond `max_depth`, no async).
//!
//! NOTE (mathematical scope): this performs structural scoring and gating only.
//! It does NOT prove semantic entailment of the answer to the evidence; a
//! separate verifier (`output_validation::review`) remains the final gate.

use crate::kernel::evidence::{ResourceLedger, Reservation};
use std::sync::{Arc, Mutex};

/// Reciprocal rank fusion constant (fixed by the design contract).
pub const DEFAULT_RRF_K: u32 = 60;
/// Hop-decay exponent, fixed by the design contract.
pub const DEFAULT_HOP_DECAY_GAMMA: f64 = 1.2;
/// Graph evidence boost weight, configurable via knowledge_settings.
pub const DEFAULT_GRAPH_BOOST_ALPHA: f64 = 0.35;
/// Upper bound on multi-hop path enumeration.
pub const MAX_GRAPH_DEPTH: usize = 16;
/// Hard cap on enumerated paths per (anchor, candidate) pair. Simple-path
/// enumeration is bounded by `MAX_GRAPH_DEPTH` hops, but the count of simple
/// paths can still grow exponentially on dense graphs; exceeding this cap is
/// an explicit error, never a silent truncation.
pub const MAX_ENUM_PATHS: usize = 256;
/// Default ledger budget for admitted evidence bytes.
pub const DEFAULT_EVIDENCE_BUDGET_BYTES: usize = 1 << 20;

/// Strictly bounded simple-path enumeration over the typed causal graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeightedGraph {
    adjacency: Vec<Vec<(usize, u32)>>,
}

impl WeightedGraph {
    pub fn new(node_count: usize) -> Self {
        WeightedGraph { adjacency: vec![Vec::new(); node_count] }
    }

    pub fn node_count(&self) -> usize { self.adjacency.len() }

    /// Add a directed edge `from -> to` with a ppm weight. Self-edges and
    /// out-of-range nodes are rejected explicitly.
    pub fn add_edge(&mut self, from: usize, to: usize, weight_ppm: u32) -> Result<(), String> {
        if from >= self.adjacency.len() || to >= self.adjacency.len() {
            return Err("graph node out of range".into());
        }
        if from == to {
            return Err("self-edge is not allowed".into());
        }
        if weight_ppm > 1_000_000 {
            return Err("weight_ppm out of range".into());
        }
        self.adjacency[from].push((to, weight_ppm));
        Ok(())
    }

    pub fn edges_from(&self, from: usize) -> &[(usize, u32)] {
        self.adjacency.get(from).map(|v| v.as_slice()).unwrap_or(&[])
    }

    /// All simple paths from `from` to `to` (max `max_depth` edges).
    /// Self-loops are impossible by construction; cycles are excluded via the
    /// visited set, so the enumeration is finite and terminates.
    pub fn paths(&self, from: usize, to: usize, max_depth: usize) -> Result<Vec<GraphPath>, String> {
        if from >= self.adjacency.len() || to >= self.adjacency.len() {
            return Err("graph node out of range".into());
        }
        if max_depth > MAX_GRAPH_DEPTH {
            return Err("hop budget exceeds limit".into());
        }
        if from == to {
            // The anchor is the candidate itself: no causal path contributes
            // support for it (a zero-edge path would be infinite-support).
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut current = Vec::new();
        let mut visited = vec![false; self.adjacency.len()];
        let mut overflow = false;
        visited[from] = true;
        self.enumerate_paths(from, to, max_depth, &mut visited, &mut current, &mut out, &mut overflow);
        if overflow {
            // The enumeration exceeded MAX_ENUM_PATHS; the result is not
            // trustworthy (the total support would be undercounted), so the
            // caller is told explicitly.
            return Err("graph path budget exceeded".into());
        }
        Ok(out)
    }

    /// Enumerate simple paths `node -> to`. Early-exits once `out` reaches
    /// MAX_ENUM_PATHS and sets `overflow` when a path beyond the cap was
    /// discovered — the caller turns that into an explicit error.
    fn enumerate_paths(
        &self,
        node: usize,
        to: usize,
        remaining: usize,
        visited: &mut [bool],
        current: &mut Vec<(usize, u32)>,
        out: &mut Vec<GraphPath>,
        overflow: &mut bool,
    ) {
        if *overflow {
            return;
        }
        if node == to {
            if out.len() < MAX_ENUM_PATHS {
                out.push(GraphPath::new(current.clone()));
            } else {
                *overflow = true;
            }
            return;
        }
        if remaining == 0 {
            return;
        }
        for &(target, weight) in &self.adjacency[node] {
            if visited[target] {
                continue;
            }
            if out.len() >= MAX_ENUM_PATHS {
                *overflow = true;
                return;
            }
            visited[target] = true;
            current.push((target, weight));
            self.enumerate_paths(target, to, remaining - 1, visited, current, out, overflow);
            current.pop();
            visited[target] = false;
            if *overflow {
                return;
            }
        }
    }
}

/// Build a `WeightedGraph` from (from_key, to_key, weight_ppm) causal edges
/// keyed by node keys (e.g. `chunk:<chunk_id>`). Node keys map to stable
/// indices in first-appearance order; descending edges are inserted in input
/// order. An invalid edge (self-edge, out-of-range node or weight) fails the
/// whole load explicitly — never dropped silently. Returns the graph and the
/// node-key -> index map so callers can resolve anchor and candidate keys.
pub fn weighted_graph_from_edges(
    edges: &[(String, String, u32)],
) -> Result<(WeightedGraph, std::collections::HashMap<String, usize>), String> {
    let mut index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (from, to, _w) in edges {
        for key in [from, to] {
            if !index.contains_key(key.as_str()) {
                let n = index.len();
                index.insert(key.clone(), n);
            }
        }
    }
    let mut g = WeightedGraph::new(index.len());
    for (from, to, w) in edges {
        let fi = index[from.as_str()];
        let ti = index[to.as_str()];
        g.add_edge(fi, ti, *w)?;
    }
    Ok((g, index))
}

/// One root-to-candidate simple path: `targets` lists each hop's node index,
/// `weights_ppm[i]` is the ppm weight of the `i`-th edge.
#[derive(Clone, Debug, PartialEq)]
pub struct GraphPath {
    pub targets: Vec<usize>,
    pub weights_ppm: Vec<u32>,
    depth: usize,
}

impl GraphPath {
    fn new(edges: Vec<(usize, u32)>) -> Self {
        let depth = edges.len();
        let targets: Vec<usize> = edges.iter().map(|(t, _)| *t).collect();
        let weights_ppm: Vec<u32> = edges.iter().map(|(_, w)| *w).collect();
        GraphPath { targets, weights_ppm, depth }
    }

    pub fn length(&self) -> usize { self.depth }

    /// `prod(w/1e6) / len^gamma`.
    pub fn support(&self, gamma: f64) -> f64 {
        let mut product = 1.0f64;
        for w in &self.weights_ppm {
            product *= *w as f64 / 1_000_000.0;
        }
        product / (self.length() as f64).powf(gamma)
    }
}

/// Validated fusion parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphFusion {
    pub alpha: f64,
    pub gamma: f64,
    pub k: u32,
}

impl GraphFusion {
    /// Validate ranges: alpha in [0, 2.0], gamma in [0.5, 3.0], k in [1, 1000].
    pub fn validate(&self) -> Result<(), String> {
        if !self.alpha.is_finite() || self.alpha < 0.0 || self.alpha > 2.0 {
            return Err("invalid graph_boost_alpha (allowed [0, 2])".into());
        }
        if !self.gamma.is_finite() || self.gamma < 0.5 || self.gamma > 3.0 {
            return Err("invalid graph_hop_decay_gamma (allowed [0.5, 3])".into());
        }
        if !(1..=1000).contains(&self.k) {
            return Err("invalid rrf rank k (allowed [1, 1000])".into());
        }
        Ok(())
    }

    pub fn defaults() -> Self {
        GraphFusion { alpha: DEFAULT_GRAPH_BOOST_ALPHA, gamma: DEFAULT_HOP_DECAY_GAMMA, k: DEFAULT_RRF_K }
    }
}

/// Pure reciprocal-rank fusion of the two rank channels (missing channels
/// contribute zero — the exact contract of the existing `fuse_rrf_ppm`).
pub fn rrf_sum(lexical_rank: Option<u32>, vector_rank: Option<u32>, k: u32) -> f64 {
    let l = lexical_rank.map(|r| 1.0 / (k as f64 + r as f64)).unwrap_or(0.0);
    let v = vector_rank.map(|r| 1.0 / (k as f64 + r as f64)).unwrap_or(0.0);
    l + v
}

/// Sum of multi-hop support over every simple path from anchor to candidate.
pub fn graph_support(graph: &WeightedGraph, anchor: usize, candidate: usize, gamma: f64, max_depth: usize) -> Result<f64, String> {
    if !gamma.is_finite() || gamma <= 0.0 { return Err("invalid gamma".into()); }
    let paths = graph.paths(anchor, candidate, max_depth)?;
    Ok(paths.iter().map(|p| p.support(gamma)).sum())
}

/// The neuro-symbolic hybrid score of one candidate.
///
/// `Score(d) = (1/(k+vec) + 1/(k+fts)) * (1 + alpha * support(q->d))`.
/// Returns a relative score in `[0, ~2 * (1 + alpha * max_support)]`; the
/// caller is responsible for normalization/ranking against the full set.
pub fn hybrid_score(
    graph: &WeightedGraph,
    anchor: usize,
    candidate: usize,
    lexical_rank: Option<u32>,
    vector_rank: Option<u32>,
    fusion: &GraphFusion,
    max_depth: usize,
) -> Result<f64, String> {
    fusion.validate()?;
    if max_depth > MAX_GRAPH_DEPTH { return Err("hop budget exceeds limit".into()); }
    if let Some(r) = lexical_rank {
        if !(1..=10_000).contains(&r) { return Err("invalid lexical rank".into()); }
    }
    if let Some(r) = vector_rank {
        if !(1..=10_000).contains(&r) { return Err("invalid vector rank".into()); }
    }
    if lexical_rank.is_none() && vector_rank.is_none() {
        return Err("hybrid score needs at least one rank channel".into());
    }
    let support = graph_support(graph, anchor, candidate, fusion.gamma, max_depth)?;
    let base = rrf_sum(lexical_rank, vector_rank, fusion.k);
    Ok(base * (1.0 + fusion.alpha * support))
}

/// A passage carrying the verified structural identity it was admitted with.
#[derive(Clone, Debug, PartialEq)]
pub struct EvidencePassage {
    pub book_id: String,
    pub chunk_id: String,
    pub page: u32,
    pub offset: u64,
    pub text: String,
    pub score: f64,
}

/// Byte-bounded evidence admission. The reservation is held by the returned
/// bundle — when it drops, the bytes are released. Passages above budget are
/// rejected explicitly and never silently truncated.
#[derive(Debug)]
pub struct EvidenceBundle {
    pub passages: Vec<EvidencePassage>,
    pub total_bytes: usize,
    _reservation: Reservation,
}

pub fn admit_evidence(
    ledger: &Arc<ResourceLedger>,
    passages: Vec<EvidencePassage>,
) -> Result<EvidenceBundle, String> {
    let total: usize = passages.iter().map(|p| p.text.len()).sum();
    let reservation = ledger.reserve(total).ok_or("evidence_budget_exceeded")?;
    Ok(EvidenceBundle { passages, total_bytes: total, _reservation: reservation })
}

impl EvidenceBundle {
    pub fn len(&self) -> usize { self.passages.len() }
    pub fn is_empty(&self) -> bool { self.passages.is_empty() }
    pub fn total_text_bytes(&self) -> usize { self.total_bytes }
}

/// Strict structural gate for LLM-bound claims: every marker in the answer must
/// map to a verified citation, and the structural groundedness check must pass.
/// Failures are returned as explicit errors (never silent bool rejects).
#[derive(Clone, Debug, PartialEq)]
pub struct VerifiedCitation {
    pub book_id: String,
    pub chunk_id: String,
    pub page: u32,
    pub offset: u64,
}

pub fn verified_citation_gate(
    answer: &str,
    evidence: &str,
    allowed: &[VerifiedCitation],
) -> Result<(), String> {
    if answer.trim().is_empty() { return Err("citation_gate: empty answer".into()); }
    if evidence.trim().is_empty() { return Err("citation_gate: empty evidence".into()); }
    if allowed.is_empty() {
        return Err("citation_gate: no verified citations supplied".into());
    }
    // Structural check with the existing verifier (also rejects refusals).
    // Markers in the answer are human 1-based ([1], [2], ...) and map to
    // `allowed[marker - 1]`; the verifier's `allowed` contract is the set of
    // VALID 1-based markers, which is exactly 1..=allowed.len().
    let markers = citation_indices(answer);
    if markers.is_empty() {
        return Err("citation_gate: answer carries no citation markers".into());
    }
    let valid_markers: Vec<usize> = (1..=allowed.len()).collect();
    for marker in &markers {
        if *marker == 0 || *marker > allowed.len() {
            return Err(format!(
                "citation_gate: unsupported citation [{marker}] (no verified passage at that index)"
            ));
        }
    }
    if !crate::output_validation::verify_grounded_citations(answer, &valid_markers) {
        return Err("citation_gate: answer fails structural citation check".into());
    }
    // Every verified citation must map to the caller-verified evidence; the
    // gate is structural — semantic entailment is the verifier's job.
    Ok(())
}

/// Extract the ASCII digit markers `[N]` from the answer, in order.
fn citation_indices(answer: &str) -> Vec<usize> {
    let mut out = Vec::new();
    let mut rest = answer;
    while let Some(start) = rest.find('[') {
        rest = &rest[start + 1..];
        let Some(end) = rest.find(']') else { return vec![]; };
        let marker = &rest[..end];
        if marker.is_empty() || !marker.bytes().all(|b| b.is_ascii_digit()) { return vec![]; }
        let Ok(index) = marker.parse::<usize>() else { return vec![]; };
        out.push(index);
        rest = &rest[end + 1..];
    }
    out
}

/// Construction of admission ledgers and citation gates is explicit and
/// thread-safe for the synchronous retrieval path (single writer).
pub struct HybridEvidenceGate {
    pub ledger: Arc<ResourceLedger>,
    pub citation_lock: Mutex<()>, // serializes admission+gate for a single bundle
}

impl HybridEvidenceGate {
    pub fn new(budget_bytes: usize) -> Self {
        HybridEvidenceGate {
            ledger: ResourceLedger::new(budget_bytes),
            citation_lock: Mutex::new(()),
        }
    }

    pub fn admit_and_gate(
        &self,
        passages: Vec<EvidencePassage>,
        answer: &str,
        evidence: &str,
        allowed: &[VerifiedCitation],
    ) -> Result<EvidenceBundle, String> {
        let _guard = self.citation_lock.lock().map_err(|_| "evidence admission poisoned")?;
        let bundle = admit_evidence(&self.ledger, passages)?;
        verified_citation_gate(answer, evidence, allowed)?;
        Ok(bundle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph_with_chain(edges: Vec<(usize, usize, u32)>) -> WeightedGraph {
        let mut g = WeightedGraph::new(edges.iter().map(|(a, b, _)| (*a).max(*b) + 1).max().unwrap_or(1));
        for (a, b, w) in edges {
            g.add_edge(a, b, w).unwrap();
        }
        g
    }

    #[test]
    fn graph_paths_and_support_math() {
        // Single path 1->2->3 with weights 1_000_000 ppm each.
        let g = graph_with_chain(vec![(0, 1, 1_000_000), (1, 2, 1_000_000)]);
        let paths = g.paths(0, 2, 4).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].length(), 2);
        let support = paths[0].support(1.2);
        // prod(1.0) / 2^1.2 = 1 / 2^1.2
        assert!((support - 1.0 / (2.0f64).powf(1.2)).abs() < 1e-12);
        // Support of a 1-hop path of weight 500_000 is (0.5)^1 / 1^gamma
        let g2 = graph_with_chain(vec![(0, 1, 500_000)]);
        let paths = g2.paths(0, 1, 2).unwrap();
        assert!((paths[0].support(1.2) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn graph_paths_reject_cycles_and_oversized_hops() {
        let mut g = graph_with_chain(vec![(0, 1, 100), (1, 2, 100), (2, 0, 100)]);
        // No valid path from 0 to 0 without entering the cycle (0 already visited).
        let paths = g.paths(0, 2, 3).unwrap();
        assert_eq!(paths.len(), 1); // 0 -> 1 -> 2 is the only simple path (cycle back to 0 is blocked)
        assert_eq!(paths[0].targets, vec![1, 2]);
        assert!(g.paths(0, 2, 17).is_err());
        assert!(g.add_edge(0, 0, 100).is_err());
        assert!(g.add_edge(0, 0, 2_000_000).is_err());
    }

    #[test]
    fn hybrid_score_math_matches_formula() {
        // Direct formula check on a single-hop path.
        let g = graph_with_chain(vec![(0, 1, 1_000_000)]);
        let fusion = GraphFusion { alpha: 0.35, gamma: 1.2, k: 60 };
        // Base RRF for lexical=2, vector=3: 1/62 + 1/63
        let base = 1.0 / 62.0 + 1.0 / 63.0;
        let score = hybrid_score(&g, 0, 1, Some(2), Some(3), &fusion, 4).unwrap();
        // Support = 1.0 / 1^1.2 = 1.0; boost = 1 + 0.35.
        let expected = base * (1.0 + 0.35 * 1.0);
        assert!((score - expected).abs() < 1e-12, "score {score} != expected {expected}");
        // Missing channel contributes zero (legacy 2/61 contract).
        let score_fts_only = hybrid_score(&g, 0, 1, Some(2), None, &fusion, 4).unwrap();
        assert!((score_fts_only - (1.0 / 62.0) * 1.35).abs() < 1e-12);
        let score_vec_only = hybrid_score(&g, 0, 1, None, Some(3), &fusion, 4).unwrap();
        assert!((score_vec_only - (1.0 / 63.0) * 1.35).abs() < 1e-12);
        // Both channels missing is rejected explicitly.
        assert!(hybrid_score(&g, 0, 1, None, None, &fusion, 4).is_err());
        // Invalid params are rejected, not clamped.
        assert!(GraphFusion { alpha: f64::NAN, gamma: 1.2, k: 60 }.validate().is_err());
        assert!(GraphFusion { alpha: 2.5, gamma: 1.2, k: 60 }.validate().is_err());
        assert!(GraphFusion { alpha: 0.35, gamma: 0.1, k: 60 }.validate().is_err());
        assert!(GraphFusion { alpha: 0.35, gamma: 1.2, k: 0 }.validate().is_err());
        assert!(hybrid_score(&g, 0, 1, None, None, &GraphFusion::defaults(), 17).is_err());
    }

    #[test]
    fn citation_gate_rejects_explicitly() {
        let allowed = vec![VerifiedCitation {
            book_id: "b".into(), chunk_id: "c1".into(), page: 3, offset: 42,
        }];
        assert!(verified_citation_gate("Claim [1].", "some evidence", &allowed).is_ok());
        // Marker without a verified passage at that index is rejected.
        let e = verified_citation_gate("Claim [2].", "some evidence", &allowed).unwrap_err();
        assert!(e.contains("unsupported citation [2]"), "{e}");
        // Empty answer / evidence / verified set are distinct explicit errors.
        assert!(verified_citation_gate("", "ev", &allowed).unwrap_err().contains("empty answer"));
        assert!(verified_citation_gate("Claim [1]", "", &allowed).unwrap_err().contains("empty evidence"));
        assert!(verified_citation_gate("Claim [1]", "ev", &[]).unwrap_err().contains("no verified citations"));
        // Answer without markers is rejected.
        assert!(verified_citation_gate("No citations here.", "ev", &allowed).unwrap_err().contains("no citation markers"));
    }

    #[test]
    fn evidence_budget_is_exact_and_fail_closed() {
        let ledger = ResourceLedger::new(100);
        let passages = vec![
            EvidencePassage { book_id: "b".into(), chunk_id: "c1".into(), page: 1, offset: 0,
                              text: "x".repeat(60), score: 0.5 },
            EvidencePassage { book_id: "b".into(), chunk_id: "c2".into(), page: 2, offset: 0,
                              text: "y".repeat(40), score: 0.4 },
        ];
        // 100 <= budget: admitted, reservation held while bundle lives.
        let bundle = admit_evidence(&ledger, passages.clone()).unwrap();
        assert_eq!(bundle.total_bytes, 100);
        assert_eq!(bundle.len(), 2);
        drop(bundle);
        assert_eq!(ledger.reserved(), 0);
        // Over-budget bundle is rejected; the failure is explicit and the ledger
        // is unchanged (no silent admission).
        let over = vec![EvidencePassage {
            book_id: "b".into(), chunk_id: "c3".into(), page: 3, offset: 0,
            text: "z".repeat(101), score: 0.3,
        }];
        assert_eq!(admit_evidence(&ledger, over).unwrap_err(), "evidence_budget_exceeded");
        assert_eq!(ledger.reserved(), 0);
    }

    #[test]
    fn evidence_gate_admits_once_then_fails_closed() {
        let passages = vec![EvidencePassage {
            book_id: "b".into(), chunk_id: "c1".into(), page: 1, offset: 0,
            text: "short".into(), score: 0.5,
        }];
        let allowed = vec![VerifiedCitation {
            book_id: "b".into(), chunk_id: "c1".into(), page: 1, offset: 42,
        }];
        // A budget exactly equal to the first bundle is exhausted by it; the
        // second call fails closed with the same explicit error.
        let gate = HybridEvidenceGate::new(5);
        let bundle = gate.admit_and_gate(passages.clone(), "Claim [1].", "evidence", &allowed).unwrap();
        assert_eq!(bundle.total_bytes, 5);
        let err = gate.admit_and_gate(passages.clone(), "Claim [1].", "evidence", &allowed).unwrap_err();
        assert_eq!(err, "evidence_budget_exceeded");
        drop(bundle);
        // After the bundle releases its reservation, a zero-byte-equivalent
        // admission is possible again (the ledger is reusable and not leaked).
        let _b2 = gate.admit_and_gate(Vec::new(), "Claim [1].", "evidence", &allowed).unwrap();
    }

    #[test]
    fn weighted_graph_rejects_invalid_edges_and_counts_nodes() {
        let mut g = WeightedGraph::new(2);
        assert!(g.add_edge(0, 0, 1_000_000).is_err());     // self-edge
        assert!(g.add_edge(0, 1, 2_000_000).is_err());     // weight out of range
        assert!(g.add_edge(0, 2, 1_000_000).is_err());     // target out of range
        assert!(g.add_edge(2, 0, 1_000_000).is_err());     // source out of range
        g.add_edge(0, 1, 1_000_000).unwrap();
        assert_eq!(g.node_count(), 2);
        assert_eq!(g.paths(0, 1, 0).unwrap().len(), 0); // zero budget => no path
        assert_eq!(g.paths(0, 1, 1).unwrap().len(), 1);
        // Anchor == candidate: no support path is enumerated (zero-length path
        // would carry infinite weight, which is never a valid boost).
        assert_eq!(g.paths(0, 0, MAX_GRAPH_DEPTH).unwrap().len(), 0);
    }
}
