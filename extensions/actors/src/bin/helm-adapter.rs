//! Host-only release boundary. Never deploy with actor or Job credentials.
use anyhow::Result;
use clap::{Parser, Subcommand};
use litek8s_actors::helm::live;
use std::path::PathBuf;

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    cmd: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Emit named RBAC, reserved history slots and a validating admission policy.
    Render {
        #[arg(long)]
        namespace: String,
        #[arg(long)]
        release: String,
        #[arg(long)]
        runner_namespace: String,
    },
    /// Trusted local cluster administrator entry point.
    Admin {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
    /// Process one short-lived signed policy decision.
    Actor {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        token: PathBuf,
    },
}
fn main() -> Result<()> {
    let result = match Args::parse().cmd {
        Command::Render {
            namespace,
            release,
            runner_namespace,
        } => live::render(&namespace, &release, &runner_namespace),
        Command::Admin { config, request } => live::admin(&config, &request),
        Command::Actor { config, token } => live::actor(&config, &token),
    };
    // Uniform response for absent, ungranted, malformed and stale requests.
    // Never print child output, kube errors, authorization or release data.
    match result {
        Ok(output) => println!("{}", serde_json::to_string(&output)?),
        Err(_) => {
            println!("{{\"error\":\"unavailable\"}}");
            std::process::exit(1)
        }
    }
    Ok(())
}
