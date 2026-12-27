//! CORE-FN-001: bounded read-only local management command.
use madar_model_core::faiss::FaissStore;
use mysql::{OptsBuilder, Pool, prelude::Queryable};

fn database_ok() -> bool {
    let Ok(password) = std::env::var("MADAR_DB_PASSWORD") else { return false; };
    if password.is_empty() { return false; }
    let Ok(port) = std::env::var("MADAR_DB_PORT").unwrap_or_else(|_| "3306".into()).parse::<u16>() else { return false; };
    let opts = OptsBuilder::default()
        .ip_or_hostname(Some(std::env::var("MADAR_DB_HOST").unwrap_or_else(|_| "127.0.0.1".into())))
        .tcp_port(port)
        .user(Some(std::env::var("MADAR_DB_USER").unwrap_or_else(|_| "core_app".into())))
        .pass(Some(password))
        .db_name(Some(std::env::var("MADAR_DB_NAME").unwrap_or_else(|_| "core".into())));
    Pool::new(opts).and_then(|pool| pool.get_conn()).and_then(|mut conn| conn.query_first::<u8, _>("SELECT 1")).map(|v| v == Some(1)).unwrap_or(false)
}

fn faiss_ok() -> bool {
    let Ok(mut index) = FaissStore::new(2) else { return false; };
    if index.add(&[1.0, 2.0], &["probe".into()]).is_err() { return false; }
    index.search(&[1.0, 2.0], 1).map(|v| v.len() == 1 && v[0].0 == "probe" && v[0].1 == 0.0).unwrap_or(false)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["core-ops"] {
        use std::io::Read;
        let mut input = String::new();
        let valid = std::io::stdin().take(32769).read_to_string(&mut input).is_ok()
            && input.len() <= 32768;
        let result = if valid { madar_model_core::operations::dispatch(&input) }
            else { serde_json::json!({"protocol":1,"error":"invalid_request"}) };
        println!("{result}");
        return;
    }
    if args == ["kb-worker"] {
        if let Err(e)=madar_model_core::kb_worker::run(){eprintln!("{}",e);std::process::exit(1);}
        return;
    }
    if args.len()==3 && args[0]=="kb-upload" {
        let result=madar_model_core::kb_ingestion::register(&args[1],&args[2],std::io::stdin().lock());
        println!("{}",match result{Ok(id)=>serde_json::json!({"protocol":1,"id":id,"status":"uploaded"}),Err(_)=>serde_json::json!({"protocol":1,"error":"upload_failed"})});
        return;
    }
    if args.len() == 3 && args[0] == "kb-control" {
        let result = book_control(&args[1], &args[2]);
        println!("{}", match result {
            Ok(()) => serde_json::json!({"protocol":1,"status":"ok"}),
            Err(error) if error == "busy" => serde_json::json!({"protocol":1,"error":"book_busy"}),
            Err(_) => serde_json::json!({"protocol":1,"error":"book_control_failed"}),
        });
        return;
    }
    if args == ["kb-settings", "get"] {
        println!("{}", get_kb_embedding_settings().unwrap_or_else(|_| serde_json::json!({"protocol":1,"error":"kb_settings_unavailable"})));
        return;
    }
    if args == ["kb-settings", "save", "--confirm-stopped"] {
        use std::io::Read;
        let mut input = String::new();
        let result = if std::io::stdin().take(8193).read_to_string(&mut input).is_ok() && input.len() <= 8192 {
            save_kb_embedding_settings(&input)
        } else { Err("invalid_request".into()) };
        match result {
            Ok(output) => println!("{}", output),
            Err(_) => {
                println!("{}", serde_json::json!({"protocol":1,"error":"kb_settings_failed"}));
                std::process::exit(1);
            }
        }
        return;
    }
    if args == ["kb-list"] {
        let result = madar_model_core::mysql::Mysql::new().and_then(|db| {
            Ok((db.list_books()?, db.all_book_graph_counts()?))
        });
        let output = match result {
            Ok((books, counts)) => serde_json::json!({"protocol":1,"books":books.into_iter().map(|b| {
                let (nodes, edges) = counts.get(&b.id).copied().unwrap_or_default();
                serde_json::json!({
                    "id":b.id,"title":b.title,"filename":b.original_filename,"active":b.is_active,
                    "status":b.status,"chunks":b.total_chunks,"vectors":b.total_vectors,
                    "graph_nodes":nodes,"graph_edges":edges
                })
            }).collect::<Vec<_>>()}),
            Err(_) => serde_json::json!({"protocol":1,"error":"kb_registry_unavailable"}),
        };
        println!("{}",output);
        return;
    }
    if args == ["kb-init", "--confirm"] {
        match madar_model_core::mysql::Mysql::new().and_then(|db| db.init_schema()) {
            Ok(()) => println!("{}",serde_json::json!({"protocol":1,"initialized":true})),
            Err(_) => { eprintln!("KB schema initialization failed; inspect database before retrying."); std::process::exit(1); }
        }
        return;
    }
    if args.len() == 2 && args[0] == "kb-backup-export" {
        use std::path::Path;
        let path = Path::new(&args[1]);
        let result = madar_model_core::mysql::Mysql::new()
            .and_then(|db| db.export_kb_vectors_and_graphs_backup(path));
        let output = match result {
            Ok(json) => json,
            Err(e) => serde_json::json!({"protocol":1,"error":"kb_backup_export_failed","detail":e}).to_string(),
        };
        println!("{output}");
        return;
    }
    if args.len() == 3 && args[0] == "kb-backup-restore" {
        use std::path::Path;
        if args[2] != "--confirm" {
            println!("{}", serde_json::json!({"protocol":1,"error":"confirmation_required","hint":"pass --confirm to restore"}));
            return;
        }
        let path = Path::new(&args[1]);
        // Pass the project's on-disk FAISS indexes directory so the restore can
        // invalidate stale sidecars after committing the restored vectors.
        let indexes_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/indexes");
        let result = madar_model_core::mysql::Mysql::new().and_then(|db| {
            db.import_kb_vectors_and_graphs_restore(path, Some(indexes_dir.as_path()))
        });
        let output = match result {
            Ok(json) => json,
            Err(e) => serde_json::json!({"protocol":1,"error":"kb_backup_restore_failed","detail":e}).to_string(),
        };
        println!("{output}");
        return;
    }
    if args.len() >= 2 && args[0] == "kb-bulk-enqueue" {
        // Parse: <source_dir> [--limit <N>] [--batch-size <M>]
        let mut limit: Option<u64> = None;
        let mut batch_size: usize = 100;
        let mut i = 0;
        let mut parse_error: Option<String> = None;
        // The first positional is the source directory (required).
        let source_dir = if args.len() > 1 { args[1].clone() } else { String::new() };
        let args_tail: &[String] = if args.len() > 1 { &args[2..] } else { &[] };
        // Validate the source directory positionally if present.
        if source_dir.is_empty() {
            parse_error = Some("source_dir is required".into());
        } else {
            while i < args_tail.len() {
                match args_tail[i].as_str() {
                    "--limit" => {
                        i += 1;
                        match args_tail.get(i).map(|v| v.parse::<u64>()) {
                            Some(Ok(n)) if n >= 1 => limit = Some(n),
                            Some(Ok(_)) => parse_error = Some("--limit must be >= 1".into()),
                            _ => parse_error = Some("--limit requires a positive integer".into()),
                        }
                        if parse_error.is_some() { break; }
                        i += 1;
                    }
                    "--batch-size" => {
                        i += 1;
                        match args_tail.get(i).map(|v| v.parse::<usize>()) {
                            Some(Ok(n)) if n >= 1 && n <= 1000 => batch_size = n,
                            Some(Ok(_)) => parse_error = Some("--batch-size must be between 1 and 1000".into()),
                            _ => parse_error = Some("--batch-size requires an integer (1-1000)".into()),
                        }
                        if parse_error.is_some() { break; }
                        i += 1;
                    }
                    other => {
                        parse_error = Some(format!("unexpected argument '{}'", other));
                        break;
                    }
                }
            }
        }
        if let Some(reason) = parse_error {
            println!("{}", serde_json::json!({"protocol":1,"error":"invalid_arguments","detail":reason}));
            return;
        }
        use std::path::Path;
        let result = madar_model_core::kb_ingestion::bulk_enqueue(Path::new(&source_dir), limit, batch_size);
        let output = match result {
            Ok(json) => json,
            Err(e) => serde_json::json!({"protocol":1,"error":"kb_bulk_enqueue_failed","detail":e}).to_string(),
        };
        println!("{output}");
        return;
    }
    if args == ["conversation"] {
        use std::io::Read;
        let mut input=String::new();
        let result=if std::io::stdin().take(32769).read_to_string(&mut input).is_ok() && input.len()<=32768 {
            serde_json::from_str(&input).map_err(|_|"invalid_json").and_then(madar_model_core::conversation::handle)
        }else{Err("invalid_request")};
        println!("{}",result.unwrap_or_else(|e|serde_json::json!({"protocol":1,"error":e})));
        return;
    }
    if args == ["supervisor"] {
        if let Err(e)=madar_model_core::model_supervisor::run(){eprintln!("{}",e);std::process::exit(1);}
        return;
    }
    if args == ["model-control"] {
        use std::io::Read;
        let mut input=String::new();
        let result=if std::io::stdin().take(8193).read_to_string(&mut input).is_ok() && input.len()<=8192 {
            serde_json::from_str(&input).map_err(|_|"invalid_json").and_then(madar_model_core::model_supervisor::request)
        }else{Err("invalid_request")};
        println!("{}",result.unwrap_or_else(|e|serde_json::json!({"protocol":1,"error":e})));
        return;
    }
    if args == ["models"] {
        println!("{}", serde_json::json!({"protocol":1,"models":madar_model_core::model_registry::inventory()}));
        return;
    }
    if args.len() == 2 && args[0] == "serve-model" {
        if let Err(error) = madar_model_core::model_registry::serve(&args[1]) {
            eprintln!("{}", error);
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().skip(1).collect::<Vec<_>>() == ["chat"] {
        use std::io::Read;
        let mut input = String::new();
        let result = if std::io::stdin().take(16001).read_to_string(&mut input).is_ok() && input.len() <= 16000 {
            madar_model_core::chat::respond(&input)
        } else { Err("invalid_message") };
        let output = match result {
            Ok(reply) => serde_json::json!({"protocol":1,"reply":reply}),
            Err(error) => serde_json::json!({"protocol":1,"error":error}),
        };
        println!("{}", output);
        return;
    }
    if std::env::args().skip(1).collect::<Vec<_>>() != ["health"] {
        eprintln!("Usage: core_control health|chat|models|serve-model <filename>");
        std::process::exit(2);
    }
    let db = database_ok();
    let faiss = faiss_ok();
    println!("{{\"protocol\":1,\"mysql\":{},\"faiss\":{}}}", db, faiss);
}

fn book_control(action: &str, id: &str) -> Result<(), String> {
    use madar_model_core::mysql::{Mysql, simple_uuid};
    use std::{fs, path::Path};
    if id.len() != 36 || !id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
        return Err("invalid_id".into());
    }
    let db = Mysql::new()?;
    let _guard = db.lock_book(id)?;
    let book = db.get_book(id)?.ok_or("unknown_book")?;
    if matches!(book.status.as_str(), "processing" | "extracting" | "extracted") {
        return Err("busy".into());
    }
    if action == "delete" {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let pipeline = madar_model_core::pipeline::Pipeline::new(std::sync::Arc::new(db), root)?;
        return pipeline.delete_book(&book.id);
    }
    if matches!(action, "enable" | "disable") {
        return if db.set_book_active(id, action == "enable")? { Ok(()) } else { Err("missing".into()) };
    }
    if action != "verify" || book.status != "indexed" || book.total_vectors <= 0 {
        return Err("not_indexed".into());
    }
    let rows = db.get_vectors(Some(id))?;
    if rows.len() != book.total_vectors as usize || book.total_chunks != book.total_vectors {
        return Err("vector_count".into());
    }
    let dim = rows[0].2 as usize;
    let mut ids = Vec::new();
    let mut flat = Vec::new();
    for (chunk, bytes, d) in rows {
        if !(1..=4096).contains(&dim) || d as usize != dim || bytes.len() != dim*4 {
            return Err("dimensions".into());
        }
        ids.push(chunk);
        for x in bytes.chunks_exact(4) {
            let v = f32::from_le_bytes([x[0], x[1], x[2], x[3]]);
            if !v.is_finite() { return Err("invalid_float".into()); }
            flat.push(v);
        }
    }
    // Compare with a fresh baseline index. Never deserialize unverified native input.
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/indexes");
    let path = root.join(format!("{id}.index"));
    let temp = root.join(format!("check-{}.index", simple_uuid()));
    let mut store = FaissStore::new(dim)?;
    store.add(&flat, &ids)?;
    let result = (|| -> Result<(), String> {
        store.save(&temp)?;
        store.save_sidecars(&temp)?;
        for ext in ["index", "dim", "kind", "ids"] {
            let expected = fs::read(temp.with_extension(ext)).map_err(|e| e.to_string())?;
            let stored = fs::read(path.with_extension(ext)).map_err(|e| e.to_string())?;
            if expected != stored { return Err("index_mismatch".into()); }
        }
        Ok(())
    })();
    for ext in ["index", "dim", "kind", "ids"] { let _ = fs::remove_file(temp.with_extension(ext)); }
    result
}

// Offline administrative command; external embedding runtime is not yet supported.
fn save_kb_embedding_settings(input: &str) -> Result<serde_json::Value, String> {
    use madar_model_core::{mysql::Mysql, pipeline::Pipeline};
    let request: serde_json::Value = serde_json::from_str(input).map_err(|_| "invalid_request")?;
    let obj = request.as_object().ok_or("invalid_request")?;
    if obj.keys().any(|k| !matches!(k.as_str(), "embedding_model" | "embedding_model_id" | "embedding_version" | "embedding_model_path")) {
        return Err("invalid_request".into());
    }
    let identity = |key: &str| -> Result<String, String> {
        let value = obj.get(key).and_then(|v| v.as_str()).ok_or("invalid_identity")?;
        if value.trim().is_empty() || value.len() > 128 || value.chars().any(char::is_control) {
            return Err("invalid_identity".into());
        }
        Ok(value.to_owned())
    };
    let model = identity("embedding_model")?;
    let id = identity("embedding_model_id")?;
    let version = identity("embedding_version")?;
    let path = match obj.get("embedding_model_path") {
        Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(p)) if !p.trim().is_empty() && p.len() <= 4096 && !p.chars().any(char::is_control) => Some(p.clone()),
        _ => return Err("invalid_path".into()),
    };
    let baseline = model == "local-hash-embed" && id == "local-blake2b-128" && version == "1.0" && path.is_none();
    if !baseline && path.is_none() { return Err("external_embedding_path_required".into()); }
    let db = std::sync::Arc::new(Mysql::new()?);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let pipeline = Pipeline::new(db, root)?;
    let mut settings = pipeline.settings.read().map_err(|_| "settings poisoned")?.clone();
    settings.embedding_model = model;
    settings.embedding_model_id = id;
    settings.embedding_version = version;
    settings.embedding_model_path = path;
    let pending = pipeline.apply_settings_offline(settings)?;
    Ok(serde_json::json!({"protocol":1,"status":"ok","reindex_required":pending,"runtime_supported":baseline}))
}

// Read-only status; do not construct a Pipeline or create resource directories.
fn get_kb_embedding_settings() -> Result<serde_json::Value, String> {
    use madar_model_core::{mysql::Mysql, pipeline::KBSettings};
    let db = Mysql::new()?;
    // Check database access before loading defaults.
    let marker = db.get_setting("embedding_reindex_pending")?.unwrap_or_else(|| "[]".into());
    let pending: Vec<String> = serde_json::from_str(&marker).map_err(|_| "invalid_reindex_marker")?;
    let books = db.list_books()?;
    let reindex_required = pending.iter().any(|id| books.iter().any(|book| &book.id == id));
    let settings = KBSettings::load(&db);
    let runtime_supported = settings.embedding_model == "local-hash-embed"
        && settings.embedding_model_id == "local-blake2b-128"
        && settings.embedding_version == "1.0"
        && settings.embedding_model_path.is_none();
    let settings: serde_json::Value = serde_json::from_str(&settings.to_json()).map_err(|_| "invalid_settings")?;
    Ok(serde_json::json!({"protocol":1,"status":"ok","settings":settings,
        "reindex_required":reindex_required,"runtime_supported":runtime_supported}))
}
