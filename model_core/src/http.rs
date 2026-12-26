//! Authenticated, loopback-only transport for the local answer verifier.
use std::{io::Read, time::Duration};

pub fn http_json_request_at(
    addr: &str,
    path: &str,
    payload: &str,
    seconds: u64,
) -> Result<String, String> {
    if addr != "127.0.0.1:18081" || path != "/v1/chat/completions" || payload.len() > 65536 {
        return Err("invalid_local_request".into());
    }
    let token = std::env::var("MADAR_CONTROL_TOKEN").map_err(|_| "missing_token")?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(seconds.clamp(1, 60)))
        .build()
        .map_err(|_| "local_client_failed")?;
    let response = client
        .post(format!("http://{addr}{path}"))
        .bearer_auth(token)
        .header("Content-Type", "application/json")
        .body(payload.to_owned())
        .send()
        .map_err(|_| "local_request_failed")?;
    if !response.status().is_success() {
        return Err("local_response_failed".into());
    }
    let mut body = String::new();
    response
        .take(65537)
        .read_to_string(&mut body)
        .map_err(|_| "invalid_response")?;
    if body.len() > 65536 {
        return Err("response_too_large".into());
    }
    Ok(body)
}
