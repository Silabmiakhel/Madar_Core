//! CORE-FN-004: local GGUF inventory and runtime launch.
use std::{path::PathBuf, process::Command};

fn root() -> PathBuf { PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..") }

pub fn inventory() -> Vec<serde_json::Value> {
    let mut models = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root().join("models")) {
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            if !kind.is_file() { continue; }
            let path = entry.path();
            if !path.extension().and_then(|s| s.to_str()).is_some_and(|s| s.eq_ignore_ascii_case("gguf")) { continue; }
            if let (Some(name), Ok(meta)) = (entry.file_name().to_str(), entry.metadata()) {
                models.push(serde_json::json!({"name":name,"bytes":meta.len()}));
            }
        }
    }
    models.sort_by(|a,b| a["name"].as_str().cmp(&b["name"].as_str()));
    models
}

pub fn serve(name: &str) -> Result<(), &'static str> {
    if !inventory().iter().any(|m| m["name"].as_str() == Some(name)) {
        return Err("model_not_found");
    }
    let executable = root().join("runtime").join(if cfg!(windows) {"llama-server.exe"} else {"llama-server"});
    if !executable.is_file() { return Err("runtime_not_installed"); }
    let status = Command::new(executable)
        .arg("-m").arg(root().join("models").join(name))
        .args(["--host","127.0.0.1","--port","18081","-c","2048","-np","1","-ngl","0","--alias","madar-local"])
        .status().map_err(|_| "runtime_unavailable")?;
    if status.success() { Ok(()) } else { Err("runtime_error") }
}
