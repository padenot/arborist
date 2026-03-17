use anyhow::{Context, Result, bail};
use reqwest::blocking::Client;

pub fn probe(client: &Client, token: &str) -> Result<serde_json::Value> {
    let response = client
        .get("https://api.github.com/user")
        .header("User-Agent", "arborist/0.1")
        .bearer_auth(token)
        .send()
        .context("github request failed")?;

    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid github json")?;

    if !status.is_success() {
        bail!("github request failed with status {status}: {body}");
    }

    Ok(body)
}
