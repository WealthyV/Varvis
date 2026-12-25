//! Signing in to a live server with an account instead of pasting a key: the
//! app shows a short code, the person confirms the same code in the browser,
//! and the app receives a token that works like a key.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
pub struct Login {
    device_code: String,
    pub user_code: String,
    pub verification_url: String,
    expires_in: f64,
    interval: f64,
}

/// Accounts live on the same server as the calls.
fn base(endpoint: &str) -> Result<String> {
    let e = endpoint.trim();
    let (scheme, rest) = e.split_once("://").unwrap_or(("wss", e));
    let host = rest.split(['/', '?']).next().unwrap_or("");
    if host.is_empty() {
        bail!("fill in the server first");
    }
    Ok(format!("{}://{host}/v1/apps", if matches!(scheme, "ws" | "http") { "http" } else { "https" }))
}

fn post(url: String, body: Value) -> Result<(u16, Value)> {
    let http = reqwest::blocking::Client::builder().timeout(Duration::from_secs(15)).build()?;
    let r = http.post(url).json(&body).send()?;
    let status = r.status().as_u16();
    Ok((status, r.json().unwrap_or(Value::Null)))
}

/// `app` is what the server knows this app as.
pub fn begin(endpoint: &str, app: &str, device: &str) -> Result<Login> {
    let name: String = device.chars().take(80).collect();
    let (status, v) = post(format!("{}/login", base(endpoint)?), json!({ "app": app, "device_name": name }))?;
    if status != 200 {
        bail!("the server doesn't offer signing in ({status})");
    }
    serde_json::from_value(v).context("unexpected answer from the server")
}

/// Waits until the person confirmed, and returns the token.
pub fn finish(endpoint: &str, login: &Login) -> Result<String> {
    let url = format!("{}/token", base(endpoint)?);
    let end = Instant::now() + Duration::from_secs_f64(login.expires_in.clamp(0.0, 3600.0));
    while Instant::now() < end {
        std::thread::sleep(Duration::from_secs_f64(login.interval.clamp(1.0, 60.0)));
        // The network may come and go while the person is in the browser.
        let Ok((status, v)) = post(url.clone(), json!({ "device_code": login.device_code })) else { continue };
        match status {
            200 => return v["token"].as_str().map(String::from).context("unexpected answer from the server"),
            400..=499 if status != 429 => break,
            _ => {}
        }
    }
    bail!("the code expired; sign in again")
}

#[cfg(test)]
mod tests {
    #[test]
    fn accounts_are_on_the_server_of_the_calls() {
        for (endpoint, want) in [
            ("a.example/v1/live/sessions", "https://a.example/v1/apps"),
            ("wss://a.example:8443/x?y=1", "https://a.example:8443/v1/apps"),
            ("http://127.0.0.1:9/v1/live", "http://127.0.0.1:9/v1/apps"),
        ] {
            assert_eq!(super::base(endpoint).unwrap(), want);
        }
        assert!(super::base(" ").is_err());
    }
}
