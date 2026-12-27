//! Local administrative operations. Django authenticates the operator and renders
//! the returned data. Only reviewed, current book passages enter governed cycles.
use crate::{
    core_learning as learning, kernel,
    mysql::{simple_uuid, Mysql},
};
use serde_json::{json, Value};
use std::{path::Path, time::Instant};

type ResultValue = Result<Value, String>;

fn field<'a>(request: &'a Value, key: &str) -> Result<&'a str, String> {
    request[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 8192)
        .ok_or_else(|| format!("missing_{key}"))
}

fn parse(raw: &str) -> ResultValue {
    serde_json::from_str(raw).map_err(|_| "invalid_report".into())
}

pub fn dispatch(input: &str) -> Value {
    let result = serde_json::from_str::<Value>(input)
        .map_err(|_| "invalid_request".to_string())
        .and_then(|request| run(&request));
    match result {
        Ok(data) => json!({"protocol":1,"data":data}),
        Err(error) => json!({"protocol":1,"error":error}),
    }
}

fn run(request: &Value) -> ResultValue {
    let action = field(request, "action")?;
    let operator = request["operator"]
        .as_u64()
        .filter(|n| *n > 0)
        .ok_or("operator_required")?;
    let reviewer = format!("staff:{operator}");
    let db = Mysql::new().map_err(|_| "database_unavailable")?;
    match action {
        "benchmark" => {
            if request["experiment_approved"] != true {
                return Err("review_required".into());
            }
            let kind = field(request, "kind")?;
            let result = crate::model_supervisor::request(
                json!({"action":"benchmark","kind":kind,"reviewer":reviewer}),
            )?;
            if result["status"] != "started" {
                return Err("benchmark_unavailable".into());
            }
            Ok(result)
        }
        "overview" => {
            let books = db.list_books().map_err(|_| "knowledge_unavailable")?;
            let active: Vec<_> = books
                .iter()
                .filter(|b| b.is_active && b.status == "indexed")
                .map(|b| json!({"id":b.id,"title":b.title,"chunks":b.total_chunks}))
                .collect();
            let entries: Vec<_> = db
                .list_fast_aq()
                .map_err(|_| "review_unavailable")?
                .into_iter()
                .map(|(id, question, answer, language, status, created)| {
                    json!({"id":id,"question":question,"answer":answer,"language":language,
                           "status":status,"created":created})
                })
                .collect();
            Ok(
                json!({"books":active,"entries":entries,"learning":parse(&learning::settings_json())?,
                "kernel":parse(&kernel::status_json())?,
                "benchmark_status":crate::model_supervisor::request(json!({"action":"benchmark_status"})).ok(),
                "semantic_index":{"enabled":false,"reason":"Model-backed embeddings required"},
                "runtime":crate::model_supervisor::request(json!({"action":"status"})).ok(),
                "resource_samples":crate::model_supervisor::request(json!({"action":"metrics"})).ok(),
                "models":crate::model_registry::inventory()}),
            )
        }
        "passages" => {
            let book = field(request, "book")?;
            let rows = db
                .review_sources(book)
                .map_err(|_| "knowledge_unavailable")?;
            Ok(json!(rows
                .into_iter()
                .map(|(id, page, text)| { json!({"id":id,"page":page,"text":text}) })
                .collect::<Vec<_>>()))
        }
        "draft" => {
            let question = field(request, "question")?;
            let book = field(request, "book")?;
            let chunk = field(request, "chunk")?;
            let language = field(request, "language")?;
            if question.chars().count() > 1200
                || !matches!(language, "fa-AF" | "fa" | "en" | "ar" | "ps")
            {
                return Err("invalid_question_or_language".into());
            }
            let _guard = db.lock_book(book).map_err(|_| "book_busy")?;
            let source = db
                .get_chunk_by_id(chunk)
                .map_err(|_| "knowledge_unavailable")?
                .filter(|row| row.book_id == book)
                .ok_or("source_unavailable")?;
            if db
                .exact_source(&[book.into()], &source.text)
                .map_err(|_| "knowledge_unavailable")?
                .is_none()
            {
                return Err("source_unavailable".into());
            }
            let id = db
                .insert_fast_aq_draft(question, &source.text, language, &json!([book]).to_string())
                .map_err(|_| "draft_failed")?
                .ok_or("duplicate_draft")?;
            Ok(json!({"id":id,"status":"draft"}))
        }
        "approve" => {
            let id = field(request, "entry")?;
            let (_, answer, evidence, status) =
                db.review_entry(id).map_err(|_| "entry_unavailable")?;
            let books: Vec<String> =
                serde_json::from_str(&evidence).map_err(|_| "invalid_evidence")?;
            let [book] = books.as_slice() else {
                return Err("single_source_required".into());
            };
            let _guard = db.lock_book(book).map_err(|_| "book_busy")?;
            if status != "draft"
                || db
                    .exact_source(&books, &answer)
                    .map_err(|_| "knowledge_unavailable")?
                    .is_none()
            {
                return Err("source_unavailable".into());
            }
            if !db
                .approve_fast_aq(id, &reviewer)
                .map_err(|_| "approval_failed")?
            {
                return Err("approval_failed".into());
            }
            crate::fast_aq_exact::invalidate();
            crate::fast_aq_index::invalidate();
            Ok(json!({"id":id,"status":"approved"}))
        }
        "revoke" => {
            let id = field(request, "entry")?;
            if !db
                .revoke_fast_aq(id, &reviewer)
                .map_err(|_| "review_failed")?
            {
                return Err("entry_unavailable".into());
            }
            crate::fast_aq_exact::invalidate();
            crate::fast_aq_index::invalidate();
            Ok(json!({"id":id,"status":"revoked"}))
        }
        "verify" => {
            let question = field(request, "question")?;
            if let Some(candidate) = request["candidate"]
                .as_str()
                .filter(|v| !v.trim().is_empty())
            {
                let book = field(request, "book")?;
                let chunk = field(request, "chunk")?;
                let _guard = db.lock_book(book).map_err(|_| "book_busy")?;
                let source = db
                    .get_chunk_by_id(chunk)
                    .map_err(|_| "knowledge_unavailable")?
                    .filter(|s| s.book_id == book)
                    .ok_or("source_unavailable")?;
                if db
                    .exact_source(&[book.into()], &source.text)
                    .map_err(|_| "source_unavailable")?
                    .is_none()
                {
                    return Err("source_unavailable".into());
                }
                let valid = crate::output_validation::verify_grounded_citations(candidate, &[1]);
                if !valid {
                    return Err("invalid_citation".into());
                }
                let status = crate::model_supervisor::request(json!({"action":"status"}))?;
                if status["state"] != "ready" {
                    return Err("model_not_ready".into());
                }
                let _lease = Mysql::lock_generation().map_err(|_| "runtime_busy")?;
                let passed = crate::output_validation::review(
                    "127.0.0.1:18081",
                    question,
                    candidate,
                    &source.text,
                    &[1],
                )?;
                if passed {
                    // Verified reasoning trace: log with full fidelity so the
                    // per-book EMA rollup improves retrieval routing over time.
                    // Log failures surface as errors, never silently.
                    let revision = db.knowledge_revision().map_err(|_| "knowledge_unavailable")?;
                    crate::trace::log_verified_trace(&db, book, revision, question, 1_000_000)
                        .map_err(|_| "trace_log_failed")?;
                }
                return Ok(json!({"citation_valid":true,"model_review_passed":passed,
                    "reviewer_model":status["model"],"automatic_approval":false}));
            }
            let found = crate::fast_aq_exact::lookup(&db, question).map_err(|_| "lookup_failed")?;
            if let Some((id, answer, evidence)) = found {
                let books: Vec<String> =
                    serde_json::from_str(&evidence).map_err(|_| "invalid_evidence")?;
                let source = db
                    .exact_source(&books, &answer)
                    .map_err(|_| "knowledge_unavailable")?;
                if let Some(source) = source {
                    return Ok(
                        json!({"entry":id,"answer":answer,"source":source,"verified_exact":true}),
                    );
                }
            }
            Ok(json!({"verified_exact":false}))
        }
        "library" => {
            let mut library =
                parse(&learning::typed_synthesis::persisted_governed_skill_library_json(&db)?)?;
            library["experience_records"] = json!(db
                .experience_history()
                .map_err(|_| "experience_unavailable")?);
            Ok(library)
        }
        "history" => {
            let runs = db.benchmark_history().map_err(|_| "history_unavailable")?;
            Ok(json!(runs.into_iter().map(|(id,kind,status,actor,started,finished,ms,output)| {
                json!({"id":id,"kind":kind,"status":status,"reviewer":actor,"started":started,
                       "finished":finished,"elapsed_ms":ms,"result":serde_json::from_str::<Value>(&output)
                           .unwrap_or_else(|_|json!(output))})
            }).collect::<Vec<_>>()))
        }
        "versions" => Ok(json!(db
            .version_history()
            .map_err(|_| "registry_unavailable")?)),
        "evolution" => evolution(&db),
        "similar_questions" => {
            let question = field(request, "question")?;
            if db
                .fast_aq_candidate(question)
                .map_err(|_| "lookup_failed")?
                .is_some()
            {
                return Ok(
                    json!({"candidate":question,"method":"exact","automatic_approval":false}),
                );
            }
            let questions = db
                .fast_aq_semantic_questions()
                .map_err(|_| "lookup_failed")?;
            if questions.len() > 10000 {
                return Err("question_limit".into());
            }
            let query = crate::embedding::local_hash_embedding(question, 128);
            let vectors: Vec<_> = questions
                .iter()
                .map(|q| crate::embedding::local_hash_embedding(q, 128))
                .collect();
            let digits = |text: &str| {
                text.chars()
                    .filter(|ch| ch.is_numeric())
                    .collect::<String>()
            };
            let result = crate::fast_aq_semantic::best(&query, &vectors)
                .and_then(|i| questions.get(i))
                .filter(|q| digits(q) == digits(question))
                .filter(|q| db.fast_aq_candidate(q).ok().flatten().is_some());
            Ok(json!({"candidate":result,"method":"lexical_hash","automatic_approval":false}))
        }
        "register_version" | "evaluate_version" | "promote_version" => {
            review(request)?;
            version_control(&db, action, request)
        }
        "weekly_books" | "nightly_experience" => {
            if request["export_approved"] != true {
                return Err("export_approval_required".into());
            }
            export(&db, action)
        }
        "calibrate" => calibration(request),
        "compare" => compare(request),
        "invalidate_book_skills" => {
            let approval = review(request)?;
            let count = db
                .invalidate_skills_for_book(&approval, field(request, "book")?)
                .map_err(|_| "source_check_failed")?;
            Ok(json!({"invalidated":count}))
        }
        "experiment" | "synthesis" | "discovery" | "distill" | "contradiction" => {
            let selections = checked_selections(&db, request)?;
            let mut books: Vec<_> = selections.iter().map(|(b, _)| b).collect();
            books.sort();
            books.dedup();
            let _guards = books
                .iter()
                .map(|book| db.lock_book(book))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| "book_busy")?;
            if books.len() != selections.len() {
                return Err("one_answer_per_book".into());
            }
            if selections != checked_selections(&db, request)? {
                return Err("source_changed".into());
            }
            let refs: Vec<_> = selections
                .iter()
                .map(|(b, a)| (b.as_str(), a.as_str()))
                .collect();
            let approval = review(request)?;
            let id = simple_uuid();
            let started = Instant::now();
            db.benchmark_begin(&id, action, &reviewer)
                .map_err(|_| "audit_unavailable")?;
            let result = cycle(&db, action, &refs, &approval, request);
            let elapsed = started.elapsed().as_millis() as u64;
            let output = match &result {
                Ok(data) => data.to_string(),
                Err(error) => json!({"error":error}).to_string(),
            };
            db.benchmark_finish(
                &id,
                if result.is_ok() {
                    "completed"
                } else {
                    "failed"
                },
                elapsed,
                &output,
            )
            .map_err(|_| "audit_unavailable")?;
            result
        }
        "skill_lifecycle" | "skill_feedback" => {
            let approval = review(request)?;
            let root =
                crate::json::Json::parse(&request.to_string()).ok_or("invalid_skill_request")?;
            parse(&learning::run_skill_admin(&db, &approval, &root)?)
        }
        "source_check" => {
            let approval = review(request)?;
            let book = field(request, "book")?;
            let count = db
                .invalidate_skills_for_changed_chunks(&approval, book)
                .map_err(|_| "source_check_failed")?;
            Ok(json!({"invalidated":count}))
        }
        _ => Err("unknown_action".into()),
    }
}

fn review(request: &Value) -> Result<learning::CycleApproval, String> {
    let approval = learning::CycleApproval {
        teacher_authorized: request["teacher_authorized"] == true,
        kb_evidence_verified: request["kb_evidence_verified"] == true,
        validation_approved: request["validation_approved"] == true,
        experiment_approved: request["experiment_approved"] == true,
    };
    if !approval.is_approved() {
        return Err("review_required".into());
    }
    Ok(approval)
}

fn checked_selections(db: &Mysql, request: &Value) -> Result<Vec<(String, String)>, String> {
    let list = request["entries"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 16)
        .ok_or("select_approved_entries")?;
    let mut selections = Vec::new();
    for value in list {
        let id = value
            .as_str()
            .filter(|s| s.len() == 36)
            .ok_or("invalid_entry")?;
        let (question, answer, evidence, _) =
            db.review_entry(id).map_err(|_| "entry_unavailable")?;
        if db
            .fast_aq_candidate_by_id(&question, id)
            .map_err(|_| "verification_failed")?
            .is_none()
        {
            return Err("approval_expired_or_ambiguous".into());
        }
        let books: Vec<String> = serde_json::from_str(&evidence).map_err(|_| "invalid_evidence")?;
        let [book] = books.as_slice() else {
            return Err("single_source_required".into());
        };
        if db
            .exact_source(&books, &answer)
            .map_err(|_| "verification_failed")?
            .is_none()
        {
            return Err("source_changed".into());
        }
        selections.push((book.clone(), id.to_owned()));
    }
    Ok(selections)
}

fn cycle(
    db: &Mysql,
    action: &str,
    refs: &[(&str, &str)],
    approval: &learning::CycleApproval,
    request: &Value,
) -> ResultValue {
    use kernel::evidence::typed_synthesis::{ClaimStatus, DEFAULT_THRESHOLD_PPM};
    let threshold = DEFAULT_THRESHOLD_PPM;
    match action {
        "experiment" => {
            let report = if let [(book, id)] = refs {
                learning::run_kb_cycle(db, approval, 0, book, id, 4096)?
            } else {
                learning::run_kb_multi_cycle(db, approval, 0, refs, 4096)?
            };
            let mut data = parse(&report.to_json())?;
            data["validation"] = report.experiment.validation;
            Ok(data)
        }
        "synthesis" => parse(&learning::run_typed_synthesis_cycle(
            db, approval, refs, threshold,
        )?),
        "discovery" => {
            let graph = learning::typed_synthesis::synthesize_kb_multi_claim(
                db,
                approval,
                refs,
                threshold,
                &[],
            )?;
            let claims: Vec<_> = graph
                .analyze_claims()
                .into_iter()
                .filter(|r| r.status == ClaimStatus::Uncontested)
                .map(|r| r.claim_id)
                .collect();
            let support: Vec<_> = graph
                .claim_support_counts()
                .map(|(id, count)| json!({"claim":id.to_hex(),"books":count}))
                .collect();
            let skills = db
                .load_governed_skills(false)
                .map_err(|_| "skills_unavailable")?;
            let mut report = parse(
                &learning::typed_synthesis::discovery_and_capability_report_json(
                    &graph,
                    &skills,
                    &claims,
                    &[],
                )?,
            )?;
            report["support"] = json!(support);
            Ok(report)
        }
        "contradiction" => {
            use kernel::evidence::{
                identity::EvidenceIdentity, typed_synthesis::ApprovedContradiction,
            };
            let edge = ApprovedContradiction {
                from: EvidenceIdentity::from_hex(field(request, "from")?)?,
                to: EvidenceIdentity::from_hex(field(request, "to")?)?,
                approved: approval.is_approved(),
            };
            let graph = learning::typed_synthesis::synthesize_kb_multi_claim(
                db,
                approval,
                refs,
                threshold,
                &[edge],
            )?;
            parse(&learning::typed_synthesis::typed_synthesis_report_json(
                &graph,
            )?)
        }
        "distill" => distill(db, refs, approval, request),
        _ => Err("unknown_cycle".into()),
    }
}

fn evolution(db: &Mysql) -> ResultValue {
    use crate::model_evolution::*;
    let config = IdleEvolutionConfig::default();
    let mix = LanguageMix::default();
    let active = crate::model_supervisor::request(json!({"action":"status"})).ok();
    let status = active
        .as_ref()
        .and_then(|s| s["state"].as_str())
        .unwrap_or("unknown");
    let (cache, hits, misses) = crate::fast_aq_exact::stats();
    Ok(
        json!({"training_enabled":config.enabled,"base":config.base_model,"small_base":SMALL_BASE_MODEL,
        "idle_seconds_required":config.min_idle_secs,"gpu_memory_limit_mb":config.max_gpu_mem_used_mb,
        "weights_dir":config.safetensors_dir,"gguf_dir":config.gguf_dir,
        "weekly_interval":config.weekly_interval_secs,"rank":config.nightly_lora_rank,
        "alpha":config.nightly_lora_alpha,"min_weekly":config.weekly_min_samples,
        "min_nightly":config.nightly_min_samples,"language_mix":parse(&mix.json())?,
        "model_state":status,"gpu_telemetry":null,
        "ready":can_start_gpu_training(&config,Track::WeeklyBooks,1,0,0,None),
        "nightly_ready":can_start_gpu_training(&config,Track::NightlyExperience,1,0,0,None),
        "cache":{"size":cache,"hits":hits,"misses":misses},
        "versions":db.version_history().map_err(|_|"registry_unavailable")?}),
    )
}

fn export(db: &Mysql, action: &str) -> ResultValue {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../state/datasets");
    std::fs::create_dir_all(&root).map_err(|_| "export_directory_failed")?;
    let folder = root.join(simple_uuid());
    let stats = if action == "weekly_books" {
        db.export_weekly_books_dataset(&folder)
    } else {
        db.export_nightly_experience_dataset(&folder)
    }
    .map_err(|_| "export_failed_or_insufficient_samples")?;
    Ok(
        json!({"samples":stats.sample_count,"train":stats.train_count,"evaluation":stats.eval_count,
        "languages":stats.languages,"digest":stats.sha256,"train_file":stats.train_path,
        "evaluation_file":stats.eval_path}),
    )
}

fn calibration(request: &Value) -> ResultValue {
    use kernel::scace::cisc::calibration::{evaluate, Sample};
    let samples: Value =
        serde_json::from_str(field(request, "samples")?).map_err(|_| "invalid_samples")?;
    let samples = samples
        .as_array()
        .filter(|v| v.len() <= 1024)
        .ok_or("invalid_samples")?;
    let rows: Vec<_> = samples
        .iter()
        .map(|r| {
            Ok(Sample {
                confidence: r["confidence"].as_f64().ok_or("invalid_confidence")?,
                correct: r["correct"].as_bool().ok_or("invalid_outcome")?,
            })
        })
        .collect::<Result<_, String>>()?;
    let m = evaluate(&rows, 0.8).ok_or("invalid_samples")?;
    Ok(
        json!({"count":rows.len(),"threshold":0.8,"brier":m.brier,"ece":m.ece,
        "coverage":m.coverage,"selective_risk":m.selective_risk}),
    )
}

fn compare(request: &Value) -> ResultValue {
    use kernel::scace::{
        ccvce::value::{optional_value, Action},
        cisc::selection::{cheapest_feasible, Candidate},
    };
    let data: Value =
        serde_json::from_str(field(request, "samples")?).map_err(|_| "invalid_candidates")?;
    let rows = data
        .as_array()
        .filter(|r| !r.is_empty() && r.len() <= 128)
        .ok_or("invalid_candidates")?;
    let mut candidates = Vec::new();
    let mut values = Vec::new();
    for row in rows {
        let cost = row["cost"].as_f64().ok_or("invalid_cost")?;
        let risk = row["risk_upper"].as_f64().ok_or("invalid_risk")?;
        let validated = row["validated"] == true;
        candidates.push(Candidate {
            cost,
            risk_upper: risk,
            evidence_valid: row["evidence_valid"] == true,
            calibrated: validated,
        });
        values.push(optional_value(
            Action {
                gain_lower: row["gain_lower"].as_f64().ok_or("invalid_gain")?,
                cost_upper: cost,
                validated,
                mandatory: row["mandatory"] == true,
            },
            0.05,
        ));
    }
    Ok(
        json!({"offline_only":true,"cheapest_feasible_index":cheapest_feasible(&candidates,0.05),
              "optional_values":values,"risk_limit":0.05,"cost_weight":0.05}),
    )
}

fn distill(
    db: &Mysql,
    refs: &[(&str, &str)],
    approval: &learning::CycleApproval,
    request: &Value,
) -> ResultValue {
    use kernel::evidence::{
        experience_distillation::{distill_teacher_traces, TeacherTrace},
        identity::EvidenceIdentity,
        skill_synthesis::synthesize_governed_skills,
        typed_synthesis::{ApprovedBook, DEFAULT_THRESHOLD_PPM},
    };
    let mut books = Vec::new();
    let mut chunks = Vec::new();
    for &(book, entry) in refs {
        let (book_digest, answer_digest, sources) = db
            .deputy_typed_sources(book, entry)
            .map_err(|_| "source_unavailable")?;
        for src in &sources {
            if src.exact_answer {
                chunks.push((book.to_owned(), src.chunk.clone(), src.digest.clone()));
            }
        }
        books.push(ApprovedBook {
            book: book.into(),
            book_digest,
            approval: entry.into(),
            answer_digest,
            sources,
        });
    }
    let claim = |s: &str| EvidenceIdentity::from_hex(s).map_err(|_| "invalid_claim");
    let premises = field(request, "premises")?
        .split_whitespace()
        .map(claim)
        .collect::<Result<Vec<_>, _>>()?;
    let teacher = field(request, "teacher")?;
    let version = field(request, "version")?;
    let target = field(request, "target")?;
    let digest = db
        .summary_digest(field(request, "summary")?)
        .map_err(|_| "digest_failed")?;
    let trace_id = db
        .summary_digest(
            &json!([
                teacher,
                version,
                target,
                premises.iter().map(|id| id.to_hex()).collect::<Vec<_>>(),
                digest
            ])
            .to_string(),
        )
        .map_err(|_| "digest_failed")?;
    let trace = TeacherTrace {
        trace_id,
        teacher_model: teacher.into(),
        teacher_version: version.into(),
        dependent: claim(target)?,
        premises: premises.clone(),
        reasoning_summary_digest: digest,
        operator_approved: approval.is_approved(),
    };
    let experiences = distill_teacher_traces(books, DEFAULT_THRESHOLD_PPM, &[], &[trace])?;
    let mapping: Vec<_> = experiences
        .iter()
        .map(|e| (e.experience_id, premises.clone()))
        .collect();
    let (_, skills) = synthesize_governed_skills(&experiences, &mapping)?;
    let report =
        parse(&learning::typed_synthesis::teacher_distillation_report_json(&experiences)?)?;
    let library = parse(&learning::typed_synthesis::governed_skill_library_json(
        &experiences,
        &mapping,
    )?)?;
    let mut book_ids: Vec<_> = refs.iter().map(|(book, _)| book.to_string()).collect();
    book_ids.sort();
    let sources: Vec<_> = experiences
        .iter()
        .map(|e| (e.experience_id, book_ids.clone()))
        .collect();
    if request["persist"] == true {
        if skills.is_empty() {
            db.persist_governed_distillation_batch(approval, &experiences, &[], &[])
        } else {
            db.persist_distillation_with_sources(approval, &experiences, &skills, &[], &sources)
        }
        .map_err(|_| "persistence_failed")?;
        for skill in &skills {
            db.register_skill_source_chunks(approval, &skill.skill_id, &chunks)
                .map_err(|_| "saved_pending_provenance_review")?;
        }
    }
    Ok(json!({"experience":report,"skills":library,"persisted":request["persist"]==true}))
}

fn version_control(db: &Mysql, action: &str, request: &Value) -> ResultValue {
    use crate::model_evolution::*;
    let tag = field(request, "tag")?;
    if !valid_version_tag(tag) {
        return Err("invalid_version_tag".into());
    }
    match action {
        "register_version" => {
            let track = match field(request, "track")? {
                "weekly_books" => Track::WeeklyBooks,
                "nightly_experience" => Track::NightlyExperience,
                _ => return Err("invalid_track".into()),
            };
            let file = |key: &str, ext: &str| -> Result<String, String> {
                let name = field(request, key)?;
                if !name.ends_with(ext) || name.contains(['/', '\\', ':']) {
                    return Err("invalid_filename".into());
                }
                let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../models")
                    .join(name);
                if !path.is_file() || path.is_symlink() {
                    return Err("artifact_unavailable".into());
                }
                Ok(name.into())
            };
            let mix = LanguageMix {
                fa_af_ppm: integer(request, "fa_af")?,
                en_ppm: integer(request, "en")?,
                ar_ppm: integer(request, "ar")?,
            };
            let version = ModelVersion {
                version_tag: tag.into(),
                track,
                base_model: field(request, "base")?.into(),
                parent_version_tag: request["parent"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                weights_path: file("weights", ".safetensors")?,
                gguf_path: file("gguf", ".gguf")?,
                dataset_digest: field(request, "digest")?.into(),
                sample_count: u64::from(integer(request, "count")?),
                lang_mix: mix,
            };
            db.register_model_version(&version)
                .map_err(|_| "registration_failed")?;
        }
        "evaluate_version" => {
            let score = QualityScores {
                eval: integer(request, "score")?,
                reasoning: integer(request, "reasoning")?,
            };
            db.record_model_evaluation(tag, score)
                .map_err(|_| "evaluation_rejected")?;
        }
        "promote_version" => {
            db.promote_or_rollback_model_version(tag)
                .map_err(|_| "promotion_rejected")?;
        }
        _ => return Err("unknown_action".into()),
    }
    Ok(json!(db
        .version_history()
        .map_err(|_| "registry_unavailable")?))
}

fn integer(request: &Value, key: &str) -> Result<u32, String> {
    field(request, key)?
        .parse()
        .map_err(|_| format!("invalid_{key}"))
}
