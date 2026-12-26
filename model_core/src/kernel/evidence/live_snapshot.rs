//! OPT-07.G.5: resident immutable CSR and bounded, explicitly authorized experiments.
//! Generation belongs to the published Arc, not a separately sampled counter.
use super::{csr_storage::CsrStorage, numeric_graph::NumericGraph,
    interning::NodeId, resource_ledger::{ResourceLedger, Reservation},
    deputy_evaluation, SelectionPolicy};
use arc_swap::ArcSwapOption;
use std::sync::{Arc, LazyLock};

const EXPERIMENT_BUDGET: usize = 64 * 1024 * 1024;
pub(crate) const MAX_NODES: usize = 262144;
pub(crate) const MAX_EDGES: usize = 1048576;
struct Resident {
    generation: u64,
    graph: CsrStorage,
    _payload: Reservation,
}
struct Holder {
    snapshot: ArcSwapOption<Resident>,
    ledger: Arc<ResourceLedger>,
}
static HOLDER: LazyLock<Holder> = LazyLock::new(|| Holder::new(EXPERIMENT_BUDGET));

#[derive(Debug)]
pub(crate) struct ExperimentReport {
    pub snapshot_generation: u64,
    pub base_policy_version: u64,
    pub attempts: u64,
    pub sparse_fallbacks: u64,
    pub budget_denials: u64,
    pub candidate: SelectionPolicy,
    pub validation: serde_json::Value,
}

impl Holder {
    fn new(budget: usize) -> Self {
        Self { snapshot: ArcSwapOption::empty(), ledger: ResourceLedger::new(budget) }
    }
    fn publish(&self, expected: u64, graph: &NumericGraph) -> Result<u64, &'static str> {
        let previous = self.snapshot.load_full();
        if previous.as_ref().map_or(0, |s| s.generation) != expected {
            return Err("stale snapshot generation");
        }
        let generation = expected.checked_add(1).ok_or("snapshot generation exhausted")?;
        let report = graph.memory_report()?;
        if report.nodes == 0 || report.nodes > MAX_NODES || report.edges > MAX_EDGES {
            return Err("snapshot graph bounds");
        }
        let payload = CsrStorage::payload_bytes(report.nodes, report.edges)
            .map_err(|_| "snapshot payload overflow")?;
        let lease = self.ledger.reserve(payload).ok_or("snapshot budget")?;
        // NumericGraph validation may allocate a degree array and Kahn queue.
        let validation = report.nodes.checked_mul(2 * std::mem::size_of::<usize>())
            .ok_or("validation budget overflow")?;
        let scratch = self.ledger.reserve(validation).ok_or("validation budget")?;
        let csr = CsrStorage::from_graph(graph, lease.bytes())?;
        drop(scratch);
        let next = Arc::new(Resident { generation, graph: csr, _payload: lease });
        let observed = self.snapshot.compare_and_swap(&previous, Some(next));
        let won = match (&*observed, &previous) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        if !won { return Err("stale snapshot generation"); }
        Ok(generation)
    }
    fn run(&self, generation: u64, roots: &[usize], limit: usize) -> Result<ExperimentReport, &'static str> {
        let snapshot = self.snapshot.load_full().ok_or("snapshot not ready")?;
        if snapshot.generation != generation { return Err("stale snapshot generation"); }
        validate_experiment_bounds(snapshot.graph.node_count(), roots, limit)?;
        let ids = roots.iter().map(|&i| {
            if i >= snapshot.graph.node_count() { return Err("unknown root"); }
            NodeId::from_index(i)
        }).collect::<Result<Vec<_>, _>>()?;
        let result = deputy_evaluation::evaluate(true, &snapshot.graph, &ids, limit, &self.ledger)?;
        let validation = validate_traversals(&snapshot.graph, &ids, limit, &self.ledger)?;
        Ok(ExperimentReport { validation, snapshot_generation: snapshot.generation,
            base_policy_version: result.base_version, attempts: result.attempts,
            sparse_fallbacks: result.sparse_fallbacks, budget_denials: result.budget_denials,
            candidate: result.candidate })
    }
}

// Compare independent traversal paths before accepting an experiment report.
fn validate_traversals(graph:&CsrStorage, roots:&[NodeId], limit:usize, ledger:&Arc<ResourceLedger>)
    -> Result<serde_json::Value, &'static str> {
    use super::{adaptive_impact_order, micro_probe_resume, workspace_accounting::dense_order_memory};
    let mut checked = 0;
    let mut scanned = 0;
    let mut discovered = 0;
    let mut visited = 0;
    let mut dense_checks = 0;
    let before = ledger.reserved();
    for &root in roots {
        let baseline = micro_probe_resume::accounted_sparse(graph,root,limit,ledger)?;
        let resumed = micro_probe_resume::run(graph,root,limit,ledger,None)?;
        if baseline.as_slice() != resumed.as_slice() { return Err("traversal mismatch"); }
        let (nodes, edges) = resumed.probe_stats();
        scanned += edges;
        discovered += nodes;
        visited += baseline.as_slice().len();
        drop(resumed);
        drop(baseline);
        let order = adaptive_impact_order::adaptive(graph,root,limit,ledger)?;
        let memory = dense_order_memory(graph.node_count(),limit)?;
        if let Some(lease) = ledger.reserve(memory.admission_bytes) {
            let reference = graph.impact_order_dense(root,limit,lease.bytes())?;
            if reference != order.as_slice() { return Err("impact order mismatch"); }
            dense_checks += 1;
        }
        checked += 1;
    }
    Ok(serde_json::json!({"roots_checked":checked,"dense_checks":dense_checks,"visited":visited,
        "probe_nodes":discovered,"probe_edges":scanned,"reserved_bytes":before,
        "limit_bytes":ledger.limit(),"denials":ledger.denied()}))
}

pub(crate) fn validate_experiment_bounds(nodes: usize, roots: &[usize], limit: usize) -> Result<(), &'static str> {
    if roots.is_empty() || roots.len() > 1024 || limit == 0 || limit > MAX_NODES {
        return Err("invalid experiment bounds");
    }
    if roots.iter().any(|&i| i >= nodes) { return Err("unknown root"); }
    Ok(())
}

// Dense root indices follow the supplied unique names' registration order.
// The caller owns authorization and provenance; this is not a public endpoint.
pub(crate) fn publish_batch(authorized: bool, expected: u64, names: &[&str],
    relations: &[(&str, &str)]) -> Result<u64, &'static str> {
    if !authorized { return Err("snapshot publication not authorized"); }
    if names.is_empty() || names.len() > MAX_NODES || relations.len() > MAX_EDGES {
        return Err("snapshot graph bounds");
    }
    let graph = NumericGraph::from_batch(names.len(), relations.len(), EXPERIMENT_BUDGET,
        EXPERIMENT_BUDGET, names.iter().copied(), relations.iter().copied())?;
    if graph.node_count() != names.len() { return Err("duplicate snapshot identity"); }
    HOLDER.publish(expected, &graph)
}

pub(crate) fn run_experiment(authorized: bool, generation: u64, roots: &[usize],
    limit: usize) -> Result<ExperimentReport, &'static str> {
    if !authorized { return Err("experiment not authorized"); }
    HOLDER.run(generation, roots, limit)
}

pub(super) fn status() -> (bool, u64, usize, usize) {
    HOLDER.snapshot.load_full().map_or((false, 0, 0, 0), |s|
        (true, s.generation, s.graph.node_count(), s.graph.edge_count()))
}

/// Observational resource metrics for the existing evidence status report.
/// Workspace estimates assume a full traversal of the sampled snapshot.
/// Neither these estimates nor the ledger represent total process RAM.
pub(super) fn resources_json(nodes: usize) -> String {
    use super::workspace_accounting::{dense_bfs_memory, dense_order_memory};
    let ledger = &HOLDER.ledger;
    let workspace = match (dense_bfs_memory(nodes, nodes), dense_order_memory(nodes, nodes)) {
        (Ok(bfs), Ok(order)) => format!(
            concat!("{{\"output_bound_bytes\":{},\"bfs_phase_bytes\":{},",
                "\"order_phase_bytes\":{},\"peak_logical_bytes\":{},",
                "\"bfs_admission_bytes\":{},\"order_admission_bytes\":{}}}"),
            bfs.output_bound_bytes, bfs.bfs_phase_bytes, order.order_phase_bytes,
            order.peak_logical_bytes, bfs.admission_bytes, order.admission_bytes),
        _ => "null".to_owned(),
    };
    format!(concat!("{{\"ledger_limit_bytes\":{},\"ledger_reserved_bytes\":{},",
        "\"reservation_denials\":{},\"full_snapshot_workspace\":{}}}"),
        ledger.limit(), ledger.reserved(), ledger.denied(), workspace)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::evidence::{live_status_tests::TEST_POLICY, versioned_policy_snapshot};
    #[test]
    fn resource_report_has_checked_workspace_estimates() {
        let empty = resources_json(0);
        assert!(empty.contains("\"full_snapshot_workspace\":null"));
        let json = crate::json::Json::parse(&resources_json(3)).unwrap();
        let workspace = json.get("full_snapshot_workspace").unwrap();
        let bytes = (3 * std::mem::size_of::<NodeId>()) as u64;
        let order = (3 * std::mem::size_of::<usize>()) as u64 + 2 * bytes;
        assert_eq!(workspace.get_u64("output_bound_bytes"), Some(bytes));
        assert_eq!(workspace.get_u64("bfs_phase_bytes"), Some(8 + bytes));
        assert_eq!(workspace.get_u64("order_phase_bytes"), Some(order));
        assert_eq!(workspace.get_u64("peak_logical_bytes"), Some(order.max(8 + bytes)));
        assert_eq!(workspace.get_u64("order_admission_bytes"), Some(8 + order));
    }

    #[test]
    fn snapshot_experiment_contract() {
        let _guard = TEST_POLICY.lock().unwrap();
        let holder = Holder::new(4096);
        let graph = NumericGraph::from_batch(3, 2, 32, 128,
            ["a","b","c"], [("a","b"),("b","c")]).unwrap();
        assert!(holder.run(1, &[0], 3).is_err());
        assert_eq!(holder.publish(0, &graph), Ok(1));
        let old = holder.snapshot.load_full().unwrap();
        let bytes = holder.ledger.reserved();
        assert!(bytes > 0);
        assert_eq!(holder.publish(0, &graph), Err("stale snapshot generation"));
        let version = versioned_policy_snapshot().0;
        let result = holder.run(1, &[0], 3).unwrap();
        assert_eq!((result.snapshot_generation, result.base_policy_version, result.attempts), (1, version, 2));
        assert_eq!(holder.ledger.reserved(), bytes);
        assert_eq!(versioned_policy_snapshot().0, version);
        std::thread::scope(|scope| {
            let a = scope.spawn(|| holder.publish(1, &graph));
            let b = scope.spawn(|| holder.publish(1, &graph));
            let results = [a.join().unwrap(), b.join().unwrap()];
            assert_eq!(results.iter().filter(|r| **r == Ok(2)).count(), 1);
        });
        assert_eq!(holder.ledger.reserved(), bytes * 2);
        assert_eq!(old.graph.node_count(), 3);
        assert!(holder.run(1, &[0], 3).is_err());
        drop(old);
        assert_eq!(holder.ledger.reserved(), bytes);
        let tiny = Holder::new(1);
        assert!(tiny.publish(0, &graph).is_err());
        assert_eq!(tiny.ledger.reserved(), 0);
        assert!(tiny.snapshot.load_full().is_none());
        assert!(publish_batch(false, 0, &["a"], &[]).is_err());
        assert!(run_experiment(false, 1, &[0], 1).is_err());
    }
}

#[cfg(test)]
mod cycle_contract {
    use super::*;
    use crate::core_learning::{CycleApproval, run_governed_evidence_cycle};
    use crate::kernel::evidence::{live_status_tests::TEST_POLICY, versioned_policy_snapshot};
    #[test]
    fn governed_cycle_contract() {
        let _guard = TEST_POLICY.lock().unwrap();
        let before = status();
        let policy = versioned_policy_snapshot().0;
        let mut approval = CycleApproval { teacher_authorized: true, kb_evidence_verified: false,
            validation_approved: true, experiment_approved: true };
        let names = ["book:a", "book:b", "book:c"];
        let relations = [("book:a", "book:b"), ("book:b", "book:c")];
        assert!(run_governed_evidence_cycle(&approval, before.1, &names, &relations, &[0], 3).is_err());
        assert_eq!(status(), before);
        approval.kb_evidence_verified = true;
        assert!(run_governed_evidence_cycle(&approval, before.1, &names, &relations, &[3], 3).is_err());
        assert_eq!(status(), before);
        let report = run_governed_evidence_cycle(&approval, before.1, &names, &relations, &[0], 3).unwrap();
        assert_eq!(report.experiment.snapshot_generation, before.1 + 1);
        assert_eq!(report.experiment.base_policy_version, policy);
        assert_eq!(report.experiment.attempts, 2);
        assert_eq!(status(), (true, before.1 + 1, 3, 2));
        assert_eq!(versioned_policy_snapshot().0, policy);
        let json = crate::json::Json::parse(&crate::core_learning::settings_json()).unwrap();
        let cycles = json.get("evidence_cycles").unwrap();
        assert_eq!(cycles.get_u64("completed"), Some(1));
        assert_eq!(cycles.get_u64("failed"), Some(1));
        assert_eq!(cycles.get_u64("rejected"), Some(1));
        assert_eq!(cycles.get_u64("attempts"), Some(2));
        assert_eq!(cycles.get_bool("automatic_learning"), Some(false));
        // Test the current internal boundary; transport authorization is a separate contract.
        approval.teacher_authorized = false;
        assert!(run_governed_evidence_cycle(&approval, before.1+1, &names, &relations, &[0], 3).is_err());
        assert_eq!(status().1, before.1+1);
        approval.teacher_authorized = true;
        let second = run_governed_evidence_cycle(&approval, before.1+1, &names, &[("book:a","book:b")], &[0], 3).unwrap();
        let report = crate::json::Json::parse(&second.to_json()).unwrap();
        assert_eq!(report.get_bool("policy_applied"), Some(false));
        let json = crate::json::Json::parse(&crate::core_learning::settings_json()).unwrap();
        assert_eq!(json.get("evidence_cycles").unwrap().get_u64("completed"), Some(2));
        assert_eq!(versioned_policy_snapshot().0, policy);
        let rows = vec![
            ("book".into(),"b".into(),"".into(),"".into(),"".into()),
            ("chapter".into(),"c".into(),"book".into(),"b".into(),"".into()),
            ("section".into(),"s".into(),"chapter".into(),"c".into(),"".into()),
            ("chunk".into(),"k".into(),"section".into(),"s".into(),"a".repeat(64)),
        ];
        let (names,edges) = crate::core_learning::kb_graph("b",&rows).unwrap();
        assert_eq!(edges,vec![(0,1),(1,2),(2,3)]);
        assert!(names.iter().all(|n| n.len()==128));
        let mut invalid = rows.clone();
        invalid[3].3 = "missing".into();
        assert!(crate::core_learning::kb_graph("b",&invalid).is_err());
        let mut changed = rows.clone();
        changed[3].4 = "b".repeat(64);
        assert_ne!(crate::core_learning::kb_graph("b",&changed).unwrap().0[3],names[3]);
        let kb = crate::core_learning::run_kb_rows(&approval,before.1+2,"b",&rows,4).unwrap();
        assert_eq!(kb.experiment.snapshot_generation,before.1+3);
        assert_eq!(status(),(true,before.1+3,4,3));
        assert_eq!(versioned_policy_snapshot().0,policy);
        // Restore empty initial holder for other tests; no production reset API.
        HOLDER.snapshot.store(None);
    }
}
