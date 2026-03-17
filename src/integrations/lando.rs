use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use rusqlite::Connection;

use crate::db::state_dir_from_db_path;
use crate::model::{CookieJarFile, LandoPageContext, LandoSessionStatus, StoredCookie};
use crate::trees::extract_phab_revision_id;
use crate::util::{compile_regex, extract_hidden_input, unix_now};

pub fn cookie_file_path(db_path: &Path) -> Result<PathBuf> {
    Ok(state_dir_from_db_path(db_path)?.join("lando-cookies.json"))
}

pub fn revision_url(revision: &str) -> String {
    let normalized = extract_phab_revision_id(revision).unwrap_or_else(|| revision.to_string());
    format!("https://lando.moz.tools/{}/", normalized)
}

pub fn save_cookie_file(path: &Path, source: &str, cookies: Vec<StoredCookie>) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating {}", parent.display()))?;
    }
    let file = CookieJarFile {
        source: source.to_string(),
        imported_at_unix: unix_now(),
        cookies,
    };
    fs::write(
        path,
        serde_json::to_vec_pretty(&file).context("failed serializing lando cookie jar")?,
    )
    .with_context(|| format!("failed writing {}", path.display()))?;
    Ok(())
}

pub fn load_cookie_file(path: &Path) -> Result<CookieJarFile> {
    let bytes = fs::read(path).with_context(|| format!("failed reading {}", path.display()))?;
    serde_json::from_slice(&bytes).context("failed parsing lando cookie jar")
}

pub fn build_cookie_jar(cookies: &[StoredCookie]) -> Result<Arc<Jar>> {
    let jar = Arc::new(Jar::default());
    for cookie in cookies {
        let mut cookie_line = format!(
            "{}={}; Domain={}; Path={}",
            cookie.name, cookie.value, cookie.domain, cookie.path
        );
        if cookie.secure {
            cookie_line.push_str("; Secure");
        }
        if cookie.http_only {
            cookie_line.push_str("; HttpOnly");
        }
        if let Some(expires_unix) = cookie.expires_unix {
            if expires_unix > 0 {
                cookie_line.push_str(&format!(
                    "; Expires={}",
                    chrono::DateTime::from_timestamp(expires_unix, 0)
                        .ok_or_else(|| anyhow!("invalid cookie expiry {}", expires_unix))?
                        .format("%a, %d %b %Y %H:%M:%S GMT")
                ));
            }
        }
        let url = Url::parse(&format!(
            "https://{}",
            cookie.domain.trim_start_matches('.')
        ))
        .with_context(|| format!("invalid cookie domain {}", cookie.domain))?;
        jar.add_cookie_str(&cookie_line, &url);
    }
    Ok(jar)
}

pub fn http_client_with_jar(jar: Arc<Jar>) -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .cookie_provider(jar)
        .build()
        .context("failed creating lando http client")
}

pub fn firefox_profiles_ini() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".mozilla/firefox/profiles.ini"))
}

pub fn parse_firefox_default_profile() -> Result<PathBuf> {
    let profiles_ini = firefox_profiles_ini()?;
    let content = fs::read_to_string(&profiles_ini)
        .with_context(|| format!("failed reading {}", profiles_ini.display()))?;
    let mut current_path: Option<String> = None;
    let mut current_is_relative = true;
    let mut current_default = false;

    let resolve = |path: &str, is_relative: bool| -> Result<PathBuf> {
        if is_relative {
            let parent = profiles_ini
                .parent()
                .ok_or_else(|| anyhow!("{} has no parent", profiles_ini.display()))?;
            Ok(parent.join(path))
        } else {
            Ok(PathBuf::from(path))
        }
    };

    for raw_line in content.lines().chain(std::iter::once("")) {
        let line = raw_line.trim();
        if line.starts_with('[') || line.is_empty() {
            if current_default {
                if let Some(path) = current_path.as_deref() {
                    return resolve(path, current_is_relative);
                }
            }
            current_path = None;
            current_is_relative = true;
            current_default = false;
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            match key {
                "Path" => current_path = Some(value.to_string()),
                "IsRelative" => current_is_relative = value == "1",
                "Default" => current_default = value == "1",
                _ => {}
            }
        }
    }
    bail!(
        "could not find default Firefox profile in {}",
        profiles_ini.display()
    )
}

pub fn read_cookies_from_firefox() -> Result<Vec<StoredCookie>> {
    let profile = parse_firefox_default_profile()?;
    let src_db = profile.join("cookies.sqlite");
    if !src_db.exists() {
        bail!("Firefox cookies DB not found at {}", src_db.display());
    }
    let tmp_db = std::env::temp_dir().join(format!(
        "arborist-lando-cookies-{}.sqlite",
        std::process::id()
    ));
    fs::copy(&src_db, &tmp_db).with_context(|| {
        format!(
            "failed copying Firefox cookies DB from {} to {}",
            src_db.display(),
            tmp_db.display()
        )
    })?;

    let result = (|| -> Result<Vec<StoredCookie>> {
        let conn = Connection::open(&tmp_db)
            .with_context(|| format!("failed opening {}", tmp_db.display()))?;
        let mut stmt = conn.prepare(
            r#"
            SELECT name, value, host, path, expiry, isSecure, isHttpOnly
            FROM moz_cookies
            WHERE host = 'lando.moz.tools' OR host = '.lando.moz.tools'
            ORDER BY host, name
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(StoredCookie {
                name: row.get(0)?,
                value: row.get(1)?,
                domain: row.get(2)?,
                path: row.get(3)?,
                expires_unix: row.get(4)?,
                secure: row.get::<_, i64>(5)? != 0,
                http_only: row.get::<_, i64>(6)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    })();

    let _ = fs::remove_file(&tmp_db);
    result
}

pub fn parse_revision_id(input: &str) -> Result<i64> {
    let revision =
        extract_phab_revision_id(input.trim()).unwrap_or_else(|| input.trim().to_string());
    let normalized = revision.trim_start_matches('D').trim_start_matches('d');
    normalized
        .parse::<i64>()
        .with_context(|| format!("invalid revision id '{input}'"))
}

pub fn parse_revision_page(html: &str, revision: &str) -> Result<LandoPageContext> {
    let csrf_token = extract_hidden_input(html, "csrfmiddlewaretoken")?
        .ok_or_else(|| anyhow!("revision page missing csrfmiddlewaretoken"))?;
    let landing_path = extract_hidden_input(html, "landing_path")?.ok_or_else(|| {
        anyhow!("revision page missing landing_path; not authenticated or not landable")
    })?;
    let confirmation_token = extract_hidden_input(html, "confirmation_token")?;
    let flags = extract_hidden_input(html, "flags")?;
    Ok(LandoPageContext {
        revision: extract_phab_revision_id(revision).unwrap_or_else(|| revision.to_string()),
        csrf_token,
        landing_path,
        confirmation_token,
        flags,
    })
}

pub fn session_status(cookie_path: &Path, revision: &str) -> Result<LandoSessionStatus> {
    let stored = load_cookie_file(cookie_path)?;
    let jar = build_cookie_jar(&stored.cookies)?;
    let client = http_client_with_jar(jar)?;
    let response = client
        .get(revision_url(revision))
        .send()
        .context("failed checking lando session")?;
    let status = response.status();
    let body = response.text().context("failed reading lando response body")?;
    let landing_form_present =
        body.contains("name=\"landing_path\"") || body.contains("name='landing_path'");
    let authenticated = status.is_success() && landing_form_present;
    Ok(LandoSessionStatus {
        cookie_file: cookie_path.display().to_string(),
        source: Some(stored.source),
        imported_at_unix: Some(stored.imported_at_unix),
        cookie_count: stored.cookies.len(),
        authenticated,
        landing_form_present,
        revision_checked: extract_phab_revision_id(revision)
            .unwrap_or_else(|| revision.to_string()),
    })
}

pub fn parse_cookie_header(header: &str) -> Vec<StoredCookie> {
    header
        .split(';')
        .filter_map(|part| {
            let trimmed = part.trim();
            let (name, value) = trimmed.split_once('=')?;
            if name.is_empty() {
                return None;
            }
            Some(StoredCookie {
                name: name.to_string(),
                value: value.to_string(),
                domain: "lando.moz.tools".to_string(),
                path: "/".to_string(),
                secure: true,
                http_only: name == "sessionid",
                expires_unix: None,
            })
        })
        .collect()
}

pub fn load_client_and_cookie_file(db_path: &Path) -> Result<(Client, CookieJarFile, PathBuf)> {
    let cookie_path = cookie_file_path(db_path)?;
    let stored = load_cookie_file(&cookie_path)
        .with_context(|| format!("no lando cookies found in {}", cookie_path.display()))?;
    let jar = build_cookie_jar(&stored.cookies)?;
    let client = http_client_with_jar(jar)?;
    Ok((client, stored, cookie_path))
}

pub fn fetch_revision_page(client: &Client, revision: &str) -> Result<String> {
    let response = client
        .get(revision_url(revision))
        .send()
        .with_context(|| format!("failed fetching Lando revision page for {revision}"))?;
    let status = response.status();
    let body = response.text().context("failed reading Lando revision page body")?;
    if !status.is_success() {
        bail!("Lando revision page request failed with status {status}");
    }
    Ok(body)
}

pub fn submit_revision(client: &Client, revision: &str) -> Result<()> {
    let page = fetch_revision_page(client, revision)?;
    let ctx = parse_revision_page(&page, revision)?;
    let mut params: Vec<(&str, String)> = vec![
        ("csrfmiddlewaretoken", ctx.csrf_token.clone()),
        ("landing_path", ctx.landing_path.clone()),
    ];
    params.push((
        "confirmation_token",
        ctx.confirmation_token.clone().unwrap_or_default(),
    ));
    params.push(("flags", ctx.flags.clone().unwrap_or_default()));

    let response = client
        .post(revision_url(revision))
        .header("Referer", revision_url(revision))
        .form(&params)
        .send()
        .with_context(|| format!("failed submitting landing request for {}", ctx.revision))?;

    let status = response.status();
    if !(status.is_success() || status.is_redirection()) {
        let body = response.text().unwrap_or_default();
        bail!("Lando landing submit failed with status {status}: {body}");
    }
    Ok(())
}

pub fn find_latest_job_for_revision(client: &Client, revision: &str) -> Result<Option<i64>> {
    let page = fetch_revision_page(client, revision)?;
    let re = compile_regex(r#"/landings/([0-9]+)/"#)?;
    let mut seen = Vec::new();
    for caps in re.captures_iter(&page) {
        if let Some(m) = caps.get(1) {
            let id = m.as_str().parse::<i64>().unwrap_or_default();
            if id > 0 && !seen.contains(&id) {
                seen.push(id);
            }
        }
    }
    Ok(seen.into_iter().max())
}

pub fn job_status(client: &Client, job_id: i64) -> Result<serde_json::Value> {
    let url = format!("https://lando.moz.tools/landing_jobs/{job_id}/");
    let response = client
        .get(&url)
        .send()
        .with_context(|| format!("failed fetching landing job {job_id}"))?;
    let status = response.status();
    let body: serde_json::Value = response.json().context("invalid landing job json")?;
    if !status.is_success() {
        bail!("landing job {job_id} request failed with status {status}: {body}");
    }
    Ok(body)
}

pub fn plain_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .context("failed creating http client")
}
