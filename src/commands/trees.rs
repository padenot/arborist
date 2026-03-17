use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{TreesCmd, TreesSubcommands};
use crate::db::{active_reservations, release_tree, reserve_tree};
use crate::model::TreeState;
use crate::trees::{
    detect_vcs, discover_trees, ensure_tree_exists, find_bug_in_trees, run_find_resume,
    select_find_match, working_copy_status,
};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, trees_cmd: TreesCmd) -> Result<()> {
    let trees = discover_trees(&ctx.trees_dir)?;
    let reservations = active_reservations(&ctx.conn)?;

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
            if ctx.json {
                print_json(json!({
                    "trees_dir": ctx.trees_dir,
                    "count": data.len(),
                    "trees": data
                }));
            } else {
                println!("trees dir: {}", ctx.trees_dir.display());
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
            if ctx.json {
                print_json(json!({
                    "trees_dir": ctx.trees_dir,
                    "count": data.len(),
                    "trees": data
                }));
            } else {
                println!("trees dir: {}", ctx.trees_dir.display());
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
                        println!("- {} [{} {}] free", item.name, item.vcs, item.working_copy);
                    }
                }
            }
        }
        TreesSubcommands::Reserve(args) => {
            ensure_tree_exists(&trees, &args.tree)?;
            let owner = args.owner.unwrap_or_else(whoami::username);
            reserve_tree(&mut ctx.conn, &args.tree, &owner, args.purpose.as_deref())?;
            if ctx.json {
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
                &mut ctx.conn,
                &args.tree,
                args.owner.as_deref(),
                args.note.as_deref(),
            )?;
            if ctx.json {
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
                trees.iter()
                    .find(|(name, _)| name == tree_name)
                    .map(|(name, path)| vec![(name.clone(), path.clone())])
                    .ok_or_else(|| anyhow!("unknown tree '{}'", tree_name))?
            } else {
                trees.clone()
            };
            let matches = find_bug_in_trees(&search_trees, &args.query, args.max_commits);
            if ctx.json {
                let owner = whoami::username();
                let action = match select_find_match(&matches, &reservations, &owner, &args.query) {
                    Ok(selected) => match run_find_resume(Path::new(&selected.path), &selected.change_id) {
                        Ok(outcome) => Some(json!({
                            "ok": true,
                            "tree": selected.tree,
                            "path": selected.path,
                            "change_id": selected.change_id,
                            "owner": owner,
                            "already_on_target": outcome.already_on_target,
                            "active_change": outcome.active_change,
                            "shell_cd": format!("cd {}", crate::util::shell_single_quote(&selected.path))
                        })),
                        Err(e) => Some(json!({ "ok": false, "error": format!("{e:#}") })),
                    },
                    Err(e) => Some(json!({ "ok": false, "error": format!("{e:#}") })),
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
                        println!("- {} {} {} {}", m.tree, m.change_id, m.commit_id, m.title);
                        if let Some(url) = m.phab_revision_url.as_deref() {
                            println!("  phab {}", url);
                        }
                    }
                }
                let owner = whoami::username();
                let selected = select_find_match(&matches, &reservations, &owner, &args.query)?;
                let outcome = run_find_resume(Path::new(&selected.path), &selected.change_id)?;
                if args.shell_cd {
                    println!("cd {}", crate::util::shell_single_quote(&selected.path));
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
    Ok(())
}
