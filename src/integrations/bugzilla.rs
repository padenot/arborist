use anyhow::{Context, Result, anyhow, bail};
use console::style;
use indicatif::ProgressBar;
use reqwest::blocking::Client;

use crate::model::TodoItem;
use crate::todo::propose_reply;
use crate::util::summarize_text;

pub fn summary_api(
    client: &Client,
    api_key: Option<&str>,
    bug: i64,
) -> Result<serde_json::Value> {
    let url = format!("https://bugzilla.mozilla.org/rest/bug/{bug}");
    let mut req = client.get(&url).query(&[(
        "include_fields",
        "id,summary,status,resolution,severity,priority,assigned_to,last_change_time,keywords,whiteboard",
    )]);
    if let Some(key) = api_key {
        req = req.query(&[("api_key", key)]);
    }
    let response = req.send().context("bugzilla bug request failed")?;
    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid bugzilla json")?;
    if !status.is_success() {
        bail!("bugzilla request failed with status {status}: {body}");
    }
    let bug_data = body
        .get("bugs")
        .and_then(|v| v.get(0))
        .cloned()
        .ok_or_else(|| anyhow!("bug {bug} not found"))?;
    Ok(bug_data)
}

pub fn latest_comment_summary(
    client: &Client,
    api_key: Option<&str>,
    bug_id: i64,
) -> Result<Option<String>> {
    let url = format!("https://bugzilla.mozilla.org/rest/bug/{bug_id}/comment");
    let mut req = client.get(url);
    if let Some(key) = api_key {
        req = req.query(&[("api_key", key)]);
    }
    let resp = req.send().context("bugzilla comment query failed")?;
    let status = resp.status();
    let body: serde_json::Value = resp.json().context("invalid bugzilla comment json")?;
    if !status.is_success() {
        return Ok(None);
    }
    let comments = body
        .get("bugs")
        .and_then(|v| v.get(bug_id.to_string()))
        .and_then(|v| v.get("comments"))
        .and_then(|v| v.as_array());
    let Some(comments) = comments else {
        return Ok(None);
    };
    for c in comments.iter().rev() {
        let text = c.get("text").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(summary) = summarize_text(text, 140) {
            return Ok(Some(summary));
        }
    }
    Ok(None)
}

pub fn needinfo_items(
    client: &Client,
    api_key: Option<&str>,
    email: &str,
    limit: usize,
    progress: Option<&ProgressBar>,
) -> Result<Vec<TodoItem>> {
    if let Some(pb) = progress {
        pb.set_length(1);
        pb.set_position(0);
        pb.set_message("query needinfo?");
    }
    let mut req = client.get("https://bugzilla.mozilla.org/rest/bug").query(&[
        ("quicksearch", format!("needinfo?({email})")),
        (
            "include_fields",
            "id,summary,status,last_change_time,assigned_to,flags".to_string(),
        ),
        ("limit", limit.to_string()),
    ]);
    if let Some(key) = api_key {
        req = req.query(&[("api_key", key)]);
    }
    let response = req.send().context("bugzilla needinfo query failed")?;
    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid bugzilla json")?;
    if let Some(pb) = progress {
        pb.inc(1);
    }
    if !status.is_success() {
        bail!("bugzilla needinfo query failed with status {status}: {body}");
    }
    let mut out = Vec::new();
    if let Some(bugs) = body.get("bugs").and_then(|v| v.as_array()) {
        if let Some(pb) = progress {
            pb.set_length(1 + bugs.len() as u64);
            pb.set_message(format!("scanning {} bugs", bugs.len()));
        }
        for bug in bugs {
            let id = bug.get("id").and_then(|v| v.as_i64()).unwrap_or_default();
            if id <= 0 {
                continue;
            }
            let summary = bug
                .get("summary")
                .and_then(|v| v.as_str())
                .unwrap_or("<no summary>")
                .to_string();
            let status = bug
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("<unknown>")
                .to_string();
            let comment_summary = latest_comment_summary(client, api_key, id).ok().flatten();
            let suggested_reply = propose_reply(
                "respond to this needinfo request",
                comment_summary.as_deref(),
            );
            out.push(TodoItem {
                source: "bugzilla".to_string(),
                url: format!("https://bugzilla.mozilla.org/show_bug.cgi?id={id}"),
                action: "respond to this needinfo request".to_string(),
                title: summary,
                status,
                comment_summary,
                suggested_reply,
            });
            if let Some(pb) = progress {
                pb.inc(1);
            }
        }
    }
    if let Some(pb) = progress {
        pb.finish_and_clear();
        pb.println(format!(
            "{}",
            style(format!("bz queue done ({} actionable)", out.len()))
                .magenta()
                .bold()
        ));
    }
    Ok(out)
}

pub fn probe(client: &Client, token: &str) -> Result<serde_json::Value> {
    let url = "https://bugzilla.mozilla.org/rest/whoami";
    let response = client
        .get(url)
        .query(&[("api_key", token)])
        .send()
        .context("bugzilla request failed")?;

    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid bugzilla json")?;
    if !status.is_success() {
        bail!("bugzilla request failed with status {status}: {body}");
    }

    Ok(body)
}
