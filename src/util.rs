use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use regex::Regex;

#[derive(Debug, Default)]
pub struct TokenStore {
    values: HashMap<String, String>,
}

impl TokenStore {
    pub fn load_from_repo(root: &Path) -> Result<Self> {
        let mut store = Self::default();
        let token_file = root.join("tokens");
        if !token_file.exists() {
            return Ok(store);
        }

        let content = fs::read_to_string(&token_file)
            .with_context(|| format!("failed reading {}", token_file.display()))?;

        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            let parsed = line
                .strip_prefix("export ")
                .and_then(|l| l.split_once('='))
                .map(|(k, v)| (k.trim().to_string(), strip_quotes(v.trim()).to_string()));

            if let Some((key, value)) = parsed {
                store.values.insert(key, value);
            }
        }

        Ok(store)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        std::env::var(key)
            .ok()
            .or_else(|| self.values.get(key).cloned())
    }
}

pub fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

pub fn default_trees_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("src/trees");
    }
    PathBuf::from("src/trees")
}

pub fn default_db_path() -> PathBuf {
    if let Ok(xdg_state_home) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(xdg_state_home).join("arborist/state.db");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/state/arborist/state.db");
    }
    PathBuf::from("/tmp/arborist/state.db")
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

pub fn print_json(value: serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    );
}

pub fn discover_mcp_url(trees_dir: &Path) -> Option<String> {
    let candidates = crate::trees::discover_trees(trees_dir).ok()?;
    for (_name, path) in candidates {
        let mcp_path = path.join(".mcp.json");
        if !mcp_path.exists() {
            continue;
        }
        let content = fs::read_to_string(&mcp_path).ok()?;
        let value: serde_json::Value = serde_json::from_str(&content).ok()?;
        let url = value
            .get("mcpServers")
            .and_then(|v| v.get("moz"))
            .and_then(|v| v.get("url"))
            .and_then(|v| v.as_str())?;
        return Some(url.to_string());
    }
    None
}

pub fn compile_regex(pattern: &str) -> Result<Regex> {
    Regex::new(pattern).with_context(|| format!("invalid regex pattern {pattern}"))
}

pub fn extract_hidden_input(html: &str, name: &str) -> Result<Option<String>> {
    let pattern = format!(
        r#"(?s)<input[^>]*name=["']{}["'][^>]*value=["']([^"']*)["'][^>]*>"#,
        regex::escape(name)
    );
    let re = compile_regex(&pattern)?;
    Ok(re
        .captures(html)
        .and_then(|caps| caps.get(1))
        .map(|m| html_unescape_minimal(m.as_str())))
}

pub fn html_unescape_minimal(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

pub fn summarize_text(text: &str, max_len: usize) -> Option<String> {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    if first.is_empty() {
        return None;
    }
    if first.chars().count() <= max_len {
        return Some(first.to_string());
    }
    let truncated: String = first.chars().take(max_len).collect();
    Some(format!("{truncated}..."))
}

pub fn shell_single_quote(value: &str) -> String {
    let escaped = value.replace('\'', "'\"'\"'");
    format!("'{escaped}'")
}
