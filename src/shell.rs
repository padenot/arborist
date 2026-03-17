use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::cli::ShellKind;

pub fn detect_shell_kind() -> ShellKind {
    let from_env = std::env::var("SHELL").ok().unwrap_or_default();
    if from_env.contains("bash") {
        ShellKind::Bash
    } else {
        ShellKind::Zsh
    }
}

pub fn default_shell_rc_path(shell: &ShellKind) -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    let rc = match shell {
        ShellKind::Zsh => ".zshrc",
        ShellKind::Bash => ".bashrc",
    };
    Ok(PathBuf::from(home).join(rc))
}

pub fn shell_integration_script() -> String {
    [
        "unalias afind >/dev/null 2>&1 || true",
        "function afind {",
        "  if [ \"$#\" -lt 1 ]; then",
        "    echo \"usage: afind <BUG|PHABID> [extra arborist find args]\" >&2",
        "    return 2",
        "  fi",
        "  local __arborist_cd",
        "  __arborist_cd=\"$(arborist trees find \"$@\" --shell-cd)\" || return $?",
        "  case \"$__arborist_cd\" in",
        "    \"\")",
        "      return 1",
        "      ;;",
        "    cd\\ *)",
        "      eval \"$__arborist_cd\"",
        "      ;;",
        "    *)",
        "      echo \"$__arborist_cd\" >&2",
        "      return 1",
        "      ;;",
        "  esac",
        "}",
        "",
    ]
    .join("\n")
}

pub fn strip_existing_shell_integration(content: &str, script: &str) -> Result<String> {
    const START_PREFIX: &str = "# >>> arborist shell integration";
    const END_PREFIX: &str = "# <<< arborist shell integration";

    let mut out = String::new();
    let mut in_managed_block = false;

    for line in content.lines() {
        let trimmed = line.trim();
        if !in_managed_block && trimmed.starts_with(START_PREFIX) {
            in_managed_block = true;
            continue;
        }
        if in_managed_block {
            if trimmed.starts_with(END_PREFIX) {
                in_managed_block = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }

    if in_managed_block {
        bail!("found integration start marker without end marker");
    }

    let mut cleaned = out.replace(script, "");
    while cleaned.contains("\n\n\n") {
        cleaned = cleaned.replace("\n\n\n", "\n\n");
    }
    Ok(cleaned.trim_end_matches('\n').to_string())
}

pub fn upsert_shell_integration(rc_path: &Path, script: &str) -> Result<()> {
    const START: &str = "# >>> arborist shell integration >>>";
    const END: &str = "# <<< arborist shell integration <<<";

    let content = if rc_path.exists() {
        fs::read_to_string(rc_path)
            .with_context(|| format!("failed reading rc file {}", rc_path.display()))?
    } else {
        String::new()
    };

    let managed = format!("{START}\n{script}{END}\n");
    let cleaned = strip_existing_shell_integration(&content, script).with_context(|| {
        format!(
            "failed sanitizing shell integration in {}",
            rc_path.display()
        )
    })?;
    let updated = if cleaned.trim().is_empty() {
        managed
    } else {
        format!("{cleaned}\n\n{managed}")
    };

    fs::write(rc_path, updated)
        .with_context(|| format!("failed writing rc file {}", rc_path.display()))?;
    Ok(())
}
