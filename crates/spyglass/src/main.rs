use clap::Parser;
use tracing::{info, trace};

use crate::{
    cli::{Cli, Commands},
    config::ConfigEngine,
};

mod cli;
mod compositor;
mod config;
mod error;
mod image_thread;
mod xkb_state;

fn init_tracing() {
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .finish();

    tracing::subscriber::set_global_default(subscriber).expect("setting default subscriber failed");
}

fn main() -> miette::Result<()> {
    init_tracing();

    let args = Cli::parse();

    let Commands::Wrap {
        arguments,
        config_plugin,
        // config,
        ..
    } = args.command;

    info!(config_plugin = ?config_plugin);
    trace!(arguments = ?arguments);

    let config = ConfigEngine::new(config_plugin)?;

    compositor::run(config, &arguments)?;

    Ok(())
}
