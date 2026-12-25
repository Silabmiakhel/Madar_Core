//! CORE-FN-006: validated durable model settings, owned by Rust.
use std::{fs,io::Write,path::{Path,PathBuf}};
use serde_json::{json,Value};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Settings {pub threads:u64,pub context:u64,pub gpu:u64}
impl Default for Settings {fn default()->Self{Self{threads:4,context:2048,gpu:0}}}
impl Settings {
    pub fn parse(v:&Value)->Result<Self,&'static str>{
        Ok(Self{
            threads:v["threads"].as_u64().filter(|n|(1..=32).contains(n)).ok_or("invalid_threads")?,
            context:v["context"].as_u64().filter(|n|(512..=8192).contains(n)).ok_or("invalid_context")?,
            gpu:v["gpu"].as_u64().filter(|n|*n<=64).ok_or("invalid_gpu")?
        })
    }
    pub fn path()->PathBuf{PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../state/model-settings.json")}
    pub fn load(path:&Path)->Result<Self,&'static str>{
        match fs::read(path){
            Ok(bytes)=>{if bytes.len()>4096{return Err("settings_too_large");}
                let v:Value=serde_json::from_slice(&bytes).map_err(|_|"invalid_settings_file")?;
                if v["version"]!=1{return Err("invalid_settings_version");}
                Self::parse(&v)},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(Self::default()),
            Err(_)=>Err("settings_read_failed")
        }
    }
    pub fn save(&self,path:&Path)->Result<(), &'static str>{
        let parent=path.parent().ok_or("settings_path_invalid")?;
        fs::create_dir_all(parent).map_err(|_|"settings_write_failed")?;
        let temp=path.with_extension("tmp");
        let result=(||{
            let mut f=fs::File::create(&temp)?;
            f.write_all(json!({"version":1,"threads":self.threads,"context":self.context,"gpu":self.gpu}).to_string().as_bytes())?;
            f.sync_all()?;drop(f);
            fs::rename(&temp,path)
        })();
        if result.is_err(){let _=fs::remove_file(&temp);return Err("settings_write_failed");}
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn rejects_invalid(){assert!(Settings::parse(&json!({"threads":0,"context":2048,"gpu":0})).is_err());}
    #[test]fn accepts_defaults(){assert_eq!(Settings::parse(&json!({"threads":4,"context":2048,"gpu":0})),Ok(Settings::default()));}
    #[test]fn durable_roundtrip(){
        let dir=std::env::temp_dir().join(format!("madar-settings-{}",std::process::id()));
        let path=dir.join("settings.json");
        let a=Settings{threads:2,context:1024,gpu:0};
        a.save(&path).unwrap();assert_eq!(Settings::load(&path).unwrap(),a);
        Settings::default().save(&path).unwrap();assert_eq!(Settings::load(&path).unwrap(),Settings::default());
        fs::remove_dir_all(dir).unwrap();
    }
}
