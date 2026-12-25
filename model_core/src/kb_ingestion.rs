//! CORE-FN-007: bounded local resource registration, with Rust-owned storage.
use crate::mysql::{Book,Mysql,simple_uuid};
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
