use clap::Parser;

#[derive(Parser, Debug)]
#[command(
    name = "clipwire",
    about = "Sync clipboard across machines via TCP/IP",
    version = concat!("version ", env!("CARGO_PKG_VERSION"))
)]
pub struct Cli {
    /// Run in server mode
    #[arg(long)]
    pub server: bool,

    /// Bind address (server mode)
    #[arg(long, default_value = "0.0.0.0")]
    pub bind: String,

    /// Port number
    #[arg(long, default_value = "8484")]
    pub port: u16,

    /// Join a server (client mode)
    #[arg(long)]
    pub join: Option<String>,
}
