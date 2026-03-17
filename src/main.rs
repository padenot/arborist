use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};
use console::style;
use indicatif::{MultiProgress, ProgressBar, ProgressDrawTarget, ProgressStyle};
use regex::Regex;
use reqwest::Url;
use reqwest::blocking::Client;
use reqwest::cookie::Jar;
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Parser, Debug)]
#[command(name = "arborist")]
#[command(about = "Manage Firefox trees for agent-driven workflows")]
#[command(after_long_help = r#"Quick Command Map

Trees
  arborist trees list
  arborist trees status
  arborist trees reserve --tree <name> [--owner <name>] [--purpose <text>]
  arborist trees release --tree <name> [--owner <name>] [--note <text>]
  arborist trees find <BUG|PHABID> [--tree <name>] [--max-commits <n>]

Probe (connectivity/auth checks)
  arborist probe phab-whoami
  arborist probe bugzilla-whoami
  arborist probe github-whoami

Bugzilla
  arborist bugzilla summary --bug <id> [--source auto|api|mcp]

Phabricator
  arborist phab review-summary --revision D<id> [--source auto|api|mcp]

Bug Workflow
  arborist bug start --bug <id> [--tree <name>] [--owner <name>] [--purpose <text>]
  arborist bug resume --bug <id> [--tree <name>] [--owner <name>]
  arborist bug status [--bug <id>]

Todo Aggregation
  arborist todo next [--limit <n>] [--phab-user <user>] [--bugzilla-email <email>]
                     [--only all|land|review|needinfo]

Shell Integration
  arborist shell init [--shell zsh|bash]
  arborist shell install [--shell zsh|bash] [--rc-file <path>]

Global Flags
  --json       Machine-readable output for automation
  --db         Override sqlite state DB path
  --trees-dir  Override tree discovery root (default: ~/src/trees)

Tip
  Run '<group> --help' for focused details, e.g.:
  arborist todo --help
  arborist bug --help
"#)]
struct Cli {
    #[arg(long, global = true)]
    json: bool,

    #[arg(long, global = true)]
    db: Option<PathBuf>,

    #[arg(long, global = true)]
    trees_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Tree discovery, reservation, and bug lookup across trees.
    Trees(TreesCmd),
    /// Connectivity and auth probes for external services.
    Probe(ProbeCmd),
    /// Bugzilla data fetch commands.
    Bugzilla(BugzillaCmd),
    /// Phabricator data fetch commands.
    Phab(PhabCmd),
    /// Bug workflow session commands (start/resume/status).
    Bug(BugCmd),
    /// Cross-system prioritization of next actions.
    Todo(TodoCmd),
    /// Lando authentication/session management.
    Auth(AuthCmd),
    /// Submit and monitor landings via Lando.
    Land(LandCmd),
    /// Shell integration for `afind` helper commands.
    Shell(ShellCmd),
}

#[derive(Subcommand, Debug)]
enum TreesSubcommands {
    /// List discovered trees and their basic metadata.
    List,
    /// Show tree reservation/working state.
    Status,
    /// Reserve a tree for active work.
    Reserve(ReserveArgs),
    /// Release a previously reserved tree.
    Release(ReleaseArgs),
    /// Find commits related to a bug ID or Phabricator revision ID across trees.
    #[command(name = "find")]
    Find(FindArgs),
}

#[derive(Args, Debug)]
struct TreesCmd {
    #[command(subcommand)]
    command: TreesSubcommands,
}

#[derive(Args, Debug)]
struct ReserveArgs {
    #[arg(long)]
    tree: String,

    #[arg(long)]
    owner: Option<String>,

    #[arg(long)]
    purpose: Option<String>,
}

#[derive(Args, Debug)]
struct ReleaseArgs {
    #[arg(long)]
    tree: String,

    #[arg(long)]
    owner: Option<String>,

    #[arg(long)]
    note: Option<String>,
}

#[derive(Args, Debug)]
struct FindArgs {
    #[arg(value_name = "BUG|PHABID")]
    query: String,

    #[arg(long)]
    tree: Option<String>,

    #[arg(long, default_value_t = 800)]
    max_commits: usize,

    #[arg(long)]
    shell_cd: bool,
}

#[derive(Subcommand, Debug)]
enum ProbeSubcommands {
    /// Probe Phabricator token validity and identity.
    PhabWhoami,
    /// Probe Bugzilla API key validity and identity.
    BugzillaWhoami,
    /// Probe GitHub token validity and identity.
    GithubWhoami,
}

#[derive(Args, Debug)]
struct ProbeCmd {
    #[command(subcommand)]
    command: ProbeSubcommands,
}

#[derive(Subcommand, Debug)]
enum BugzillaSubcommands {
    /// Fetch a bug summary (auto/API/MCP source selection).
    Summary(BugzillaSummaryArgs),
}

#[derive(Args, Debug)]
struct BugzillaCmd {
    #[command(subcommand)]
    command: BugzillaSubcommands,
}

#[derive(Subcommand, Debug)]
enum PhabSubcommands {
    /// Summarize revision status and recent review comments.
    ReviewSummary(PhabReviewSummaryArgs),
    /// Submit or update a patch stack with moz-phab.
    Submit(PhabSubmitArgs),
}

#[derive(Args, Debug)]
struct PhabCmd {
    #[command(subcommand)]
    command: PhabSubcommands,
}

#[derive(Subcommand, Debug)]
enum BugSubcommands {
    /// Start a tracked bug work session.
    Start(BugStartArgs),
    /// Resume a tracked bug work session.
    Resume(BugResumeArgs),
    /// Show tracked bug work sessions.
    Status(BugStatusArgs),
}

#[derive(Args, Debug)]
struct BugCmd {
    #[command(subcommand)]
    command: BugSubcommands,
}

#[derive(Args, Debug)]
struct BugStartArgs {
    #[arg(long)]
    bug: String,

    #[arg(long)]
    tree: Option<String>,

    #[arg(long)]
    owner: Option<String>,

    #[arg(long)]
    purpose: Option<String>,
}

#[derive(Args, Debug)]
struct BugResumeArgs {
    #[arg(long)]
    bug: String,

    #[arg(long)]
    tree: Option<String>,

    #[arg(long)]
    owner: Option<String>,
}

#[derive(Args, Debug)]
struct BugStatusArgs {
    #[arg(long)]
    bug: Option<String>,
}

#[derive(Subcommand, Debug)]
enum TodoSubcommands {
    /// Aggregate actionable work from Phabricator and Bugzilla.
    Next(TodoNextArgs),
}

#[derive(Args, Debug)]
struct TodoCmd {
    #[command(subcommand)]
    command: TodoSubcommands,
}

#[derive(Subcommand, Debug)]
enum AuthSubcommands {
    /// Manage the Lando web session used for landing.
    Lando(AuthLandoCmd),
}

#[derive(Args, Debug)]
struct AuthCmd {
    #[command(subcommand)]
    command: AuthSubcommands,
}

#[derive(Subcommand, Debug)]
enum AuthLandoSubcommands {
    /// Import `lando.moz.tools` cookies from the local Firefox profile.
    ImportFirefoxCookies,
    /// Import a raw Cookie header string for `lando.moz.tools`.
    ImportCookieHeader(AuthLandoImportCookieHeaderArgs),
    /// Show whether arborist has a live Lando session.
    Status,
    /// Remove the local arborist copy of Lando cookies.
    Clear,
}

#[derive(Args, Debug)]
struct AuthLandoCmd {
    #[command(subcommand)]
    command: AuthLandoSubcommands,
}

#[derive(Args, Debug)]
struct AuthLandoImportCookieHeaderArgs {
    #[arg(long)]
    cookie_header: String,
}

#[derive(Subcommand, Debug)]
enum LandSubcommands {
    /// Show status for a Lando landing job.
    Status(LandStatusArgs),
}

#[derive(Args, Debug)]
struct LandCmd {
    #[command(subcommand)]
    command: Option<LandSubcommands>,

    #[arg(value_name = "START_REV")]
    start_rev: Option<String>,

    #[arg(value_name = "END_REV")]
    end_rev: Option<String>,

    #[arg(long)]
    tree: Option<String>,

    #[arg(long)]
    path: Option<PathBuf>,

    #[arg(long, default_value = "autoland@origin")]
    destination: String,

    #[arg(long)]
    queue: bool,

    #[arg(long)]
    upstream: Option<String>,

    #[arg(long)]
    interactive: bool,

    #[arg(long)]
    force: bool,
}

#[derive(Args, Debug)]
struct LandStatusArgs {
    #[arg(long)]
    job: Option<i64>,

    #[arg(long)]
    revision: Option<String>,
}

#[derive(Subcommand, Debug)]
enum ShellSubcommands {
    /// Print shell integration script.
    Init(ShellInitArgs),
    /// Install shell integration into rc file.
    Install(ShellInstallArgs),
}

#[derive(Args, Debug)]
struct ShellCmd {
    #[command(subcommand)]
    command: ShellSubcommands,
}

#[derive(Clone, Debug, ValueEnum)]
enum ShellKind {
    Zsh,
    Bash,
}

#[derive(Args, Debug)]
struct ShellInitArgs {
    #[arg(long, value_enum)]
    shell: Option<ShellKind>,
}

#[derive(Args, Debug)]
struct ShellInstallArgs {
    #[arg(long, value_enum)]
    shell: Option<ShellKind>,

    #[arg(long)]
    rc_file: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct TodoNextArgs {
    #[arg(long, default_value_t = 20)]
    limit: usize,

    #[arg(long, default_value = "padenot")]
    phab_user: String,

    #[arg(long, default_value = "padenot@mozilla.com")]
    bugzilla_email: String,

    #[arg(long, value_enum, default_value = "all")]
    only: TodoOnly,
}

#[derive(Clone, Debug, ValueEnum)]
enum TodoOnly {
    All,
    Land,
    Review,
    Needinfo,
}

#[derive(Clone, Debug, ValueEnum)]
enum DataSource {
    Auto,
    Api,
    Mcp,
}

#[derive(Args, Debug)]
struct BugzillaSummaryArgs {
    #[arg(long)]
    bug: i64,

    #[arg(long, value_enum, default_value = "auto")]
    source: DataSource,
}

#[derive(Args, Debug)]
struct PhabReviewSummaryArgs {
    #[arg(long)]
    revision: String,

    #[arg(long, value_enum, default_value = "auto")]
    source: DataSource,
}

#[derive(Args, Debug)]
struct PhabSubmitArgs {
    #[arg(value_name = "START_REV")]
    start_rev: Option<String>,

    #[arg(value_name = "END_REV")]
    end_rev: Option<String>,

    #[arg(long)]
    tree: Option<String>,

    #[arg(long)]
    path: Option<PathBuf>,

    #[arg(long)]
    message: Option<String>,

    #[arg(long)]
    interactive: bool,

    #[arg(long)]
    force: bool,

    #[arg(long)]
    single: bool,

    #[arg(long)]
    upstream: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct ActiveReservation {
    tree: String,
    owner: String,
    purpose: Option<String>,
    reserved_at: String,
}

#[derive(Debug, Clone, Serialize)]
struct TreeState {
    name: String,
    path: String,
    vcs: String,
    working_copy: String,
    reservation: Option<ActiveReservation>,
}

#[derive(Debug, Clone, Serialize)]
struct BugMatch {
    tree: String,
    path: String,
    vcs: String,
    change_id: String,
    commit_id: String,
    title: String,
    phab_revision_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct BugWorkRow {
    id: i64,
    bug_id: String,
    tree: String,
    change_id: Option<String>,
    status: String,
    created_at: String,
    updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
struct TodoItem {
    source: String,
    url: String,
    action: String,
    title: String,
    status: String,
    comment_summary: Option<String>,
    suggested_reply: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredCookie {
    name: String,
    value: String,
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    expires_unix: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CookieJarFile {
    source: String,
    imported_at_unix: i64,
    cookies: Vec<StoredCookie>,
}

#[derive(Debug, Clone, Serialize)]
struct LandoSessionStatus {
    cookie_file: String,
    source: Option<String>,
    imported_at_unix: Option<i64>,
    cookie_count: usize,
    authenticated: bool,
    landing_form_present: bool,
    revision_checked: String,
}

#[derive(Debug, Clone, Serialize)]
struct LandoPageContext {
    revision: String,
    csrf_token: String,
    landing_path: String,
    confirmation_token: Option<String>,
    flags: Option<String>,
}

struct TodoProgress {
    _multi: MultiProgress,
    phab_queue: Option<ProgressBar>,
    bugzilla_queue: ProgressBar,
    merge_queue: ProgressBar,
    pipeline: ProgressBar,
}

impl TodoProgress {
    fn draw_target() -> ProgressDrawTarget {
        ProgressDrawTarget::stderr_with_hz(20)
    }

    fn queue_bar(multi: &MultiProgress, label: &str, total: u64, color: &str) -> ProgressBar {
        let pb = multi.add(ProgressBar::new(total));
        let tmpl = format!(
            "{{bar:34.{color}/black}} {{pos:>3}}/{{len:<3}} {{prefix:>14}} {{msg}}",
            color = color
        );
        pb.set_style(ProgressStyle::with_template(&tmpl).expect("valid progress template"));
        pb.set_prefix(label.to_string());
        pb.set_message("queued");
        pb
    }

    fn new(has_phab: bool) -> Self {
        let multi = MultiProgress::new();
        multi.set_draw_target(Self::draw_target());
        multi.set_move_cursor(true);
        let phab = if has_phab {
            Some(Self::queue_bar(&multi, "phab queue", 2, "cyan"))
        } else {
            None
        };
        let bugzilla = Self::queue_bar(&multi, "bz queue", 1, "magenta");
        let merge = Self::queue_bar(&multi, "merge queue", 4, "yellow");
        let pipeline = multi.add(ProgressBar::new(4));
        pipeline.set_style(
            ProgressStyle::with_template("{bar:40.cyan/blue} {pos}/{len} {prefix:>10} {msg}")
                .expect("valid progress template"),
        );
        pipeline.set_prefix("pipeline".to_string());
        pipeline.set_message("starting");
        Self {
            _multi: multi,
            phab_queue: phab,
            bugzilla_queue: bugzilla,
            merge_queue: merge,
            pipeline,
        }
    }
}

fn style_status(status: &str) -> console::StyledObject<&str> {
    if status.eq_ignore_ascii_case("accepted") {
        style(status).black().on_green().bold()
    } else if status.eq_ignore_ascii_case("changes planned")
        || status.eq_ignore_ascii_case("needs revision")
    {
        style(status).black().on_yellow().bold()
    } else {
        style(status).dim()
    }
}

fn style_source(source: &str) -> console::StyledObject<String> {
    match source {
        "phabricator" => style(format!("[{}]", source)).cyan().bold(),
        "bugzilla" => style(format!("[{}]", source)).magenta().bold(),
        _ => style(format!("[{}]", source)).white().bold(),
    }
}

fn print_todo_report(items: &[TodoItem]) {
    let needinfo = items
        .iter()
        .filter(|item| item.action == "respond to this needinfo request")
        .count();
    let review = items
        .iter()
        .filter(|item| item.action == "answer review comments")
        .count();
    let land = items
        .iter()
        .filter(|item| item.action == "land this patch")
        .count();
    let phab_count = items
        .iter()
        .filter(|item| item.source == "phabricator")
        .count();
    let bz_count = items
        .iter()
        .filter(|item| item.source == "bugzilla")
        .count();

    println!();
    println!(
        "{}",
        style("========== ARBORIST TODO NEXT ==========")
            .cyan()
            .bold()
    );
    println!(
        "{} {}   {} {}   {} {}   {} {}   {} {}",
        style("total").bold(),
        style(items.len()).white().bold(),
        style("needinfo").bold(),
        style(needinfo).magenta().bold(),
        style("review").bold(),
        style(review).yellow().bold(),
        style("land").bold(),
        style(land).green().bold(),
        style("phab/bz").bold(),
        style(format!("{phab_count}/{bz_count}")).cyan().bold()
    );
    println!(
        "{}",
        style("========================================")
            .cyan()
            .bold()
    );

    let mut current_group = String::new();
    for item in items {
        if item.action != current_group {
            current_group = item.action.clone();
            println!();
            println!(
                "{}",
                style(format!("--- {} ---", current_group.to_uppercase()))
                    .yellow()
                    .bold()
            );
        }
        println!(
            "{} {} {}",
            style_source(&item.source),
            style_status(&item.status),
            style(&item.url).underlined().blue()
        );
        println!(
            "{} {}",
            style("title").bold().white(),
            style(&item.title).bold()
        );
        if let Some(summary) = item.comment_summary.as_deref() {
            println!("{} {}", style("comment").yellow().bold(), summary);
        }
        if let Some(reply) = item.suggested_reply.as_deref() {
            println!("{} {}", style("draft").green().bold(), reply);
        }
        println!(
            "{}",
            style("----------------------------------------").dim()
        );
    }
}

#[derive(Debug, Default)]
struct TokenStore {
    values: HashMap<String, String>,
}

impl TokenStore {
    fn load_from_repo(root: &Path) -> Result<Self> {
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

    fn get(&self, key: &str) -> Option<String> {
        std::env::var(key)
            .ok()
            .or_else(|| self.values.get(key).cloned())
    }
}

fn strip_quotes(s: &str) -> &str {
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

fn default_trees_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join("src/trees");
    }
    PathBuf::from("src/trees")
}

fn default_db_path() -> PathBuf {
    if let Ok(xdg_state_home) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(xdg_state_home).join("arborist/state.db");
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(".local/state/arborist/state.db");
    }
    PathBuf::from("/tmp/arborist/state.db")
}

fn state_dir_from_db_path(db_path: &Path) -> Result<PathBuf> {
    db_path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("db path {} has no parent directory", db_path.display()))
}

fn lando_cookie_file_path(db_path: &Path) -> Result<PathBuf> {
    Ok(state_dir_from_db_path(db_path)?.join("lando-cookies.json"))
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn lando_revision_url(revision: &str) -> String {
    let normalized = extract_phab_revision_id(revision).unwrap_or_else(|| revision.to_string());
    format!("https://lando.moz.tools/{}/", normalized)
}

fn save_lando_cookie_file(path: &Path, source: &str, cookies: Vec<StoredCookie>) -> Result<()> {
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

fn load_lando_cookie_file(path: &Path) -> Result<CookieJarFile> {
    let bytes = fs::read(path).with_context(|| format!("failed reading {}", path.display()))?;
    serde_json::from_slice(&bytes).context("failed parsing lando cookie jar")
}

fn build_lando_cookie_jar(cookies: &[StoredCookie]) -> Result<Arc<Jar>> {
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

fn lando_http_client_with_jar(jar: Arc<Jar>) -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .cookie_provider(jar)
        .build()
        .context("failed creating lando http client")
}

fn firefox_profiles_ini() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".mozilla/firefox/profiles.ini"))
}

fn parse_firefox_default_profile() -> Result<PathBuf> {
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

fn read_lando_cookies_from_firefox() -> Result<Vec<StoredCookie>> {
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

fn detect_shell_kind() -> ShellKind {
    let from_env = std::env::var("SHELL").ok().unwrap_or_default();
    if from_env.contains("bash") {
        ShellKind::Bash
    } else {
        ShellKind::Zsh
    }
}

fn default_shell_rc_path(shell: &ShellKind) -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let rc = match shell {
        ShellKind::Zsh => ".zshrc",
        ShellKind::Bash => ".bashrc",
    };
    Ok(PathBuf::from(home).join(rc))
}

fn shell_integration_script() -> String {
    [
        "unalias afind >/dev/null 2>&1 || true",
        "function afind {",
        "  if [ \"$#\" -lt 1 ]; then",
        "    echo \"usage: afind <BUG|PHABID> [extra arborist find args]\" >&2",
        "    return 2",
        "  fi",
        "  local __arborist_cd",
        "  __arborist_cd=\"$(arborist trees find \"$@\" --shell-cd)\" || return $?",
        "  case \"$__arborist_cd\" in",
        "    \"\")",
        "      return 1",
        "      ;;",
        "    cd\\ *)",
        "      eval \"$__arborist_cd\"",
        "      ;;",
        "    *)",
        "      echo \"$__arborist_cd\" >&2",
        "      return 1",
        "      ;;",
        "  esac",
        "}",
        "",
    ]
    .join("\n")
}

fn strip_existing_shell_integration(content: &str, script: &str) -> Result<String> {
    const START_PREFIX: &str = "# >>> arborist shell integration";
    const END_PREFIX: &str = "# <<< arborist shell integration";

    let mut out = String::new();
    let mut in_managed_block = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if !in_managed_block && trimmed.starts_with(START_PREFIX) {
            in_managed_block = true;
            continue;
        }
        if in_managed_block {
            if trimmed.starts_with(END_PREFIX) {
                in_managed_block = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }

    if in_managed_block {
        bail!("found integration start marker without end marker");
    }

    // Backward compatibility: remove legacy unmanaged snippets from older installs.
    let mut cleaned = out.replace(script, "");
    while cleaned.contains("\n\n\n") {
        cleaned = cleaned.replace("\n\n\n", "\n\n");
    }
    Ok(cleaned.trim_end_matches('\n').to_string())
}

fn upsert_shell_integration(rc_path: &Path, script: &str) -> Result<()> {
    const START: &str = "# >>> arborist shell integration >>>";
    const END: &str = "# <<< arborist shell integration <<<";

    let content = if rc_path.exists() {
        fs::read_to_string(rc_path)
            .with_context(|| format!("failed reading rc file {}", rc_path.display()))?
    } else {
        String::new()
    };

    let managed = format!("{START}\n{script}{END}\n");
    let cleaned = strip_existing_shell_integration(&content, script).with_context(|| {
        format!(
            "failed sanitizing shell integration in {}",
            rc_path.display()
        )
    })?;
    let updated = if cleaned.trim().is_empty() {
        managed
    } else {
        format!("{cleaned}\n\n{managed}")
    };

    fs::write(rc_path, updated)
        .with_context(|| format!("failed writing rc file {}", rc_path.display()))?;
    Ok(())
}

fn open_db(path: &Path) -> Result<Connection> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed creating db dir {}", parent.display()))?;
    }

    let conn =
        Connection::open(path).with_context(|| format!("failed opening db {}", path.display()))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    init_schema(&conn)?;
    Ok(conn)
}

fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS reservations (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            tree TEXT NOT NULL,
            owner TEXT NOT NULL,
            purpose TEXT,
            reserved_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            released_at TEXT,
            release_note TEXT
        );

        CREATE UNIQUE INDEX IF NOT EXISTS idx_reservations_tree_active
        ON reservations(tree)
        WHERE released_at IS NULL;

        CREATE TABLE IF NOT EXISTS bug_work (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            bug_id TEXT NOT NULL,
            tree TEXT NOT NULL,
            change_id TEXT,
            status TEXT NOT NULL,
            created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
            updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        "#,
    )?;
    Ok(())
}

fn active_reservations(conn: &Connection) -> Result<HashMap<String, ActiveReservation>> {
    let mut stmt = conn.prepare(
        r#"
        SELECT tree, owner, purpose, reserved_at
        FROM reservations
        WHERE released_at IS NULL
        "#,
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(ActiveReservation {
            tree: row.get(0)?,
            owner: row.get(1)?,
            purpose: row.get(2)?,
            reserved_at: row.get(3)?,
        })
    })?;

    let mut map = HashMap::new();
    for row in rows {
        let reservation = row?;
        map.insert(reservation.tree.clone(), reservation);
    }

    Ok(map)
}

fn discover_trees(trees_dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut trees = Vec::new();
    let entries = fs::read_dir(trees_dir)
        .with_context(|| format!("failed reading trees dir {}", trees_dir.display()))?;

    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        trees.push((name, path));
    }

    trees.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(trees)
}

fn detect_vcs(path: &Path) -> String {
    if path.join(".jj").exists() {
        return "jj".to_string();
    }
    if path.join(".git").exists() {
        return "git".to_string();
    }
    "unknown".to_string()
}

fn working_copy_status(path: &Path, vcs: &str) -> String {
    match vcs {
        "jj" => {
            let output = Command::new("jj").arg("status").current_dir(path).output();
            match output {
                Ok(out) if out.status.success() => {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if stdout.to_lowercase().contains("clean") {
                        "clean".to_string()
                    } else {
                        "dirty".to_string()
                    }
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                    if stderr.contains("Failed to lock working copy")
                        || stderr.contains("Permission denied")
                    {
                        return "unknown(read-only)".to_string();
                    }
                    if stderr.is_empty() {
                        format!("error(exit={})", out.status)
                    } else {
                        format!("error: {}", stderr)
                    }
                }
                Err(_) => "unknown(jj missing?)".to_string(),
            }
        }
        "git" => {
            let output = Command::new("git")
                .args(["status", "--porcelain"])
                .current_dir(path)
                .output();
            match output {
                Ok(out) if out.status.success() => {
                    if out.stdout.is_empty() {
                        "clean".to_string()
                    } else {
                        "dirty".to_string()
                    }
                }
                Ok(out) => format!("error(exit={})", out.status),
                Err(_) => "unknown(git missing?)".to_string(),
            }
        }
        _ => "unknown".to_string(),
    }
}

fn reserve_tree(
    conn: &mut Connection,
    tree: &str,
    owner: &str,
    purpose: Option<&str>,
) -> Result<()> {
    let tx = conn.transaction()?;
    let res = tx.execute(
        r#"
        INSERT INTO reservations (tree, owner, purpose)
        VALUES (?1, ?2, ?3)
        "#,
        params![tree, owner, purpose],
    );

    match res {
        Ok(_) => {
            tx.commit()?;
            Ok(())
        }
        Err(e) => {
            if e.to_string().contains("idx_reservations_tree_active")
                || e.to_string().to_lowercase().contains("unique")
            {
                bail!("tree '{tree}' is already reserved");
            }
            Err(e.into())
        }
    }
}

fn release_tree(
    conn: &mut Connection,
    tree: &str,
    owner: Option<&str>,
    note: Option<&str>,
) -> Result<()> {
    let tx = conn.transaction()?;
    let rows = if let Some(owner) = owner {
        tx.execute(
            r#"
            UPDATE reservations
            SET released_at = CURRENT_TIMESTAMP,
                release_note = ?3
            WHERE tree = ?1
              AND owner = ?2
              AND released_at IS NULL
            "#,
            params![tree, owner, note],
        )?
    } else {
        tx.execute(
            r#"
            UPDATE reservations
            SET released_at = CURRENT_TIMESTAMP,
                release_note = ?2
            WHERE tree = ?1
              AND released_at IS NULL
            "#,
            params![tree, note],
        )?
    };

    if rows == 0 {
        bail!("no active reservation found for tree '{tree}'");
    }

    tx.commit()?;
    Ok(())
}

fn choose_free_tree(
    trees: &[(String, PathBuf)],
    reservations: &HashMap<String, ActiveReservation>,
    preferred: Option<&str>,
) -> Result<(String, PathBuf)> {
    if let Some(name) = preferred {
        let (tree_name, path) = trees
            .iter()
            .find(|(n, _)| n == name)
            .cloned()
            .ok_or_else(|| anyhow!("unknown tree '{name}'"))?;
        if detect_vcs(&path) != "jj" {
            bail!("tree '{name}' is not a jj repository");
        }
        if reservations.contains_key(&tree_name) {
            bail!("tree '{name}' is already reserved");
        }
        return Ok((tree_name, path));
    }

    for (name, path) in trees {
        if reservations.contains_key(name) {
            continue;
        }
        if detect_vcs(path) != "jj" {
            continue;
        }
        return Ok((name.clone(), path.clone()));
    }
    bail!("no free jj tree found")
}

fn run_cmd(path: &Path, program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(path)
        .output()
        .with_context(|| format!("failed to execute {program} {}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!(
            "command failed: {} {} (status {})\nstdout:\n{}\nstderr:\n{}",
            program,
            args.join(" "),
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

fn run_cmd_streaming(path: &Path, program: &str, args: &[String]) -> Result<()> {
    let status = Command::new(program)
        .args(args)
        .current_dir(path)
        .status()
        .with_context(|| format!("failed to execute {program} {}", args.join(" ")))?;
    if !status.success() {
        bail!(
            "command failed: {} {} (status {})",
            program,
            args.join(" "),
            status
        );
    }
    Ok(())
}

fn run_cmd_capture(path: &Path, program: &str, args: &[String]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .current_dir(path)
        .output()
        .with_context(|| format!("failed to execute {program} {}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        bail!(
            "command failed: {} {} (status {})\nstdout:\n{}\nstderr:\n{}",
            program,
            args.join(" "),
            output.status,
            stdout.trim(),
            stderr.trim()
        );
    }
    Ok(format!("{stdout}{stderr}"))
}

fn capture_current_change_id(path: &Path) -> Result<Option<String>> {
    let out = run_cmd(
        path,
        "jj",
        &[
            "log",
            "--ignore-working-copy",
            "-r",
            "@",
            "--no-graph",
            "-T",
            "change_id.shortest(8) ++ \"\\n\"",
        ],
    )?;
    let change = out.lines().next().map(|s| s.trim().to_string());
    Ok(change.filter(|v| !v.is_empty()))
}

fn create_bug_work(
    conn: &Connection,
    bug_id: &str,
    tree: &str,
    change_id: Option<&str>,
    status: &str,
) -> Result<i64> {
    conn.execute(
        r#"
        INSERT INTO bug_work (bug_id, tree, change_id, status)
        VALUES (?1, ?2, ?3, ?4)
        "#,
        params![bug_id, tree, change_id, status],
    )?;
    Ok(conn.last_insert_rowid())
}

fn list_bug_work(conn: &Connection, bug: Option<&str>) -> Result<Vec<BugWorkRow>> {
    let mut out = Vec::new();
    if let Some(bug_id) = bug {
        let mut stmt = conn.prepare(
            "SELECT id, bug_id, tree, change_id, status, created_at, updated_at FROM bug_work WHERE bug_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map([bug_id], map_bug_work_row)?;
        for row in rows {
            out.push(row?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, bug_id, tree, change_id, status, created_at, updated_at FROM bug_work ORDER BY id DESC LIMIT 200",
        )?;
        let rows = stmt.query_map([], map_bug_work_row)?;
        for row in rows {
            out.push(row?);
        }
    }
    Ok(out)
}

fn latest_bug_work(conn: &Connection, bug: &str) -> Result<Option<BugWorkRow>> {
    let rows = list_bug_work(conn, Some(bug))?;
    Ok(rows.into_iter().next())
}

fn map_bug_work_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<BugWorkRow> {
    Ok(BugWorkRow {
        id: row.get(0)?,
        bug_id: row.get(1)?,
        tree: row.get(2)?,
        change_id: row.get(3)?,
        status: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn ensure_tree_exists(trees: &[(String, PathBuf)], tree: &str) -> Result<()> {
    if trees.iter().any(|(name, _)| name == tree) {
        return Ok(());
    }
    bail!("unknown tree '{tree}'")
}

fn resolve_tree_path(
    trees: &[(String, PathBuf)],
    tree: Option<&str>,
    path: Option<&Path>,
) -> Result<PathBuf> {
    match (tree, path) {
        (Some(name), Some(path)) => {
            let expected = trees
                .iter()
                .find(|(tree_name, _)| tree_name == name)
                .map(|(_, p)| p)
                .ok_or_else(|| anyhow!("unknown tree '{name}'"))?;
            if expected != path {
                bail!(
                    "--tree {} resolves to {}, which does not match --path {}",
                    name,
                    expected.display(),
                    path.display()
                );
            }
            Ok(path.to_path_buf())
        }
        (Some(name), None) => trees
            .iter()
            .find(|(tree_name, _)| tree_name == name)
            .map(|(_, p)| p.clone())
            .ok_or_else(|| anyhow!("unknown tree '{name}'")),
        (None, Some(path)) => Ok(path.to_path_buf()),
        (None, None) => std::env::current_dir().context("failed reading current dir"),
    }
}

fn require_submit_range<'a>(
    start_rev: Option<&'a str>,
    end_rev: Option<&'a str>,
) -> Result<(&'a str, &'a str)> {
    match (start_rev, end_rev) {
        (Some(start), Some(end)) => Ok((start, end)),
        (None, None) => bail!(
            "provide explicit START_REV and END_REV; use the same value twice for a single revision"
        ),
        _ => bail!("provide both START_REV and END_REV"),
    }
}

fn moz_phab_reorg_output_indicates_change(output: &str) -> bool {
    !output.contains("Reorganisation is not needed.")
}

fn run_moz_phab_submit(
    repo_path: &Path,
    start_rev: &str,
    end_rev: &str,
    interactive: bool,
    force: bool,
    upstream: Option<&str>,
) -> Result<()> {
    let is_single = start_rev == end_rev;
    if !is_single {
        let mut reorg_args = vec!["reorg".to_string()];
        if !interactive {
            reorg_args.push("--yes".to_string());
        }
        if force {
            reorg_args.push("--force".to_string());
        }
        if let Some(upstream) = upstream {
            reorg_args.push("--upstream".to_string());
            reorg_args.push(upstream.to_string());
        }
        reorg_args.push(start_rev.to_string());
        reorg_args.push(end_rev.to_string());
        let reorg_output = run_cmd_capture(repo_path, "moz-phab", &reorg_args)?;
        if moz_phab_reorg_output_indicates_change(&reorg_output) {
            eprintln!(
                "warning: moz-phab reorg changed or would change stack linkage before submit"
            );
            eprintln!("{reorg_output}");
        }
    }

    let mut moz_phab_args = vec![
        "submit".to_string(),
        "--path".to_string(),
        repo_path.display().to_string(),
    ];
    if interactive {
        moz_phab_args.push("--interactive".to_string());
    } else {
        moz_phab_args.push("--yes".to_string());
    }
    if force {
        moz_phab_args.push("--force".to_string());
    }
    if let Some(upstream) = upstream {
        moz_phab_args.push("--upstream".to_string());
        moz_phab_args.push(upstream.to_string());
    }
    moz_phab_args.push(start_rev.to_string());
    moz_phab_args.push(end_rev.to_string());
    run_cmd_streaming(repo_path, "moz-phab", &moz_phab_args)
}

fn current_jj_status(path: &Path) -> Result<String> {
    run_cmd(path, "jj", &["status"])
}

fn jj_status_has_conflicts(status: &str) -> bool {
    status.contains("(conflict)") || status.contains("unresolved conflicts")
}

fn print_json(value: serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    );
}

fn discover_mcp_url(trees_dir: &Path) -> Option<String> {
    let candidates = discover_trees(trees_dir).ok()?;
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

fn mcp_call_tool(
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

fn parse_jj_line(line: &str, tree: &str, path: &Path, vcs: &str) -> Option<BugMatch> {
    let mut parts = line.splitn(3, '\t');
    let change_id = parts.next()?.trim();
    let commit_id = parts.next()?.trim();
    let title = parts.next()?.trim();
    if change_id.is_empty() || commit_id.is_empty() || title.is_empty() {
        return None;
    }
    Some(BugMatch {
        tree: tree.to_string(),
        path: path.display().to_string(),
        vcs: vcs.to_string(),
        change_id: change_id.to_string(),
        commit_id: commit_id.to_string(),
        title: title.to_string(),
        phab_revision_url: None,
    })
}

enum FindQueryKind {
    Bug(String),
    Phab(String),
}

fn extract_phab_revision_id(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    for i in 0..bytes.len() {
        let current = bytes[i];
        if current != b'D' && current != b'd' {
            continue;
        }
        if i > 0 && bytes[i - 1].is_ascii_alphanumeric() {
            continue;
        }

        let mut end = i + 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == i + 1 {
            continue;
        }
        if end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
            continue;
        }
        return Some(format!("D{}", &input[i + 1..end]));
    }
    None
}

fn classify_find_query(query: &str) -> FindQueryKind {
    let trimmed = query.trim();
    if let Some(revision) = extract_phab_revision_id(trimmed) {
        return FindQueryKind::Phab(revision);
    }
    FindQueryKind::Bug(trimmed.to_string())
}

fn extract_phab_revision_url(text: &str) -> Option<String> {
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != 'D' && c != 'd' {
            continue;
        }
        let mut digits = String::new();
        while let Some(next) = chars.peek() {
            if next.is_ascii_digit() {
                digits.push(*next);
                chars.next();
            } else {
                break;
            }
        }
        if digits.is_empty() {
            continue;
        }
        if digits.len() >= 5 {
            return Some(format!(
                "https://phabricator.services.mozilla.com/D{}",
                digits
            ));
        }
    }
    None
}

fn phab_revision_url_for_commit(path: &Path, commit_id: &str) -> Option<String> {
    let output = Command::new("jj")
        .arg("log")
        .arg("--ignore-working-copy")
        .arg("-r")
        .arg(commit_id)
        .arg("--no-graph")
        .arg("-T")
        .arg("description ++ \"\\n\"")
        .current_dir(path)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let desc = String::from_utf8_lossy(&output.stdout);
    extract_phab_revision_url(&desc)
}

fn phab_revision_for_revset(path: &Path, revset: &str) -> Result<String> {
    let out = run_cmd(
        path,
        "jj",
        &[
            "log",
            "--ignore-working-copy",
            "-r",
            revset,
            "--no-graph",
            "-T",
            "description ++ \"\\n\"",
        ],
    )?;
    extract_phab_revision_id(&out).ok_or_else(|| {
        anyhow!(
            "could not infer Phabricator revision from revset '{}'",
            revset
        )
    })
}

fn find_change_in_trees(
    trees: &[(String, PathBuf)],
    query: &str,
    max_commits: usize,
) -> Vec<BugMatch> {
    let query_lower = query.to_lowercase();
    let mut matches = Vec::new();
    for (tree, path) in trees {
        let vcs = detect_vcs(path);
        if vcs != "jj" {
            continue;
        }
        let output = Command::new("jj")
            .arg("log")
            .arg("--ignore-working-copy")
            .arg("-n")
            .arg(max_commits.to_string())
            .arg("--no-graph")
            .arg("-T")
            .arg("change_id.shortest(8) ++ \"\\t\" ++ commit_id.shortest(12) ++ \"\\t\" ++ description.first_line() ++ \"\\n\"")
            .current_dir(path)
            .output();
        let Ok(out) = output else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            let Some(mut entry) = parse_jj_line(line, tree, path, &vcs) else {
                continue;
            };
            let change_match = entry.change_id.to_lowercase().starts_with(&query_lower);
            let commit_match = entry.commit_id.to_lowercase().starts_with(&query_lower);
            if !(change_match || commit_match) {
                continue;
            }
            entry.phab_revision_url = phab_revision_url_for_commit(path, &entry.commit_id);
            matches.push(entry);
        }
    }
    matches
}

fn find_bug_in_trees(trees: &[(String, PathBuf)], bug: &str, max_commits: usize) -> Vec<BugMatch> {
    let mut matches = Vec::new();
    let query_kind = classify_find_query(bug);
    let bug_needle = match &query_kind {
        FindQueryKind::Bug(id) => Some(format!("bug {}", id).to_lowercase()),
        FindQueryKind::Phab(_) => None,
    };
    let phab_needle = match &query_kind {
        FindQueryKind::Phab(id) => Some(id.to_lowercase()),
        FindQueryKind::Bug(_) => None,
    };
    for (tree, path) in trees {
        let vcs = detect_vcs(path);
        if vcs != "jj" {
            continue;
        }

        let output = Command::new("jj")
            .arg("log")
            .arg("--ignore-working-copy")
            .arg("-n")
            .arg(max_commits.to_string())
            .arg("--no-graph")
            .arg("-T")
            .arg("change_id.shortest(8) ++ \"\\t\" ++ commit_id.shortest(12) ++ \"\\t\" ++ description.first_line() ++ \"\\n\"")
            .current_dir(path)
            .output();

        let Ok(out) = output else {
            continue;
        };
        if !out.status.success() {
            continue;
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some(mut entry) = parse_jj_line(line, tree, path, &vcs) {
                match (&bug_needle, &phab_needle) {
                    (Some(needle), None) => {
                        if !line.to_lowercase().contains(needle) {
                            continue;
                        }
                        entry.phab_revision_url =
                            phab_revision_url_for_commit(path, &entry.commit_id);
                        matches.push(entry);
                    }
                    (None, Some(phab)) => {
                        if line.to_lowercase().contains(phab) {
                            entry.phab_revision_url = Some(format!(
                                "https://phabricator.services.mozilla.com/{}",
                                phab.to_uppercase()
                            ));
                            matches.push(entry);
                            continue;
                        }
                        let phab_url = phab_revision_url_for_commit(path, &entry.commit_id);
                        let is_match = phab_url
                            .as_ref()
                            .map(|url| url.to_lowercase().ends_with(&format!("/{}", phab)))
                            .unwrap_or(false);
                        if is_match {
                            entry.phab_revision_url = phab_url;
                            matches.push(entry);
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    matches
}

fn shell_single_quote(value: &str) -> String {
    let escaped = value.replace('\'', "'\"'\"'");
    format!("'{escaped}'")
}

#[derive(Debug, Clone)]
struct FindResumeOutcome {
    active_change: Option<String>,
    already_on_target: bool,
}

fn current_change_description(path: &Path) -> Result<String> {
    let out = run_cmd(
        path,
        "jj",
        &[
            "log",
            "--ignore-working-copy",
            "-r",
            "@",
            "--no-graph",
            "-T",
            "description ++ \"\\n\"",
        ],
    )?;
    Ok(out.trim().to_string())
}

fn run_find_resume(path: &Path, base_change_id: &str) -> Result<FindResumeOutcome> {
    let current_change = capture_current_change_id(path)?;
    if current_change.as_deref() == Some(base_change_id) {
        return Ok(FindResumeOutcome {
            active_change: current_change,
            already_on_target: true,
        });
    }

    let diff = run_cmd(path, "jj", &["diff", "--summary"])?;
    if !diff.trim().is_empty() {
        let desc = current_change_description(path)?;
        if desc.is_empty() {
            let status = run_cmd(path, "jj", &["status"])?;
            eprintln!(
                "warning: switching to change {} with unnamed local changes:\n{}",
                base_change_id, status
            );
        }
    }

    run_cmd(path, "jj", &["new", base_change_id])?;
    let active_change = capture_current_change_id(path)?;
    if let Some(change_id) = active_change.as_deref() {
        run_cmd(path, "jj", &["edit", change_id])?;
    }

    Ok(FindResumeOutcome {
        active_change,
        already_on_target: false,
    })
}

fn select_find_match<'a>(
    matches: &'a [BugMatch],
    reservations: &HashMap<String, ActiveReservation>,
    owner: &str,
    query: &str,
) -> Result<&'a BugMatch> {
    if matches.is_empty() {
        bail!("no matching commits found");
    }

    let mut trees: Vec<&str> = Vec::new();
    for m in matches {
        if !trees.iter().any(|name| *name == m.tree) {
            trees.push(&m.tree);
        }
    }

    if trees.len() == 1 {
        let tree = trees[0];
        return matches
            .iter()
            .find(|m| m.tree == tree)
            .ok_or_else(|| anyhow!("internal error: missing selected tree match"));
    }

    let owner_trees: Vec<&str> = trees
        .iter()
        .copied()
        .filter(|tree| {
            reservations
                .get(*tree)
                .map(|r| r.owner == owner)
                .unwrap_or(false)
        })
        .collect();
    if owner_trees.len() == 1 {
        let tree = owner_trees[0];
        return matches
            .iter()
            .find(|m| m.tree == tree)
            .ok_or_else(|| anyhow!("internal error: missing owner-selected tree match"));
    }

    let mut lines = Vec::new();
    for m in matches {
        lines.push(format!(
            "- {} {} {} {}",
            m.tree, m.change_id, m.commit_id, m.title
        ));
        if lines.len() >= 12 {
            lines.push("- ...".to_string());
            break;
        }
    }
    bail!(
        "ambiguous query: found matches in multiple trees ({})\ncandidates:\n{}\nchoose one by rerunning with --tree, e.g.:\n{}",
        trees.join(", "),
        lines.join("\n"),
        trees
            .iter()
            .map(|tree| format!("  afind {} --tree {}", shell_single_quote(query), tree))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

fn probe_phab(client: &Client, token: &str) -> Result<serde_json::Value> {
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

fn phab_api_call(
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

fn parse_revision_id(input: &str) -> Result<i64> {
    let revision =
        extract_phab_revision_id(input.trim()).unwrap_or_else(|| input.trim().to_string());
    let normalized = revision.trim_start_matches('D').trim_start_matches('d');
    normalized
        .parse::<i64>()
        .with_context(|| format!("invalid revision id '{input}'"))
}

fn compile_regex(pattern: &str) -> Result<Regex> {
    Regex::new(pattern).with_context(|| format!("invalid regex pattern {pattern}"))
}

fn extract_hidden_input(html: &str, name: &str) -> Result<Option<String>> {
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

fn html_unescape_minimal(input: &str) -> String {
    input
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

fn parse_lando_revision_page(html: &str, revision: &str) -> Result<LandoPageContext> {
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

fn lando_session_status(cookie_path: &Path, revision: &str) -> Result<LandoSessionStatus> {
    let stored = load_lando_cookie_file(cookie_path)?;
    let jar = build_lando_cookie_jar(&stored.cookies)?;
    let client = lando_http_client_with_jar(jar)?;
    let response = client
        .get(lando_revision_url(revision))
        .send()
        .context("failed checking lando session")?;
    let status = response.status();
    let body = response
        .text()
        .context("failed reading lando response body")?;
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

fn parse_cookie_header(header: &str) -> Vec<StoredCookie> {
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

fn load_lando_client_and_cookie_file(db_path: &Path) -> Result<(Client, CookieJarFile, PathBuf)> {
    let cookie_path = lando_cookie_file_path(db_path)?;
    let stored = load_lando_cookie_file(&cookie_path)
        .with_context(|| format!("no lando cookies found in {}", cookie_path.display()))?;
    let jar = build_lando_cookie_jar(&stored.cookies)?;
    let client = lando_http_client_with_jar(jar)?;
    Ok((client, stored, cookie_path))
}

fn lando_fetch_revision_page(client: &Client, revision: &str) -> Result<String> {
    let response = client
        .get(lando_revision_url(revision))
        .send()
        .with_context(|| format!("failed fetching Lando revision page for {revision}"))?;
    let status = response.status();
    let body = response
        .text()
        .context("failed reading Lando revision page body")?;
    if !status.is_success() {
        bail!("Lando revision page request failed with status {status}");
    }
    Ok(body)
}

fn lando_submit_revision(client: &Client, revision: &str) -> Result<()> {
    let page = lando_fetch_revision_page(client, revision)?;
    let ctx = parse_lando_revision_page(&page, revision)?;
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
        .post(lando_revision_url(revision))
        .header("Referer", lando_revision_url(revision))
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

fn lando_find_latest_job_for_revision(client: &Client, revision: &str) -> Result<Option<i64>> {
    let page = lando_fetch_revision_page(client, revision)?;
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

fn lando_job_status(client: &Client, job_id: i64) -> Result<serde_json::Value> {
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

fn plain_http_client() -> Result<Client> {
    Client::builder()
        .timeout(Duration::from_secs(20))
        .build()
        .context("failed creating http client")
}

fn phab_review_summary_api(
    client: &Client,
    token: &str,
    revision: i64,
) -> Result<serde_json::Value> {
    let result = phab_api_call(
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

    let tx_result = phab_api_call(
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

fn bugzilla_summary_api(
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

fn phab_user_phid(client: &Client, token: &str, username: &str) -> Result<String> {
    let result = phab_api_call(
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

fn phab_todo_items(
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
    let user_phid = phab_user_phid(client, token, username)?;
    if let Some(pb) = progress {
        pb.inc(1);
        pb.set_message("differential.revision.search");
    }
    let fetch_limit = (limit.saturating_mul(10)).clamp(50, 100);
    let result = phab_api_call(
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
                    phab_latest_comment_summary(&client, &token, candidate.revision_id)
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

fn bugzilla_needinfo_items(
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
            let comment_summary = bugzilla_latest_comment_summary(client, api_key, id)
                .ok()
                .flatten();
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

fn action_matches_filter(action: &str, filter: &TodoOnly) -> bool {
    match filter {
        TodoOnly::All => true,
        TodoOnly::Land => action == "land this patch",
        TodoOnly::Review => action == "answer review comments",
        TodoOnly::Needinfo => action == "respond to this needinfo request",
    }
}

fn summarize_text(text: &str, max_len: usize) -> Option<String> {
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

fn propose_reply(action: &str, comment_summary: Option<&str>) -> Option<String> {
    match action {
        "answer review comments" => {
            let summary = comment_summary.unwrap_or("the feedback");
            Some(format!(
                "Thanks for the review. I'll address this ({summary}) and upload an updated revision shortly."
            ))
        }
        "respond to this needinfo request" => {
            let summary = comment_summary.unwrap_or("the request");
            Some(format!(
                "Thanks for the ping. Here's the requested update regarding {summary}: <fill in concrete status/answer>."
            ))
        }
        _ => None,
    }
}

fn phab_latest_comment_summary(
    client: &Client,
    token: &str,
    revision_id: i64,
) -> Result<Option<String>> {
    let tx_result = phab_api_call(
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

fn bugzilla_latest_comment_summary(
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

fn probe_bugzilla(client: &Client, token: &str) -> Result<serde_json::Value> {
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

fn probe_github(client: &Client, token: &str) -> Result<serde_json::Value> {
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

fn run() -> Result<()> {
    let cli = Cli::parse();
    let repo_root = std::env::current_dir().context("failed reading current dir")?;

    let trees_dir = cli.trees_dir.unwrap_or_else(default_trees_dir);
    let db_path = cli.db.unwrap_or_else(default_db_path);
    let mut conn = open_db(&db_path)?;
    let token_store = TokenStore::load_from_repo(&repo_root)?;
    let mcp_url = std::env::var("ARBORIST_MCP_URL")
        .ok()
        .or_else(|| discover_mcp_url(&trees_dir));

    match cli.command {
        Commands::Trees(trees_cmd) => {
            let trees = discover_trees(&trees_dir)?;
            let reservations = active_reservations(&conn)?;

            match trees_cmd.command {
                TreesSubcommands::List => {
                    let data: Vec<TreeState> = trees
                        .iter()
                        .map(|(name, path)| {
                            let vcs = detect_vcs(path);
                            TreeState {
                                name: name.clone(),
                                path: path.display().to_string(),
                                vcs,
                                working_copy: "unknown".to_string(),
                                reservation: reservations.get(name).cloned(),
                            }
                        })
                        .collect();

                    if cli.json {
                        print_json(json!({
                            "trees_dir": trees_dir,
                            "count": data.len(),
                            "trees": data
                        }));
                    } else {
                        println!("trees dir: {}", trees_dir.display());
                        for item in data {
                            if let Some(r) = item.reservation {
                                println!(
                                    "- {} [{}] reserved by {} at {} ({})",
                                    item.name,
                                    item.vcs,
                                    r.owner,
                                    r.reserved_at,
                                    r.purpose.unwrap_or_else(|| "no-purpose".to_string())
                                );
                            } else {
                                println!("- {} [{}] free", item.name, item.vcs);
                            }
                        }
                    }
                }
                TreesSubcommands::Status => {
                    let data: Vec<TreeState> = trees
                        .iter()
                        .map(|(name, path)| {
                            let vcs = detect_vcs(path);
                            let wc = working_copy_status(path, &vcs);
                            TreeState {
                                name: name.clone(),
                                path: path.display().to_string(),
                                vcs,
                                working_copy: wc,
                                reservation: reservations.get(name).cloned(),
                            }
                        })
                        .collect();

                    if cli.json {
                        print_json(json!({
                            "trees_dir": trees_dir,
                            "count": data.len(),
                            "trees": data
                        }));
                    } else {
                        println!("trees dir: {}", trees_dir.display());
                        for item in data {
                            if let Some(r) = item.reservation {
                                println!(
                                    "- {} [{} {}] reserved by {} ({})",
                                    item.name,
                                    item.vcs,
                                    item.working_copy,
                                    r.owner,
                                    r.purpose.unwrap_or_else(|| "no-purpose".to_string())
                                );
                            } else {
                                println!(
                                    "- {} [{} {}] free",
                                    item.name, item.vcs, item.working_copy
                                );
                            }
                        }
                    }
                }
                TreesSubcommands::Reserve(args) => {
                    ensure_tree_exists(&trees, &args.tree)?;
                    let owner = args.owner.unwrap_or_else(whoami::username);
                    reserve_tree(&mut conn, &args.tree, &owner, args.purpose.as_deref())?;

                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "reserve",
                            "tree": args.tree,
                            "owner": owner,
                            "purpose": args.purpose,
                        }));
                    } else {
                        println!("reserved tree '{}' for {}", args.tree, owner);
                    }
                }
                TreesSubcommands::Release(args) => {
                    ensure_tree_exists(&trees, &args.tree)?;
                    release_tree(
                        &mut conn,
                        &args.tree,
                        args.owner.as_deref(),
                        args.note.as_deref(),
                    )?;
                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "release",
                            "tree": args.tree,
                            "owner_filter": args.owner,
                            "note": args.note,
                        }));
                    } else {
                        println!("released tree '{}'", args.tree);
                    }
                }
                TreesSubcommands::Find(args) => {
                    let search_trees: Vec<(String, PathBuf)> = if let Some(tree_name) = &args.tree {
                        trees
                            .iter()
                            .find(|(name, _)| name == tree_name)
                            .map(|(name, path)| vec![(name.clone(), path.clone())])
                            .ok_or_else(|| anyhow!("unknown tree '{}'", tree_name))?
                    } else {
                        trees.clone()
                    };
                    let matches = find_bug_in_trees(&search_trees, &args.query, args.max_commits);
                    if cli.json {
                        let owner = whoami::username();
                        let action = match select_find_match(
                            &matches,
                            &reservations,
                            &owner,
                            &args.query,
                        ) {
                            Ok(selected) => {
                                match run_find_resume(
                                    Path::new(&selected.path),
                                    &selected.change_id,
                                ) {
                                    Ok(outcome) => Some(json!({
                                        "ok": true,
                                        "tree": selected.tree,
                                        "path": selected.path,
                                        "change_id": selected.change_id,
                                        "owner": owner,
                                        "already_on_target": outcome.already_on_target,
                                        "active_change": outcome.active_change,
                                        "shell_cd": format!("cd {}", shell_single_quote(&selected.path))
                                    })),
                                    Err(e) => Some(json!({
                                        "ok": false,
                                        "error": format!("{e:#}")
                                    })),
                                }
                            }
                            Err(e) => Some(json!({
                                "ok": false,
                                "error": format!("{e:#}")
                            })),
                        };
                        print_json(json!({
                            "query": args.query,
                            "tree_filter": args.tree,
                            "matches": matches,
                            "count": matches.len(),
                            "action": action
                        }));
                    } else if matches.is_empty() {
                        if args.shell_cd {
                            bail!("no commits found for query {} across jj trees", args.query);
                        }
                        println!("no commits found for query {} across jj trees", args.query);
                    } else {
                        if !args.shell_cd {
                            println!("matches for query {}:", args.query);
                            for m in &matches {
                                println!(
                                    "- {} {} {} {}",
                                    m.tree, m.change_id, m.commit_id, m.title
                                );
                                if let Some(url) = m.phab_revision_url.as_deref() {
                                    println!("  phab {}", url);
                                }
                            }
                        }
                        let owner = whoami::username();
                        let selected =
                            select_find_match(&matches, &reservations, &owner, &args.query)?;
                        let outcome =
                            run_find_resume(Path::new(&selected.path), &selected.change_id)?;
                        if args.shell_cd {
                            println!("cd {}", shell_single_quote(&selected.path));
                        } else {
                            println!();
                            if outcome.already_on_target {
                                println!(
                                    "already on change {} in tree '{}' ({})",
                                    selected.change_id, selected.tree, selected.path
                                );
                                println!("nothing to do");
                            } else {
                                println!(
                                    "resumed in tree '{}' at {} on top of change {}",
                                    selected.tree, selected.path, selected.change_id
                                );
                            }
                            if let Some(change) = outcome.active_change {
                                println!("active change: {}", change);
                            }
                            println!("next: cd {}", selected.path);
                        }
                    }
                }
            }
        }
        Commands::Probe(probe_cmd) => {
            let client = Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .context("failed creating http client")?;

            match probe_cmd.command {
                ProbeSubcommands::PhabWhoami => {
                    let token = token_store
                        .get("PHABRICATOR_TOKEN")
                        .ok_or_else(|| anyhow!("missing PHABRICATOR_TOKEN in env or ./tokens"))?;
                    let body = probe_phab(&client, &token)?;

                    if cli.json {
                        print_json(body);
                    } else {
                        let username = body
                            .get("result")
                            .and_then(|v| v.get("userName"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        println!("phab user: {username}");
                    }
                }
                ProbeSubcommands::BugzillaWhoami => {
                    let token = token_store
                        .get("BMO_API_KEY")
                        .ok_or_else(|| anyhow!("missing BMO_API_KEY in env or ./tokens"))?;
                    let body = probe_bugzilla(&client, &token)?;

                    if cli.json {
                        print_json(body);
                    } else {
                        let login = body
                            .get("name")
                            .and_then(|v| v.as_str())
                            .or_else(|| {
                                body.get("users")
                                    .and_then(|u| u.get(0))
                                    .and_then(|v| v.get("name"))
                                    .and_then(|v| v.as_str())
                            })
                            .unwrap_or("<unknown>");
                        println!("bugzilla user: {login}");
                    }
                }
                ProbeSubcommands::GithubWhoami => {
                    let token = token_store
                        .get("GITHUB_TOKEN")
                        .ok_or_else(|| anyhow!("missing GITHUB_TOKEN in env or ./tokens"))?;
                    let body = probe_github(&client, &token)?;

                    if cli.json {
                        print_json(body);
                    } else {
                        let login = body
                            .get("login")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        println!("github user: {login}");
                    }
                }
            }
        }
        Commands::Bugzilla(bug_cmd) => {
            let client = Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .context("failed creating http client")?;
            match bug_cmd.command {
                BugzillaSubcommands::Summary(args) => {
                    let api_key = token_store.get("BMO_API_KEY");
                    let result = match args.source {
                        DataSource::Api => {
                            bugzilla_summary_api(&client, api_key.as_deref(), args.bug)?
                        }
                        DataSource::Mcp => {
                            let mcp = mcp_url.clone().ok_or_else(|| {
                                anyhow!("no MCP URL found (set ARBORIST_MCP_URL or .mcp.json)")
                            })?;
                            let text = mcp_call_tool(
                                &client,
                                &mcp,
                                "get_bugzilla_bug",
                                json!({ "bug_id": args.bug }),
                            )?;
                            json!({ "source": "mcp", "bug": args.bug, "summary_text": text })
                        }
                        DataSource::Auto => {
                            match bugzilla_summary_api(&client, api_key.as_deref(), args.bug) {
                                Ok(v) => v,
                                Err(_) => {
                                    let mcp = mcp_url.clone().ok_or_else(|| {
                                        anyhow!(
                                            "bugzilla api failed and no MCP URL found for fallback"
                                        )
                                    })?;
                                    let text = mcp_call_tool(
                                        &client,
                                        &mcp,
                                        "get_bugzilla_bug",
                                        json!({ "bug_id": args.bug }),
                                    )?;
                                    json!({ "source": "mcp", "bug": args.bug, "summary_text": text })
                                }
                            }
                        }
                    };

                    if cli.json {
                        print_json(result);
                    } else if let Some(text) = result.get("summary_text").and_then(|v| v.as_str()) {
                        println!("{text}");
                    } else {
                        let id = result
                            .get("id")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(args.bug);
                        let summary = result
                            .get("summary")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<no-summary>");
                        let status = result
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        let assignee = result
                            .get("assigned_to")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        println!("Bug {id} [{status}] {summary}");
                        println!("assignee: {assignee}");
                    }
                }
            }
        }
        Commands::Phab(phab_cmd) => {
            let client = Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .context("failed creating http client")?;
            match phab_cmd.command {
                PhabSubcommands::ReviewSummary(args) => {
                    let rev_id = parse_revision_id(&args.revision)?;
                    let phab_token = token_store.get("PHABRICATOR_TOKEN");
                    let result = match args.source {
                        DataSource::Api => {
                            let token = phab_token.as_deref().ok_or_else(|| {
                                anyhow!("missing PHABRICATOR_TOKEN in env or ./tokens")
                            })?;
                            phab_review_summary_api(&client, token, rev_id)?
                        }
                        DataSource::Mcp => {
                            let mcp = mcp_url.clone().ok_or_else(|| {
                                anyhow!("no MCP URL found (set ARBORIST_MCP_URL or .mcp.json)")
                            })?;
                            let text = mcp_call_tool(
                                &client,
                                &mcp,
                                "get_phabricator_revision",
                                json!({ "revision_id": rev_id }),
                            )?;
                            json!({ "source": "mcp", "revision": format!("D{}", rev_id), "summary_text": text })
                        }
                        DataSource::Auto => {
                            match phab_token
                                .as_deref()
                                .map(|t| phab_review_summary_api(&client, t, rev_id))
                                .transpose()
                            {
                                Ok(Some(v)) => v,
                                _ => {
                                    let mcp = mcp_url.clone().ok_or_else(|| {
                                        anyhow!("phabricator api failed and no MCP URL found for fallback")
                                    })?;
                                    let text = mcp_call_tool(
                                        &client,
                                        &mcp,
                                        "get_phabricator_revision",
                                        json!({ "revision_id": rev_id }),
                                    )?;
                                    json!({ "source": "mcp", "revision": format!("D{}", rev_id), "summary_text": text })
                                }
                            }
                        }
                    };

                    if cli.json {
                        print_json(result);
                    } else if let Some(text) = result.get("summary_text").and_then(|v| v.as_str()) {
                        println!("{text}");
                    } else {
                        let rev = result
                            .get("revision")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        let title = result
                            .get("title")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<no-title>");
                        let status = result
                            .get("status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("<unknown>");
                        println!("{rev} [{status}] {title}");
                        if let Some(uri) = result.get("uri").and_then(|v| v.as_str()) {
                            println!("url: {uri}");
                        }
                        let comments = result
                            .get("comments")
                            .and_then(|v| v.as_array())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        println!("comments: {comments}");
                    }
                }
                PhabSubcommands::Submit(args) => {
                    let trees = discover_trees(&trees_dir).unwrap_or_default();
                    let repo_path =
                        resolve_tree_path(&trees, args.tree.as_deref(), args.path.as_deref())?;
                    let (start_rev, end_rev): (&str, &str) =
                        require_submit_range(args.start_rev.as_deref(), args.end_rev.as_deref())?;

                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "phab-submit",
                            "path": repo_path,
                            "start_rev": start_rev,
                            "end_rev": end_rev,
                        }));
                    } else {
                        println!("submitting patch stack from {}", repo_path.display());
                    }
                    if let Some(message) = args.message.as_deref() {
                        eprintln!(
                            "note: custom --message is not yet forwarded by arborist phab submit: {message}"
                        );
                    }
                    if args.single && start_rev != end_rev {
                        eprintln!("note: --single ignored because START_REV != END_REV");
                    }
                    run_moz_phab_submit(
                        &repo_path,
                        start_rev,
                        end_rev,
                        args.interactive,
                        args.force,
                        args.upstream.as_deref(),
                    )?;
                }
            }
        }
        Commands::Bug(bug_cmd) => {
            let trees = discover_trees(&trees_dir)?;
            let reservations = active_reservations(&conn)?;
            match bug_cmd.command {
                BugSubcommands::Start(args) => {
                    let owner = args.owner.unwrap_or_else(whoami::username);
                    let (tree_name, tree_path) =
                        choose_free_tree(&trees, &reservations, args.tree.as_deref())?;
                    let purpose = args
                        .purpose
                        .clone()
                        .unwrap_or_else(|| format!("bug {}", args.bug));

                    reserve_tree(&mut conn, &tree_name, &owner, Some(&purpose))?;
                    let start_result = (|| -> Result<Option<String>> {
                        run_cmd(&tree_path, "jj", &["git", "fetch"])?;
                        run_cmd(
                            &tree_path,
                            "jj",
                            &[
                                "rebase",
                                "--skip-emptied",
                                "-r",
                                "mutable() & mine()",
                                "-d",
                                "main@origin",
                            ],
                        )?;
                        run_cmd(&tree_path, "jj", &["new", "main"])?;
                        capture_current_change_id(&tree_path)
                    })();

                    let change_id = match start_result {
                        Ok(c) => c,
                        Err(e) => {
                            let _ = release_tree(
                                &mut conn,
                                &tree_name,
                                Some(&owner),
                                Some("auto-release on bug start failure"),
                            );
                            return Err(e);
                        }
                    };

                    let row_id = create_bug_work(
                        &conn,
                        &args.bug,
                        &tree_name,
                        change_id.as_deref(),
                        "started",
                    )?;

                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "bug-start",
                            "row_id": row_id,
                            "bug": args.bug,
                            "tree": tree_name,
                            "owner": owner,
                            "change_id": change_id
                        }));
                    } else {
                        println!("started bug {} on tree {}", args.bug, tree_name);
                    }
                }
                BugSubcommands::Resume(args) => {
                    let owner = args.owner.unwrap_or_else(whoami::username);
                    let previous = latest_bug_work(&conn, &args.bug)?
                        .ok_or_else(|| anyhow!("no previous bug session for bug {}", args.bug))?;
                    let target_tree = args.tree.clone().unwrap_or(previous.tree.clone());
                    let tree_path = trees
                        .iter()
                        .find(|(n, _)| n == &target_tree)
                        .map(|(_, p)| p.clone())
                        .ok_or_else(|| anyhow!("tree '{}' not found", target_tree))?;
                    if detect_vcs(&tree_path) != "jj" {
                        bail!("tree '{}' is not a jj repository", target_tree);
                    }

                    if let Some(active) = reservations.get(&target_tree) {
                        if active.owner != owner {
                            bail!(
                                "tree '{}' is reserved by '{}'; cannot resume as '{}'",
                                target_tree,
                                active.owner,
                                owner
                            );
                        }
                    } else {
                        reserve_tree(
                            &mut conn,
                            &target_tree,
                            &owner,
                            Some(&format!("bug {} resume", args.bug)),
                        )?;
                    }

                    let target_change = previous.change_id.clone().ok_or_else(|| {
                        anyhow!("bug {} has no recorded change_id to resume", args.bug)
                    })?;
                    let resume_result = run_cmd(&tree_path, "jj", &["new", &target_change]);
                    if let Err(e) = resume_result {
                        return Err(e);
                    }
                    let current_change = capture_current_change_id(&tree_path)?;
                    let row_id = create_bug_work(
                        &conn,
                        &args.bug,
                        &target_tree,
                        current_change.as_deref(),
                        "resumed",
                    )?;

                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "bug-resume",
                            "row_id": row_id,
                            "bug": args.bug,
                            "tree": target_tree,
                            "owner": owner,
                            "change_id": current_change,
                            "base_change_id": target_change
                        }));
                    } else {
                        println!("resumed bug {} on tree {}", args.bug, target_tree);
                    }
                }
                BugSubcommands::Status(args) => {
                    let rows = list_bug_work(&conn, args.bug.as_deref())?;
                    if cli.json {
                        print_json(json!({
                            "count": rows.len(),
                            "entries": rows
                        }));
                    } else if rows.is_empty() {
                        println!("no bug sessions recorded");
                    } else {
                        for row in rows {
                            println!(
                                "- #{} bug {} [{}] tree={} change={} created={}",
                                row.id,
                                row.bug_id,
                                row.status,
                                row.tree,
                                row.change_id.unwrap_or_else(|| "-".to_string()),
                                row.created_at
                            );
                        }
                    }
                }
            }
        }
        Commands::Todo(todo_cmd) => {
            let client = Client::builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .context("failed creating http client")?;
            match todo_cmd.command {
                TodoSubcommands::Next(args) => {
                    let phab_token = token_store.get("PHABRICATOR_TOKEN");
                    let bmo_api_key = token_store.get("BMO_API_KEY");
                    let progress = if cli.json {
                        None
                    } else {
                        Some(TodoProgress::new(phab_token.is_some()))
                    };
                    if let Some(progress) = progress.as_ref() {
                        if let Some(pb) = progress.phab_queue.as_ref() {
                            pb.set_message("queued");
                        }
                        progress.bugzilla_queue.set_message("queued");
                        progress
                            .merge_queue
                            .set_message("waiting for source queues");
                        progress.pipeline.set_message("queueing source jobs");
                        progress.pipeline.inc(1);
                    }

                    let phab_progress = progress
                        .as_ref()
                        .and_then(|p| p.phab_queue.as_ref().cloned())
                        .map(Arc::new);
                    let bz_progress = progress
                        .as_ref()
                        .map(|p| Arc::new(p.bugzilla_queue.clone()));
                    let phab_task = phab_token.map(|token| {
                        let client = client.clone();
                        let username = args.phab_user.clone();
                        let token = token.to_string();
                        let limit = args.limit;
                        let progress = phab_progress;
                        thread::spawn(move || {
                            phab_todo_items(&client, &token, &username, limit, progress.as_deref())
                        })
                    });
                    let bugzilla_task = {
                        let client = client.clone();
                        let email = args.bugzilla_email.clone();
                        let api_key = bmo_api_key;
                        let limit = args.limit;
                        let progress = bz_progress;
                        thread::spawn(move || {
                            bugzilla_needinfo_items(
                                &client,
                                api_key.as_deref(),
                                &email,
                                limit,
                                progress.as_deref(),
                            )
                        })
                    };

                    let mut items: Vec<TodoItem> = Vec::new();
                    if let Some(task) = phab_task {
                        match task.join() {
                            Ok(Ok(mut phab_items)) => {
                                if let Some(progress) = progress.as_ref() {
                                    progress.pipeline.set_message("phab complete");
                                    progress.pipeline.inc(1);
                                }
                                items.append(&mut phab_items);
                            }
                            Ok(Err(err)) => {
                                if let Some(progress) = progress.as_ref() {
                                    if let Some(pb) = progress.phab_queue.as_ref() {
                                        pb.abandon_with_message("failed");
                                    }
                                }
                                return Err(err);
                            }
                            Err(_) => bail!("phab worker thread panicked"),
                        }
                    } else if let Some(progress) = progress.as_ref() {
                        if let Some(pb) = progress.phab_queue.as_ref() {
                            pb.finish_with_message("skipped (no token)");
                        }
                    }

                    let mut needinfo_items = match bugzilla_task.join() {
                        Ok(Ok(items)) => {
                            if let Some(progress) = progress.as_ref() {
                                progress.pipeline.set_message("bugzilla complete");
                                progress.pipeline.inc(1);
                            }
                            items
                        }
                        Ok(Err(err)) => {
                            if let Some(progress) = progress.as_ref() {
                                progress.bugzilla_queue.abandon_with_message("failed");
                            }
                            return Err(err);
                        }
                        Err(_) => bail!("bugzilla worker thread panicked"),
                    };

                    if let Some(progress) = progress.as_ref() {
                        progress.merge_queue.set_position(0);
                        progress.merge_queue.set_message("append source queues");
                    }
                    items.append(&mut needinfo_items);
                    if let Some(progress) = progress.as_ref() {
                        progress.merge_queue.inc(1);
                        progress.merge_queue.set_message("apply action filter");
                    }
                    items.retain(|item| action_matches_filter(&item.action, &args.only));
                    if let Some(progress) = progress.as_ref() {
                        progress.merge_queue.inc(1);
                        progress.merge_queue.set_message("priority sort");
                    }
                    items.sort_by_key(|item| match item.action.as_str() {
                        "respond to this needinfo request" => 0,
                        "answer review comments" => 1,
                        "land this patch" => 2,
                        _ => 3,
                    });
                    if let Some(progress) = progress.as_ref() {
                        progress.merge_queue.inc(1);
                        progress.merge_queue.set_message("dedup + truncate");
                    }
                    items.dedup_by(|a, b| a.url == b.url);
                    items.truncate(args.limit);
                    if let Some(progress) = progress.as_ref() {
                        progress.merge_queue.inc(1);
                        progress
                            .merge_queue
                            .finish_with_message(format!("done ({} total)", items.len()));
                        progress.pipeline.set_message("rendering report");
                        progress.pipeline.inc(1);
                        progress.pipeline.finish_with_message("done");
                    }

                    if cli.json {
                        print_json(json!({
                            "count": items.len(),
                            "items": items
                        }));
                    } else if items.is_empty() {
                        println!("{}", style("no immediate todo items found").yellow().bold());
                    } else {
                        print_todo_report(&items);
                    }
                }
            }
        }
        Commands::Auth(auth_cmd) => match auth_cmd.command {
            AuthSubcommands::Lando(lando_cmd) => match lando_cmd.command {
                AuthLandoSubcommands::ImportFirefoxCookies => {
                    let cookies = read_lando_cookies_from_firefox()?;
                    if cookies.is_empty() {
                        bail!(
                            "no cookies for lando.moz.tools found in the default Firefox profile; log into Lando in Firefox first"
                        );
                    }
                    let cookie_path = lando_cookie_file_path(&db_path)?;
                    save_lando_cookie_file(&cookie_path, "firefox", cookies.clone())?;
                    let status = lando_session_status(&cookie_path, "D287122")?;
                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "auth-lando-import-firefox-cookies",
                            "cookie_count": cookies.len(),
                            "status": status,
                        }));
                    } else {
                        println!(
                            "imported {} Lando cookies from Firefox into {}",
                            cookies.len(),
                            cookie_path.display()
                        );
                        if status.authenticated {
                            println!("Lando session looks live");
                        } else {
                            println!(
                                "Lando cookies were imported, but the session does not look authenticated"
                            );
                        }
                    }
                }
                AuthLandoSubcommands::ImportCookieHeader(args) => {
                    let cookies = parse_cookie_header(&args.cookie_header);
                    if cookies.is_empty() {
                        bail!("cookie header did not contain any parseable cookies");
                    }
                    let cookie_path = lando_cookie_file_path(&db_path)?;
                    save_lando_cookie_file(&cookie_path, "manual-cookie-header", cookies.clone())?;
                    let status = lando_session_status(&cookie_path, "D287122")?;
                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "auth-lando-import-cookie-header",
                            "cookie_count": cookies.len(),
                            "status": status,
                        }));
                    } else {
                        println!(
                            "imported {} Lando cookies into {}",
                            cookies.len(),
                            cookie_path.display()
                        );
                        println!(
                            "authenticated: {}",
                            if status.authenticated { "yes" } else { "no" }
                        );
                    }
                }
                AuthLandoSubcommands::Status => {
                    let cookie_path = lando_cookie_file_path(&db_path)?;
                    if !cookie_path.exists() {
                        if cli.json {
                            print_json(json!({
                                "cookie_file": cookie_path,
                                "authenticated": false,
                                "cookie_count": 0,
                                "source": null,
                            }));
                        } else {
                            println!("no local Lando cookie jar at {}", cookie_path.display());
                        }
                    } else {
                        let status = lando_session_status(&cookie_path, "D287122")?;
                        if cli.json {
                            print_json(serde_json::to_value(status).unwrap_or_else(|_| json!({})));
                        } else {
                            println!("cookie file: {}", status.cookie_file);
                            println!(
                                "source: {}",
                                status.source.unwrap_or_else(|| "<unknown>".to_string())
                            );
                            println!("cookies: {}", status.cookie_count);
                            println!(
                                "authenticated: {}",
                                if status.authenticated { "yes" } else { "no" }
                            );
                        }
                    }
                }
                AuthLandoSubcommands::Clear => {
                    let cookie_path = lando_cookie_file_path(&db_path)?;
                    if cookie_path.exists() {
                        fs::remove_file(&cookie_path).with_context(|| {
                            format!("failed removing {}", cookie_path.display())
                        })?;
                    }
                    if cli.json {
                        print_json(json!({
                            "ok": true,
                            "action": "auth-lando-clear",
                            "cookie_file": cookie_path,
                        }));
                    } else {
                        println!("removed local Lando cookie jar {}", cookie_path.display());
                    }
                }
            },
        },
        Commands::Land(land_cmd) => match land_cmd.command {
            Some(LandSubcommands::Status(args)) => {
                let client = match load_lando_client_and_cookie_file(&db_path) {
                    Ok((client, _, _)) => client,
                    Err(_) => plain_http_client()?,
                };
                let job_id = if let Some(job_id) = args.job {
                    job_id
                } else if let Some(revision) = args.revision.as_deref() {
                    lando_find_latest_job_for_revision(&client, revision)?.ok_or_else(|| {
                        anyhow!("no Lando landing jobs found on revision {}", revision)
                    })?
                } else {
                    bail!("provide either --job <id> or --revision D<id>");
                };
                let body = lando_job_status(&client, job_id)?;
                if cli.json {
                    print_json(body);
                } else {
                    let status = body
                        .get("status")
                        .and_then(|v| v.as_str())
                        .unwrap_or("<unknown>");
                    let landed_commit_id = body
                        .get("landed_commit_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    println!("job {} [{}]", job_id, status);
                    if !landed_commit_id.is_empty() {
                        println!("landed commit: {}", landed_commit_id);
                    }
                    if let Some(url) = body.get("url").and_then(|v| v.as_str()) {
                        println!("url: {}", url);
                    }
                }
            }
            None => {
                let trees = discover_trees(&trees_dir)?;
                let reservations = active_reservations(&conn)?;
                let owner = whoami::username();
                let start_rev = land_cmd
                    .start_rev
                    .as_deref()
                    .ok_or_else(|| anyhow!("missing START_REV"))?;
                let end_rev = land_cmd
                    .end_rev
                    .as_deref()
                    .ok_or_else(|| anyhow!("missing END_REV"))?;
                let search_trees: Vec<(String, PathBuf)> = if let Some(tree_name) = &land_cmd.tree {
                    trees
                        .iter()
                        .find(|(name, _)| name == tree_name)
                        .map(|(name, path)| vec![(name.clone(), path.clone())])
                        .ok_or_else(|| anyhow!("unknown tree '{}'", tree_name))?
                } else if let Some(path) = land_cmd.path.as_deref() {
                    let tree_name = trees
                        .iter()
                        .find(|(_, candidate_path)| candidate_path == path)
                        .map(|(name, _)| name.clone())
                        .unwrap_or_else(|| path.display().to_string());
                    vec![(tree_name, path.to_path_buf())]
                } else {
                    trees.clone()
                };

                let matches = find_change_in_trees(&search_trees, start_rev, 800);
                let selected = select_find_match(&matches, &reservations, &owner, start_rev)?;
                let tree_path = PathBuf::from(&selected.path);
                let resume_outcome = run_find_resume(&tree_path, &selected.change_id)?;

                run_cmd(&tree_path, "jj", &["git", "fetch"])?;
                run_cmd(
                    &tree_path,
                    "jj",
                    &[
                        "rebase",
                        "--skip-emptied",
                        "-r",
                        "mutable() & mine()",
                        "-d",
                        &land_cmd.destination,
                    ],
                )?;

                let status = current_jj_status(&tree_path)?;
                if jj_status_has_conflicts(&status) {
                    bail!(
                        "rebase produced conflicts in {}\n{}",
                        tree_path.display(),
                        status.trim()
                    );
                }

                run_moz_phab_submit(
                    &tree_path,
                    start_rev,
                    end_rev,
                    land_cmd.interactive,
                    land_cmd.force,
                    land_cmd.upstream.as_deref(),
                )?;

                let revision = phab_revision_for_revset(&tree_path, end_rev)?;
                let mut queued_job_id = None;
                if land_cmd.queue {
                    let (lando_client, _, _) = load_lando_client_and_cookie_file(&db_path)?;
                    lando_submit_revision(&lando_client, &revision)?;
                    queued_job_id = lando_find_latest_job_for_revision(&lando_client, &revision)?;
                }

                if cli.json {
                    print_json(json!({
                        "ok": true,
                        "action": "land",
                        "revision": revision,
                        "tree": selected.tree,
                        "path": selected.path,
                        "change_id": selected.change_id,
                        "active_change": resume_outcome.active_change,
                        "destination": land_cmd.destination,
                        "queued_job_id": queued_job_id,
                    }));
                } else {
                    println!("tree: {} ({})", selected.tree, selected.path);
                    if let Some(change) = resume_outcome.active_change.as_deref() {
                        println!("active change: {change}");
                    }
                    println!("rebased onto {}", land_cmd.destination);
                    println!("submitted revisions {}..{}", start_rev, end_rev);
                    println!("landing revision: {}", revision);
                    if let Some(job_id) = queued_job_id {
                        println!("queued landing job {}", job_id);
                    }
                }
            }
        },
        Commands::Shell(shell_cmd) => match shell_cmd.command {
            ShellSubcommands::Init(args) => {
                let _shell = args.shell.unwrap_or_else(detect_shell_kind);
                let script = shell_integration_script();
                print!("{script}");
            }
            ShellSubcommands::Install(args) => {
                let shell = args.shell.unwrap_or_else(detect_shell_kind);
                let rc_path = if let Some(path) = args.rc_file {
                    path
                } else {
                    default_shell_rc_path(&shell)?
                };
                let script = shell_integration_script();
                upsert_shell_integration(&rc_path, &script)?;
                if cli.json {
                    print_json(json!({
                        "ok": true,
                        "action": "shell-install",
                        "shell": match shell {
                            ShellKind::Zsh => "zsh",
                            ShellKind::Bash => "bash",
                        },
                        "rc_file": rc_path,
                    }));
                } else {
                    println!(
                        "installed arborist shell integration in {}",
                        rc_path.display()
                    );
                    println!("reload shell: source {}", rc_path.display());
                }
            }
        },
    }

    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_phab_revision_id_supports_common_inputs() {
        assert_eq!(
            extract_phab_revision_id("D12345"),
            Some("D12345".to_string())
        );
        assert_eq!(
            extract_phab_revision_id("d98765"),
            Some("D98765".to_string())
        );
        assert_eq!(
            extract_phab_revision_id("https://phabricator.services.mozilla.com/D424242?view=all"),
            Some("D424242".to_string())
        );
        assert_eq!(extract_phab_revision_id("bug 424242"), None);
        assert_eq!(extract_phab_revision_id("prefixD424242"), None);
    }

    #[test]
    fn strip_existing_shell_integration_removes_all_managed_blocks() {
        let script = shell_integration_script();
        let legacy_block = format!(
            "# >>> arborist shell integration v0 >>>\n{script}# <<< arborist shell integration v0 <<<\n"
        );
        let current_block = format!(
            "# >>> arborist shell integration >>>\n{script}# <<< arborist shell integration <<<\n"
        );
        let content = format!("export A=1\n\n{legacy_block}\n{current_block}\nalias x=y\n");

        let cleaned =
            strip_existing_shell_integration(&content, &script).expect("strip should work");

        assert!(cleaned.contains("export A=1"));
        assert!(cleaned.contains("alias x=y"));
        assert!(!cleaned.contains("arborist shell integration"));
        assert!(!cleaned.contains("function afind"));
    }

    #[test]
    fn strip_existing_shell_integration_removes_legacy_unmanaged_script() {
        let script = shell_integration_script();
        let content = format!("export A=1\n\n{script}\nalias x=y\n");

        let cleaned =
            strip_existing_shell_integration(&content, &script).expect("strip should work");

        assert!(cleaned.contains("export A=1"));
        assert!(cleaned.contains("alias x=y"));
        assert!(!cleaned.contains("function afind"));
    }

    #[test]
    fn select_find_match_ambiguous_includes_disambiguation_commands() {
        let matches = vec![
            BugMatch {
                tree: "firefox".to_string(),
                path: "/tmp/firefox".to_string(),
                vcs: "jj".to_string(),
                change_id: "abcd1234".to_string(),
                commit_id: "111111111111".to_string(),
                title: "Bug 1 - one".to_string(),
                phab_revision_url: None,
            },
            BugMatch {
                tree: "firefox-3".to_string(),
                path: "/tmp/firefox-3".to_string(),
                vcs: "jj".to_string(),
                change_id: "dcba4321".to_string(),
                commit_id: "222222222222".to_string(),
                title: "Bug 1 - two".to_string(),
                phab_revision_url: None,
            },
        ];

        let err = select_find_match(&matches, &HashMap::new(), "nobody", "D282786")
            .expect_err("must be ambiguous");
        let text = format!("{err:#}");
        assert!(text.contains("choose one by rerunning with --tree"));
        assert!(text.contains("afind 'D282786' --tree firefox"));
        assert!(text.contains("afind 'D282786' --tree firefox-3"));
    }
}
