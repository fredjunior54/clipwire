mod client;
mod clipboard;
mod desktop;
mod pairing;
mod protocol;
mod server;
mod state;
mod tls;

use clap::Parser;

#[derive(Parser)]
#[command(name = "clipwire", about = "Sync clipboards across Linux desktops over TLS", version = concat!("version ", env!("CARGO_PKG_VERSION")))]
struct Cli {}

fn main() {
    Cli::parse();
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::INFO)
        .init();
    if let Err(error) = desktop::run() {
        eprintln!("Error: {error}");
        std::process::exit(1);
    }
}
