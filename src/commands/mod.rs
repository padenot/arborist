mod auth;
mod bug;
mod bugzilla;
mod land;
mod phab;
mod probe;
mod shell;
mod todo;
mod trees;

use anyhow::Result;

use crate::app::AppContext;
use crate::cli::Commands;

pub fn dispatch(ctx: &mut AppContext, command: Commands) -> Result<()> {
    match command {
        Commands::Trees(cmd) => trees::handle(ctx, cmd),
        Commands::Probe(cmd) => probe::handle(ctx, cmd),
        Commands::Bugzilla(cmd) => bugzilla::handle(ctx, cmd),
        Commands::Phab(cmd) => phab::handle(ctx, cmd),
        Commands::Bug(cmd) => bug::handle(ctx, cmd),
        Commands::Todo(cmd) => todo::handle(ctx, cmd),
        Commands::Auth(cmd) => auth::handle(ctx, cmd),
        Commands::Land(cmd) => land::handle(ctx, cmd),
        Commands::Shell(cmd) => shell::handle(ctx, cmd),
    }
}
