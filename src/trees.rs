use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};

use crate::model::{ActiveReservation, BugMatch, FindResumeOutcome};
use crate::util::shell_single_quote;

pub fn discover_trees(trees_dir: &Path) -> Result<Vec<(String, PathBuf)>> {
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

pub fn detect_vcs(path: &Path) -> String {
    if path.join(".jj").exists() {
        return "jj".to_string();
    }
    if path.join(".git").exists() {
        return "git".to_string();
    }
    "unknown".to_string()
}

pub fn working_copy_status(path: &Path, vcs: &str) -> String {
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

pub fn choose_free_tree(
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

pub fn run_cmd(path: &Path, program: &str, args: &[&str]) -> Result<String> {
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

pub fn run_cmd_streaming(path: &Path, program: &str, args: &[String]) -> Result<()> {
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

pub fn run_cmd_capture(path: &Path, program: &str, args: &[String]) -> Result<String> {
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

pub fn capture_current_change_id(path: &Path) -> Result<Option<String>> {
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

pub fn ensure_tree_exists(trees: &[(String, PathBuf)], tree: &str) -> Result<()> {
    if trees.iter().any(|(name, _)| name == tree) {
        return Ok(());
    }
    bail!("unknown tree '{tree}'")
}

pub fn resolve_tree_path(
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

pub fn require_submit_range<'a>(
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

pub fn moz_phab_reorg_output_indicates_change(output: &str) -> bool {
    !output.contains("Reorganisation is not needed.")
}

pub fn run_moz_phab_submit(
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

pub fn current_jj_status(path: &Path) -> Result<String> {
    run_cmd(path, "jj", &["status"])
}

pub fn jj_status_has_conflicts(status: &str) -> bool {
    status.contains("(conflict)") || status.contains("unresolved conflicts")
}

pub fn parse_jj_line(line: &str, tree: &str, path: &Path, vcs: &str) -> Option<BugMatch> {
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

pub enum FindQueryKind {
    Bug(String),
    Phab(String),
}

pub fn extract_phab_revision_id(input: &str) -> Option<String> {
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

pub fn classify_find_query(query: &str) -> FindQueryKind {
    let trimmed = query.trim();
    if let Some(revision) = extract_phab_revision_id(trimmed) {
        return FindQueryKind::Phab(revision);
    }
    FindQueryKind::Bug(trimmed.to_string())
}

pub fn extract_phab_revision_url(text: &str) -> Option<String> {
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

pub fn phab_revision_url_for_commit(path: &Path, commit_id: &str) -> Option<String> {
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

pub fn phab_revision_for_revset(path: &Path, revset: &str) -> Result<String> {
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

pub fn find_change_in_trees(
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

pub fn find_bug_in_trees(
    trees: &[(String, PathBuf)],
    bug: &str,
    max_commits: usize,
) -> Vec<BugMatch> {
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

pub fn current_change_description(path: &Path) -> Result<String> {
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

pub fn run_find_resume(path: &Path, base_change_id: &str) -> Result<FindResumeOutcome> {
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

pub fn select_find_match<'a>(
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
