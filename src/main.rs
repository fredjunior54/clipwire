mod cli;
mod client;
mod clipboard;
mod protocol;
mod server;

use clap::{CommandFactory, Parser};
use std::sync::Arc;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::INFO)
        .init();

    let cli = cli::Cli::parse();

    // No arguments: print the version, then the full help, and exit normally (status 0)
    if std::env::args_os().len() == 1 {
        println!("clipwire version {}", env!("CARGO_PKG_VERSION"));
        println!();

        let mut cmd = cli::Cli::command();
        cmd.print_help().expect("failed to print help");
        println!();
        std::process::exit(0);
    }

    let clipboard = match clipboard::detect_backend() {
        Ok(cb) => Arc::from(cb),
        Err(e) => {
            tracing::error!("Clipboard detection failed: {}", e);
            std::process::exit(1);
        }
    };

    if cli.server {
        tracing::info!("🚀 Starting in server mode");
        if let Err(e) = server::run(&cli.bind, cli.port, clipboard).await {
            tracing::error!("Server error: {}", e);
            std::process::exit(1);
        }
    } else if let Some(join_addr) = cli.join {
        tracing::info!("🚀 Starting in client mode, joining {}", join_addr);
        let addr = if join_addr.contains(':') {
            join_addr
        } else {
            format!("{}:{}", join_addr, cli.port)
        };
        if let Err(e) = client::run(&addr, clipboard).await {
            tracing::error!("Client error: {}", e);
            std::process::exit(1);
        }
    } else {
        tracing::error!("Must specify either --server or --join <address>");
        std::process::exit(1);
    }
}
