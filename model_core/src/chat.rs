//! CORE-FN-003: bounded local model transport; no KB reasoning yet.
use std::{io::Read, time::Duration};
use serde_json::{json, Value};

pub fn respond(prompt: &str) -> Result<String, &'static str> {
    if prompt.trim().is_empty() || prompt.chars().count() > 4000 {
        return Err("invalid_message");
    }
    let model = std::env::var("MADAR_CHAT_MODEL").map_err(|_| "model_not_configured")?;
    if model.trim().is_empty() { return Err("model_not_configured"); }
    let client = reqwest::blocking::Client::builder()
        .no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(90))
        .build().map_err(|_| "runtime_unavailable")?;
    let response = client.post("http://127.0.0.1:11434/api/chat")
        .json(&json!({"model": model, "messages":[{"role":"user","content":prompt}],
            "stream":false,"options":{"num_predict":512}}))
        .send().map_err(|_| "runtime_unavailable")?;
    if !response.status().is_success() { return Err("runtime_error"); }
    let mut body = Vec::new();
    response.take(262145).read_to_end(&mut body).map_err(|_| "runtime_error")?;
    if body.len() > 262144 { return Err("response_too_large"); }
    let data: Value = serde_json::from_slice(&body).map_err(|_| "invalid_response")?;
    let reply = data["message"]["content"].as_str().ok_or("invalid_response")?;
    if reply.trim().is_empty() { return Err("invalid_response"); }
    Ok(reply.to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_invalid_prompt() {
        assert_eq!(super::respond(" "), Err("invalid_message"));
        assert_eq!(super::respond(&"a".repeat(4001)), Err("invalid_message"));
    }
}
