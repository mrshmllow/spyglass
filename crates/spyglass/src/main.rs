use clap::Parser;
use tracing::trace;

use crate::{
    cli::{Cli, Commands},
    config::ConfigEngine,
};

mod cli;
mod compositor;
mod config;
mod error;
mod hermes_watcher;
mod image_thread;
mod ui;
mod xkb_state;

pub const ADWAITA_SANS_REGULAR_BYTES: &[u8; 879_797] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/fonts/adwaita/adwaita-sans/AdwaitaSans-Regular.ttf"
));

pub const ADWAITA_SANS_ITALIC_BYTES: &[u8; 910_352] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/fonts/adwaita/adwaita-sans/AdwaitaSans-Italic.ttf"
));

pub const ADWAITA_MONO_BYTES: &[u8; 1_419_152] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/fonts/adwaita/adwaita-mono/AdwaitaMono-Regular.ttf"
));

fn init_tracing() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn,spyglass=info"));

    let subscriber = tracing_subscriber::fmt().with_env_filter(filter).finish();

    tracing::subscriber::set_global_default(subscriber).expect("setting default subscriber failed");
}

fn main() -> miette::Result<()> {
    init_tracing();

    let args = Cli::parse();

    let Commands::Wrap {
        arguments,
        // config,
        ..
    } = args.command;

    trace!(arguments = ?arguments);

    let config = ConfigEngine::new()?;

    compositor::run(config, &arguments)?;

    Ok(())
}
