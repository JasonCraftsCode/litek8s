//! Independent cluster administrator tools for a single-server protected trial.
use anyhow::Result;
use clap::{Parser, Subcommand};
use litek8s_actors::runner::verifier;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    cmd: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Validate host and cluster state, serve admission and renew evidence.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
    /// Send one administrator request to the private local control socket.
    Control {
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
}

fn main() -> Result<()> {
    match Args::parse().cmd {
        Command::Serve { config } => verifier::serve(&config),
        Command::Control { socket, request } => {
            println!(
                "{}",
                serde_json::to_string_pretty(&verifier::request(&socket, &request)?)?
            );
            Ok(())
        }
    }
}
