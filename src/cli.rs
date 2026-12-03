//! Command-line interface of `cwsh`.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::config::{ProviderId, Role};
use crate::policy::{InteractionMode, PermissionMode};

#[derive(Debug, Parser)]
#[command(
    name = "cwsh",
    version,
    about = "corewave-shell: orchestrate your AIs from one terminal"
)]
pub struct Cli {
    /// Use this config file instead of ~/.config/corewave-shell/config.toml
    #[arg(long, global = true, value_name = "PATH")]
    pub config: Option<PathBuf>,

    /// Interaction mode: chat, research, plan, execute, or auto
    #[arg(long, global = true, value_enum)]
    pub mode: Option<InteractionMode>,

    /// Permission profile: ask, auto, plan, or skip
    #[arg(long, global = true, value_enum)]
    pub permissions: Option<PermissionMode>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Inspect and manage configuration
    #[command(subcommand)]
    Config(ConfigCommand),

    /// Show which provider and model serves each role
    Roles,

    /// Hot-swap the subagent for a role and save it to the config
    Swap {
        /// coder, architect, blender_script, qa_tester or local_bg
        role: Role,
        /// anthropic, deepseek, openai, gemini, junie, claude_code or ollama
        provider: ProviderId,
        /// Model name as the provider expects it (use `default` for junie)
        model: String,
    },

    /// Find the AI tools already installed here (Claude Code, Junie, ...)
    Detect {
        /// Enable what was found and save it to the config
        #[arg(long)]
        apply: bool,
    },

    /// Give Claude Opus a goal: it plans, delegates to the roles, and validates
    Run {
        /// What you want done
        #[arg(required = true, num_args = 1..)]
        goal: Vec<String>,

        /// Directory subagents work in (default: the current directory)
        #[arg(long, value_name = "DIR")]
        workspace: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print the path of the global config file
    Path,
    /// Print the effective configuration (API keys are masked)
    Show,
    /// Create the default, commented config file
    Init {
        /// Overwrite an existing file
        #[arg(long)]
        force: bool,
    },
    /// Validate the configuration and report warnings
    Check,
}
