use std::path::PathBuf;

use clap::Parser;
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "stock-pulse-daemon", about = "Plasma Stock Pulse real-time background daemon")]
struct Args {
    /// Bind address (loopback recommended)
    #[arg(long, default_value = "127.0.0.1")]
    host: String,

    /// Loopback HTTP/WebSocket API port
    #[arg(long, env = "PLASMA_STOCK_PULSE_PORT", default_value_t = 17429)]
    port: u16,

    /// Custom config.json path
    #[arg(long)]
    config: Option<PathBuf>,

    /// Enable debug logging
    #[arg(long)]
    debug: bool,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    let filter = if args.debug {
        EnvFilter::new("plasma_stock_pulse=debug,stock_pulse_daemon=debug")
    } else {
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new("plasma_stock_pulse=info,stock_pulse_daemon=info"))
    };

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .init();

    plasma_stock_pulse::daemon::serve(args.host, args.port, args.config).await;
}
