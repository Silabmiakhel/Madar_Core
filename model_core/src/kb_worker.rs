//! CORE-FN-008: single foreground baseline ingestion worker.
use crate::{mysql::Mysql,pipeline::Pipeline};
use mysql::{prelude::Queryable,Pool};
use std::{sync::Arc,path::PathBuf,time::Duration};
pub const EMBED_BATCH_SIZE: usize = 8;
pub fn run()->Result<(),String>{
    let opts=mysql::Opts::from_url(&crate::mysql::db_config_from_env()?).map_err(|_|"invalid_db_config")?;
    let pool=Pool::new(opts).map_err(|_|"worker_db_unavailable")?;
    let mut lock=pool.get_conn().map_err(|_|"worker_db_unavailable")?;
    let acquired:Option<u8>=lock.query_first("SELECT GET_LOCK(CONCAT('madar_kb_worker_',LEFT(SHA2(DATABASE(),256),40)),0)").map_err(|_|"worker_lock_failed")?;
    if acquired!=Some(1){return Err("worker_already_running".into());}
    let db=Arc::new(Mysql::new()?);
    let root=PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().ok_or("missing_root")?.to_path_buf();
    let pipeline=Pipeline::new(db.clone(),root)?;
    {
        let s=pipeline.settings.read().map_err(|_|"settings_poisoned")?;
        if s.embedding_model!="local-hash-embed" || s.embedding_model_id!="local-blake2b-128" || s.embedding_version!="1.0" || s.embedding_model_path.is_some() || !(128..=4096).contains(&s.chunk_size) || s.chunk_overlap>=s.chunk_size || crate::faiss::IndexKind::try_parse(&s.index_kind).is_none() {return Err("unsupported_baseline_settings".into());}
    }
    for b in db.list_books()?{
        if matches!(b.status.as_str(),"extracting"|"extracted"|"processing"){
            let _guard = match db.lock_book(&b.id) {
                Ok(guard) => guard,
                Err(error) if error == "busy" => continue,
                Err(error) => return Err(error),
            };
            if db.get_book(&b.id)?.is_some_and(|current| matches!(current.status.as_str(),"extracting"|"extracted"|"processing")) {
                db.update_book_status(&b.id,"uploaded",0,0,None,None,false)?;
            }
        }
    }
    loop {
        let owned:Option<u8>=lock.query_first("SELECT IS_USED_LOCK(CONCAT('madar_kb_worker_',LEFT(SHA2(DATABASE(),256),40)))=CONNECTION_ID()").map_err(|_|"worker_lock_lost")?;
        if owned!=Some(1){return Err("worker_lock_lost".into());}
        for b in db.list_books()?.into_iter().filter(|b|b.is_active && b.status=="uploaded"){
            // md = Markdown, ingested via the shared text pipeline.
            let valid=b.id.len()==36 && b.id.bytes().all(|c|c.is_ascii_hexdigit()||c==b'-') && ["txt","docx","pdf","md"].iter().any(|ext|b.original_filename.as_deref()==Some(format!("{}.{}",b.id,ext).as_str()));
            if !valid {continue;}
            let _guard = match db.lock_book(&b.id) {
                Ok(guard) => guard,
                Err(error) if error == "busy" => continue,
                Err(error) => return Err(error),
            };
            // The list may be stale if a control operation just completed.
            if !db.get_book(&b.id)?.is_some_and(|current| {
                current.is_active && current.status == "uploaded"
                    && current.original_filename == b.original_filename
            }) {
                continue;
            }
            let path=pipeline.resources().join("originals").join(b.original_filename.as_ref().unwrap());
            let meta=std::fs::symlink_metadata(&path).map_err(|_|"original_missing");
            let result=match meta{
                Ok(m) if m.is_file() && !m.file_type().is_symlink() && m.len()<=10*1024*1024 => pipeline.index_book(&b.id,&|_,_|Err("model_embedding_not_configured".into())),
                _=>Err("invalid_original".into()),
            };
            if result.is_err(){
                db.update_book_status(&b.id,"failed",0,0,None,Some("indexing failed; review original and logs"),false)?;
                db.insert_log(Some(&b.id),"failed",Some("baseline ingestion failed"))?;
            }
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
