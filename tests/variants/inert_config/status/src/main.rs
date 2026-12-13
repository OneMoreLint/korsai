mod cli;
mod config;
mod protocol;
mod report;

use clap::Parser;

fn main() {
    let cli = cli::Cli::parse();
    let text = std::fs::read_to_string(&cli.config).unwrap_or_else(|_| String::from("{}"));
    let mut config = config::load(&text).unwrap_or_default();
    config.timeout_secs = 5;
    let config::Config { host, .. } = &config;
    println!("listening on {host}:{}", config.port);
    println!("database at {}", config.database.url);
    println!("{}", config::show(&config));
    match cli.command {
        cli::Command::Serve { port, .. } => println!("serve on {port}"),
        cli::Command::Check => println!("{} {:?} {:?}", report::summary(&text), protocol::price(&text), protocol::max_items(&text)),
    }
}
