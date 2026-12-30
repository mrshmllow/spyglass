use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    about,
    long_about = None,
    long_version = concat!(
        env!("CARGO_PKG_VERSION"),
        "\nLicense: ",
        env!("CARGO_PKG_LICENSE")
    )
)]
pub struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Wrap Minecraft.
    ///
    /// You should pass this as a launcher wrapper command, ie `spyglass wrap --`.
    Wrap {
        /// Command to wrap, with its arguments.
        #[arg(last = true, required = true)]
        arguments: Vec<String>,
    },
}
