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
    if args == ["kb-worker"] {
        if let Err(e)=madar_model_core::kb_worker::run(){eprintln!("{}",e);std::process::exit(1);}
        return;
    }
    if args.len()==3 && args[0]=="kb-upload" {
        let result=madar_model_core::kb_ingestion::register(&args[1],&args[2],std::io::stdin().lock());
        println!("{}",match result{Ok(id)=>serde_json::json!({"protocol":1,"id":id,"status":"uploaded"}),Err(_)=>serde_json::json!({"protocol":1,"error":"upload_failed"})});
        return;
    }
    if args == ["kb-list"] {
        let result = madar_model_core::mysql::Mysql::new().and_then(|db| db.list_books());
        let output = match result {
            Ok(books) => serde_json::json!({"protocol":1,"books":books.into_iter().map(|b| serde_json::json!({
                "id":b.id,"title":b.title,"filename":b.original_filename,"active":b.is_active,
                "status":b.status,"chunks":b.total_chunks,"vectors":b.total_vectors
            })).collect::<Vec<_>>()}),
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
