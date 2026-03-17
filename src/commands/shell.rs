use anyhow::Result;
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{ShellCmd, ShellKind, ShellSubcommands};
use crate::shell::{
    default_shell_rc_path, detect_shell_kind, shell_integration_script, upsert_shell_integration,
};
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, shell_cmd: ShellCmd) -> Result<()> {
    match shell_cmd.command {
        ShellSubcommands::Init(args) => {
            let _shell = args.shell.unwrap_or_else(detect_shell_kind);
            let script = shell_integration_script();
            print!("{script}");
        }
        ShellSubcommands::Install(args) => {
            let shell = args.shell.unwrap_or_else(detect_shell_kind);
            let rc_path = if let Some(path) = args.rc_file {
                path
            } else {
                default_shell_rc_path(&shell)?
            };
            let script = shell_integration_script();
            upsert_shell_integration(&rc_path, &script)?;
            if ctx.json {
                print_json(json!({
                    "ok": true,
                    "action": "shell-install",
                    "shell": match shell {
                        ShellKind::Zsh => "zsh",
                        ShellKind::Bash => "bash",
                    },
                    "rc_file": rc_path,
                }));
            } else {
                println!(
                    "installed arborist shell integration in {}",
                    rc_path.display()
                );
                println!("reload shell: source {}", rc_path.display());
            }
        }
    }
    Ok(())
}
