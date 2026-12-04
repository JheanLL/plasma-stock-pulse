pub mod alerts;
pub mod config_store;
pub mod daemon;
pub mod market_hours;
pub mod models;
pub mod news;
pub mod providers;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
