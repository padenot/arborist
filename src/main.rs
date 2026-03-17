mod app;
mod cli;
mod commands;
mod db;
mod integrations;
mod model;
mod shell;
mod todo;
mod trees;
mod util;

use anyhow::Result;
use clap::Parser;

use crate::app::AppContext;
use crate::cli::Cli;

fn run() -> Result<()> {
    let cli = Cli::parse();
    let mut ctx = AppContext::from_cli(&cli)?;
    commands::dispatch(&mut ctx, cli.command)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}
