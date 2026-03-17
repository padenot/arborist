use std::thread;

use anyhow::{Context, Result, anyhow, bail};
use console::style;
use indicatif::ProgressBar;
use reqwest::blocking::Client;
use serde_json::json;

use crate::model::TodoItem;
use crate::todo::propose_reply;
use crate::util::summarize_text;

pub fn probe(client: &Client, token: &str) -> Result<serde_json::Value> {
    let url = "https://phabricator.services.mozilla.com/api/user.whoami";
    let response = client
        .post(url)
        .form(&[("api.token", token)])
        .send()
        .context("phab request failed")?;

    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid phab json")?;

    if !status.is_success() {
        bail!("phab request failed with status {status}: {body}");
    }

    Ok(body)
}

pub fn api_call(
    client: &Client,
    token: &str,
    method: &str,
    mut params: Vec<(String, String)>,
) -> Result<serde_json::Value> {
    let url = format!("https://phabricator.services.mozilla.com/api/{method}");
    params.push(("api.token".to_string(), token.to_string()));
    let response = client
        .post(&url)
        .form(&params)
        .send()
        .with_context(|| format!("phab request failed for {method}"))?;
    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid phab json")?;
    if !status.is_success() {
        bail!("phab {method} failed with status {status}: {body}");
    }
    if !body
        .get("error_code")
        .unwrap_or(&serde_json::Value::Null)
        .is_null()
    {
        bail!(
            "phab {method} error {}: {}",
            body.get("error_code").unwrap_or(&serde_json::Value::Null),
            body.get("error_info").unwrap_or(&serde_json::Value::Null)
        );
    }
    Ok(body
        .get("result")
        .cloned()
        .ok_or_else(|| anyhow!("phab response missing result"))?)
}

pub fn review_summary_api(client: &Client, token: &str, revision: i64) -> Result<serde_json::Value> {
    let result = api_call(
        client,
        token,
        "differential.revision.search",
        vec![("constraints[ids][0]".to_string(), revision.to_string())],
    )?;

    let rev = result
        .get("data")
        .and_then(|d| d.get(0))
        .cloned()
        .ok_or_else(|| anyhow!("revision D{revision} not found"))?;

    let tx_result = api_call(
        client,
        token,
        "transaction.search",
        vec![
            ("objectIdentifier".to_string(), format!("D{}", revision)),
            ("limit".to_string(), "200".to_string()),
        ],
    )
    .unwrap_or_else(|_| json!({"data": []}));

    let mut comments = Vec::new();
    if let Some(items) = tx_result.get("data").and_then(|v| v.as_array()) {
        for item in items {
            let tx_type = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if tx_type != "comment" {
                continue;
            }
            let author = item
                .get("authorPHID")
                .and_then(|v| v.as_str())
                .unwrap_or("<unknown>");
            let content = item
                .get("comments")
                .and_then(|v| v.get(0))
                .and_then(|v| v.get("content"))
                .and_then(|v| v.get("raw"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            if content.is_empty() {
                continue;
            }
            comments.push(json!({
                "author_phid": author,
                "content": content
            }));
        }
    }

    Ok(json!({
        "revision": format!("D{}", revision),
        "title": rev.get("fields").and_then(|f| f.get("title")).and_then(|v| v.as_str()).unwrap_or(""),
        "status": rev.get("fields").and_then(|f| f.get("status")).and_then(|v| v.get("name")).and_then(|v| v.as_str()).unwrap_or(""),
        "summary": rev.get("fields").and_then(|f| f.get("summary")).and_then(|v| v.as_str()).unwrap_or(""),
        "uri": rev.get("fields").and_then(|f| f.get("uri")).and_then(|v| v.as_str()).unwrap_or(""),
        "comments": comments,
    }))
}

pub fn user_phid(client: &Client, token: &str, username: &str) -> Result<String> {
    let result = api_call(
        client,
        token,
        "user.search",
        vec![(
            "constraints[usernames][0]".to_string(),
            username.to_string(),
        )],
    )?;
    let phid = result
        .get("data")
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("phid"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("phab user '{username}' not found"))?;
    Ok(phid.to_string())
}

pub fn latest_comment_summary(client: &Client, token: &str, revision_id: i64) -> Result<Option<String>> {
    let tx_result = api_call(
        client,
        token,
        "transaction.search",
        vec![
            ("objectIdentifier".to_string(), format!("D{}", revision_id)),
            ("limit".to_string(), "100".to_string()),
        ],
    )?;
    let mut latest: Option<String> = None;
    if let Some(items) = tx_result.get("data").and_then(|v| v.as_array()) {
        for item in items {
            if item.get("type").and_then(|v| v.as_str()) != Some("comment") {
                continue;
            }
            let content = item
                .get("comments")
                .and_then(|v| v.get(0))
                .and_then(|v| v.get("content"))
                .and_then(|v| v.get("raw"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if let Some(summary) = summarize_text(content, 140) {
                latest = Some(summary);
                break;
            }
        }
    }
    Ok(latest)
}

pub fn todo_items(
    client: &Client,
    token: &str,
    username: &str,
    limit: usize,
    progress: Option<&ProgressBar>,
) -> Result<Vec<TodoItem>> {
    #[derive(Clone)]
    struct PhabCandidate {
        action: String,
        title: String,
        status: String,
        url: String,
        revision_id: i64,
    }

    if let Some(pb) = progress {
        pb.set_length(2);
        pb.set_position(0);
        pb.set_message("user.search");
    }
    let user_phid = user_phid(client, token, username)?;
    if let Some(pb) = progress {
        pb.inc(1);
        pb.set_message("differential.revision.search");
    }
    let fetch_limit = (limit.saturating_mul(10)).clamp(50, 100);
    let result = api_call(
        client,
        token,
        "differential.revision.search",
        vec![
            ("constraints[authorPHIDs][0]".to_string(), user_phid),
            ("limit".to_string(), fetch_limit.to_string()),
        ],
    )?;

    let mut candidates: Vec<PhabCandidate> = Vec::new();
    let mut scanned_count: u64 = 0;
    if let Some(revs) = result.get("data").and_then(|v| v.as_array()) {
        scanned_count = revs.len() as u64;
        if let Some(pb) = progress {
            pb.inc(1);
            pb.set_length(2 + scanned_count);
            pb.set_message(format!("processing {} revisions", revs.len()));
        }
        for rev in revs {
            let fields = rev.get("fields").unwrap_or(&serde_json::Value::Null);
            let status_value = fields
                .get("status")
                .and_then(|v| v.get("value"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let status_name = fields
                .get("status")
                .and_then(|v| v.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or(status_value);
            let action = match status_value {
                "accepted" => Some("land this patch"),
                "needs-revision" | "changes-planned" => Some("answer review comments"),
                _ => None,
            };
            if let Some(pb) = progress {
                pb.inc(1);
            }
            let Some(action) = action else {
                continue;
            };
            let title = fields
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("<no title>")
                .to_string();
            let url = fields
                .get("uri")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if url.is_empty() {
                continue;
            }
            let revision_id = rev.get("id").and_then(|v| v.as_i64()).unwrap_or_default();
            candidates.push(PhabCandidate {
                action: action.to_string(),
                title,
                status: status_name.to_string(),
                url,
                revision_id,
            });
        }
    }

    if let Some(pb) = progress {
        pb.set_length(2 + scanned_count + candidates.len() as u64);
        pb.set_message(format!(
            "enriching {} actionable revisions",
            candidates.len()
        ));
    }

    if candidates.is_empty() {
        if let Some(pb) = progress {
            pb.finish_with_message("done (0 actionable)");
        }
        return Ok(Vec::new());
    }

    let worker_count = candidates.len().min(8);
    let chunk_size = candidates.len().div_ceil(worker_count);
    let mut handles = Vec::new();
    let progress_bar = progress.cloned();
    for (chunk_index, chunk) in candidates.chunks(chunk_size).enumerate() {
        let client = client.clone();
        let token = token.to_string();
        let chunk = chunk.to_vec();
        let progress_bar = progress_bar.clone();
        handles.push(thread::spawn(move || {
            let mut out: Vec<(usize, TodoItem)> = Vec::new();
            for (offset, candidate) in chunk.into_iter().enumerate() {
                let global_index = chunk_index * chunk_size + offset;
                let comment_summary = if candidate.revision_id > 0 {
                    latest_comment_summary(&client, &token, candidate.revision_id)
                        .ok()
                        .flatten()
                } else {
                    None
                };
                let suggested_reply = propose_reply(&candidate.action, comment_summary.as_deref());
                out.push((
                    global_index,
                    TodoItem {
                        source: "phabricator".to_string(),
                        url: candidate.url,
                        action: candidate.action,
                        title: candidate.title,
                        status: candidate.status,
                        comment_summary,
                        suggested_reply,
                    },
                ));
                if let Some(pb) = progress_bar.as_ref() {
                    pb.inc(1);
                }
            }
            out
        }));
    }

    let mut indexed: Vec<(usize, TodoItem)> = Vec::new();
    for handle in handles {
        let mut items = handle
            .join()
            .map_err(|_| anyhow!("phab enrichment worker thread panicked"))?;
        indexed.append(&mut items);
    }
    indexed.sort_by_key(|(index, _)| *index);
    let out: Vec<TodoItem> = indexed.into_iter().map(|(_, item)| item).collect();

    if let Some(pb) = progress {
        pb.finish_and_clear();
        pb.println(format!(
            "{}",
            style(format!("phab queue done ({} actionable)", out.len()))
                .cyan()
                .bold()
        ));
    }
    Ok(out)
}
