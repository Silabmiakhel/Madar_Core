//! CORE-FN-007: bounded local resource registration, with Rust-owned storage.
use crate::mysql::{Book,Mysql,simple_uuid};
use mysql::prelude::Queryable;
use std::{io::{Read,Write},path::PathBuf,sync::Arc};
const MAX_BYTES:u64=10*1024*1024;
pub fn register(title:&str, extension:&str, input:impl Read)->Result<String,String>{
    if title.trim().is_empty() || title.chars().count()>200 || title.chars().any(char::is_control) || !matches!(extension,"pdf"|"docx"|"txt"){return Err("invalid_resource".into());}
    let mut bytes=Vec::new();
    input.take(MAX_BYTES+1).read_to_end(&mut bytes).map_err(|_|"read_failed")?;
    if bytes.is_empty() || bytes.len() as u64>MAX_BYTES{return Err("invalid_size".into());}
    if !match extension {"pdf"=>bytes.starts_with(b"%PDF-"),"docx"=>bytes.starts_with(b"PK\x03\x04"),"txt"=>std::str::from_utf8(&bytes).is_ok(),_=>false}{return Err("invalid_format".into());}
    let db=Arc::new(Mysql::new()?);
    let root=PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().ok_or("missing_root")?.to_path_buf();
    let pipeline=crate::pipeline::Pipeline::new(db.clone(),root)?;
    let id=simple_uuid();
    let filename=format!("{}.{}",id,extension);
    let path=pipeline.resources().join("originals").join(&filename);
    let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|_|"storage_failed")?;
    if file.write_all(&bytes).and_then(|_|file.sync_all()).is_err(){drop(file);let _=std::fs::remove_file(&path);return Err("storage_failed".into());}
    drop(file);
    let book=Book{id:id.clone(),title:title.trim().into(),is_active:true,original_filename:Some(filename),author:None,language:None,subject:None,edition:None,category:None,file_type:Some(extension.into()),file_size:Some(bytes.len() as i64),total_pages:0,total_chunks:0,total_vectors:0,embedding_model:None,embedding_version:None,index_file:None,status:"uploaded".into(),error_message:None};
    // Preserve original on ambiguous database failure for reconciliation.
    db.insert_book(&book)?;
    Ok(id)
}

// =============================================================================
// CORE-KB-BULK-01: synchronous Bulk Book Enqueue
// =============================================================================
// Synchronous, single-threaded scan/validate/deduplicate/copy/register pipeline.
// No async, no threads, no new dependencies, no kb.revision transaction changes.

use crate::mysql::BulkBookRecord;
use std::collections::HashSet;
use std::path::PathBuf as BulkPathBuf;

/// Shared 10 MiB file-size cap (matches the single-upload registration and the
/// worker's own validity check).
const BULK_MAX_BYTES: u64 = MAX_BYTES;
/// Supported extensions for bulk enqueue (see task): PDF, DOCX, TXT and Markdown.
const BULK_SUPPORTED_EXTENSIONS: [&str; 4] = ["pdf", "docx", "txt", "md"];
/// Defensive cap on recursion depth (10-30 levels is plenty in practice).
const BULK_MAX_WALK_DEPTH: usize = 32;
const BULK_MAX_BATCH_SIZE: usize = 1000;

/// A single per-file failure (path + human-readable reason).
pub struct BulkFileError {
    pub path: BulkPathBuf,
    pub reason: String,
}

/// A copied-but-not-yet-committed record awaiting its batch insert.
struct PendingBook {
    record: BulkBookRecord,
    source_path: BulkPathBuf,
}

// ---------- walk ----------

fn collect_files(
    dir: &std::path::Path,
    depth: usize,
    files: &mut Vec<BulkPathBuf>,
    errors: &mut Vec<BulkFileError>,
) {
    if depth > BULK_MAX_WALK_DEPTH {
        errors.push(BulkFileError {
            path: dir.to_path_buf(),
            reason: "walk depth exceeded".into(),
        });
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) => {
            errors.push(BulkFileError {
                path: dir.to_path_buf(),
                reason: format!("unreadable directory: {}", e),
            });
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                errors.push(BulkFileError {
                    path: dir.to_path_buf(),
                    reason: format!("read directory entry: {}", e),
                });
                continue;
            }
        };
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) => {
                errors.push(BulkFileError {
                    path: path.clone(),
                    reason: format!("stat: {}", e),
                });
                continue;
            }
        };
        // Never follow symlinks; only real files may be registered.
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files(&path, depth + 1, files, errors);
        } else if meta.is_file() {
            files.push(path);
        }
        // Any other type (fifos, sockets, devices) is ignored.
    }
}

// ---------- validation ----------

fn validate_bulk_file(ext: &str, bytes: &[u8]) -> Result<(), String> {
    match ext {
        "pdf" => {
            if bytes.starts_with(b"%PDF-") { Ok(()) } else { Err("invalid PDF magic bytes".into()) }
        }
        "docx" => {
            if bytes.starts_with(b"PK\x03\x04") { Ok(()) } else { Err("invalid DOCX magic bytes".into()) }
        }
        // Text formats are validated strictly as UTF-8 (same rule as single upload).
        "txt" | "md" => match std::str::from_utf8(bytes) {
            Ok(_) => Ok(()),
            Err(_) => Err("not valid UTF-8".into()),
        },
        _ => Err("unsupported extension".into()),
    }
}

fn bulk_title(path: &std::path::Path) -> Result<String, String> {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if stem.is_empty() || stem.chars().count() > 200 || stem.chars().any(char::is_control) {
        return Err("invalid title".into());
    }
    Ok(stem)
}

// ---------- SHA-256 (via MySQL, same primitive as the rest of the codebase) ----------

fn sha256_hex(db: &Mysql, bytes: &Vec<u8>) -> Result<String, String> {
    let mut conn = db.conn()?;
    conn.exec_first::<String, _, _>("SELECT SHA2(?,256)", (bytes,))
        .map_err(|e| format!("sha2 digest: {}", e))?
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| "sha2 digest unavailable".to_string())
}

// ---------- batch commit ----------

fn commit_batch(
    db: &Mysql,
    batch: &mut Vec<PendingBook>,
    enqueued: &mut u64,
    errors: &mut Vec<BulkFileError>,
) {
    if batch.is_empty() {
        return;
    }
    let records: Vec<BulkBookRecord> = batch.iter().map(|p| p.record.clone()).collect();
    match db.insert_books_batch(&records) {
        Ok(n) => *enqueued += n as u64,
        Err(e) => {
            // Copied files are preserved for reconciliation (same deliberate
            // choice as the single-upload path); every record in the failed
            // batch is reported as an error.
            for p in batch.iter() {
                errors.push(BulkFileError {
                    path: p.source_path.clone(),
                    reason: format!("batch insert failed: {}", e),
                });
            }
        }
    }
    batch.clear();
}

// ---------- main entry point ----------

/// Synchronous bulk enqueue of a directory of books.
///
/// `source_dir` is scanned recursively (symlinks never followed), files with a
/// supported extension (`.pdf`, `.docx`, `.txt`, `.md`) are hashed (SHA-256) and
/// deduplicated against the stored `content_hash`, copied into the managed
/// `resources/originals` storage using collision-free filenames, and inserted as
/// `uploaded` in controlled SQL transactions (`batch_size` per transaction).
///
/// `limit` caps the number of books enqueued in this run (`None` = unlimited).
/// Returns the JSON summary envelope (`protocol`, `status`, `scanned`, `enqueued`,
/// `skipped_duplicate`, `skipped_unsupported`, `skipped_limit`, `errors`).
pub fn bulk_enqueue(
    source_dir: &std::path::Path,
    limit: Option<u64>,
    batch_size: usize,
) -> Result<String, String> {
    let canonical = source_dir
        .canonicalize()
        .map_err(|e| format!("source directory unavailable: {}", e))?;
    if !canonical.is_dir() {
        return Err("source directory is not a directory".into());
    }
    let batch_size = batch_size.clamp(1, BULK_MAX_BATCH_SIZE);

    // ---------------- scan phase ----------------
    let mut files: Vec<BulkPathBuf> = Vec::new();
    let mut errors: Vec<BulkFileError> = Vec::new();
    collect_files(&canonical, 0, &mut files, &mut errors);
    files.sort();
    let scanned = files.len() as u64;

    let mut supported: Vec<BulkPathBuf> = Vec::new();
    let mut skipped_unsupported: u64 = 0;
    for f in files {
        let ext = f
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if BULK_SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
            supported.push(f);
        } else {
            skipped_unsupported += 1;
        }
    }

    // ---------------- snapshot existing hashes (strict dedup) ----------------
    let db = Arc::new(Mysql::new()?);
    let existing: HashSet<String> = db.existing_content_hashes()?.into_iter().collect();

    // ---------------- originals storage ----------------
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("missing_root")?
        .to_path_buf();
    let originals_dir = root.join("resources").join("originals");
    std::fs::create_dir_all(&originals_dir).map_err(|e| format!("create originals dir: {}", e))?;

    let mut enqueued: u64 = 0;
    let mut skipped_duplicate: u64 = 0;
    let mut skipped_limit: u64 = 0;
    let mut run_hashes: HashSet<String> = HashSet::new();
    let mut batch: Vec<PendingBook> = Vec::new();

    for path in supported {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        // Title/size pre-checks (cheap, before any read).
        let size = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) => {
                errors.push(BulkFileError {
                    path: path.clone(),
                    reason: format!("stat: {}", e),
                });
                continue;
            }
        };
        if size == 0 {
            errors.push(BulkFileError {
                path: path.clone(),
                reason: "empty file".into(),
            });
            continue;
        }
        if size > BULK_MAX_BYTES {
            errors.push(BulkFileError {
                path: path.clone(),
                reason: "file too large".into(),
            });
            continue;
        }
        let title = match bulk_title(&path) {
            Ok(t) => t,
            Err(reason) => {
                errors.push(BulkFileError {
                    path: path.clone(),
                    reason,
                });
                continue;
            }
        };

        // Read + format validation.
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                errors.push(BulkFileError {
                    path: path.clone(),
                    reason: format!("read: {}", e),
                });
                continue;
            }
        };
        if let Err(reason) = validate_bulk_file(&ext, &bytes) {
            errors.push(BulkFileError {
                path: path.clone(),
                reason,
            });
            continue;
        }

        // SHA-256 content hash (strict deduplication).
        let hash = match sha256_hex(&db, &bytes) {
            Ok(h) => h,
            Err(reason) => {
                errors.push(BulkFileError {
                    path: path.clone(),
                    reason,
                });
                continue;
            }
        };
        if existing.contains(&hash) || run_hashes.contains(&hash) {
            skipped_duplicate += 1;
            continue;
        }

        // --limit enforcement: only files we actually enqueue record their hash.
        if let Some(n) = limit {
            if enqueued >= n {
                skipped_limit += 1;
                continue;
            }
        }

        // Copy into managed storage: collision-free filename, never overwrite.
        let id = simple_uuid();
        let filename = format!("{}.{}", id, ext);
        let dest = originals_dir.join(&filename);
        let copy_ok = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
            .and_then(|mut file| file.write_all(&bytes).and_then(|_| file.sync_all()))
            .is_ok();
        if !copy_ok {
            // Best-effort cleanup; errors are left in place for reconciliation.
            let _ = std::fs::remove_file(&dest);
            errors.push(BulkFileError {
                path: path.clone(),
                reason: "storage_failed".into(),
            });
            continue;
        }
        run_hashes.insert(hash.clone());

        let record = BulkBookRecord {
            id,
            title,
            is_active: true,
            original_filename: Some(filename),
            file_type: Some(ext),
            file_size: Some(size as i64),
            content_hash: hash,
            status: "uploaded".into(),
        };
        batch.push(PendingBook {
            record,
            source_path: path.clone(),
        });
        if batch.len() >= batch_size {
            commit_batch(&db, &mut batch, &mut enqueued, &mut errors);
        }
    }
    commit_batch(&db, &mut batch, &mut enqueued, &mut errors);

    // ---------------- summary ----------------
    let errors_json: Vec<serde_json::Value> = errors
        .iter()
        .map(|e| {
            serde_json::json!({
                "path": e.path.to_string_lossy().into_owned(),
                "reason": &e.reason,
            })
        })
        .collect();
    let summary = serde_json::json!({
        "protocol": 1,
        "status": "ok",
        "scanned": scanned,
        "enqueued": enqueued,
        "skipped_duplicate": skipped_duplicate,
        "skipped_unsupported": skipped_unsupported,
        "skipped_limit": skipped_limit,
        "errors": errors_json,
    });
    Ok(summary.to_string())
}
