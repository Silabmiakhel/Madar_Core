//! CORE-FN-005: single-owner local model lifecycle supervisor.
use std::{io::{BufRead, BufReader, Write, Read}, net::{TcpListener,TcpStream}, process::{Child,Command,Stdio}, time::Duration};
use serde_json::{json,Value};
const ADDRESS: &str = "127.0.0.1:18082";
fn token() -> Result<String, &'static str> {
    std::env::var("MADAR_CONTROL_TOKEN").ok().filter(|s| s.len() >= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric())).ok_or("control_token_required")
}
struct State { child: Option<Child>, name: Option<String>, threads:u64, context:u64, gpu:u64 }
impl State {
    fn stop(&mut self) -> Result<(), &'static str> {
        if let Some(child) = self.child.as_mut() {
            if child.try_wait().map_err(|_|"process_error")?.is_none() {
                child.kill().map_err(|_|"stop_failed")?;
                child.wait().map_err(|_|"stop_failed")?;
            }
        }
        self.child=None; self.name=None; Ok(())
    }
    fn refresh(&mut self) {
        if self.child.as_mut().is_some_and(|c| matches!(c.try_wait(),Ok(Some(_)))) {
            self.child=None; self.name=None;
        }
    }
    fn start(&mut self,name:&str,key:&str) -> Result<(), &'static str> {
        if !crate::model_registry::inventory().iter().any(|m|m["name"].as_str()==Some(name)) {return Err("model_not_found");}
        if self.child.is_some() {return Err("unload_first");}
        if TcpStream::connect_timeout(&"127.0.0.1:18081".parse().unwrap(),Duration::from_millis(300)).is_ok(){return Err("runtime_port_busy");}
        let root=std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let exe=root.join("runtime").join(if cfg!(windows){"llama-server.exe"}else{"llama-server"});
        let child=Command::new(exe).arg("-m").arg(root.join("models").join(name))
            .args(["--host","127.0.0.1","--port","18081","-np","1","--alias","madar-local","--api-key",key])
            .arg("-t").arg(self.threads.to_string()).arg("-c").arg(self.context.to_string()).arg("-ngl").arg(self.gpu.to_string())
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_|"launch_failed")?;
        self.child=Some(child); self.name=Some(name.to_owned()); Ok(())
    }
    fn status(&self,key:&str)->Value {
        let ready=self.child.is_some() && reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_millis(700)).build().ok().and_then(|c|c.get("http://127.0.0.1:18081/health").bearer_auth(key).send().ok()).is_some_and(|r|r.status().is_success());
        json!({"protocol":1,"model":self.name,"state":if ready {"ready"}else if self.child.is_some(){"starting"}else{"stopped"},"threads":self.threads,"context":self.context,"gpu":self.gpu})
    }
    fn handle(&mut self,v:Value,key:&str)->Result<Value,&'static str>{
        if v["token"].as_str()!=Some(key){return Err("unauthorized");}
        self.refresh();
        match v["action"].as_str(){
            Some("status")=>{},
            Some("load")=>self.start(v["model"].as_str().ok_or("invalid_model")?,key)?,
            Some("unload")=>self.stop()?,
            Some("restart")=>{let name=self.name.clone().ok_or("no_active_model")?;self.stop()?;self.start(&name,key)?;},
            Some("settings")=>{
                if self.child.is_some(){return Err("unload_first");}
                let t=v["threads"].as_u64().filter(|n|(1..=32).contains(n)).ok_or("invalid_threads")?;
                let c=v["context"].as_u64().filter(|n|(512..=8192).contains(n)).ok_or("invalid_context")?;
                let g=v["gpu"].as_u64().filter(|n|*n<=64).ok_or("invalid_gpu")?;
                self.threads=t;self.context=c;self.gpu=g;
            },
            _=>return Err("invalid_action")
        }
        Ok(self.status(key))
    }
}
impl Drop for State {fn drop(&mut self){let _=self.stop();}}
pub fn run()->Result<(), &'static str>{
    let key=token()?;
    let listener=TcpListener::bind(ADDRESS).map_err(|_|"supervisor_port_busy")?;
    let mut state=State{child:None,name:None,threads:4,context:2048,gpu:0};
    for stream in listener.incoming(){
        let Ok(mut stream)=stream else{continue};
        let _=stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _=stream.set_write_timeout(Some(Duration::from_secs(2)));
        let mut line=String::new();
        let result=if BufReader::new(&stream).take(8193).read_line(&mut line).is_ok() && line.len()<=8192 {
            serde_json::from_str(&line).map_err(|_|"invalid_json").and_then(|v|state.handle(v,&key))
        }else{Err("invalid_request")};
        let value=result.unwrap_or_else(|e|json!({"protocol":1,"error":e}));
        let _=writeln!(stream,"{}",value);
    }
    Ok(())
}
pub fn request(mut value:Value)->Result<Value,&'static str>{
    if !value.is_object(){return Err("invalid_request");}
    value["token"]=json!(token()?);
    let mut stream=TcpStream::connect_timeout(&ADDRESS.parse().unwrap(),Duration::from_secs(2)).map_err(|_|"supervisor_unavailable")?;
    stream.set_read_timeout(Some(Duration::from_secs(5))).map_err(|_|"connection_error")?;
    stream.set_write_timeout(Some(Duration::from_secs(2))).map_err(|_|"connection_error")?;
    writeln!(stream,"{}",value).map_err(|_|"connection_error")?;
    let mut line=String::new();
    BufReader::new(stream).take(8193).read_line(&mut line).map_err(|_|"connection_error")?;
    serde_json::from_str(&line).map_err(|_|"invalid_response")
}
