//! Local CEL/Cedar comparison. No service or journal is opened.
use anyhow::{Result, ensure};
use clap::Parser;
use litek8s_actors::policy::{CatalogSpec, Engine, local_catalog, shadow_report};
use std::{fs::File, io::Read, path::PathBuf};

#[derive(Parser)]
struct Args {
    /// Current local catalog. Defaults to the embedded starter JSON.
    #[arg(long)]
    current: Option<PathBuf>,
    /// Proposed local catalog. Defaults to a new native Cedar revision.
    #[arg(long)]
    candidate: Option<PathBuf>,
}

fn read(path: PathBuf) -> Result<CatalogSpec> {
    let mut data = Vec::new();
    File::open(path)?
        .take(512 * 1024 + 1)
        .read_to_end(&mut data)?;
    local_catalog(&data)
}

fn run(args: Args) -> Result<()> {
    let current = match args.current {
        Some(path) => read(path)?,
        None => local_catalog(include_bytes!("../policies/starter.json"))?,
    };
    let next = match args.candidate {
        Some(path) => read(path)?,
        None => CatalogSpec::starter(
            &current.tenant,
            current.revision.saturating_add(1),
            Engine::Cedar,
            current.reviewers.clone(),
        ),
    };
    let report = shadow_report(current, next)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    ensure!(
        report["decisionsMatch"] == true,
        "policy decision mismatch or unavailable evaluation"
    );
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    std::thread::Builder::new()
        .stack_size(8 * 1024 * 1024)
        .spawn(move || run(args))?
        .join()
        .map_err(|_| anyhow::anyhow!("shadow comparison interrupted"))?
}
