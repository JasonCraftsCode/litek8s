//! Read a signed witness export. This command has no journal access.
use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(about = "Check a signed oversight history and print its redacted incident timeline")]
struct Args {
    /// Independent witness JSON export.
    #[arg(long)]
    evidence: PathBuf,
    /// Enrolled tenant, from outside the export.
    #[arg(long)]
    tenant: String,
    /// Pinned Ed25519 witness verification key, 64 hex digits.
    #[arg(long)]
    public_key: String,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let report = litek8s_actors::timeline::read(&args.evidence, &args.tenant, &args.public_key)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
