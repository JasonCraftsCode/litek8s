use anyhow::Result;
use clap::{Parser, Subcommand};
use litek8s_actors::{contract, coordinator, harness, inventory, pilot, rehearsal, runner};
use serde_json::json;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    version,
    about = "Run one independent actor component or a disposable offline trial"
)]
struct Args {
    #[command(subcommand)]
    command: Command,
}
#[derive(clap::Args)]
struct Config {
    #[arg(long)]
    config: PathBuf,
}

#[derive(Subcommand)]
enum Command {
    /// Watch one reviewed assignment through the private management interface.
    Supervise(Config),
    /// Check fixture and schema integrity. Does not open a journal.
    Contract,
    /// Run both policy catalogs, all harness fixtures and the scripted D1–D4 pilot.
    Rehearse,
    /// Exercise scoped repository access on disposable, locally created inputs.
    RepositoryTrial {
        #[arg(long)]
        git: PathBuf,
        #[arg(long)]
        git_sha256: String,
    },
    /// Stage one approved public document for a later, separate review.
    DocumentStage {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        approved: String,
    },
    /// Read the pinned two-file review snapshot from the disposable stock repository.
    RepositorySnapshot {
        #[arg(long)]
        git: PathBuf,
        #[arg(long)]
        git_sha256: String,
    },
    /// Inspect one connected review export without starting a build or publishing.
    RepositoryStage {
        #[arg(long)]
        git: PathBuf,
        #[arg(long)]
        git_sha256: String,
        #[arg(long)]
        review: PathBuf,
        #[arg(long)]
        review_sha256: String,
    },
    /// Private paired command for the disposable, offline repository.py supervisor.
    RepositoryKvmTrial {
        #[arg(long)]
        git: PathBuf,
        #[arg(long)]
        git_sha256: String,
        #[arg(long)]
        approved: String,
        #[arg(long)]
        source_key: String,
        #[arg(long)]
        supervisor_key: String,
        #[arg(long, requires = "review_sha256")]
        review: Option<PathBuf>,
        #[arg(long, requires = "review")]
        review_sha256: Option<String>,
    },
    /// Inspect the native Goose tool catalog before admitting a model request.
    GooseTrial {
        #[arg(long)]
        goose: PathBuf,
        #[arg(long)]
        goose_sha256: String,
    },
    /// Run the pinned, separately built Rig SDK worker in isolation.
    RigTrial {
        #[arg(long)]
        worker: PathBuf,
        #[arg(long)]
        worker_sha256: String,
    },
    /// Inventory a local Pi SDK or run the isolated scripted-provider trial with both pins.
    PiTrial {
        #[arg(long)]
        node: PathBuf,
        #[arg(long)]
        sdk: PathBuf,
        #[arg(long, requires = "sdk_sha256")]
        node_sha256: Option<String>,
        #[arg(long, requires = "node_sha256")]
        sdk_sha256: Option<String>,
    },
    /// Deliver a verified witness snapshot to one pinned hint or billing receiver.
    Relay {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        evidence: PathBuf,
    },
    /// Print only the public verification key for an existing private witness seed.
    WitnessKey {
        #[arg(long)]
        signing_key: PathBuf,
    },
    /// Mirror one evidence page and acknowledge reservations, or verify a local export.
    Witness {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        export: bool,
    },
    /// Offline snapshot, writer fencing and recovery for the synthetic site.
    Custody {
        #[command(subcommand)]
        action: litek8s_actors::store::recovery::operator::Action,
    },
    /// Retire one suspended SQLite tenant using independent, signed authorization.
    Retirement {
        #[command(subcommand)]
        action: litek8s_actors::store::retirement::Action,
    },
    /// Insert one new tenant with a separate provisioning credential.
    #[cfg(feature = "postgres")]
    ProvisionPostgres(Config),
    /// Inspect the selected coordinator profile without starting services.
    Preflight(Config),
    /// Private actor HTTPS and MCP endpoints.
    Coordinator(Config),
    #[cfg(target_os = "linux")]
    #[command(hide = true)]
    WorkerSdk { revision: String },
    /// Retrieve and process one approved task through the pinned gateway.
    Worker {
        #[arg(long)]
        attempt: String,
        #[arg(long)]
        deadline: i64,
        #[arg(long)]
        bridge: std::net::SocketAddrV4,
    },
    /// Synthetic inventory with a separate receipt database.
    Inventory(Config),
}

// Static musl binaries can start with too little discoverable main-thread
// stack for Cedar's recursion guard. RUST_MIN_STACK only affects spawned
// threads. Give catalog compilation and local evaluation a known stack even
// when running directly from the scratch image.
fn main() -> Result<()> {
    std::thread::Builder::new()
        .name("actors".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(run)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn run() -> Result<()> {
    let output = match Args::parse().command {
        Command::Supervise(cfg) => coordinator::watch::run(&cfg.config).await?,
        Command::Contract => {
            let suite = contract::verify_cases(contract::CASES)?;
            json!({"version":suite["version"],"cases":suite["cases"].as_array().unwrap().len()})
        }
        Command::Rehearse => {
            json!({"actors":rehearsal::rehearse()?,"harness":harness::rehearse()?,"pilot":pilot::rehearse()?})
        }
        Command::RepositoryTrial { git, git_sha256 } => {
            pilot::repository::trial(&git, &git_sha256)?
        }
        Command::DocumentStage { config, approved } => {
            pilot::document::stage(&config, &approved).await?
        }
        Command::RepositorySnapshot { git, git_sha256 } => {
            pilot::repository::snapshot(&git, &git_sha256)?
        }
        Command::RepositoryStage {
            git,
            git_sha256,
            review,
            review_sha256,
        } => pilot::repository::stage(&git, &git_sha256, &review, &review_sha256)?,
        Command::RepositoryKvmTrial {
            git,
            git_sha256,
            approved,
            source_key,
            supervisor_key,
            review,
            review_sha256,
        } => pilot::repository::kvm::paired(
            &git,
            &git_sha256,
            &approved,
            &source_key,
            &supervisor_key,
            review.as_deref().zip(review_sha256.as_deref()),
        )?,
        Command::GooseTrial {
            goose,
            goose_sha256,
        } => harness::goose::trial(&goose, &goose_sha256)?,
        Command::RigTrial {
            worker,
            worker_sha256,
        } => harness::rig::trial(&worker, &worker_sha256)?,
        Command::PiTrial {
            node,
            sdk,
            node_sha256,
            sdk_sha256,
        } => harness::pi::trial(&node, &sdk, node_sha256.as_deref(), sdk_sha256.as_deref())?,
        Command::Relay { config, evidence } => {
            litek8s_actors::relay::run(&config, &evidence).await?
        }
        Command::WitnessKey { signing_key } => litek8s_actors::witness::public_key(&signing_key)?,
        Command::Witness { config, export } => {
            litek8s_actors::witness::run(&config, export).await?
        }
        Command::Custody { action } => action.run()?,
        Command::Retirement { action } => action.run()?,
        #[cfg(feature = "postgres")]
        Command::ProvisionPostgres(c) => coordinator::provision_postgres(&c.config)?,
        Command::Preflight(c) => coordinator::preflight(&c.config)?,
        Command::Coordinator(c) => return coordinator::run(&c.config).await,
        #[cfg(target_os = "linux")]
        Command::WorkerSdk { revision } => return runner::worker::sdk(&revision),
        Command::Worker {
            attempt,
            deadline,
            bridge,
        } => return runner::worker::run(&attempt, deadline, bridge).await,
        Command::Inventory(c) => return inventory::run(&c.config).await,
    };
    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}
