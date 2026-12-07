mod cli;
mod client;
mod clipboard;
mod pairing;
mod protocol;
mod server;
mod state;
mod tls;

use clap::{CommandFactory, Parser};
use cli::{Cli, Command};
use std::sync::Arc;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::INFO)
        .init();
    if let Err(error) = run(Cli::parse()).await {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    let Some(command) = cli.command else {
        println!("clipwire version {}\n", env!("CARGO_PKG_VERSION"));
        Cli::command().print_help().map_err(|e| e.to_string())?;
        println!();
        return Ok(());
    };
    let state = state::State::open()?;
    match command {
        Command::Serve { listen } => {
            server::run(listen, state, Arc::from(clipboard::detect_backend()?)).await
        }
        Command::Pair { server } => pairing::run(&server, &state).await,
        Command::Connect => {
            let stream = pairing::connect(&state.pairing()?).await?;
            client::run(stream, Arc::from(clipboard::detect_backend()?)).await
        }
    }
}
