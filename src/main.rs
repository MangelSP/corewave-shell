//! corewave-shell (`cwsh`): an interactive shell that orchestrates several AIs,
//! with Claude Opus as the principal orchestrator.

mod cli;
mod commands;
mod config;
mod discovery;
mod extension;
mod media;
mod mods;
mod orchestrator;
mod policy;
mod providers;
mod runtime;
mod shell;
mod skills;

use std::path::Path;

use anyhow::{Context, Result};
use clap::Parser;

use cli::{Cli, Command, ConfigCommand};
use config::{ConfigError, paths, store};

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let global_path = match cli.config {
        Some(path) => path,
        None => paths::global_config_file().ok_or(ConfigError::NoConfigDir)?,
    };

    match cli.command {
        Some(Command::Config(command)) => run_config(command, &global_path),
        Some(Command::Roles) => commands::roles(&global_path).await,
        Some(Command::Swap {
            role,
            provider,
            model,
        }) => commands::swap(&global_path, role, provider, &model).await,
        Some(Command::Detect { apply }) => commands::detect(&global_path, apply).await,
        Some(Command::Run { goal, workspace }) => {
            commands::run(
                &global_path,
                &goal.join(" "),
                workspace,
                cli.mode,
                cli.permissions,
            )
            .await
        }
        None => shell::run(&global_path, cli.mode, cli.permissions).await,
    }
}

fn run_config(command: ConfigCommand, global_path: &Path) -> Result<()> {
    match command {
        ConfigCommand::Path => println!("{}", global_path.display()),
        ConfigCommand::Init { force } => {
            store::init(global_path, force)?;
            println!("Created {}", global_path.display());
        }
        ConfigCommand::Show => {
            let loaded = load(global_path)?;
            print!("{}", toml::to_string_pretty(&loaded.config.redacted())?);
        }
        ConfigCommand::Check => {
            let loaded = load(global_path)?;
            describe_sources(&loaded);
            let warnings = loaded.config.warnings();
            if warnings.is_empty() {
                println!("OK: no problems found.");
            } else {
                for warning in &warnings {
                    println!("warning: {warning}");
                }
            }
        }
    }
    Ok(())
}

fn load(global_path: &Path) -> Result<store::Loaded> {
    let cwd = std::env::current_dir().context("could not read the current directory")?;
    Ok(store::load(global_path, &cwd)?)
}

fn describe_sources(loaded: &store::Loaded) {
    if loaded.global_exists {
        println!("global:  {}", loaded.global_path.display());
    } else {
        println!(
            "global:  {} (not found, using defaults; run `cwsh config init`)",
            loaded.global_path.display()
        );
    }
    if let Some(project) = &loaded.project_path {
        println!("project: {}", project.display());
    }
}
