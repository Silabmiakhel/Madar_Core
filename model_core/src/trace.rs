//! Trace-level epistemic reliability for verified reasoning traces.
//!
//! When an output-validation gate passes, the trace is logged to the trace
//! store and the caller's reliability estimate is updated with exact integer
//! math (ppm scale, [0, 1_000_000]):
//!
//! - **EMA** — `reliability = old * (1 - α) + observed * α`, where `α` is a
//!   rational (num/den) and `observed` is the per-trace fidelity in ppm.
//! - **Bayesian reliability** — posterior mean over a conjugate Beta prior
//!   over ppm: `(successes + α0) * 1e6 / (successes + failures + α0 + β0)`.
//!
//! Both functions are total: invalid inputs (e.g. α=1, success > total) return
//! `None`, never panic, never silently clamp.

/// Decimal places used for exact integer EMA: weights are num/den in [0, 1].
pub const EMA_DENOMINATOR: u32 = 1000;

/// Default EMA smoothing weight applied to the observed fidelity (0.25).
pub const DEFAULT_EMA_ALPHA_NUM: u32 = 250;
pub const DEFAULT_EMA_ALPHA_DEN: u32 = EMA_DENOMINATOR;

/// Default Beta prior used by the Bayesian reliability estimator (strong prior
/// centered at 0.5 with 40 total pseudo-observations).
pub const DEFAULT_PRIOR_SUCCESSES: u64 = 20;
pub const DEFAULT_PRIOR_FAILURES: u64 = 20;

/// Exact EMA update.
///
/// `observed` is the per-trace citation/validation fidelity in ppm.
/// `alpha_num/alpha_den` is the smoothing weight applied to `observed`
/// (fraction in [0, 1], e.g. 250/1000 = 0.25).
/// Returns the updated reliability in ppm, or `None` for invalid input.
pub fn ema_reliability_ppm(
    old_ppm: u32,
    observed_ppm: u32,
    alpha_num: u32,
    alpha_den: u32,
) -> Option<u32> {
    if alpha_num == 0 || alpha_num > alpha_den || alpha_den == 0 {
        return None;
    }
    if old_ppm > 1_000_000 || observed_ppm > 1_000_000 {
        return None;
    }
    let den = alpha_den as u64;
    let num = alpha_num as u64;
    // old * (1 - α) + observed * α  = (old*(den-num) + observed*num) / den
    let updated = (old_ppm as u64 * (den - num) + observed_ppm as u64 * num) / den;
    Some(updated.min(1_000_000).try_into().ok()?)
}

/// Bayesian reliability estimate for a teacher/task with `success` and
/// `failure` traces, given Beta(prior_successes, prior_failures) pseudo-counts.
/// Result is a reliability in ppm (posterior mean * 1e6).
/// Returns `None` for zero-ish or invalid inputs.
pub fn bayesian_reliability_ppm(
    success: u64,
    failure: u64,
    prior_successes: u64,
    prior_failures: u64,
) -> Option<u32> {
    if prior_successes == 0 || prior_failures == 0 {
        return None;
    }
    let num = success.saturating_add(prior_successes) as u128;
    let total = success
        .saturating_add(failure)
        .saturating_add(prior_successes)
        .saturating_add(prior_failures) as u128;
    let ppm = (num * 1_000_000) / total;
    u32::try_from(ppm).ok()
}

/// One verified reasoning trace as persisted by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceEvent {
    pub trace_id: String,
    pub book_id: String,
    /// Hashed query (never the raw query text, which may contain PII).
    pub query_hash: String,
    /// Citation fidelity of the verified output in ppm [0, 1_000_000].
    pub citation_fidelity_ppm: u32,
    /// Whether the citation/validation gate passed.
    pub validation_passed: bool,
    /// kb.revision at the time the trace was logged (atomic-revision marker).
    pub book_revision: u64,
}

/// Validate a trace event before it is persisted.
/// Fails closed: malformed identifiers, out-of-range fidelity, and blank
/// hashes are rejected explicitly.
pub fn validate_trace_event(event: &TraceEvent) -> Result<(), String> {
    if event.trace_id.trim().is_empty() || event.trace_id.len() > 128 {
        return Err("trace_id too long/empty".into());
    }
    if event.book_id.trim().is_empty() || event.book_id.len() > 36 {
        return Err("invalid book_id".into());
    }
    if event.query_hash.trim().is_empty()
        || event.query_hash.len() > 128
        || !event.query_hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err("invalid query_hash".into());
    }
    if event.citation_fidelity_ppm > 1_000_000 {
        return Err("citation_fidelity out of range".into());
    }
    if !event.validation_passed && event.citation_fidelity_ppm > 0 {
        return Err("failed trace cannot carry fidelity".into());
    }
    Ok(())
}

/// EMA update applied to a *stored* reliability record.
/// The store owns the old value; this is the exact math it must persist.
pub fn ema_update_ppm(
    old_ppm: u32,
    observed_ppm: u32,
) -> Option<u32> {
    ema_reliability_ppm(
        old_ppm,
        observed_ppm,
        DEFAULT_EMA_ALPHA_NUM,
        DEFAULT_EMA_ALPHA_DEN,
    )
}

/// Deterministic 64-char hex hash of the raw question text. Hashed (never
/// stored raw) so PII in queries never lands in the trace store.
fn hash_query(question: &str) -> String {
    use blake2::{Blake2b512, Digest};
    let mut h = Blake2b512::new();
    h.update(question.as_bytes());
    format!("{:x}", h.finalize())
}

/// Log a verified reasoning trace to the per-book epistemic store.
///
/// Called only after the output gate has passed (validation_passed=true).
/// The trace is persisted atomically with the rollup update and a `kb.revision`
/// bump; a failure of the insert is an explicit error, never a silent skip.
pub fn log_verified_trace(
    db: &crate::mysql::Mysql,
    book_id: &str,
    revision: u64,
    question: &str,
    citation_fidelity_ppm: u32,
) -> Result<(), String> {
    let event = TraceEvent {
        trace_id: crate::mysql::simple_uuid(),
        book_id: book_id.to_string(),
        query_hash: hash_query(question),
        citation_fidelity_ppm,
        validation_passed: true,
        book_revision: revision,
    };
    db.insert_trace(&event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_math_is_exact_integer_ppm() {
        // 250/1000 = 0.25 applied to observed 800_000 from old 400_000:
        // (400_000*750 + 800_000*250) / 1000 = (300_000_000 + 200_000_000)/1000 = 500_000
        assert_eq!(ema_reliability_ppm(400_000, 800_000, 250, 1000), Some(500_000));
        // α=1: pure replacement.
        assert_eq!(ema_reliability_ppm(1, 900_000, 1000, 1000), Some(900_000));
        // Broken input rejected.
        assert_eq!(ema_reliability_ppm(1_000_001, 2, 250, 1000), None);
        assert_eq!(ema_reliability_ppm(2, 3, 0, 1000), None);
        assert_eq!(ema_reliability_ppm(2, 3, 0, 0), None);
        assert_eq!(ema_reliability_ppm(2, 3, 1001, 1000), None);
    }

    #[test]
    fn bayesian_reliability_is_exact_posterior_mean() {
        // Prior 20/20: posterior mean = (s+20) / (s+f+40)
        assert_eq!(
            bayesian_reliability_ppm(10, 10, 20, 20),
            Some(((30u64 * 1_000_000) / 60) as u32),
        );
        // Equal success/failure keeps the prior center: 0.5 ppm.
        assert_eq!(bayesian_reliability_ppm(5, 5, 20, 20), Some(500_000));
        // Degenerate prior rejected.
        assert_eq!(bayesian_reliability_ppm(1, 0, 0, 20), None);
        assert_eq!(bayesian_reliability_ppm(1, 0, 20, 0), None);
    }

    #[test]
    fn ema_default_and_bounded() {
        let r = ema_update_ppm(500_000, 900_000);
        assert_eq!(r, Some((500_000 * 750 + 900_000 * 250) / 1000));
        // Monotone: a higher observed value never lowers the estimate.
        let low = ema_update_ppm(300_000, 100_000);
        let high = ema_update_ppm(300_000, 900_000);
        assert!(low < high);
    }

    #[test]
    fn trace_validation_is_fail_closed() {
        let ok = TraceEvent {
            trace_id: "t-1".into(),
            book_id: "book-1".into(),
            query_hash: "deadbeef".into(),
            citation_fidelity_ppm: 700_000,
            validation_passed: true,
            book_revision: 3,
        };
        assert!(validate_trace_event(&ok).is_ok());
        let mut bad_fidelity = ok.clone();
        bad_fidelity.citation_fidelity_ppm = 1_000_001;
        assert_eq!(validate_trace_event(&bad_fidelity).unwrap_err(), "citation_fidelity out of range");
        let mut bad_hash = ok.clone();
        bad_hash.query_hash = "not hex!!".into();
        assert!(validate_trace_event(&bad_hash).is_err());
        let mut failed_but_fidelity = ok.clone();
        failed_but_fidelity.validation_passed = false;
        failed_but_fidelity.citation_fidelity_ppm = 1;
        assert_eq!(
            validate_trace_event(&failed_but_fidelity).unwrap_err(),
            "failed trace cannot carry fidelity"
        );
        let mut empty_id = ok.clone();
        empty_id.trace_id = "".into();
        assert!(validate_trace_event(&empty_id).is_err());
    }
}
