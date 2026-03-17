use anyhow::{Context, Result, anyhow, bail};
use reqwest::blocking::Client;
use serde_json::json;

pub fn call_tool(
    client: &Client,
    mcp_url: &str,
    tool_name: &str,
    arguments: serde_json::Value,
) -> Result<String> {
    let payload = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool_name,
            "arguments": arguments
        }
    });

    let response = client
        .post(mcp_url)
        .header("Accept", "application/json, text/event-stream")
        .json(&payload)
        .send()
        .with_context(|| format!("mcp request failed for {tool_name}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        bail!("mcp request failed with status {status}: {body}");
    }

    let text = response
        .text()
        .context("failed to read mcp response body")?;
    let data_line = text
        .lines()
        .find_map(|line| line.strip_prefix("data: "))
        .ok_or_else(|| anyhow!("mcp response did not include a data line"))?;

    let value: serde_json::Value =
        serde_json::from_str(data_line).context("invalid mcp json payload")?;

    if let Some(error_msg) = value
        .get("error")
        .and_then(|e| e.get("message"))
        .and_then(|v| v.as_str())
    {
        bail!("mcp error: {error_msg}");
    }

    let is_error = value
        .get("result")
        .and_then(|r| r.get("isError"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let text_out = value
        .get("result")
        .and_then(|r| r.get("content"))
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();

    if is_error {
        bail!("mcp tool error: {text_out}");
    }

    Ok(text_out)
}
