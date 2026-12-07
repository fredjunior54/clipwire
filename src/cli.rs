use clap::{Parser, Subcommand};
use std::net::SocketAddr;

#[derive(Parser)]
#[command(
    name = "clipwire",
    about = "Sync clipboard across machines via TCP/IP",
    version = concat!("version ", env!("CARGO_PKG_VERSION"))
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Listen for paired clients and interactive pairing requests
    Serve {
        /// IP address and port to listen on
        #[arg(long, default_value = "0.0.0.0:8484")]
        listen: SocketAddr,
    },
    /// Pair with a server at HOST or HOST:PORT
    Pair { server: String },
    /// Sync with the saved server
    Connect,
}
