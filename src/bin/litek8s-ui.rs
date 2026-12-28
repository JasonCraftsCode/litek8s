use clap::Parser;

#[derive(Parser)]
#[command(name = "litek8s-ui", version = litek8s::config::VERSION, about = "Terminal UI for litek8s and Kubernetes clusters")]
struct Cli {
    #[command(flatten)]
    ui: litek8s::ui::UiArgs,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let args = Cli::parse();
    let sibling = std::env::current_exe()?.with_file_name("litek8s");
    let cli = if sibling.is_file() { sibling } else { "litek8s".into() };
    litek8s::ui::run_with_cli(args.ui, cli).await
}
