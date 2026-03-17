use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{LandCmd, LandSubcommands};
use crate::db::active_reservations;
use crate::integrations::lando;
use crate::trees::{
    current_jj_status, discover_trees, find_change_in_trees, jj_status_has_conflicts,
    phab_revision_for_revset, run_cmd, run_find_resume, run_moz_phab_submit, select_find_match,
};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, land_cmd: LandCmd) -> Result<()> {
    match land_cmd.command {
        Some(LandSubcommands::Status(args)) => {
            let client = match lando::load_client_and_cookie_file(&ctx.db_path) {
                Ok((client, _, _)) => client,
                Err(_) => lando::plain_http_client()?,
            };
            let job_id = if let Some(job_id) = args.job {
                job_id
            } else if let Some(revision) = args.revision.as_deref() {
                lando::find_latest_job_for_revision(&client, revision)?.ok_or_else(|| {
                    anyhow!("no Lando landing jobs found on revision {}", revision)
                })?
            } else {
                bail!("provide either --job <id> or --revision D<id>");
            };
            let body = lando::job_status(&client, job_id)?;
            if ctx.json {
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
            let trees = discover_trees(&ctx.trees_dir)?;
            let reservations = active_reservations(&ctx.conn)?;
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
                let (lando_client, _, _) = lando::load_client_and_cookie_file(&ctx.db_path)?;
                lando::submit_revision(&lando_client, &revision)?;
                queued_job_id = lando::find_latest_job_for_revision(&lando_client, &revision)?;
            }

            if ctx.json {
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
    }
    Ok(())
}
