//! `ai git`: git through GitButler's `but`, told in plain text for agents to act on with `but`.
//!
//! `ai git status` reads `but status --json`, and from git the target's name and the linked
//! worktrees' folders, and prints the workspace with no colour, no drawing and no hints
//! ([`status`]); [`read`] runs `but` and reads git.

pub mod read;
pub mod status;

use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};

/// `ai git`.
#[derive(Args)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(
        about = "the workspace in plain text: uncommitted changes, stacks and the target.",
        after_help = "Reads but status --json. Commits show but's id, branches their full \
                      name and uncommitted files their path, as but's commands take them. but \
                      finds a file by its path only in the checkout it runs in, so run it in the \
                      one the file is listed under: the main checkout or the worktree's folder. \
                      Commits only on a branch's remote are counted where but's JSON lists them. It \
                      leaves out other versions of the branch's commits, and those of a worktree's \
                      branch, and does not tell whether branch and remote have diverged. While \
                      but resolve has a commit's conflicts to resolve, shows its files instead."
    )]
    Status,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        match self.command {
            Command::Status => {
                let dir = env::current_dir().context("Cannot tell the current directory.")?;
                let text = read::status(&dir)?;
                io::stdout().lock().write_all(text.as_bytes())?;
                Ok(ExitCode::SUCCESS)
            }
        }
    }
}
