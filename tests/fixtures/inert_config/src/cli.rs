use clap::{Parser, Subcommand};

/// Command-line options.
#[derive(Debug, Parser)]
pub struct Cli {
    /// Path to the config file.
    #[arg(long, default_value = "svc.json")]
    pub config: String,
    /// Print what would change without changing it.
    #[arg(long)]
    pub dry_run: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    Serve {
        #[arg(long, default_value_t = 8080)]
        port: u16,
        #[arg(long, default_value_t = 4)]
        workers: usize,
    },
    Check,
}
