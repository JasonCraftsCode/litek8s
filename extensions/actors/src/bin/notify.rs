//! Optional private notification sender. No coordinator, credential or Pod
//! access. Every destination is a synthetic contact on this machine.
use anyhow::Result;
use clap::{Parser, Subcommand};
use litek8s_actors::notifications as n;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Replay all six paging fixtures against private sockets.
    Trial,
    /// Start the loopback sender with mutually authenticated HTTPS ingress.
    Serve {
        #[arg(long)]
        config: PathBuf,
    },
    /// Capture synthetic notices on a private Unix socket.
    Receiver {
        #[arg(long)]
        socket: PathBuf,
        #[arg(long)]
        db: PathBuf,
    },
    /// Capture synthetic notices via mutually authenticated HTTPS.
    Webhook {
        #[arg(long)]
        config: PathBuf,
    },
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Args::parse().command {
        Command::Trial => {
            println!("{}", n::trial()?);
            Ok(())
        }
        Command::Serve { config } => n::serve(&config).await,
        Command::Receiver { socket, db } => n::receiver(&socket, &db).await,
        Command::Webhook { config } => n::webhook(&config).await,
    }
}
