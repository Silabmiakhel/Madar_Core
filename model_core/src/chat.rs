//! CORE-FN-003: bounded local model transport; no KB reasoning yet.
use std::{io::Read, time::Duration};
use serde_json::{json, Value};

pub fn respond(prompt: &str) -> Result<String, &'static str> { respond_measured(prompt).map(|(reply,_)|reply) }

pub fn respond_measured(prompt: &str) -> Result<(String,Option<f64>), &'static str> {
    if prompt.trim().is_empty() || prompt.chars().count() > 4000 {
        return Err("invalid_message");
    }
    let client = reqwest::blocking::Client::builder()
        .no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(300))
        .build().map_err(|_| "runtime_unavailable")?;
    let key = std::env::var("MADAR_CONTROL_TOKEN").map_err(|_| "control_token_required")?;
    let state = crate::model_supervisor::request(json!({"action":"status"}))?;
    if state["state"] != "ready" {return Err("model_not_ready");}
    let response = client.post("http://127.0.0.1:18081/v1/chat/completions").bearer_auth(key)
        .json(&json!({"model": "madar-local", "messages":[{"role":"user","content":prompt}],
            "stream":false,"max_tokens":512,"chat_template_kwargs":{"enable_thinking":false}}))
        .send().map_err(|_| "runtime_unavailable")?;
    if !response.status().is_success() { return Err("runtime_error"); }
    let mut body = Vec::new();
    response.take(262145).read_to_end(&mut body).map_err(|_| "runtime_error")?;
    if body.len() > 262144 { return Err("response_too_large"); }
    let data: Value = serde_json::from_slice(&body).map_err(|_| "invalid_response")?;
    let reply = data["choices"][0]["message"]["content"].as_str().ok_or("invalid_response")?;
    if reply.trim().is_empty() { return Err("invalid_response"); }
    let speed=data["timings"]["predicted_per_second"].as_f64().filter(|n|n.is_finite() && *n>=0.0);
    Ok((reply.to_owned(),speed))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rejects_invalid_prompt() {
        assert_eq!(super::respond(" "), Err("invalid_message"));
        assert_eq!(super::respond(&"a".repeat(4001)), Err("invalid_message"));
    }
}
