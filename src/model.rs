use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
pub struct ActiveReservation {
    pub tree: String,
    pub owner: String,
    pub purpose: Option<String>,
    pub reserved_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TreeState {
    pub name: String,
    pub path: String,
    pub vcs: String,
    pub working_copy: String,
    pub reservation: Option<ActiveReservation>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BugMatch {
    pub tree: String,
    pub path: String,
    pub vcs: String,
    pub change_id: String,
    pub commit_id: String,
    pub title: String,
    pub phab_revision_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BugWorkRow {
    pub id: i64,
    pub bug_id: String,
    pub tree: String,
    pub change_id: Option<String>,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct TodoItem {
    pub source: String,
    pub url: String,
    pub action: String,
    pub title: String,
    pub status: String,
    pub comment_summary: Option<String>,
    pub suggested_reply: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub expires_unix: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CookieJarFile {
    pub source: String,
    pub imported_at_unix: i64,
    pub cookies: Vec<StoredCookie>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LandoSessionStatus {
    pub cookie_file: String,
    pub source: Option<String>,
    pub imported_at_unix: Option<i64>,
    pub cookie_count: usize,
    pub authenticated: bool,
    pub landing_form_present: bool,
    pub revision_checked: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LandoPageContext {
    pub revision: String,
    pub csrf_token: String,
    pub landing_path: String,
    pub confirmation_token: Option<String>,
    pub flags: Option<String>,
}

#[derive(Debug, Clone)]
pub struct FindResumeOutcome {
    pub active_change: Option<String>,
    pub already_on_target: bool,
}
