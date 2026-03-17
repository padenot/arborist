use std::path::PathBuf;

use anyhow::{Context, Result};
use rusqlite::Connection;

use crate::cli::Cli;
use crate::db::open_db;
use crate::util::{TokenStore, default_db_path, default_trees_dir, discover_mcp_url};

pub struct AppContext {
    pub json: bool,
    pub trees_dir: PathBuf,
    pub db_path: PathBuf,
    pub conn: Connection,
    pub token_store: TokenStore,
    pub mcp_url: Option<String>,
}

impl AppContext {
    pub fn from_cli(cli: &Cli) -> Result<Self> {
        let repo_root = std::env::current_dir().context("failed reading current dir")?;
        let trees_dir = cli.trees_dir.clone().unwrap_or_else(default_trees_dir);
        let db_path = cli.db.clone().unwrap_or_else(default_db_path);
        let conn = open_db(&db_path)?;
        let token_store = TokenStore::load_from_repo(&repo_root)?;
        let mcp_url = std::env::var("ARBORIST_MCP_URL")
            .ok()
            .or_else(|| discover_mcp_url(&trees_dir));

        Ok(Self {
            json: cli.json,
            trees_dir,
            db_path,
            conn,
            token_store,
            mcp_url,
        })
    }
}
