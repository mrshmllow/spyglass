use std::{fmt::Display, str::FromStr};

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
pub struct Cli {
    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Wrap Minecraft.
    ///
    /// You should pass this as a launcher wrapper command, ie `comp wrap --`.
    Wrap {
        #[arg(long, value_name = ":kdl | :luau | <CONFIG_PLUGIN>", default_value_t = ConfigPlugin::BuiltinKdl)]
        config_plugin: ConfigPlugin,

        /// Command to wrap, with its arguments.
        #[arg(last = true, required = true)]
        arguments: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub enum ConfigPlugin {
    BuiltinLuau,
    BuiltinKdl,
    Custom(String),
}

impl FromStr for ConfigPlugin {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            ":luau" => Ok(Self::BuiltinLuau),
            ":kdl" => Ok(Self::BuiltinKdl),
            str => Ok(Self::Custom(str.to_string())),
        }
    }
}

impl Display for ConfigPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BuiltinKdl => write!(f, ":kdl"),
            Self::BuiltinLuau => write!(f, ":luau"),
            Self::Custom(str) => write!(f, "{str}"),
        }
    }
}
