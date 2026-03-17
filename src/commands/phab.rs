use anyhow::{Context, Result, anyhow};
use reqwest::blocking::Client;
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{DataSource, PhabCmd, PhabSubcommands};
use crate::integrations::{lando, mcp, phabricator};
use crate::trees::{discover_trees, require_submit_range, resolve_tree_path, run_moz_phab_submit};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, phab_cmd: PhabCmd) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("failed creating http client")?;
    match phab_cmd.command {
        PhabSubcommands::ReviewSummary(args) => {
            let rev_id = lando::parse_revision_id(&args.revision)?;
            let phab_token = ctx.token_store.get("PHABRICATOR_TOKEN");
            let result = match args.source {
                DataSource::Api => {
                    let token = phab_token
                        .as_deref()
                        .ok_or_else(|| anyhow!("missing PHABRICATOR_TOKEN in env or ./tokens"))?;
                    phabricator::review_summary_api(&client, token, rev_id)?
                }
                DataSource::Mcp => {
                    let mcp_url = ctx
                        .mcp_url
                        .clone()
                        .ok_or_else(|| anyhow!("no MCP URL found (set ARBORIST_MCP_URL or .mcp.json)"))?;
                    let text = mcp::call_tool(
                        &client,
                        &mcp_url,
                        "get_phabricator_revision",
                        json!({ "revision_id": rev_id }),
                    )?;
                    json!({ "source": "mcp", "revision": format!("D{}", rev_id), "summary_text": text })
                }
                DataSource::Auto => {
                    match phab_token
                        .as_deref()
                        .map(|t| phabricator::review_summary_api(&client, t, rev_id))
                        .transpose()
                    {
                        Ok(Some(v)) => v,
                        _ => {
                            let mcp_url = ctx
                                .mcp_url
                                .clone()
                                .ok_or_else(|| anyhow!("phabricator api failed and no MCP URL found for fallback"))?;
                            let text = mcp::call_tool(
                                &client,
                                &mcp_url,
                                "get_phabricator_revision",
                                json!({ "revision_id": rev_id }),
                            )?;
                            json!({ "source": "mcp", "revision": format!("D{}", rev_id), "summary_text": text })
                        }
                    }
                }
            };
            if ctx.json {
                print_json(result);
            } else if let Some(text) = result.get("summary_text").and_then(|v| v.as_str()) {
                println!("{text}");
            } else {
                let rev = result.get("revision").and_then(|v| v.as_str()).unwrap_or("<unknown>");
                let title = result.get("title").and_then(|v| v.as_str()).unwrap_or("<no-title>");
                let status = result.get("status").and_then(|v| v.as_str()).unwrap_or("<unknown>");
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
            let trees = discover_trees(&ctx.trees_dir).unwrap_or_default();
            let repo_path = resolve_tree_path(&trees, args.tree.as_deref(), args.path.as_deref())?;
            let (start_rev, end_rev) =
                require_submit_range(args.start_rev.as_deref(), args.end_rev.as_deref())?;
            if ctx.json {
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
    Ok(())
}
