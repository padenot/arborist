use anyhow::{Context, Result, anyhow};
use reqwest::blocking::Client;
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{BugzillaCmd, BugzillaSubcommands, DataSource};
use crate::integrations::{bugzilla, mcp};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, bug_cmd: BugzillaCmd) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("failed creating http client")?;
    match bug_cmd.command {
        BugzillaSubcommands::Summary(args) => {
            let api_key = ctx.token_store.get("BMO_API_KEY");
            let result = match args.source {
                DataSource::Api => bugzilla::summary_api(&client, api_key.as_deref(), args.bug)?,
                DataSource::Mcp => {
                    let mcp_url = ctx
                        .mcp_url
                        .clone()
                        .ok_or_else(|| anyhow!("no MCP URL found (set ARBORIST_MCP_URL or .mcp.json)"))?;
                    let text = mcp::call_tool(
                        &client,
                        &mcp_url,
                        "get_bugzilla_bug",
                        json!({ "bug_id": args.bug }),
                    )?;
                    json!({ "source": "mcp", "bug": args.bug, "summary_text": text })
                }
                DataSource::Auto => match bugzilla::summary_api(&client, api_key.as_deref(), args.bug) {
                    Ok(v) => v,
                    Err(_) => {
                        let mcp_url = ctx
                            .mcp_url
                            .clone()
                            .ok_or_else(|| anyhow!("bugzilla api failed and no MCP URL found for fallback"))?;
                        let text = mcp::call_tool(
                            &client,
                            &mcp_url,
                            "get_bugzilla_bug",
                            json!({ "bug_id": args.bug }),
                        )?;
                        json!({ "source": "mcp", "bug": args.bug, "summary_text": text })
                    }
                },
            };
            if ctx.json {
                print_json(result);
            } else if let Some(text) = result.get("summary_text").and_then(|v| v.as_str()) {
                println!("{text}");
            } else {
                let id = result.get("id").and_then(|v| v.as_i64()).unwrap_or(args.bug);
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
    Ok(())
}
