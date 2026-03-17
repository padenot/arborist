use std::fs;

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::app::AppContext;
use crate::cli::{AuthCmd, AuthLandoSubcommands, AuthSubcommands};
use crate::integrations::lando;
use crate::util::print_json;

pub fn handle(ctx: &mut AppContext, auth_cmd: AuthCmd) -> Result<()> {
    match auth_cmd.command {
        AuthSubcommands::Lando(lando_cmd) => match lando_cmd.command {
            AuthLandoSubcommands::ImportFirefoxCookies => {
                let cookies = lando::read_cookies_from_firefox()?;
                if cookies.is_empty() {
                    bail!(
                        "no cookies for lando.moz.tools found in the default Firefox profile; log into Lando in Firefox first"
                    );
                }
                let cookie_path = lando::cookie_file_path(&ctx.db_path)?;
                lando::save_cookie_file(&cookie_path, "firefox", cookies.clone())?;
                let status = lando::session_status(&cookie_path, "D287122")?;
                if ctx.json {
                    print_json(json!({
                        "ok": true,
                        "action": "auth-lando-import-firefox-cookies",
                        "cookie_count": cookies.len(),
                        "status": status,
                    }));
                } else {
                    println!(
                        "imported {} Lando cookies from Firefox into {}",
                        cookies.len(),
                        cookie_path.display()
                    );
                    if status.authenticated {
                        println!("Lando session looks live");
                    } else {
                        println!(
                            "Lando cookies were imported, but the session does not look authenticated"
                        );
                    }
                }
            }
            AuthLandoSubcommands::ImportCookieHeader(args) => {
                let cookies = lando::parse_cookie_header(&args.cookie_header);
                if cookies.is_empty() {
                    bail!("cookie header did not contain any parseable cookies");
                }
                let cookie_path = lando::cookie_file_path(&ctx.db_path)?;
                lando::save_cookie_file(&cookie_path, "manual-cookie-header", cookies.clone())?;
                let status = lando::session_status(&cookie_path, "D287122")?;
                if ctx.json {
                    print_json(json!({
                        "ok": true,
                        "action": "auth-lando-import-cookie-header",
                        "cookie_count": cookies.len(),
                        "status": status,
                    }));
                } else {
                    println!(
                        "imported {} Lando cookies into {}",
                        cookies.len(),
                        cookie_path.display()
                    );
                    println!(
                        "authenticated: {}",
                        if status.authenticated { "yes" } else { "no" }
                    );
                }
            }
            AuthLandoSubcommands::Status => {
                let cookie_path = lando::cookie_file_path(&ctx.db_path)?;
                if !cookie_path.exists() {
                    if ctx.json {
                        print_json(json!({
                            "cookie_file": cookie_path,
                            "authenticated": false,
                            "cookie_count": 0,
                            "source": null,
                        }));
                    } else {
                        println!("no local Lando cookie jar at {}", cookie_path.display());
                    }
                } else {
                    let status = lando::session_status(&cookie_path, "D287122")?;
                    if ctx.json {
                        print_json(serde_json::to_value(status).unwrap_or_else(|_| json!({})));
                    } else {
                        println!("cookie file: {}", status.cookie_file);
                        println!(
                            "source: {}",
                            status.source.unwrap_or_else(|| "<unknown>".to_string())
                        );
                        println!("cookies: {}", status.cookie_count);
                        println!(
                            "authenticated: {}",
                            if status.authenticated { "yes" } else { "no" }
                        );
                    }
                }
            }
            AuthLandoSubcommands::Clear => {
                let cookie_path = lando::cookie_file_path(&ctx.db_path)?;
                if cookie_path.exists() {
                    fs::remove_file(&cookie_path).with_context(|| {
                        format!("failed removing {}", cookie_path.display())
                    })?;
                }
                if ctx.json {
                    print_json(json!({
                        "ok": true,
                        "action": "auth-lando-clear",
                        "cookie_file": cookie_path
                    }));
                } else {
                    println!("removed local Lando cookie jar {}", cookie_path.display());
                }
            }
        },
    }
    Ok(())
}
