use super::*;

impl Mysql{
    pub(crate) fn register_model_version(&self,v:&crate::model_evolution::ModelVersion)->Result<(),String>{
        if !v.validate(){return Err("invalid model registry metadata".into());}
        self.conn()?.exec_drop("INSERT INTO model_registry (version_tag,track,base_model,parent_version_tag,weights_path,gguf_path,dataset_digest,sample_count,lang_mix_json,status) VALUES (?,?,?,?,?,?,?,?,?,'training')",
            (&v.version_tag,v.track.label(),&v.base_model,&v.parent_version_tag,&v.weights_path,&v.gguf_path,&v.dataset_digest,v.sample_count,v.lang_mix.json())).map_err(|e|e.to_string())
    }
    pub(crate) fn record_model_evaluation(&self,tag:&str,s:crate::model_evolution::QualityScores)->Result<(),String>{
        if !crate::model_evolution::valid_version_tag(tag)||!s.valid(){return Err("invalid evaluation".into());}
        let mut conn=self.conn()?;
        conn.exec_drop("UPDATE model_registry SET status='evaluating',eval_score_ppm=?,reasoning_score_ppm=? WHERE version_tag=? AND status='training'",(s.eval,s.reasoning,tag)).map_err(|e|e.to_string())?;
        if conn.affected_rows()!=1{return Err("version not in training state".into());}Ok(())
    }
    pub(crate) fn promote_or_rollback_model_version(&self,tag:&str)->Result<crate::model_evolution::Promotion,String>{
        use crate::model_evolution::{QualityScores,Promotion,promote_or_rollback,valid_version_tag};
        if !valid_version_tag(tag){return Err("invalid version tag".into());}
        let mut conn=self.conn()?;
        let mut tx=conn.start_transaction(mysql::TxOpts::default()).map_err(|e|e.to_string())?;
        let gate:Option<u8>=tx.query_first("SELECT id FROM model_registry_gate WHERE id=1 FOR UPDATE").map_err(|e|e.to_string())?;
        if gate!=Some(1){return Err("missing registry gate".into());}
        let candidate:Option<(u32,u32,Option<String>)>=tx.exec_first("SELECT eval_score_ppm,reasoning_score_ppm,parent_version_tag FROM model_registry WHERE version_tag=? AND status='evaluating' AND eval_score_ppm IS NOT NULL AND reasoning_score_ppm IS NOT NULL FOR UPDATE",(tag,)).map_err(|e|e.to_string())?;
        let (eval,reasoning,parent)=candidate.ok_or("candidate not evaluated")?;
        let active:Option<(String,u32,u32)>=tx.query_first("SELECT version_tag,eval_score_ppm,reasoning_score_ppm FROM model_registry WHERE status='active' FOR UPDATE").map_err(|e|e.to_string())?;
        if parent.as_deref()!=active.as_ref().map(|a|a.0.as_str()){return Err("candidate parent is not current active version".into());}
        let decision=promote_or_rollback(QualityScores{eval,reasoning},active.as_ref().map(|a|QualityScores{eval:a.1,reasoning:a.2}))?;
        match decision{
            Promotion::RolledBack=>tx.exec_drop("UPDATE model_registry SET status='rolled_back' WHERE version_tag=?",(tag,)).map_err(|e|e.to_string())?,
            Promotion::Active=>{
                if let Some((old,_,_))=active{tx.exec_drop("UPDATE model_registry SET status='rolled_back' WHERE version_tag=?",(old,)).map_err(|e|e.to_string())?;}
                tx.exec_drop("UPDATE model_registry SET status='active',activated_at=CURRENT_TIMESTAMP(6) WHERE version_tag=?",(tag,)).map_err(|e|e.to_string())?;
            }
        }
        tx.commit().map_err(|e|e.to_string())?;Ok(decision)
    }
}

impl Mysql{
    fn export_evolution_dataset(&self,dir:&std::path::Path,weekly:bool)->Result<crate::model_evolution::DatasetStats,String>{
        use crate::model_evolution::*;
        let mut conn=self.conn()?;
        let mut tx=conn.start_transaction(mysql::TxOpts::default().set_isolation_level(Some(mysql::IsolationLevel::RepeatableRead))).map_err(|e|e.to_string())?;
        let sql=if weekly{
            "SELECT k.text,'',COALESCE(b.language,'') FROM knowledge_chunks k JOIN knowledge_books b ON b.id=k.book_id WHERE b.is_active=TRUE AND b.status='indexed' ORDER BY BINARY k.id LIMIT 100001"
        }else{
            r#"SELECT a.question,a.answer,a.language FROM fast_aq_entries a
            WHERE a.status='approved' AND a.approved_at IS NOT NULL AND TRIM(COALESCE(a.approved_by,''))<>''
            AND JSON_TYPE(a.evidence_json)='ARRAY' AND JSON_LENGTH(a.evidence_json)>0
            AND NOT EXISTS (SELECT 1 FROM JSON_TABLE(a.evidence_json,'$[*]' COLUMNS (book_id VARCHAR(255) PATH '$' NULL ON ERROR)) j
              LEFT JOIN knowledge_books b ON BINARY b.id=BINARY j.book_id
              WHERE b.id IS NULL OR b.is_active=FALSE OR b.status<>'indexed' OR b.updated_at>=a.approved_at OR b.indexed_at IS NULL OR b.indexed_at>=a.approved_at)
            ORDER BY BINARY a.id LIMIT 100001"#
        };
        let mut raw=Vec::new();let mut bytes=0usize;
        {
            let result=tx.query_iter(sql).map_err(|e|e.to_string())?;
            for row in result{
                let (a,b,lang):(String,String,String)=mysql::from_row_opt(row.map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
                bytes=bytes.checked_add(a.len()+b.len()+lang.len()).ok_or("dataset size overflow")?;
                if raw.len()>=DATASET_MAX_ROWS||bytes>DATASET_MAX_BYTES{return Err("dataset input limit exceeded".into());}
                raw.push((a,b,lang));
            }
        }
        let mut rows=Vec::new();
        for (a,b,lang) in raw{
            let line=if weekly{book_line(&a)}else{experience_line(&a,&b)};
            if let Some(line)=line{
                let digest:String=tx.exec_first("SELECT SHA2(?,256)",(&line,)).map_err(|e|e.to_string())?.ok_or("SHA2 unavailable")?;
                rows.push((digest,line,language_bucket(&lang).to_owned()));
            }
        }
        tx.commit().map_err(|e|e.to_string())?;
        write_dataset(dir,rows,|s|{
            // Hash exact framed bytes with MySQL SHA2; server packet limits may reject large exports.
            conn.exec_first("SELECT SHA2(?,256)",(s,)).map_err(|e|e.to_string())?.ok_or("SHA2 unavailable".into())
        })
    }
    pub(crate) fn export_weekly_books_dataset(&self,dir:&std::path::Path)->Result<crate::model_evolution::DatasetStats,String>{self.export_evolution_dataset(dir,true)}
    pub(crate) fn export_nightly_experience_dataset(&self,dir:&std::path::Path)->Result<crate::model_evolution::DatasetStats,String>{self.export_evolution_dataset(dir,false)}
}
#[test]
#[ignore = "Requires live MySQL and CREATE/DROP DATABASE privileges; run alone"]
fn opt16_2_live_model_registry_and_dataset_export(){
    use crate::model_evolution::*;
    with_opt15_3_isolated_database(|db|{
        let root=std::env::temp_dir().join(format!("madar-opt16-2-{}",simple_uuid()));
        std::fs::create_dir(&root).unwrap();
        struct Cleanup(std::path::PathBuf);
        impl Drop for Cleanup{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let guard=Cleanup(root.clone());
        let mut conn=db.conn().unwrap();
        let book=simple_uuid();
        conn.exec_drop("INSERT INTO knowledge_books(id,title,language,status,indexed_at,updated_at) VALUES (?,'fixture','en','indexed','2020-01-01','2020-01-01')",(&book,)).unwrap();
        for i in 0..20{
            let body=format!("Fixture sample {} contains sufficient text for deterministic dataset export.",i);
            conn.exec_drop("INSERT INTO knowledge_chunks(id,book_id,chunk_index,text) VALUES (?,?,?,?)",(simple_uuid(),&book,i,&body)).unwrap();
            conn.exec_drop("INSERT INTO fast_aq_entries(id,question,answer,language,status,evidence_json,approved_by,approved_at) VALUES (?,?,?,'en','approved',?,'fixture','2021-01-01')",(simple_uuid(),format!("Question {}",i),body,format!("[\"{}\"]",book))).unwrap();
        }
        let a=db.export_weekly_books_dataset(&root.join("weekly")).unwrap();
        let b=db.export_nightly_experience_dataset(&root.join("nightly")).unwrap();
        for s in [&a,&b]{assert_eq!((s.sample_count,s.train_count,s.eval_count),(20,19,1));assert_eq!(s.languages["en"],20);assert_eq!(s.sha256.len(),64);assert!(s.train_path.exists()&&s.eval_path.exists());}
        let tag=build_madar_version_tag(1,"20261225").unwrap();
        let next=build_madar_version_tag(2,"20261225").unwrap();
        let version=|tag:String,parent:Option<String>|ModelVersion{version_tag:tag,track:Track::WeeklyBooks,base_model:DEFAULT_BASE_MODEL.into(),parent_version_tag:parent,weights_path:"fixture/weights".into(),gguf_path:"fixture/model.gguf".into(),dataset_digest:a.sha256.clone(),sample_count:20,lang_mix:LanguageMix::default()};
        db.register_model_version(&version(tag.clone(),None)).unwrap();
        db.record_model_evaluation(&tag,QualityScores{eval:800000,reasoning:800000}).unwrap();
        assert_eq!(db.promote_or_rollback_model_version(&tag).unwrap(),Promotion::Active);
        db.register_model_version(&version(next.clone(),Some(tag.clone()))).unwrap();
        db.record_model_evaluation(&next,QualityScores{eval:799999,reasoning:900000}).unwrap();
        assert_eq!(db.promote_or_rollback_model_version(&next).unwrap(),Promotion::RolledBack);
        let active:Option<String>=conn.query_first("SELECT version_tag FROM model_registry WHERE status='active'").unwrap();assert_eq!(active,Some(tag));
        let status:Option<String>=conn.exec_first("SELECT status FROM model_registry WHERE version_tag=?",(next,)).unwrap();assert_eq!(status.as_deref(),Some("rolled_back"));
        drop(conn);std::fs::remove_dir_all(&root).unwrap();assert!(!root.exists());drop(guard);
        println!("[PASS] OPT16.2 registry and both dataset exports; [CLEANUP PASS] files");
    });
}
