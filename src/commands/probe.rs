use anyhow::{Context, Result, anyhow};
use reqwest::blocking::Client;

use crate::app::AppContext;
use crate::cli::{ProbeCmd, ProbeSubcommands};
use crate::integrations::{bugzilla, github, phabricator};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, probe_cmd: ProbeCmd) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .context("failed creating http client")?;
    match probe_cmd.command {
        ProbeSubcommands::PhabWhoami => {
            let token = ctx
                .token_store
                .get("PHABRICATOR_TOKEN")
                .ok_or_else(|| anyhow!("missing PHABRICATOR_TOKEN in env or ./tokens"))?;
            let body = phabricator::probe(&client, &token)?;
            if ctx.json {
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
            let token = ctx
                .token_store
                .get("BMO_API_KEY")
                .ok_or_else(|| anyhow!("missing BMO_API_KEY in env or ./tokens"))?;
            let body = bugzilla::probe(&client, &token)?;
            if ctx.json {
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
            let token = ctx
                .token_store
                .get("GITHUB_TOKEN")
                .ok_or_else(|| anyhow!("missing GITHUB_TOKEN in env or ./tokens"))?;
            let body = github::probe(&client, &token)?;
            if ctx.json {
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
    Ok(())
}
