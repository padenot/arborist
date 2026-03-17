use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result, bail};
use console::style;
use reqwest::blocking::Client;
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{TodoCmd, TodoSubcommands};
use crate::integrations::{bugzilla, phabricator};
use crate::todo::{TodoProgress, action_matches_filter, print_todo_report};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, todo_cmd: TodoCmd) -> Result<()> {
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .context("failed creating http client")?;
    match todo_cmd.command {
        TodoSubcommands::Next(args) => {
            let phab_token = ctx.token_store.get("PHABRICATOR_TOKEN");
            let bmo_api_key = ctx.token_store.get("BMO_API_KEY");
            let progress = if ctx.json {
                None
            } else {
                Some(TodoProgress::new(phab_token.is_some()))
            };
            if let Some(progress) = progress.as_ref() {
                if let Some(pb) = progress.phab_queue.as_ref() {
                    pb.set_message("queued");
                }
                progress.bugzilla_queue.set_message("queued");
                progress.merge_queue.set_message("waiting for source queues");
                progress.pipeline.set_message("queueing source jobs");
                progress.pipeline.inc(1);
            }

            let phab_progress = progress
                .as_ref()
                .and_then(|p| p.phab_queue.as_ref().cloned())
                .map(Arc::new);
            let bz_progress = progress.as_ref().map(|p| Arc::new(p.bugzilla_queue.clone()));
            let phab_task = phab_token.map(|token| {
                let client = client.clone();
                let username = args.phab_user.clone();
                let token = token.to_string();
                let limit = args.limit;
                let progress = phab_progress;
                thread::spawn(move || phabricator::todo_items(&client, &token, &username, limit, progress.as_deref()))
            });
            let bugzilla_task = {
                let client = client.clone();
                let email = args.bugzilla_email.clone();
                let api_key = bmo_api_key;
                let limit = args.limit;
                let progress = bz_progress;
                thread::spawn(move || bugzilla::needinfo_items(&client, api_key.as_deref(), &email, limit, progress.as_deref()))
            };

            let mut items = Vec::new();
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

            if ctx.json {
                print_json(json!({ "count": items.len(), "items": items }));
            } else if items.is_empty() {
                println!("{}", style("no immediate todo items found").yellow().bold());
            } else {
                print_todo_report(&items);
            }
        }
    }
    Ok(())
}
