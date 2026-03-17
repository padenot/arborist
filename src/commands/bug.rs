use anyhow::{Result, anyhow, bail};
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{BugCmd, BugSubcommands};
use crate::db::{active_reservations, create_bug_work, latest_bug_work, list_bug_work, release_tree, reserve_tree};
use crate::trees::{capture_current_change_id, choose_free_tree, detect_vcs, discover_trees, run_cmd};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, bug_cmd: BugCmd) -> Result<()> {
    let trees = discover_trees(&ctx.trees_dir)?;
    let reservations = active_reservations(&ctx.conn)?;
    match bug_cmd.command {
        BugSubcommands::Start(args) => {
            let owner = args.owner.unwrap_or_else(whoami::username);
            let (tree_name, tree_path) =
                choose_free_tree(&trees, &reservations, args.tree.as_deref())?;
            let purpose = args
                .purpose
                .clone()
                .unwrap_or_else(|| format!("bug {}", args.bug));
            reserve_tree(&mut ctx.conn, &tree_name, &owner, Some(&purpose))?;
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
                        &mut ctx.conn,
                        &tree_name,
                        Some(&owner),
                        Some("auto-release on bug start failure"),
                    );
                    return Err(e);
                }
            };
            let row_id = create_bug_work(
                &ctx.conn,
                &args.bug,
                &tree_name,
                change_id.as_deref(),
                "started",
            )?;
            if ctx.json {
                print_json(json!({
                    "ok": true, "action": "bug-start", "row_id": row_id, "bug": args.bug,
                    "tree": tree_name, "owner": owner, "change_id": change_id
                }));
            } else {
                println!("started bug {} on tree {}", args.bug, tree_name);
            }
        }
        BugSubcommands::Resume(args) => {
            let owner = args.owner.unwrap_or_else(whoami::username);
            let previous = latest_bug_work(&ctx.conn, &args.bug)?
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
                    &mut ctx.conn,
                    &target_tree,
                    &owner,
                    Some(&format!("bug {} resume", args.bug)),
                )?;
            }
            let target_change = previous
                .change_id
                .clone()
                .ok_or_else(|| anyhow!("bug {} has no recorded change_id to resume", args.bug))?;
            run_cmd(&tree_path, "jj", &["new", &target_change])?;
            let current_change = capture_current_change_id(&tree_path)?;
            let row_id = create_bug_work(
                &ctx.conn,
                &args.bug,
                &target_tree,
                current_change.as_deref(),
                "resumed",
            )?;
            if ctx.json {
                print_json(json!({
                    "ok": true, "action": "bug-resume", "row_id": row_id, "bug": args.bug,
                    "tree": target_tree, "owner": owner, "change_id": current_change, "base_change_id": target_change
                }));
            } else {
                println!("resumed bug {} on tree {}", args.bug, target_tree);
            }
        }
        BugSubcommands::Status(args) => {
            let rows = list_bug_work(&ctx.conn, args.bug.as_deref())?;
            if ctx.json {
                print_json(json!({ "count": rows.len(), "entries": rows }));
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
    Ok(())
}
